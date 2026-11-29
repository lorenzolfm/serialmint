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
    let secret_key = seed.derive_secret_key("sat", 0, 8).unwrap();
    let mut public_keys = std::collections::BTreeMap::new();
    public_keys.insert(8, secret_key.public_key());
    let keyset_id = cashu::KeysetId::derive_v2(&public_keys, "sat", 0, None).unwrap();
    let zero_fee = database::types::NonNegativeInteger::try_from(0).unwrap();
    let keyset = database
        .write(async |connection| {
            database::queries::keysets::create_initial(
                connection,
                keyset_id,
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
    let blinded_signature = cashu::sign(&secret_key, &blinded_message);
    let dleq = cashu::prove_dleq(&secret_key, &blinded_message, &blinded_signature).unwrap();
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

    let request_digest = database::queries::RequestDigest::new([0xab; 32]);
    assert_eq!(format!("{request_digest:?}"), "RequestDigest(..)");

    database
        .write(async |connection| {
            database::queries::proofs::insert_spent(
                connection,
                std::slice::from_ref(&new_proof),
                Some(request_digest),
            )
            .await?;
            database::queries::proofs::bump_state_versions(connection, &[hashed_secret]).await?;
            database::queries::proofs::bump_state_versions(connection, &[hashed_secret]).await?;
            database::queries::blind_signatures::insert_batch(
                connection,
                std::slice::from_ref(&new_signature),
                database::queries::blind_signatures::SignatureQuote::Swap,
                Some(request_digest),
            )
            .await
        })
        .await
        .unwrap();

    let (found_proofs, found_signatures, state_versions) = database
        .read(async |connection| {
            let found_proofs =
                database::queries::proofs::find_by_hashed_secrets(connection, &[hashed_secret])
                    .await?;
            let found_signatures = database::queries::blind_signatures::find_by_blinded_messages(
                connection,
                &[blinded_message],
            )
            .await?;
            let state_versions =
                database::queries::proofs::find_state_versions(connection, &[hashed_secret])
                    .await?;
            Ok((found_proofs, found_signatures, state_versions))
        })
        .await
        .unwrap();

    assert_eq!(found_proofs.len(), 1);
    assert_eq!(found_proofs[0].hashed_secret(), hashed_secret);
    assert_eq!(found_proofs[0].keyset_row_id(), keyset.id());
    assert_eq!(found_proofs[0].amount(), 8);
    assert!(matches!(found_proofs[0].state(), database::queries::proofs::ProofState::Spent { .. }));
    assert_eq!(found_proofs[0].witness(), Some("{\"signatures\":[\"aa\"]}"));
    assert_eq!(found_proofs[0].request_digest(), Some(request_digest));
    assert_eq!(state_versions, vec![(hashed_secret, 2)]);

    assert_eq!(found_signatures.len(), 1);
    assert_eq!(found_signatures[0].blinded_message(), blinded_message);
    assert_eq!(found_signatures[0].keyset_id(), keyset_id);
    assert_eq!(found_signatures[0].amount(), 8);
    assert_eq!(found_signatures[0].blinded_signature(), blinded_signature);
    assert_eq!(found_signatures[0].dleq(), dleq);
    assert_eq!(found_signatures[0].request_digest(), Some(request_digest));

    let duplicate_proof = database
        .write(async |connection| {
            database::queries::proofs::insert_spent(
                connection,
                std::slice::from_ref(&new_proof),
                None,
            )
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
                database::queries::blind_signatures::SignatureQuote::Swap,
                None,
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
        .await
        .unwrap_err();
    assert!(
        matches!(
            corrupted_point_read,
            database::Error::Query(diesel::result::Error::DeserializationError(_))
        ),
        "{corrupted_point_read:?}"
    );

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

    let balances = database
        .read(async |connection| {
            database::queries::blind_signatures::outstanding_by_keyset(connection).await
        })
        .await
        .unwrap();
    assert_eq!(balances.len(), 1);
    assert_eq!(balances[0].keyset_id(), keyset.keyset_id());
    assert_eq!(balances[0].issued_satoshis(), 16);
    assert_eq!(balances[0].spent_satoshis(), 16);
    assert_eq!(
        balances[0].outstanding(),
        database::queries::blind_signatures::OutstandingBalance::Solvent(0)
    );
}
