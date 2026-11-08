//! The samples: a value of each domain, and the worked example of one feature through every layer,
//! which a copy follows and then deletes. A sample is found by its public id, and the row's id
//! stays in the server: only [`ArchiveTarget`] holds it, between the read and the write of one
//! transaction.

use time::OffsetDateTime;

use crate::{
    Error, ReadConn, TxnAt, WriteConn,
    prelude::*,
    schema::samples,
    types::{
        NonEmptyBytea, NonEmptyText, NonNegBigint, NonNegInt, NonNegSmallint, PosBigint, PosInt,
        PosSmallint, SampleId, Tautology, Uuidv7,
    },
};

/// A sample as a caller writes it: a value of each domain, and neither id nor time, as the database
/// gives the one and [`create`] makes the rest.
#[derive(Debug, Clone, PartialEq, Eq, Queryable)]
pub struct NewSample {
    pub non_empty_text: NonEmptyText,
    pub non_empty_bytea: NonEmptyBytea,
    pub pos_smallint: PosSmallint,
    pub pos_int: PosInt,
    pub pos_bigint: PosBigint,
    pub non_neg_smallint: NonNegSmallint,
    pub non_neg_int: NonNegInt,
    pub non_neg_bigint: NonNegBigint,
    pub tautology: Tautology,
    pub uuidv7: Uuidv7,
}

/// A sample as a client sees it: each column but the row's id, so no sample that a query gives back
/// can put the id on the wire. Read through [`SAMPLE_COLUMNS`], whose order is the fields' own.
#[derive(Debug, Clone, PartialEq, Eq, Queryable)]
pub struct Sample {
    pub public_id: Uuidv7,
    pub created_at: OffsetDateTime,
    /// `None` until the sample is archived.
    pub archived_at: Option<OffsetDateTime>,
    pub values: NewSample,
}

type SampleColumns = (
    samples::public_id,
    samples::created_at,
    samples::archived_at,
    (
        samples::non_empty_text,
        samples::non_empty_bytea,
        samples::pos_smallint,
        samples::pos_int,
        samples::pos_bigint,
        samples::non_neg_smallint,
        samples::non_neg_int,
        samples::non_neg_bigint,
        samples::tautology,
        samples::uuidv7,
    ),
);

/// The columns of a [`Sample`], which `Queryable` reads by position and not by name: in the order
/// of its fields, and those of [`NewSample`] in a tuple of their own. A swap of two columns of one
/// type would still compile, but no two here have one type: each domain is a type of its own, and
/// `archived_at` is nullable where `created_at` isn't.
const SAMPLE_COLUMNS: SampleColumns = (
    samples::public_id,
    samples::created_at,
    samples::archived_at,
    (
        samples::non_empty_text,
        samples::non_empty_bytea,
        samples::pos_smallint,
        samples::pos_int,
        samples::pos_bigint,
        samples::non_neg_smallint,
        samples::non_neg_int,
        samples::non_neg_bigint,
        samples::tautology,
        samples::uuidv7,
    ),
);

/// Stores `sample` under a new public id, at the transaction's time, and gives it back as stored.
pub async fn create(conn: &mut WriteConn<'_>, sample: &NewSample) -> Result<Sample, Error> {
    let now = conn.now();
    let public_id = Uuidv7::new(now);
    let insert = diesel::insert_into(samples::table).values((
        samples::public_id.eq(public_id),
        samples::created_at.eq(now),
        // Written out, as each column is, though NULL is what a column left out would hold.
        samples::archived_at.eq(None::<TxnAt>),
        samples::non_empty_text.eq(&sample.non_empty_text),
        samples::non_empty_bytea.eq(&sample.non_empty_bytea),
        samples::pos_smallint.eq(sample.pos_smallint),
        samples::pos_int.eq(sample.pos_int),
        samples::pos_bigint.eq(sample.pos_bigint),
        samples::non_neg_smallint.eq(sample.non_neg_smallint),
        samples::non_neg_int.eq(sample.non_neg_int),
        samples::non_neg_bigint.eq(sample.non_neg_bigint),
        samples::tautology.eq(sample.tautology),
        samples::uuidv7.eq(sample.uuidv7),
    ));
    let stored: Sample = insert.returning(SAMPLE_COLUMNS).get_returned(conn).await?;
    // No domain changes the value it takes, and the table has no default or trigger, so the row
    // holds what was written. A difference is a bug here, in a domain or in a type's `ToSql`.
    let written =
        Sample { public_id, created_at: now.get(), archived_at: None, values: sample.clone() };
    assert_eq!(stored, written);
    Ok(stored)
}

/// The sample that `public_id` names, archived or not.
pub async fn find_by_public_id(
    conn: &mut ReadConn<'_>,
    public_id: Uuidv7,
) -> Result<Option<Sample>, Error> {
    let find = samples::table.filter(samples::public_id.eq(public_id)).select(SAMPLE_COLUMNS);
    let found: Option<Sample> = find.get_one(conn).await.optional()?;
    if let Some(sample) = &found {
        assert_eq!(sample.public_id, public_id);
    }
    Ok(found)
}

/// Up to `limit` samples, archived or not, in the order of their public ids: those after `after`,
/// or from the first. A version 7 starts with its time, so that is the order they were made in, to
/// the millisecond. A `u16`, so that the read is bounded whatever the caller asks.
///
/// A `LIMIT` of its own, and not a check of the count: the query matches more than `limit`
/// whenever a page has a next one. #39 adds the methods that check a count.
pub async fn list_after_public_id(
    conn: &mut ReadConn<'_>,
    after: Option<Uuidv7>,
    limit: u16,
) -> Result<Vec<Sample>, Error> {
    let mut list = samples::table
        .select(SAMPLE_COLUMNS)
        .order(samples::public_id)
        .limit(i64::from(limit))
        .into_boxed();
    if let Some(after) = after {
        list = list.filter(samples::public_id.gt(after));
    }
    let samples: Vec<Sample> = list.load(conn).await?;
    assert!(samples.len() <= usize::from(limit), "{} rows", samples.len());
    // What keyset paging rests on: a page whose rows were out of order, or not all after `after`,
    // would make the next page skip or repeat samples.
    for pair in samples.windows(2) {
        assert!(
            pair[0].public_id < pair[1].public_id,
            "{} {}",
            *pair[0].public_id,
            *pair[1].public_id
        );
    }
    if let Some(after) = after {
        for sample in &samples {
            assert!(sample.public_id > after, "{} after {}", *sample.public_id, *after);
        }
    }
    Ok(samples)
}

/// What archiving a sample reads first: the row's id, to archive it by, and whether it is archived
/// already. Only a row makes one, as only a row makes a [`SampleId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Queryable)]
pub struct ArchiveTarget {
    pub id: SampleId,
    pub archived: bool,
}

/// What [`archive_by_id`] needs of the sample that `public_id` names.
pub async fn find_archive_target_by_public_id(
    conn: &mut ReadConn<'_>,
    public_id: Uuidv7,
) -> Result<Option<ArchiveTarget>, Error> {
    let find = samples::table
        .filter(samples::public_id.eq(public_id))
        .select((samples::id, samples::archived_at.is_not_null()));
    find.get_one(conn).await.optional()
}

/// Archives the sample of `id` at the transaction's time, and gives it back as stored.
///
/// The update is guarded by `archived_at IS NULL`, so it never moves the time of a sample that is
/// archived already: that sample is no row, and so `NotFound`. A caller reads the [`ArchiveTarget`]
/// first, in the same transaction, and archives only a sample that isn't. Another transaction that
/// archives it in between fails this one to serialize, which runs it again from that read. So the
/// `NotFound` can't happen to such a caller, and is an error and not an outcome.
pub async fn archive_by_id(conn: &mut WriteConn<'_>, id: SampleId) -> Result<Sample, Error> {
    let now = conn.now();
    let unarchived =
        samples::table.filter(samples::id.eq(id)).filter(samples::archived_at.is_null());
    let update = diesel::update(unarchived).set(samples::archived_at.eq(now));
    let sample: Sample = update.returning(SAMPLE_COLUMNS).get_returned(conn).await?;
    assert_eq!(sample.archived_at, Some(now.get()));
    Ok(sample)
}
