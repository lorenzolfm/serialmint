//! What the keys were at the first boot: one row, which the boot records once and holds its keys to
//! at every boot after. [`create`] takes what `seal` sealed and `bidx` tagged, which only they
//! make, so the row holds a ciphertext of each class and a tag of the key check, and nothing else.

use seal::{Ciphertext, Regular, Sensitive};

use crate::{
    Error, ReadConn, WriteConn,
    prelude::*,
    schema::key_checks,
    types::{Bidx, SealedBytea, Tautology},
};

/// The row as the boot reads it: what it opens, and the tag that it makes again.
#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = key_checks, check_for_backend(diesel::pg::Pg))]
pub struct KeyChecks {
    /// For a `seal::Open` to open, as `seal::Sensitive`.
    pub sensitive: SealedBytea<Sensitive>,
    /// For a `seal::Open` to open, as `seal::Regular`.
    pub regular: SealedBytea<Regular>,
    /// A `bidx::KeyCheckBidx`, under the key that the first boot had.
    pub bidx: Bidx,
}

/// The row, or `None` where no boot has recorded the keys yet. One at most, as its id is a
/// tautology.
pub async fn find(conn: &mut ReadConn<'_>) -> Result<Option<KeyChecks>, Error> {
    key_checks::table.select(KeyChecks::as_select()).load_at_most_one(conn).await
}

/// Records the keys, as `sensitive`, `regular` and `bidx` show them, at the transaction's time.
///
/// A row there already is refused by the primary key, as a `UniqueViolation`. A caller reads
/// [`find`] first, in the same transaction, and creates only where it finds none, so that two
/// boots at once can't both write one: the second fails to serialize, and reads the first's row.
pub async fn create(
    conn: &mut WriteConn<'_>,
    sensitive: &Ciphertext<Sensitive>,
    regular: &Ciphertext<Regular>,
    bidx: &bidx::KeyCheckBidx,
) -> Result<(), Error> {
    let now = conn.now();
    let insert = diesel::insert_into(key_checks::table).values((
        key_checks::id.eq(Tautology),
        key_checks::created_at.eq(now),
        key_checks::sensitive.eq(SealedBytea::from(sensitive)),
        key_checks::regular.eq(SealedBytea::from(regular)),
        key_checks::bidx.eq(Bidx::from(bidx)),
    ));
    insert.execute_one(conn).await
}
