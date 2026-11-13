use seal::{Ciphertext, Regular, Sensitive};

use crate::{
    Error, ReadConnection, WriteConnection,
    prelude::*,
    schema::key_checks,
    types::{BlindIndex, SealedBytea, Tautology},
};

#[derive(Debug, Clone, PartialEq, Queryable, Selectable)]
#[diesel(table_name = key_checks, check_for_backend(diesel::pg::Pg))]
pub struct KeyChecks {
    pub sensitive: SealedBytea<Sensitive>,
    pub regular: SealedBytea<Regular>,
    pub blind_index: BlindIndex,
}

pub async fn find(connection: &mut ReadConnection<'_>) -> Result<Option<KeyChecks>, Error> {
    key_checks::table.select(KeyChecks::as_select()).load_at_most_one(connection).await
}

pub async fn create(
    connection: &mut WriteConnection<'_>,
    sensitive: &Ciphertext<Sensitive>,
    regular: &Ciphertext<Regular>,
    blind_index: &blind_index::KeyCheckBlindIndex,
) -> Result<(), Error> {
    let now = connection.now();
    let insert = diesel::insert_into(key_checks::table).values((
        key_checks::id.eq(Tautology),
        key_checks::created_at.eq(now),
        key_checks::sensitive.eq(SealedBytea::from(sensitive)),
        key_checks::regular.eq(SealedBytea::from(regular)),
        key_checks::blind_index.eq(BlindIndex::from(blind_index)),
    ));
    insert.execute_one(connection).await
}
