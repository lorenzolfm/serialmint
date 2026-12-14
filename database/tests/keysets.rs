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

fn sample_keyset_id(fill: u8) -> Option<database::queries::keysets::KeysetIdV2> {
    let mut bytes = [fill; cashu::KEYSET_ID_V2_BYTES];
    bytes[0] = 0x01;
    let id = cashu::KeysetId::from_bytes(&bytes).ok()?;
    database::queries::keysets::KeysetIdV2::try_from(id).ok()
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

#[test]
fn derivation_index_and_input_fee_enforce_bounds() {
    assert_eq!(database::queries::keysets::DerivationIndex::INITIAL.get(), 0);
    let next = database::queries::keysets::DerivationIndex::INITIAL.next().unwrap();
    assert_eq!(next.get(), 1);
    let at_max = database::queries::keysets::DerivationIndex::new(
        database::queries::keysets::DERIVATION_INDEX_MAX,
    )
    .unwrap();
    assert_eq!(at_max.next(), None);
    let over_index = database::queries::keysets::DerivationIndex::new(
        database::queries::keysets::DERIVATION_INDEX_MAX + 1,
    )
    .unwrap_err();
    assert_eq!(over_index.value, database::queries::keysets::DERIVATION_INDEX_MAX + 1);
    assert!(over_index.to_string().contains("1000"), "{over_index}");
    assert_eq!(database::queries::keysets::RotatedDerivationIndex::new(0).unwrap_err().value, 0);

    assert_eq!(database::queries::keysets::InputFeePartsPerThousand::ZERO.get(), 0);
    let at_max = database::queries::keysets::InputFeePartsPerThousand::new(
        database::queries::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX,
    )
    .unwrap();
    assert_eq!(at_max.get(), database::queries::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX);
    let over = database::queries::keysets::InputFeePartsPerThousand::new(
        database::queries::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX + 1,
    )
    .unwrap_err();
    assert_eq!(over.value, database::queries::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX + 1);
    assert!(over.to_string().contains("100001"), "{over}");

    let v1 = cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V1_BYTES]).unwrap();
    let not_v2 = database::queries::keysets::KeysetIdV2::try_from(v1).unwrap_err();
    assert_eq!(not_v2, database::queries::keysets::NotV2KeysetId);
    assert_eq!(not_v2.to_string(), "keyset id must be a v2 keyset id");
}

#[tokio::test]
async fn create_initial_returns_none_on_conflict_and_queries_round_trip() {
    let (_test_database, database) = setup().await;
    let first_id = sample_keyset_id(0xaa).unwrap();
    let zero_fee = database::queries::keysets::InputFeePartsPerThousand::ZERO;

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
    assert_eq!(created.derivation_index(), database::queries::keysets::DerivationIndex::INITIAL);
    assert_eq!(created.input_fee_parts_per_thousand(), zero_fee);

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

    let unknown_id = sample_keyset_id(0xcc).unwrap();
    let queried_ids =
        database::queries::NonEmptyBatch::try_from_vec(vec![first_id, unknown_id]).unwrap();
    let queried_row_ids =
        database::queries::NonEmptyBatch::try_from_vec(vec![created.id()]).unwrap();
    let (all, active, by_id, by_unknown_id, active_sat, by_ids, by_row_ids, created_is_active) =
        database
            .read(async |connection| {
                let all = database::queries::keysets::list(connection).await?;
                let active = database::queries::keysets::list_active(connection).await?;
                let by_id =
                    database::queries::keysets::find_by_keyset_id(connection, first_id).await?;
                let by_unknown_id =
                    database::queries::keysets::find_by_keyset_id(connection, unknown_id).await?;
                let active_sat = database::queries::keysets::find_active(
                    connection,
                    database::queries::keysets::MintUnit::Sat,
                )
                .await?;
                let by_ids =
                    database::queries::keysets::find_by_keyset_ids(connection, &queried_ids)
                        .await?;
                let by_row_ids =
                    database::queries::keysets::find_by_ids(connection, &queried_row_ids).await?;
                let created_is_active =
                    database::queries::keysets::is_active(connection, created.id()).await?;
                Ok((
                    all,
                    active,
                    by_id,
                    by_unknown_id,
                    active_sat,
                    by_ids,
                    by_row_ids,
                    created_is_active,
                ))
            })
            .await
            .unwrap();
    assert_eq!(all, [database::queries::keysets::Keyset::Active(created)]);
    assert_eq!(active, [created]);
    assert_eq!(by_id, Some(database::queries::keysets::Keyset::Active(created)));
    assert_eq!(by_unknown_id, None);
    assert_eq!(active_sat, Some(created));
    assert_eq!(by_ids, [database::queries::keysets::Keyset::Active(created)]);
    assert_eq!(by_row_ids, [database::queries::keysets::Keyset::Active(created)]);
    assert!(created_is_active);
}

#[tokio::test]
async fn rotate_transitions_atomically_and_refuses_an_already_deactivated_keyset() {
    let (_test_database, database) = setup().await;
    let first_id = sample_keyset_id(0xaa).unwrap();
    let second_id = sample_keyset_id(0xbb).unwrap();
    let third_id = sample_keyset_id(0xcc).unwrap();
    let zero_fee = database::queries::keysets::InputFeePartsPerThousand::ZERO;
    let rotated_fee = database::queries::keysets::InputFeePartsPerThousand::new(100).unwrap();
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
    let passed = database::queries::admin_user_auth_attempts::Attempt::step_up_rotation(
        database::queries::admin_user_auth_attempts::ActiveGate::Open,
        database::queries::admin_user_auth_attempts::PasswordCheck::Matches,
        database::queries::admin_user_auth_attempts::SecondFactor::NotAsked,
    )
    .unwrap();
    let next_index = initial.derivation_index().next().unwrap();

    let rotated = database
        .write(async |connection| {
            let recorded = database::queries::admin_user_auth_attempts::record_rotation(
                connection,
                admin_id,
                passed,
                client_address,
            )
            .await?;
            database::queries::keysets::rotate(
                connection,
                &initial,
                next_index,
                second_id,
                rotated_fee,
                &recorded,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(rotated.deactivated.id(), initial.id());
    assert_eq!(rotated.deactivated.keyset_id(), first_id);
    assert_eq!(rotated.active.keyset_id(), second_id);
    assert_eq!(rotated.active.derivation_index().get(), 1);
    assert_eq!(rotated.active.input_fee_parts_per_thousand(), rotated_fee);

    let both_ids =
        database::queries::NonEmptyBatch::try_from_vec(vec![first_id, second_id]).unwrap();
    let both_row_ids = database::queries::NonEmptyBatch::try_from_vec(vec![
        rotated.deactivated.id(),
        rotated.active.id(),
    ])
    .unwrap();
    let (found_both, found_both_rows, first_is_active, second_is_active) = database
        .read(async |connection| {
            let found_both =
                database::queries::keysets::find_by_keyset_ids(connection, &both_ids).await?;
            let found_both_rows =
                database::queries::keysets::find_by_ids(connection, &both_row_ids).await?;
            let first_is_active =
                database::queries::keysets::is_active(connection, rotated.deactivated.id()).await?;
            let second_is_active =
                database::queries::keysets::is_active(connection, rotated.active.id()).await?;
            Ok((found_both, found_both_rows, first_is_active, second_is_active))
        })
        .await
        .unwrap();
    assert_eq!(found_both.len(), 2);
    assert!(
        found_both.contains(&database::queries::keysets::Keyset::Deactivated(rotated.deactivated,))
    );
    assert!(found_both.contains(&database::queries::keysets::Keyset::Active(rotated.active)));
    assert_eq!(found_both_rows.len(), 2);
    assert!(
        found_both_rows
            .contains(&database::queries::keysets::Keyset::Deactivated(rotated.deactivated,))
    );
    assert!(found_both_rows.contains(&database::queries::keysets::Keyset::Active(rotated.active)));
    assert!(!first_is_active);
    assert!(second_is_active);

    let second_attempt = database
        .write(async |connection| {
            let recorded = database::queries::admin_user_auth_attempts::record_rotation(
                connection,
                admin_id,
                passed,
                client_address,
            )
            .await?;
            database::queries::keysets::rotate(
                connection,
                &initial,
                next_index,
                third_id,
                rotated_fee,
                &recorded,
            )
            .await
        })
        .await
        .unwrap_err();
    assert!(matches!(second_attempt, database::Error::RowCount { .. }), "{second_attempt:?}");
}
