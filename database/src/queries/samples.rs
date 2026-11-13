//! The samples: a value of each domain, and the worked example of one feature through every layer,
//! which a copy follows and then deletes. A sample is found by its public id, and the row's id
//! stays in the server: only [`ArchiveTarget`] holds it, between the read and the write of one
//! transaction.
//!
//! Its `secret` is sealed: [`create`] takes a [`Ciphertext`] of [`SecretClass`] for it, which only
//! `seal` makes, so the column holds what a cipher sealed under that class's key and nothing
//! else, and a read gives the sealed bytes back. A ciphertext of another class doesn't compile
//! there:
//!
//! ```compile_fail,E0308
//! use database::{WriteConnection, queries::samples::{self, NewSample}};
//!
//! async fn store(
//!     connection: &mut WriteConnection<'_>,
//!     sample: &NewSample,
//!     secret: &seal::Ciphertext<seal::Regular>,
//!     note: Option<&seal::Ciphertext<seal::Regular>>,
//!     secret_blind_index: &blind_index::SampleSecretLowerBlindIndex,
//! ) {
//!     let _ = samples::create(connection, sample, secret, note, secret_blind_index).await;
//! }
//! ```
//!
//! where one of its class does, so the error above is about the class:
//!
//! ```
//! use database::{WriteConnection, queries::samples::{self, NewSample}};
//!
//! async fn store(
//!     connection: &mut WriteConnection<'_>,
//!     sample: &NewSample,
//!     secret: &seal::Ciphertext<seal::Sensitive>,
//!     note: Option<&seal::Ciphertext<seal::Regular>>,
//!     secret_blind_index: &blind_index::SampleSecretLowerBlindIndex,
//! ) {
//!     let _ = samples::create(connection, sample, secret, note, secret_blind_index).await;
//! }
//! ```
//!
//! Its `note` is sealed too, under [`NoteClass`], and optional: `None` stores `NULL`, and no
//! ciphertext, and a read gives `None` back. A caller seals the two in one call, each a ciphertext
//! of its own class, and opens them in one, as the class of each column, as `seal::Seal::seal`
//! and `seal::Open::open` say. A note of the
//! secret's class doesn't compile either:
//!
//! ```compile_fail,E0308
//! use database::{WriteConnection, queries::samples::{self, NewSample}};
//!
//! async fn store(
//!     connection: &mut WriteConnection<'_>,
//!     sample: &NewSample,
//!     secret: &seal::Ciphertext<seal::Sensitive>,
//!     note: Option<&seal::Ciphertext<seal::Sensitive>>,
//!     secret_blind_index: &blind_index::SampleSecretLowerBlindIndex,
//! ) {
//!     let _ = samples::create(connection, sample, secret, note, secret_blind_index).await;
//! }
//! ```
//!
//! Beside it, `secret_blind_index` holds the secret's blind index, [`SecretBlindIndex`], which only
//! `blind_index` makes, and which is the same each time for one secret, where its ciphertext isn't.
//! So a sample is found by its secret with [`find_by_secret_blind_index`], and the column's unique
//! index refuses a second sample with the first's secret.

use std::num::NonZeroU16;

use seal::Ciphertext;

use time::OffsetDateTime;

use crate::{
    Error, Page, ReadConnection, TransactionAt, WriteConnection,
    prelude::*,
    schema::samples,
    types::{
        BlindIndex, NonEmptyBytea, NonEmptyText, NonNegativeBigint, NonNegativeInteger,
        NonNegativeSmallint, PositiveBigint, PositiveInteger, PositiveSmallint, SampleId,
        SealedBytea, Tautology, Uuidv7,
    },
};

/// The class that `secret` is sealed under, which [`create`] takes and a reader opens it as. The
/// column is of its domain, `sealed_sensitive`, which holds each row to its id, whoever writes it,
/// and which only a `SealedBytea` of this class reads and writes.
pub type SecretClass = seal::Sensitive;

/// The class that `note` is sealed under, which [`create`] takes and a reader opens it as: of
/// another class than the secret's, so that one call seals both, each under its own key. The
/// column is of its domain, `sealed_regular`, as the secret's is of its own.
pub type NoteClass = seal::Regular;

/// The index that `secret_blind_index` holds of the secret, which [`create`] and
/// [`find_by_secret_blind_index`] take.
pub type SecretBlindIndex = blind_index::SampleSecretLowerBlindIndex;

/// A sample as a caller writes it: a value of each domain, and neither id nor time, as the database
/// gives the one and [`create`] makes the rest. `Selectable` so that [`Sample`] embeds it.
#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = samples, check_for_backend(diesel::pg::Pg))]
pub struct NewSample {
    pub non_empty_text: NonEmptyText,
    pub non_empty_bytea: NonEmptyBytea,
    pub positive_smallint: PositiveSmallint,
    pub positive_integer: PositiveInteger,
    pub positive_bigint: PositiveBigint,
    pub non_negative_smallint: NonNegativeSmallint,
    pub non_negative_integer: NonNegativeInteger,
    pub non_negative_bigint: NonNegativeBigint,
    pub tautology: Tautology,
    pub uuidv7: Uuidv7,
}

/// A sample as stored: each column but the row's id, so no sample that a query gives back can put
/// the id on the wire. Each query that gives one back selects it with `as_select()` or
/// `as_returning()`, which name the columns from its fields, so the two can't drift apart.
///
/// Every column but the id, as each caller shows a whole sample. Which fields a caller reads is
/// what `as_select()` can't check, as `queries` says.
#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = samples, check_for_backend(diesel::pg::Pg))]
pub struct Sample {
    pub public_id: Uuidv7,
    pub created_at: OffsetDateTime,
    /// `None` until the sample is archived.
    pub archived_at: Option<OffsetDateTime>,
    /// What [`create`] was given, sealed, for a `seal::Open` to open, as [`SecretClass`].
    pub secret: SealedBytea<SecretClass>,
    /// The tag that [`create`] was given beside `secret`, of the same secret, as
    /// [`SecretBlindIndex`] makes it. Nothing here can tell that it is: Postgres has no key to
    /// make a tag with, so a row that another writer stored can hold a tag of another secret, or
    /// of another key. A reader that opens `secret` makes its tag again and holds the two to each
    /// other.
    pub secret_blind_index: BlindIndex,
    /// What [`create`] was given, sealed, for a `seal::Open` to open, as [`NoteClass`], or `None`,
    /// as `NULL`, where it was given none.
    pub note: Option<SealedBytea<NoteClass>>,
    #[diesel(embed)]
    pub values: NewSample,
}

/// Stores `sample`, its sealed `secret`, that secret's `secret_blind_index` and its sealed `note`,
/// or `NULL` for none, under a new public id, at the transaction's time, and gives it back as
/// stored.
///
/// A `secret_blind_index` that another sample holds is refused by
/// `samples_secret_blind_index_unique`, as a `UniqueViolation`. A caller reads
/// [`exists_by_secret_blind_index`] first, in the same transaction, and creates only where it finds
/// none. Another transaction that stores the same tag in between fails this one to serialize, which
/// runs it again from that read. So the error can't happen to such a caller, and is an error and
/// not an outcome.
pub async fn create(
    connection: &mut WriteConnection<'_>,
    sample: &NewSample,
    secret: &Ciphertext<SecretClass>,
    note: Option<&Ciphertext<NoteClass>>,
    secret_blind_index: &SecretBlindIndex,
) -> Result<Sample, Error> {
    let now = connection.now();
    let public_id = Uuidv7::new(now);
    let secret = SealedBytea::from(secret);
    let note = note.map(SealedBytea::from);
    let secret_blind_index = BlindIndex::from(secret_blind_index);
    let insert = diesel::insert_into(samples::table).values((
        samples::public_id.eq(public_id),
        samples::created_at.eq(now),
        // Written out, as each column is, though NULL is what a column left out would hold.
        samples::archived_at.eq(None::<TransactionAt>),
        samples::secret.eq(&secret),
        samples::secret_blind_index.eq(&secret_blind_index),
        samples::note.eq(&note),
        samples::non_empty_text.eq(&sample.non_empty_text),
        samples::non_empty_bytea.eq(&sample.non_empty_bytea),
        samples::positive_smallint.eq(sample.positive_smallint),
        samples::positive_integer.eq(sample.positive_integer),
        samples::positive_bigint.eq(sample.positive_bigint),
        samples::non_negative_smallint.eq(sample.non_negative_smallint),
        samples::non_negative_integer.eq(sample.non_negative_integer),
        samples::non_negative_bigint.eq(sample.non_negative_bigint),
        samples::tautology.eq(sample.tautology),
        samples::uuidv7.eq(sample.uuidv7),
    ));
    let stored: Sample = insert.returning(Sample::as_returning()).get_one(connection).await?;
    // No domain changes the value it takes, and the table has no default or trigger, so the row
    // holds what was written. A difference is a bug here, in a domain or in a type's `ToSql`.
    let written = Sample {
        public_id,
        created_at: now.get(),
        archived_at: None,
        secret,
        secret_blind_index,
        note,
        values: sample.clone(),
    };
    assert_eq!(stored, written);
    Ok(stored)
}

/// The sample that `public_id` names, archived or not.
pub async fn find_by_public_id(
    connection: &mut ReadConnection<'_>,
    public_id: Uuidv7,
) -> Result<Option<Sample>, Error> {
    let find = samples::table.filter(samples::public_id.eq(public_id)).select(Sample::as_select());
    let found: Option<Sample> = find.load_at_most_one(connection).await?;
    if let Some(sample) = &found {
        assert_eq!(sample.public_id, public_id);
    }
    Ok(found)
}

/// The sample whose secret has `secret_blind_index` for its tag, archived or not. One at most, as
/// the column is unique.
pub async fn find_by_secret_blind_index(
    connection: &mut ReadConnection<'_>,
    secret_blind_index: &SecretBlindIndex,
) -> Result<Option<Sample>, Error> {
    let secret_blind_index = BlindIndex::from(secret_blind_index);
    let find = samples::table.filter(samples::secret_blind_index.eq(secret_blind_index));
    find.select(Sample::as_select()).load_at_most_one(connection).await
}

/// Whether a sample, archived or not, has `secret_blind_index` for its secret's tag: what
/// [`create`]'s caller reads first, which needs to know no more of the sample than that, and so
/// reads none of its columns.
pub async fn exists_by_secret_blind_index(
    connection: &mut ReadConnection<'_>,
    secret_blind_index: &SecretBlindIndex,
) -> Result<bool, Error> {
    let secret_blind_index = BlindIndex::from(secret_blind_index);
    let find = samples::table.filter(samples::secret_blind_index.eq(secret_blind_index));
    diesel::select(diesel::dsl::exists(find)).load_one(connection).await
}

/// What a watch of a sample reads of it: its public id, and when it was archived, if it was.
#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = samples, check_for_backend(diesel::pg::Pg))]
pub struct Archived {
    pub public_id: Uuidv7,
    /// `None` until the sample is archived.
    pub archived_at: Option<OffsetDateTime>,
}

/// Whether each sample that `public_ids` names is archived, and when, in no order: one row for each
/// that there is, and none for one that there isn't. A `u16` of them at most, so that the read is
/// bounded, which `samples_public_id_unique` answers.
pub async fn find_archived_by_public_ids(
    connection: &mut ReadConnection<'_>,
    public_ids: &[Uuidv7],
) -> Result<Vec<Archived>, Error> {
    let ids = public_ids.len();
    let count = u16::try_from(ids);
    let count = count.unwrap_or_else(|_| unreachable!("{ids} public ids, past what a read takes"));
    let find = samples::table.filter(samples::public_id.eq_any(public_ids));
    let found: Vec<Archived> =
        find.select(Archived::as_select()).load_at_most(connection, count).await?;
    for sample in &found {
        assert!(public_ids.contains(&sample.public_id), "{}", *sample.public_id);
    }
    Ok(found)
}

/// A page of up to `size` samples, archived or not, in the order of their public ids: those after
/// `after`, or from the first. A version 7 starts with its time, so that is the order they were
/// made in, to the millisecond. A `NonZeroU16`, so that the read is bounded whatever the caller
/// asks.
pub async fn list_after_public_id(
    connection: &mut ReadConnection<'_>,
    after: Option<Uuidv7>,
    size: NonZeroU16,
) -> Result<Page<Sample>, Error> {
    let mut list =
        samples::table.select(Sample::as_select()).order(samples::public_id).into_boxed();
    if let Some(after) = after {
        list = list.filter(samples::public_id.gt(after));
    }
    let page: Page<Sample> = list.load_page(connection, size).await?;
    let samples = page.rows();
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
        for sample in samples {
            assert!(sample.public_id > after, "{} after {}", *sample.public_id, *after);
        }
    }
    Ok(page)
}

/// What archiving a sample reads first: the row's id, to archive it by, and whether it is archived
/// already. Only a row makes one, as only a row makes a [`SampleId`].
#[derive(Queryable, Selectable)]
#[diesel(table_name = samples, check_for_backend(diesel::pg::Pg))]
pub struct ArchiveTarget {
    pub id: SampleId,
    /// Whether the sample has an `archived_at`, which is all that archiving it needs of the time.
    #[diesel(select_expression = samples::archived_at.is_not_null())]
    #[diesel(select_expression_type = diesel::dsl::IsNotNull<samples::archived_at>)]
    pub archived: bool,
}

/// What [`archive_by_id`] needs of the sample that `public_id` names.
pub async fn find_archive_target_by_public_id(
    connection: &mut ReadConnection<'_>,
    public_id: Uuidv7,
) -> Result<Option<ArchiveTarget>, Error> {
    let find =
        samples::table.filter(samples::public_id.eq(public_id)).select(ArchiveTarget::as_select());
    find.load_at_most_one(connection).await
}

/// Archives the sample of `id` at the transaction's time, and gives it back as stored.
///
/// The update is guarded by `archived_at IS NULL`, so it never moves the time of a sample that is
/// archived already: that sample is no row, and so [`Error::RowCount`]. A caller reads the
/// [`ArchiveTarget`] first, in the same transaction, and archives only a sample that isn't. Another
/// transaction that archives it in between fails this one to serialize, which runs it again from
/// that read. So the error can't happen to such a caller, and is an error and not an outcome.
pub async fn archive_by_id(
    connection: &mut WriteConnection<'_>,
    id: SampleId,
) -> Result<Sample, Error> {
    let now = connection.now();
    let unarchived =
        samples::table.filter(samples::id.eq(id)).filter(samples::archived_at.is_null());
    let update = diesel::update(unarchived).set(samples::archived_at.eq(now));
    let sample: Sample = update.returning(Sample::as_returning()).get_one(connection).await?;
    assert_eq!(sample.archived_at, Some(now.get()));
    Ok(sample)
}

/// Deletes the samples archived longest ago, before `before`, `batch` at most, and gives back how
/// many: fewer than `batch` where it left none. The purge that the cron `purge-archived-samples`
/// runs, a batch in each transaction. A sample that isn't archived stays, however old. A batch, as
/// a delete of each sample past the age has no bound: one that a backlog made run past
/// `statement_timeout` would fail each time after. `samples_archived_at` gives the oldest without
/// a read of the table.
pub async fn delete_archived_before(
    connection: &mut WriteConnection<'_>,
    before: OffsetDateTime,
    batch: NonZeroU16,
) -> Result<usize, Error> {
    // By another name, as diesel takes a subquery of the table that it deletes from for one that
    // reads the outer row.
    let archived_samples = diesel::alias!(samples as archived_samples);
    let archived_at = archived_samples.field(samples::archived_at);
    let oldest = archived_samples
        .select(archived_samples.field(samples::id))
        .filter(archived_at.lt(before))
        .order(archived_at)
        .limit(i64::from(batch.get()));
    let archived = samples::table.filter(samples::id.eq_any(oldest));
    diesel::delete(archived).execute_at_most(connection, usize::from(batch.get())).await
}

/// How many samples there are in each state, as one transaction saw them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Not archived yet.
    pub active: u64,
    pub archived: u64,
}

/// How many samples are in each state. Two counts in one transaction, which is `SERIALIZABLE`, so
/// both are of one snapshot, and no sample is counted twice or missed. Each reads the whole table,
/// as `samples` has no index on `archived_at`.
pub async fn count_by_state(connection: &mut ReadConnection<'_>) -> Result<Counts, Error> {
    let active = samples::table.filter(samples::archived_at.is_null()).count();
    let active: i64 = active.load_one(connection).await?;
    let archived = samples::table.filter(samples::archived_at.is_not_null()).count();
    let archived: i64 = archived.load_one(connection).await?;
    // `count` is never below zero, and its bigint is an i64.
    let count = |counted: i64| u64::try_from(counted).unwrap_or_else(|_| unreachable!("{counted}"));
    Ok(Counts { active: count(active), archived: count(archived) })
}
