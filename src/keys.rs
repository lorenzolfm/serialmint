//! The keys held to the data under them. The first boot after the `key_checks` migration seals a
//! fixed value under each class's key and makes a fixed tag under `BLIND_INDEX_KEY`, and records
//! the three. Every boot after opens each value and makes the tag again, and one whose keys don't
//! give them back stops before it seals or tags anything, naming the setting that differs.
//!
//! So a key that changes is a boot that fails, where it would otherwise serve: its cipher would
//! seal new rows under the same id as the old ones, which nothing could tell apart, and every old
//! row would fail to open, and its indexes would find no old row by its secret, and so let a
//! second sample with that secret through the unique index. Rows that something other than this
//! process wrote, under keys that aren't these, are still told only as each is read, as the samples
//! feature says.
//!
//! A database that held rows before the first boot holds them under keys that nothing recorded,
//! and that boot records whatever keys it has. So a copy whose database already has data boots
//! under the keys that the data is under, the first time.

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

/// What the first boot seals under each class's key, and every boot after opens. Not a secret: what
/// it tells is whether a key opens it.
const VALUE: &[u8] = b"key check";

/// What the check came to: the keys recorded now, as no boot had, or found to be those recorded.
#[derive(Debug, PartialEq)]
pub(crate) enum Checked {
    Recorded,
    Matched,
}

/// Why the check failed: the database, or a key that isn't the one that the data is under.
#[derive(Debug)]
pub(crate) enum KeyCheckError {
    Database(database::Error),
    /// The fixed value wasn't sealed, as the OS gave no nonce.
    Seal(SealError),
    /// The class's key doesn't open what the first boot sealed under its own.
    OtherKey(KeyId, OpenError),
    /// The class's key opens what is recorded, to a value that isn't the fixed one: a row that
    /// the boot didn't write.
    NotTheValue(KeyId),
    /// `BLIND_INDEX_KEY` makes another tag of the fixed value than the first boot's.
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

/// Records the keys that `cipher` and `indexes` hold, where no boot has, or holds them to those
/// recorded. One transaction, which reads the row and writes it only where there is none, so that
/// two boots at once record one: the second fails to serialize, and reads the first's. A trace of
/// its own, a `key check` span, which its transaction is under.
pub(crate) async fn check(
    database: &Database,
    cipher: &(impl Seal + Open),
    indexes: &Indexes,
) -> Result<Checked, KeyCheckError> {
    checked(database, cipher, indexes).instrument(tracing::info_span!("key check")).await
}

/// What [`check`] does, under its span.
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
        // Reads.
        let recorded = key_checks::find(connection).await?;

        // Refusal gates, before the first write: the row there is what the keys are held to.
        if recorded.is_some() {
            return Ok(recorded);
        }

        // Writes.
        key_checks::create(connection, &sensitive, &regular, &tag).await?;

        // Success.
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

/// `sealed` opens, as its class, `C`, to [`VALUE`].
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

    /// Far more than any test here waits for a connection.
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

    /// The testing cipher with its key of `id` replaced by one of zeros: the other key is its own.
    fn cipher_with_another(id: KeyId) -> Cipher {
        let zeros = || key("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=");
        // `seal::testing`'s, of `0x53` and `0x52`.
        let sensitive = "U1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1M=";
        let regular = "UlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlI=";
        let keys = match id {
            KeyId::Sensitive => Keys { sensitive: zeros(), regular: key(regular) },
            KeyId::Regular => Keys { sensitive: key(sensitive), regular: zeros() },
        };
        Cipher::new(keys).unwrap()
    }

    /// The first boot records the keys, and each boot after on the same keys matches them.
    #[tokio::test]
    async fn the_first_boot_records_the_keys_and_each_after_matches_them() {
        let (_test_database, database) = setup().await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());

        assert_eq!(check(&database, &cipher, &indexes).await.unwrap(), Checked::Recorded);
        assert_eq!(check(&database, &cipher, &indexes).await.unwrap(), Checked::Matched);
        assert_eq!(check(&database, &cipher, &indexes).await.unwrap(), Checked::Matched);
    }

    /// A boot whose key of either class, or whose `BLIND_INDEX_KEY`, isn't the first boot's fails,
    /// and names the setting, and never the key. The keys recorded stay as they were.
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

    /// A row that no boot wrote, with the trigger that keeps the first one's off: its value opens
    /// under the key, to another value, which the check refuses as the row's and not the key's.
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

        // And with the trigger on, the row can't be changed, nor deleted, so the next boot can't
        // record other keys.
        client
            .batch_execute("ALTER TABLE key_checks ENABLE TRIGGER key_checks_fixed")
            .await
            .unwrap();
        let deleted = client.batch_execute("DELETE FROM key_checks").await.unwrap_err();
        assert_eq!(deleted.code(), Some(&SqlState::CHECK_VIOLATION));
    }
}
