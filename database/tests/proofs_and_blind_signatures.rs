#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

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

#[test]
fn denomination_enforces_power_of_two_bounds_and_secret_redacts_debug() {
    assert_eq!(database::queries::Denomination::new(1).unwrap().get(), 1);
    assert_eq!(
        database::queries::Denomination::new(database::queries::DENOMINATION_MAX).unwrap().get(),
        database::queries::DENOMINATION_MAX
    );
    assert!(database::queries::Denomination::new(0).is_err());
    assert!(database::queries::Denomination::new(3).is_err());
    assert!(database::queries::Denomination::new(database::queries::DENOMINATION_MAX * 2).is_err());

    let secret =
        database::queries::proofs::ProofSecret::try_from("bearer-ecash-secret".to_owned()).unwrap();
    let debugged = format!("{secret:?}");
    assert_eq!(debugged, "ProofSecret(..)");
    assert!(!debugged.contains("bearer-ecash-secret"));
}

#[tokio::test]
async fn proofs_and_blind_signatures_round_trip_and_reject_duplicate_primary_keys() {
    let (test_database, database) = setup().await;
    let seed = cashu::testing::seed();
    let unit = cashu::Unit::parse("sat").unwrap();
    let eight = std::num::NonZeroU64::new(8).unwrap();
    let secret_key = seed.derive_secret_key(unit, 0, eight).unwrap();
    let mut public_keys = std::collections::BTreeMap::new();
    public_keys.insert(eight, secret_key.public_key());
    let keyset_keys = cashu::KeysetKeys::new(public_keys).unwrap();
    let keyset_id = cashu::KeysetId::derive_v2(&keyset_keys, unit, 0, None);
    let keyset_id_v2 = database::queries::keysets::KeysetIdV2::try_from(keyset_id).unwrap();
    let zero_fee = database::queries::keysets::InputFeePartsPerThousand::ZERO;
    let keyset = database
        .write(async |connection| {
            database::queries::keysets::create_initial(
                connection,
                keyset_id_v2,
                database::queries::keysets::MintUnit::Sat,
                zero_fee,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();

    let blinding = cashu::Scalar::from_bytes(&[7_u8; cashu::SCALAR_BYTES]).unwrap();
    let hashed_secret = cashu::hash_to_curve(b"secret-alpha").unwrap();
    let blinded_message = cashu::blind(b"secret-alpha", &blinding).unwrap();
    let signed = cashu::sign_with_dleq(&secret_key, &blinded_message).unwrap();
    let blinded_signature = signed.blinded_signature;
    let dleq = signed.dleq;
    let signature =
        cashu::unblind(&blinded_signature, &blinding, &secret_key.public_key()).unwrap();
    let amount = database::queries::Denomination::new(8).unwrap();

    let new_proof = database::queries::proofs::NewSpentProof {
        hashed_secret,
        keyset_row_id: keyset.id(),
        amount,
        secret: database::queries::proofs::ProofSecret::try_from("secret-alpha".to_owned())
            .unwrap(),
        signature,
        witness: Some(
            database::queries::proofs::ProofWitness::try_from(
                "{\"signatures\":[\"aa\"]}".to_owned(),
            )
            .unwrap(),
        ),
    };
    let new_signature = database::queries::blind_signatures::NewBlindSignature {
        blinded_message,
        keyset_row_id: keyset.id(),
        amount,
        blinded_signature,
        dleq,
    };

    database
        .write(async |connection| {
            database::queries::proofs::insert_spent(connection, std::slice::from_ref(&new_proof))
                .await?;
            database::queries::blind_signatures::insert_batch(
                connection,
                std::slice::from_ref(&new_signature),
            )
            .await
        })
        .await
        .unwrap();

    let (found_proofs, found_signatures) = database
        .read(async |connection| {
            let found_proofs =
                database::queries::proofs::find_by_hashed_secrets(connection, &[hashed_secret])
                    .await?;
            let found_signatures = database::queries::blind_signatures::find_by_blinded_messages(
                connection,
                &[blinded_message],
            )
            .await?;
            Ok((found_proofs, found_signatures))
        })
        .await
        .unwrap();

    assert_eq!(found_proofs.len(), 1);
    assert_eq!(found_proofs[0].hashed_secret(), hashed_secret);
    assert_eq!(found_proofs[0].keyset_row_id(), keyset.id());
    assert_eq!(found_proofs[0].amount(), 8);
    assert!(matches!(found_proofs[0].state(), database::queries::proofs::ProofState::Spent { .. }));
    assert_eq!(found_proofs[0].witness(), Some("{\"signatures\":[\"aa\"]}"));

    assert_eq!(found_signatures.len(), 1);
    assert_eq!(found_signatures[0].blinded_message(), blinded_message);
    assert_eq!(found_signatures[0].keyset_id(), keyset_id);
    assert_eq!(found_signatures[0].amount(), 8);
    assert_eq!(found_signatures[0].blinded_signature(), blinded_signature);
    assert_eq!(found_signatures[0].dleq(), dleq);

    let duplicate_proof = database
        .write(async |connection| {
            database::queries::proofs::insert_spent(connection, std::slice::from_ref(&new_proof))
                .await
        })
        .await
        .unwrap_err();
    assert_eq!(
        duplicate_proof.unique_violation_constraint(),
        Some(database::queries::proofs::PRIMARY_KEY_CONSTRAINT)
    );

    let duplicate_signature = database
        .write(async |connection| {
            database::queries::blind_signatures::insert_batch(
                connection,
                std::slice::from_ref(&new_signature),
            )
            .await
        })
        .await
        .unwrap_err();
    assert_eq!(
        duplicate_signature.unique_violation_constraint(),
        Some(database::queries::blind_signatures::PRIMARY_KEY_CONSTRAINT)
    );

    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let mut off_curve = [0_u8; cashu::POINT_COMPRESSED_BYTES];
    off_curve[0] = 0x02;
    assert!(cashu::Point::from_compressed_bytes(&off_curve).is_err());
    let valid_hashed = cashu::hash_to_curve(b"off-curve-signature-row").unwrap();
    client
        .execute(
            "INSERT INTO proofs (
               hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at
             ) VALUES ($1::bytea, $2, 8, 'off-curve-signature-row', $3::bytea, now(), now())",
            &[&valid_hashed.to_compressed_bytes().as_slice(), &*keyset.id(), &off_curve.as_slice()],
        )
        .await
        .unwrap();
    let corrupted_point_read = database
        .read(async |connection| {
            database::queries::proofs::find_by_hashed_secrets(connection, &[valid_hashed]).await
        })
        .await;
    assert!(corrupted_point_read.is_ok(), "find_by_hashed_secrets does not deserialize signature");

    let valid_blinded = cashu::hash_to_curve(b"off-curve-blinded-signature").unwrap();
    client
        .execute(
            "INSERT INTO blind_signatures (
               blinded_message, keyset_id, amount, blinded_signature,
               dleq_challenge, dleq_response, created_at
             ) VALUES (
               $1::bytea, $2, 8, $3::bytea,
               decode(repeat('11', 32), 'hex'), decode(repeat('22', 32), 'hex'), now()
             )",
            &[
                &valid_blinded.to_compressed_bytes().as_slice(),
                &*keyset.id(),
                &off_curve.as_slice(),
            ],
        )
        .await
        .unwrap();
    let off_curve_read = database
        .read(async |connection| {
            database::queries::blind_signatures::find_by_blinded_messages(
                connection,
                &[valid_blinded],
            )
            .await
        })
        .await
        .unwrap_err();
    assert!(
        matches!(
            off_curve_read,
            database::Error::Query(diesel::result::Error::DeserializationError(_))
        ),
        "{off_curve_read:?}"
    );
    assert!(
        format!("{off_curve_read:?}").contains("a cashu_point that is invalid"),
        "{off_curve_read:?}"
    );
}
