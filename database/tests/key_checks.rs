//! What `queries::key_checks` holds on its own: no row until one is created, the row as it was
//! written, and a second one refused by the primary key.

use std::{num::NonZeroUsize, time::Duration};

use database::{
    Database, Error, WaitTimeout,
    queries::key_checks::{self, KeyChecks},
    types::{BlindIndex, SealedBytea},
};
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use seal::{Ciphertext, Regular, Seal, Sensitive};

/// Far more than any test here waits for a connection.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

async fn setup() -> Result<(database::testing::TestDatabase, Database), database::BuildError> {
    let test_database = database::testing::test_database().await;
    let database = Database::build(test_database.url(), NonZeroUsize::MIN, CONNECTION_WAIT_MAX)?;
    Ok((test_database, database))
}

/// What each class seals, and the tag, under the testing keys, written to the row.
async fn create(
    database: &Database,
    value: &[u8],
) -> Result<KeyChecks, Box<dyn std::error::Error>> {
    let cipher = seal::testing::cipher();
    let (sensitive, regular): (Ciphertext<Sensitive>, Ciphertext<Regular>) =
        cipher.seal(&(value, value))?;
    let tag = blind_index::KeyCheckBlindIndex::generate(&blind_index::testing::indexes());
    let written = KeyChecks {
        sensitive: SealedBytea::from(&sensitive),
        regular: SealedBytea::from(&regular),
        blind_index: BlindIndex::from(&tag),
    };
    database
        .write(async |connection| key_checks::create(connection, &sensitive, &regular, &tag).await)
        .await?;
    Ok(written)
}

#[tokio::test]
async fn the_row_is_none_until_created_and_then_as_written() {
    let (_test_database, database) = setup().await.unwrap();
    let found = database.read(async |connection| key_checks::find(connection).await).await.unwrap();
    assert_eq!(found, None);

    let written = create(&database, b"a").await.unwrap();

    let found = database.read(async |connection| key_checks::find(connection).await).await.unwrap();
    assert_eq!(found, Some(written));
}

#[tokio::test]
async fn a_second_row_is_refused_by_the_primary_key() {
    let (_test_database, database) = setup().await.unwrap();
    let first = create(&database, b"a").await.unwrap();

    let refused = create(&database, b"b").await.unwrap_err();

    let refused = refused.downcast::<Error>().unwrap();
    let Error::Query(DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, info)) =
        *refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(info.constraint_name(), Some("key_checks_pkey"));
    let found = database.read(async |connection| key_checks::find(connection).await).await.unwrap();
    assert_eq!(found, Some(first));
}
