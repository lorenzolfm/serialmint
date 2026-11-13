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

pub type SecretClass = seal::Sensitive;

pub type NoteClass = seal::Regular;

pub type SecretBlindIndex = blind_index::SampleSecretLowerBlindIndex;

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

#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = samples, check_for_backend(diesel::pg::Pg))]
pub struct Sample {
    pub public_id: Uuidv7,
    pub created_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
    pub secret: SealedBytea<SecretClass>,
    pub secret_blind_index: BlindIndex,
    pub note: Option<SealedBytea<NoteClass>>,
    #[diesel(embed)]
    pub values: NewSample,
}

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

pub async fn find_by_secret_blind_index(
    connection: &mut ReadConnection<'_>,
    secret_blind_index: &SecretBlindIndex,
) -> Result<Option<Sample>, Error> {
    let secret_blind_index = BlindIndex::from(secret_blind_index);
    let find = samples::table.filter(samples::secret_blind_index.eq(secret_blind_index));
    find.select(Sample::as_select()).load_at_most_one(connection).await
}

pub async fn exists_by_secret_blind_index(
    connection: &mut ReadConnection<'_>,
    secret_blind_index: &SecretBlindIndex,
) -> Result<bool, Error> {
    let secret_blind_index = BlindIndex::from(secret_blind_index);
    let find = samples::table.filter(samples::secret_blind_index.eq(secret_blind_index));
    diesel::select(diesel::dsl::exists(find)).load_one(connection).await
}

#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = samples, check_for_backend(diesel::pg::Pg))]
pub struct Archived {
    pub public_id: Uuidv7,
    pub archived_at: Option<OffsetDateTime>,
}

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

#[derive(Queryable, Selectable)]
#[diesel(table_name = samples, check_for_backend(diesel::pg::Pg))]
pub struct ArchiveTarget {
    pub id: SampleId,
    #[diesel(select_expression = samples::archived_at.is_not_null())]
    #[diesel(select_expression_type = diesel::dsl::IsNotNull<samples::archived_at>)]
    pub archived: bool,
}

pub async fn find_archive_target_by_public_id(
    connection: &mut ReadConnection<'_>,
    public_id: Uuidv7,
) -> Result<Option<ArchiveTarget>, Error> {
    let find =
        samples::table.filter(samples::public_id.eq(public_id)).select(ArchiveTarget::as_select());
    find.load_at_most_one(connection).await
}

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

pub async fn delete_archived_before(
    connection: &mut WriteConnection<'_>,
    before: OffsetDateTime,
    batch: NonZeroU16,
) -> Result<usize, Error> {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub active: u64,
    pub archived: u64,
}

pub async fn count_by_state(connection: &mut ReadConnection<'_>) -> Result<Counts, Error> {
    let active = samples::table.filter(samples::archived_at.is_null()).count();
    let active: i64 = active.load_one(connection).await?;
    let archived = samples::table.filter(samples::archived_at.is_not_null()).count();
    let archived: i64 = archived.load_one(connection).await?;
    let count = |counted: i64| u64::try_from(counted).unwrap_or_else(|_| unreachable!("{counted}"));
    Ok(Counts { active: count(active), archived: count(archived) })
}
