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

fn sample_keyset_id(fill: u8) -> Result<database::queries::keysets::KeysetIdV2, String> {
    let mut bytes = [fill; cashu::KEYSET_ID_V2_BYTES];
    bytes[0] = 0x01;
    let id = cashu::KeysetId::from_bytes(&bytes).map_err(|error| error.to_string())?;
    database::queries::keysets::KeysetIdV2::try_from(id).map_err(|error| error.to_string())
}

async fn create_two_keysets(
    database: &database_runtime::Database,
) -> Result<(database::types::KeysetRowId, database::types::KeysetRowId), String> {
    let first_id = sample_keyset_id(0x11)?;
    let second_id = sample_keyset_id(0x22)?;
    let zero_fee = database::queries::keysets::InputFeePartsPerThousand::ZERO;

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
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "initial keyset already existed".to_owned())?;

    let sealed_email =
        seal::testing::cipher().seal("solvency-admin@example.com").map_err(|e| e.to_string())?;
    let email_tag = blind_index::AdminEmailLowerBlindIndex::generate(
        &blind_index::testing::indexes(),
        "solvency-admin@example.com",
    );
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let generated = password::Password::generate().map_err(|error| error.to_string())?;
    let password_hash = hasher
        .slot()
        .map_err(|error| error.to_string())?
        .hash(&generated)
        .map_err(|error| error.to_string())?;
    let host = database::queries::admin_users::Host::try_from("test".to_owned())
        .map_err(|error| error.to_string())?;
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
        .map_err(|error| error.to_string())?;

    let client_address = database::queries::admin_user_auth_attempts::ClientAddress::from(
        std::net::IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 19)),
    );
    let passed = database::queries::admin_user_auth_attempts::Attempt::step_up_rotation(
        database::queries::admin_user_auth_attempts::ActiveGate::Open,
        database::queries::admin_user_auth_attempts::PasswordCheck::Matches,
        database::queries::admin_user_auth_attempts::SecondFactor::NotAsked,
    )
    .map_err(|_| "step-up rotation attempt failed".to_owned())?;
    let next_index =
        initial.derivation_index().next().ok_or_else(|| "no next derivation index".to_owned())?;

    let rotated = database
        .write(async |connection| {
            let recorded = database::queries::admin_user_auth_attempts::record_rotation(
                connection,
                created_admin.id,
                passed,
                client_address,
            )
            .await?;
            database::queries::keysets::rotate(
                connection, &initial, next_index, second_id, zero_fee, &recorded,
            )
            .await
        })
        .await
        .map_err(|error| error.to_string())?;

    Ok((rotated.deactivated.id(), rotated.active.id()))
}

#[tokio::test]
async fn liabilities_satoshis_matches_snapshot_across_ledger_states() {
    let (test_database, database) = setup().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);

    let (empty_scalar, empty_snapshot) = database
        .read(async |connection| {
            let scalar = database::queries::solvency::liabilities_satoshis(connection).await?;
            let snapshot = database::queries::solvency::snapshot(connection).await?;
            Ok((scalar, snapshot))
        })
        .await
        .unwrap();
    assert_eq!(empty_scalar, 0);
    assert_eq!(empty_scalar, empty_snapshot.liabilities_satoshis);

    let (first_keyset, second_keyset) = create_two_keysets(&database).await.unwrap();

    client
        .execute(
            "INSERT INTO keyset_balance_deltas (keyset_id, issued_satoshis, spent_satoshis)
             VALUES ($1, 100, 0), ($1, 40, 25), ($2, 80, 0), ($2, 16, 16), ($2, 20, 5)",
            &[&*first_keyset, &*second_keyset],
        )
        .await
        .unwrap();

    client
        .execute(
            "INSERT INTO mint_quotes (
               quote_sha256, unit, amount, created_at, expires_at, updated_at,
               request, payment_hash, amount_paid, amount_issued, paid_at
             ) VALUES
               (decode(repeat('a1', 32), 'hex'), 'sat', 50,
                now(), now() + INTERVAL '15 minutes', now(),
                'lnbc500n1p0padqqq', decode(repeat('d1', 32), 'hex'), 50, 0, now()),
               (decode(repeat('a2', 32), 'hex'), 'sat', 40,
                now(), now() + INTERVAL '15 minutes', now(),
                'lnbc400n1p0padqqr', decode(repeat('d2', 32), 'hex'), 40, 15, now()),
               (decode(repeat('a3', 32), 'hex'), 'sat', 90,
                now(), now() + INTERVAL '15 minutes', now(),
                NULL, NULL, 0, 0, NULL)",
            &[],
        )
        .await
        .unwrap();

    client
        .execute(
            "INSERT INTO melt_quotes (
               quote_sha256, unit, amount, fee_reserve, request, payment_hash,
               created_at, expires_at, pending_at, pay_message_id, state_version
             ) VALUES (
               decode(repeat('b1', 32), 'hex'), 'sat', 300, 12, 'lnbc3000n1p0slvq',
               decode(repeat('b2', 32), 'hex'),
               now(), now() + INTERVAL '15 minutes', now(), 1, 1
             )",
            &[],
        )
        .await
        .unwrap();

    let (normal_scalar, normal_snapshot) = database
        .read(async |connection| {
            let scalar = database::queries::solvency::liabilities_satoshis(connection).await?;
            let snapshot = database::queries::solvency::snapshot(connection).await?;
            Ok((scalar, snapshot))
        })
        .await
        .unwrap();
    assert_eq!(normal_snapshot.outstanding_satoshis, 115 + 95);
    assert_eq!(normal_snapshot.paid_unminted_satoshis, 50 + 25);
    assert_eq!(normal_snapshot.pending_melt_amount_satoshis, 300);
    assert_eq!(normal_snapshot.pending_melt_fee_reserve_satoshis, 12);
    assert_eq!(normal_scalar, 285);
    assert_eq!(normal_scalar, normal_snapshot.liabilities_satoshis);

    client
        .execute(
            "INSERT INTO keyset_balance_deltas (keyset_id, issued_satoshis, spent_satoshis)
             VALUES ($1, 0, 200)",
            &[&*first_keyset],
        )
        .await
        .unwrap();

    let (anomaly_scalar, anomaly_snapshot) = database
        .read(async |connection| {
            let scalar = database::queries::solvency::liabilities_satoshis(connection).await?;
            let snapshot = database::queries::solvency::snapshot(connection).await?;
            Ok((scalar, snapshot))
        })
        .await
        .unwrap();
    assert!(matches!(
        anomaly_snapshot.balances[0].outstanding(),
        database::queries::blind_signatures::OutstandingBalance::SpentExceedsIssued {
            excess_satoshis: 85
        }
    ));
    assert_eq!(anomaly_snapshot.outstanding_satoshis, 95);
    assert_eq!(anomaly_snapshot.paid_unminted_satoshis, 75);
    assert_eq!(anomaly_scalar, 170);
    assert_eq!(anomaly_scalar, anomaly_snapshot.liabilities_satoshis);
}
