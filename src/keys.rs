use std::fmt;

use blind_index::{Indexes, KeyCheckBlindIndex};
use database::{
    Database,
    queries::key_checks,
    types::{BlindIndex, SealedBytea},
};
use seal::{Ciphertext, Class, KeyId, Open, OpenError, Regular, Seal, SealError, Sensitive};
use tracing::Instrument;

use crate::environment::key_setting;

const VALUE: &[u8] = b"key check";

#[derive(Debug, PartialEq)]
pub(crate) enum Checked {
    Recorded,
    Matched,
}

#[derive(Debug)]
pub(crate) enum KeyCheckError {
    Database(database::Error),
    Seal(SealError),
    OtherKey(KeyId, OpenError),
    NotTheValue(KeyId),
    OtherBlindIndexKey,
}

impl fmt::Display for KeyCheckError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "the key checks: {error}"),
            Self::Seal(error) => write!(formatter, "the key checks: {error}"),
            Self::OtherKey(id, error) => write!(
                formatter,
                "{}: not the key that the database's values are sealed under, as it didn't open \
                 what the first boot sealed: {error}",
                key_setting(*id)
            ),
            Self::NotTheValue(id) => write!(
                formatter,
                "{}: opens the database's key check to another value, which no boot wrote",
                key_setting(*id)
            ),
            Self::OtherBlindIndexKey => formatter.write_str(
                "BLIND_INDEX_KEY: not the key that the database's tags are under, as it makes \
                 another tag of the key check than the first boot did",
            ),
        }
    }
}

impl std::error::Error for KeyCheckError {}

pub(crate) async fn check(
    database: &Database,
    cipher: &(impl Seal + Open),
    indexes: &Indexes,
) -> Result<Checked, KeyCheckError> {
    checked(database, cipher, indexes).instrument(tracing::info_span!("key check")).await
}

async fn checked(
    database: &Database,
    cipher: &(impl Seal + Open),
    indexes: &Indexes,
) -> Result<Checked, KeyCheckError> {
    let (sensitive, regular): (Ciphertext<Sensitive>, Ciphertext<Regular>) =
        cipher.seal(&(VALUE, VALUE)).map_err(KeyCheckError::Seal)?;
    let tag = KeyCheckBlindIndex::generate(indexes);
    let ours = BlindIndex::from(&tag);
    let recorded = database.write(async move |connection| {
        let recorded = key_checks::find(connection).await?;

        if recorded.is_some() {
            return Ok(recorded);
        }

        key_checks::create(connection, &sensitive, &regular, &tag).await?;

        Ok(None)
    });
    let Some(recorded) = recorded.await.map_err(KeyCheckError::Database)? else {
        return Ok(Checked::Recorded);
    };
    opens(cipher, &recorded.sensitive)?;
    opens(cipher, &recorded.regular)?;
    if recorded.blind_index != ours {
        return Err(KeyCheckError::OtherBlindIndexKey);
    }
    Ok(Checked::Matched)
}

fn opens<C: Class>(cipher: &impl Open, sealed: &SealedBytea<C>) -> Result<(), KeyCheckError> {
    match cipher.open::<_, Vec<u8>, _>(sealed) {
        Ok(value) if value == VALUE => Ok(()),
        Ok(_) => Err(KeyCheckError::NotTheValue(C::ID)),
        Err(error) => Err(KeyCheckError::OtherKey(C::ID, error)),
    }
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroUsize, time::Duration};

    use database::{Database, WaitTimeout, testing::TestDatabase};
    use seal::{Cipher, Ciphertext, Key, KeyId, Keys, OpenError, Seal, Sensitive};
    use tokio_postgres::{NoTls, error::SqlState};

    use super::{Checked, KeyCheckError, VALUE, check};

    const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

    async fn setup() -> (TestDatabase, Database) {
        let test_database = database::testing::test_database().await;
        let database =
            Database::build(test_database.url(), NonZeroUsize::MIN, CONNECTION_WAIT_MAX).unwrap();
        (test_database, database)
    }

    fn key(text: &str) -> Key {
        text.parse().unwrap()
    }

    fn cipher_with_another(id: KeyId) -> Cipher {
        let zeros = || key("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=");
        let sensitive = "U1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1M=";
        let regular = "UlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlI=";
        let keys = match id {
            KeyId::Sensitive => Keys { sensitive: zeros(), regular: key(regular) },
            KeyId::Regular => Keys { sensitive: key(sensitive), regular: zeros() },
        };
        Cipher::new(keys).unwrap()
    }

    #[tokio::test]
    async fn the_first_boot_records_the_keys_and_each_after_matches_them() {
        let (_test_database, database) = setup().await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());

        assert_eq!(check(&database, &cipher, &indexes).await.unwrap(), Checked::Recorded);
        assert_eq!(check(&database, &cipher, &indexes).await.unwrap(), Checked::Matched);
        assert_eq!(check(&database, &cipher, &indexes).await.unwrap(), Checked::Matched);
    }

    #[tokio::test]
    async fn a_boot_under_another_key_fails_naming_its_setting() {
        let (_test_database, database) = setup().await;
        let indexes = blind_index::testing::indexes();
        check(&database, &seal::testing::cipher(), &indexes).await.unwrap();

        for (id, setting) in
            [(KeyId::Sensitive, "CIPHER_KEY_SENSITIVE"), (KeyId::Regular, "CIPHER_KEY_REGULAR")]
        {
            let error = check(&database, &cipher_with_another(id), &indexes).await.unwrap_err();
            let KeyCheckError::OtherKey(found, OpenError::TagMismatch) = error else {
                panic!("{error:?}");
            };
            assert_eq!(found, id);
            assert_eq!(
                error.to_string(),
                format!(
                    "{setting}: not the key that the database's values are sealed under, as it \
                     didn't open what the first boot sealed: a ciphertext whose tag doesn't match"
                ),
            );
        }

        let theirs = blind_index::Indexes::new(&format!("{}==", "A".repeat(86)).parse().unwrap());
        let error = check(&database, &seal::testing::cipher(), &theirs).await.unwrap_err();
        assert!(matches!(error, KeyCheckError::OtherBlindIndexKey), "{error:?}");
        assert_eq!(
            error.to_string(),
            "BLIND_INDEX_KEY: not the key that the database's tags are under, as it makes another \
             tag of the key check than the first boot did",
        );

        let checked = check(&database, &seal::testing::cipher(), &indexes).await.unwrap();
        assert_eq!(checked, Checked::Matched);
    }

    #[tokio::test]
    async fn a_key_check_of_another_value_is_refused() {
        let (test_database, database) = setup().await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        check(&database, &cipher, &indexes).await.unwrap();
        let other: Ciphertext<Sensitive> = cipher.seal(b"another value").unwrap();
        assert_ne!(VALUE, b"another value");
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        client
            .batch_execute("ALTER TABLE key_checks DISABLE TRIGGER key_checks_fixed")
            .await
            .unwrap();
        let update = "UPDATE key_checks SET sensitive = $1::bytea";
        client.execute(update, &[&other.as_bytes()]).await.unwrap();

        let error = check(&database, &cipher, &indexes).await.unwrap_err();
        assert!(matches!(error, KeyCheckError::NotTheValue(KeyId::Sensitive)), "{error:?}");
        assert_eq!(
            error.to_string(),
            "CIPHER_KEY_SENSITIVE: opens the database's key check to another value, which no boot \
             wrote",
        );

        client
            .batch_execute("ALTER TABLE key_checks ENABLE TRIGGER key_checks_fixed")
            .await
            .unwrap();
        let deleted = client.batch_execute("DELETE FROM key_checks").await.unwrap_err();
        assert_eq!(deleted.code(), Some(&SqlState::CHECK_VIOLATION));
    }
}
