use tracing::Instrument as _;
const VALUE: &[u8] = b"key check";

#[derive(Debug, PartialEq)]
pub(crate) enum Checked {
    Recorded,
    Matched,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Inspected {
    Uninitialized,
    NoKeysets,
    Matched,
}

#[derive(Debug)]
pub(crate) enum KeyCheckError {
    Database(database::Error),
    Keysets(features::keysets::BootError),
    Seal(seal::SealError),
    OtherKey(seal::KeyId, seal::OpenError),
    NotTheValue(seal::KeyId),
    OtherBlindIndexKey,
}

impl std::fmt::Display for KeyCheckError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "database key check failed: {error}"),
            Self::Keysets(error) => std::fmt::Display::fmt(error, formatter),
            Self::Seal(error) => write!(formatter, "key encryption check failed: {error}"),
            Self::OtherKey(id, error) => write!(
                formatter,
                "{}: does not match the encryption key used to initialize this database ({error}); \
                 see docs/runbooks/disaster-recovery.md",
                crate::environment::key_setting(*id)
            ),
            Self::NotTheValue(id) => write!(
                formatter,
                "{}: decrypted the database key check to an unexpected value; \
                 see docs/runbooks/disaster-recovery.md",
                crate::environment::key_setting(*id)
            ),
            Self::OtherBlindIndexKey => formatter.write_str(
                "BLIND_INDEX_KEY: does not match the blind-index key used to initialize this \
                 database; see docs/runbooks/disaster-recovery.md",
            ),
        }
    }
}

impl std::error::Error for KeyCheckError {}

pub(crate) async fn check(
    database: &database_runtime::Database,
    cipher: &(impl seal::Seal + seal::Open),
    indexes: &blind_index::Indexes,
) -> Result<Checked, KeyCheckError> {
    let checked = async {
        let (sensitive, regular, totp, admin_log): (
            seal::Ciphertext<seal::Sensitive>,
            seal::Ciphertext<seal::Regular>,
            seal::Ciphertext<seal::Totp>,
            seal::Ciphertext<seal::AdminLog>,
        ) = cipher.seal(&(VALUE, VALUE, VALUE, VALUE)).map_err(KeyCheckError::Seal)?;
        let tag = blind_index::KeyCheckBlindIndex::generate(indexes);
        let ours = database::types::BlindIndex::from(&tag);
        let recorded = database::within(
            database::Budget::of(1),
            database.write(async move |connection| {
                let recorded = database::queries::key_checks::find(connection).await?;

                if let Some(recorded) = recorded {
                    return Ok(std::ops::ControlFlow::Continue(recorded));
                }

                database::queries::key_checks::create(
                    connection, &sensitive, &regular, &totp, &admin_log, &tag,
                )
                .await?;

                Ok(std::ops::ControlFlow::Break(()))
            }),
        );
        let std::ops::ControlFlow::Continue(recorded) =
            recorded.await.map_err(KeyCheckError::Database)?
        else {
            return Ok(Checked::Recorded);
        };
        verify_recorded(cipher, &ours, &recorded)?;
        Ok(Checked::Matched)
    };
    checked.instrument(tracing::info_span!("key check")).await
}

pub(crate) async fn check_blind_index(
    database: &database_runtime::Database,
    indexes: &blind_index::Indexes,
) -> Result<(), KeyCheckError> {
    let checked = async {
        let recorded = database::within(
            database::Budget::of(1),
            database.read(async move |connection| {
                database::queries::key_checks::find_blind_index(connection).await
            }),
        )
        .await
        .map_err(KeyCheckError::Database)?;
        let Some(recorded) = recorded else {
            return Ok(());
        };
        let tag = blind_index::KeyCheckBlindIndex::generate(indexes);
        if recorded != database::types::BlindIndex::from(&tag) {
            return Err(KeyCheckError::OtherBlindIndexKey);
        }
        Ok(())
    };
    checked.instrument(tracing::info_span!("blind index key check")).await
}

pub(crate) async fn inspect(
    database: &database_runtime::Database,
    cipher: &impl seal::Open,
    indexes: &blind_index::Indexes,
    mint_keys: &features::keysets::MintKeys,
) -> Result<Inspected, KeyCheckError> {
    let inspected = async {
        let tag = blind_index::KeyCheckBlindIndex::generate(indexes);
        let ours = database::types::BlindIndex::from(&tag);
        let (recorded, keysets) = database::within(
            database::Budget::of(1),
            database.read(async move |connection| {
                let recorded = database::queries::key_checks::find(connection).await?;
                let keysets = database::queries::keysets::list(connection).await?;
                Ok((recorded, keysets))
            }),
        )
        .await
        .map_err(KeyCheckError::Database)?;
        if !keysets.is_empty() {
            features::keysets::verify_existing(mint_keys, &keysets)
                .map_err(KeyCheckError::Keysets)?;
        }
        let Some(recorded) = recorded else {
            return Ok(Inspected::Uninitialized);
        };
        verify_recorded(cipher, &ours, &recorded)?;
        if keysets.is_empty() {
            return Ok(Inspected::NoKeysets);
        }
        Ok(Inspected::Matched)
    };
    inspected.instrument(tracing::info_span!("key inspect")).await
}

fn verify_recorded(
    cipher: &impl seal::Open,
    ours: &database::types::BlindIndex,
    recorded: &database::queries::key_checks::KeyChecks,
) -> Result<(), KeyCheckError> {
    opens(cipher, &recorded.sensitive)?;
    opens(cipher, &recorded.regular)?;
    opens(cipher, &recorded.totp)?;
    opens(cipher, &recorded.admin_log)?;
    if recorded.blind_index != *ours {
        return Err(KeyCheckError::OtherBlindIndexKey);
    }
    Ok(())
}

fn opens<C: seal::Class>(
    cipher: &impl seal::Open,
    sealed: &database::types::SealedBytea<C>,
) -> Result<(), KeyCheckError> {
    match cipher.open::<_, Vec<u8>, _>(sealed) {
        Ok(value) if value == VALUE => Ok(()),
        Ok(_) => Err(KeyCheckError::NotTheValue(C::ID)),
        Err(error) => Err(KeyCheckError::OtherKey(C::ID, error)),
    }
}

#[cfg(test)]
mod tests {
    use seal::Seal as _;
    const CONNECTION_WAIT_MAX: database::WaitTimeout =
        database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

    async fn setup() -> (database::testing::TestDatabase, database_runtime::Database) {
        let test_database = database::testing::test_database().await;
        let (database, _close) = database_runtime::Database::build(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "test",
                std::num::NonZeroU16::MIN,
                CONNECTION_WAIT_MAX,
            ),
        );
        (test_database, database)
    }

    fn key(text: &str) -> seal::Key {
        text.parse().unwrap()
    }

    #[tokio::test]
    async fn the_first_boot_records_the_keys_and_each_after_matches_them() {
        let (_test_database, database) = setup().await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());

        assert_eq!(
            crate::keys::check(&database, &cipher, &indexes).await.unwrap(),
            crate::keys::Checked::Recorded
        );
        assert_eq!(
            crate::keys::check(&database, &cipher, &indexes).await.unwrap(),
            crate::keys::Checked::Matched
        );
        assert_eq!(
            crate::keys::check(&database, &cipher, &indexes).await.unwrap(),
            crate::keys::Checked::Matched
        );
    }

    #[tokio::test]
    async fn a_boot_under_another_key_fails_naming_its_setting() {
        let (_test_database, database) = setup().await;
        let indexes = blind_index::testing::indexes();
        crate::keys::check(&database, &seal::testing::cipher(), &indexes).await.unwrap();

        for (id, setting) in [
            (seal::KeyId::Sensitive, "CIPHER_KEY_SENSITIVE"),
            (seal::KeyId::Regular, "CIPHER_KEY_REGULAR"),
            (seal::KeyId::Totp, "CIPHER_KEY_TOTP"),
            (seal::KeyId::AdminLog, "CIPHER_KEY_ADMIN_LOG"),
        ] {
            let zeros = || key("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=");
            let sensitive = "U1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1NTU1M=";
            let regular = "UlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlJSUlI=";
            let totp = "VFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFQ=";
            let admin_log = "TExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTEw=";
            let key_of = |of: seal::KeyId, text: &str| if of == id { zeros() } else { key(text) };
            let cipher = seal::Cipher::new(seal::Keys {
                sensitive: key_of(seal::KeyId::Sensitive, sensitive),
                regular: key_of(seal::KeyId::Regular, regular),
                totp: key_of(seal::KeyId::Totp, totp),
                admin_log: key_of(seal::KeyId::AdminLog, admin_log),
            })
            .unwrap();
            let error = crate::keys::check(&database, &cipher, &indexes).await.unwrap_err();
            let crate::keys::KeyCheckError::OtherKey(found, seal::OpenError::TagMismatch) = error
            else {
                panic!("{error:?}");
            };
            assert_eq!(found, id);
            assert_eq!(
                error.to_string(),
                format!(
                    "{setting}: does not match the encryption key used to initialize this \
                     database (a ciphertext whose tag doesn't match); see \
                     docs/runbooks/disaster-recovery.md"
                ),
            );
        }

        let theirs = blind_index::Indexes::new(&format!("{}==", "A".repeat(86)).parse().unwrap());
        let error =
            crate::keys::check(&database, &seal::testing::cipher(), &theirs).await.unwrap_err();
        assert!(matches!(error, crate::keys::KeyCheckError::OtherBlindIndexKey), "{error:?}");
        assert_eq!(
            error.to_string(),
            "BLIND_INDEX_KEY: does not match the blind-index key used to initialize this \
             database; see docs/runbooks/disaster-recovery.md",
        );

        let checked =
            crate::keys::check(&database, &seal::testing::cipher(), &indexes).await.unwrap();
        assert_eq!(checked, crate::keys::Checked::Matched);
    }

    #[tokio::test]
    async fn a_key_check_of_another_value_is_refused() {
        let (test_database, database) = setup().await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        crate::keys::check(&database, &cipher, &indexes).await.unwrap();
        let other: seal::Ciphertext<seal::Sensitive> = cipher.seal(b"another value").unwrap();
        assert_ne!(crate::keys::VALUE, b"another value");
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client
            .batch_execute("ALTER TABLE key_checks DISABLE TRIGGER key_checks_fixed")
            .await
            .unwrap();
        let update = "UPDATE key_checks SET sensitive = $1::bytea";
        client.execute(update, &[&other.as_bytes()]).await.unwrap();

        let error = crate::keys::check(&database, &cipher, &indexes).await.unwrap_err();
        assert!(
            matches!(error, crate::keys::KeyCheckError::NotTheValue(seal::KeyId::Sensitive)),
            "{error:?}"
        );
        assert_eq!(
            error.to_string(),
            "CIPHER_KEY_SENSITIVE: decrypted the database key check to an unexpected value; see \
             docs/runbooks/disaster-recovery.md",
        );

        client
            .batch_execute("ALTER TABLE key_checks ENABLE TRIGGER key_checks_fixed")
            .await
            .unwrap();
        let deleted = client.batch_execute("DELETE FROM key_checks").await.unwrap_err();
        assert_eq!(deleted.code(), Some(&tokio_postgres::error::SqlState::CHECK_VIOLATION));
    }

    #[tokio::test]
    async fn check_blind_index_allows_uninitialized_db_and_rejects_mismatched_key() {
        let (test_database, database) = setup().await;
        let indexes = blind_index::testing::indexes();

        crate::keys::check_blind_index(&database, &indexes).await.unwrap();

        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        let rows: i64 =
            client.query_one("SELECT count(*) FROM key_checks", &[]).await.unwrap().get(0);
        assert_eq!(rows, 0);

        crate::keys::check(&database, &seal::testing::cipher(), &indexes).await.unwrap();
        crate::keys::check_blind_index(&database, &indexes).await.unwrap();

        let theirs = blind_index::Indexes::new(&format!("{}==", "A".repeat(86)).parse().unwrap());
        let error = crate::keys::check_blind_index(&database, &theirs).await.unwrap_err();
        assert!(matches!(error, crate::keys::KeyCheckError::OtherBlindIndexKey), "{error:?}");
        assert_eq!(
            error.to_string(),
            "BLIND_INDEX_KEY: does not match the blind-index key used to initialize this \
             database; see docs/runbooks/disaster-recovery.md",
        );
    }

    #[tokio::test]
    async fn inspect_reports_uninitialized_without_writing_and_verifies_recorded_keys() {
        let (test_database, database) = setup().await;
        let mint_keys = features::keysets::MintKeys::new(cashu::testing::seed()).unwrap();
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);

        assert_eq!(
            crate::keys::inspect(&database, &cipher, &indexes, &mint_keys).await.unwrap(),
            crate::keys::Inspected::Uninitialized
        );
        let rows: i64 =
            client.query_one("SELECT count(*) FROM key_checks", &[]).await.unwrap().get(0);
        assert_eq!(rows, 0);

        assert_eq!(
            crate::keys::check(&database, &cipher, &indexes).await.unwrap(),
            crate::keys::Checked::Recorded
        );
        assert_eq!(
            crate::keys::inspect(&database, &cipher, &indexes, &mint_keys).await.unwrap(),
            crate::keys::Inspected::NoKeysets
        );
        let booted = database::within(
            database::Budget::of(2),
            features::keysets::boot(&database.pool(), &mint_keys),
        )
        .await
        .unwrap();
        assert!(matches!(booted, features::keysets::BootOutcome::CreatedInitial(_)));
        assert_eq!(
            crate::keys::inspect(&database, &cipher, &indexes, &mint_keys).await.unwrap(),
            crate::keys::Inspected::Matched
        );

        let wrong_indexes =
            blind_index::Indexes::new(&format!("{}==", "A".repeat(86)).parse().unwrap());
        let error =
            crate::keys::inspect(&database, &cipher, &wrong_indexes, &mint_keys).await.unwrap_err();
        assert!(matches!(error, crate::keys::KeyCheckError::OtherBlindIndexKey), "{error:?}");
    }

    #[test]
    fn key_check_error_display_uses_plain_language_and_cites_runbook() {
        let other_key = crate::keys::KeyCheckError::OtherKey(
            seal::KeyId::Sensitive,
            seal::OpenError::TagMismatch,
        )
        .to_string();
        assert!(other_key.starts_with("CIPHER_KEY_SENSITIVE: does not match"), "{other_key}");
        assert!(other_key.contains("docs/runbooks/disaster-recovery.md"), "{other_key}");

        let not_the_value =
            crate::keys::KeyCheckError::NotTheValue(seal::KeyId::Regular).to_string();
        assert!(
            not_the_value.starts_with("CIPHER_KEY_REGULAR: decrypted the database key check"),
            "{not_the_value}"
        );
        assert!(not_the_value.contains("docs/runbooks/disaster-recovery.md"), "{not_the_value}");

        let blind = crate::keys::KeyCheckError::OtherBlindIndexKey.to_string();
        assert!(blind.starts_with("BLIND_INDEX_KEY: does not match"), "{blind}");
        assert!(blind.contains("docs/runbooks/disaster-recovery.md"), "{blind}");
    }
}
