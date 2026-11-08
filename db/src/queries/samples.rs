//! The table that holds a value of each domain.

use crate::{
    Error, WriteConn,
    prelude::*,
    schema::samples,
    types::{
        NonEmptyBytea, NonEmptyText, NonNegBigint, NonNegInt, NonNegSmallint, PosBigint, PosInt,
        PosSmallint, SampleId, Tautology, Uuidv7,
    },
};

/// A sample as a caller writes it: a value of each domain, and no id, which the database gives.
#[derive(Debug, Clone, PartialEq, Eq, Insertable, Queryable, Selectable)]
#[diesel(table_name = samples, check_for_backend(diesel::pg::Pg))]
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

/// A sample as stored, with the id that its row was given.
#[derive(Debug, Clone, PartialEq, Eq, Queryable, Selectable)]
#[diesel(table_name = samples, check_for_backend(diesel::pg::Pg))]
pub struct Sample {
    pub id: SampleId,
    #[diesel(embed)]
    pub values: NewSample,
}

/// Stores `sample`, and gives it back as stored, with its row's id.
pub async fn create(conn: &mut WriteConn<'_>, sample: &NewSample) -> Result<Sample, Error> {
    let insert = diesel::insert_into(samples::table).values(sample);
    let stored: Sample = insert.returning(Sample::as_returning()).get_returned(conn).await?;
    // No domain changes the value it takes, and the table has no default or trigger, so the row
    // holds what was written. A difference is a bug here, in a domain or in a type's `ToSql`.
    assert_eq!(&stored.values, sample);
    Ok(stored)
}
