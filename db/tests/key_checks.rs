//! What `queries::key_checks` holds on its own: no row until one is created, the row as it was
//! written, and a second one refused by the primary key.

use std::{num::NonZeroUsize, time::Duration};

use db::{
    Db, Error, WaitTimeout,
    queries::key_checks::{self, KeyChecks},
    types::{Bidx, SealedBytea},
};
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use seal::{Ciphertext, Regular, Seal, Sensitive};

/// Far more than any test here waits for a connection.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

async fn setup() -> Result<(db::testing::Database, Db), db::BuildError> {
    let database = db::testing::database().await;
    let db = Db::build(database.url(), NonZeroUsize::MIN, CONNECTION_WAIT_MAX)?;
    Ok((database, db))
}

/// What each class seals, and the tag, under the testing keys, written to the row.
async fn create(db: &Db, value: &[u8]) -> Result<KeyChecks, Box<dyn std::error::Error>> {
    let cipher = seal::testing::cipher();
    let (sensitive, regular): (Ciphertext<Sensitive>, Ciphertext<Regular>) =
        cipher.seal(&(value, value))?;
    let tag = bidx::KeyCheckBidx::generate(&bidx::testing::indexes());
    let written = KeyChecks {
        sensitive: SealedBytea::from(&sensitive),
        regular: SealedBytea::from(&regular),
        bidx: Bidx::from(&tag),
    };
    db.write(async |conn| key_checks::create(conn, &sensitive, &regular, &tag).await).await?;
    Ok(written)
}

#[tokio::test]
async fn the_row_is_none_until_created_and_then_as_written() {
    let (_database, db) = setup().await.unwrap();
    let found = db.read(async |conn| key_checks::find(conn).await).await.unwrap();
    assert_eq!(found, None);

    let written = create(&db, b"a").await.unwrap();

    let found = db.read(async |conn| key_checks::find(conn).await).await.unwrap();
    assert_eq!(found, Some(written));
}

#[tokio::test]
async fn a_second_row_is_refused_by_the_primary_key() {
    let (_database, db) = setup().await.unwrap();
    let first = create(&db, b"a").await.unwrap();

    let refused = create(&db, b"b").await.unwrap_err();

    let refused = refused.downcast::<Error>().unwrap();
    let Error::Query(DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, info)) =
        *refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(info.constraint_name(), Some("key_checks_pkey"));
    let found = db.read(async |conn| key_checks::find(conn).await).await.unwrap();
    assert_eq!(found, Some(first));
}
