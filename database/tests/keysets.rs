#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use seal::Seal as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

async fn setup() -> (database::testing::TestDatabase, database_runtime::Database) {
    let test_database = database::testing::test_database().await;
    let (database, _close) = database_runtime::Database::build_with_budgeting(
        test_database.database_url(),
        database_runtime::PoolOptions::new("test", std::num::NonZeroU16::MIN, CONNECTION_WAIT_MAX),
        database::Budgeting::WhenScoped,
    );
    (test_database, database)
}

fn sample_keyset_id(fill: u8) -> Result<cashu::KeysetId, cashu::KeysetIdError> {
    let mut bytes = [fill; cashu::KEYSET_ID_V2_BYTES];
    bytes[0] = 0x01;
    cashu::KeysetId::from_bytes(&bytes)
}

#[test]
fn mint_unit_parses_sat_and_refuses_others() {
    assert_eq!(
        "sat".parse::<database::queries::keysets::MintUnit>(),
        Ok(database::queries::keysets::MintUnit::Sat)
    );
    assert_eq!(database::queries::keysets::MintUnit::Sat.to_string(), "sat");
    let refused = "usd".parse::<database::queries::keysets::MintUnit>().unwrap_err();
    assert_eq!(refused, database::queries::keysets::UnknownMintUnit);
    assert_eq!(refused.to_string(), "unit must be sat");
}

#[tokio::test]
async fn create_initial_is_idempotent_on_conflict_and_queries_round_trip() {
    let (_test_database, database) = setup().await;
    let first_id = sample_keyset_id(0xaa).unwrap();
    let zero_fee = database::types::NonNegativeInteger::try_from(0).unwrap();

    let created = database
        .write(async |connection| {
            database::queries::keysets::create_initial(
                connection,
                first_id,
                database::queries::keysets::MintUnit::Sat,
                zero_fee,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(created.keyset_id(), first_id);
    assert_eq!(created.unit(), database::queries::keysets::MintUnit::Sat);
    assert_eq!(created.derivation_index(), 0);
    assert_eq!(created.input_fee_parts_per_thousand(), 0);
    assert!(created.is_active());
    assert_eq!(created.deactivated_at(), None);

    let duplicate = database
        .write(async |connection| {
            database::queries::keysets::create_initial(
                connection,
                sample_keyset_id(0xbb).unwrap(),
                database::queries::keysets::MintUnit::Sat,
                zero_fee,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(duplicate, None);

    let (all, active, by_id, active_sat) = database
        .read(async |connection| {
            let all = database::queries::keysets::list(connection).await?;
            let active = database::queries::keysets::list_active(connection).await?;
            let by_id = database::queries::keysets::find_by_keyset_id(connection, first_id).await?;
            let active_sat = database::queries::keysets::find_active(
                connection,
                database::queries::keysets::MintUnit::Sat,
            )
            .await?;
            Ok((all, active, by_id, active_sat))
        })
        .await
        .unwrap();
    assert_eq!(all, [created]);
    assert_eq!(active, [created]);
    assert_eq!(by_id, Some(created));
    assert_eq!(active_sat, Some(created));
}

#[tokio::test]
async fn deactivate_on_an_already_deactivated_keyset_fails_row_count() {
    let (_test_database, database) = setup().await;
    let first_id = sample_keyset_id(0xaa).unwrap();
    let zero_fee = database::types::NonNegativeInteger::try_from(0).unwrap();
    let initial = database
        .write(async |connection| {
            database::queries::keysets::create_initial(
                connection,
                first_id,
                database::queries::keysets::MintUnit::Sat,
                zero_fee,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();

    let sealed_email = seal::testing::cipher().seal("admin@example.com").unwrap();
    let email_tag = blind_index::AdminEmailLowerBlindIndex::generate(
        &blind_index::testing::indexes(),
        "admin@example.com",
    );
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let password_hash =
        hasher.slot().unwrap().hash(&password::Password::generate().unwrap()).unwrap();
    let host = database::queries::admin_users::Host::try_from("test".to_owned()).unwrap();
    let created_admin = database
        .write(async |connection| {
            database::queries::admin_users::create(
                connection,
                &sealed_email,
                &email_tag,
                &password_hash,
                &host,
            )
            .await
        })
        .await
        .unwrap();
    let admin_id = created_admin.id;

    let client_address = database::queries::admin_user_auth_attempts::ClientAddress::from(
        std::net::IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 7)),
    );
    let passed = database::queries::admin_user_auth_attempts::Attempt::step_up(
        database::queries::admin_user_auth_attempts::StepUp::RotateKeyset,
        database::queries::admin_user_auth_attempts::ActiveGate::Open,
        database::queries::admin_user_auth_attempts::PasswordCheck::Matches,
        database::queries::admin_user_auth_attempts::SecondFactor::NotAsked,
    )
    .judged()
    .unwrap();

    database
        .write(async |connection| {
            let attempt_id = database::queries::admin_user_auth_attempts::record(
                connection,
                admin_id,
                passed,
                client_address,
            )
            .await?;
            database::queries::keysets::deactivate(connection, initial.id(), admin_id, attempt_id)
                .await
        })
        .await
        .unwrap();

    let second_attempt = database
        .write(async |connection| {
            let attempt_id = database::queries::admin_user_auth_attempts::record(
                connection,
                admin_id,
                passed,
                client_address,
            )
            .await?;
            database::queries::keysets::deactivate(connection, initial.id(), admin_id, attempt_id)
                .await
        })
        .await
        .unwrap_err();
    assert!(matches!(second_attempt, database::Error::RowCount { .. }), "{second_attempt:?}");
}
