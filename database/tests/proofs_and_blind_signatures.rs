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

    let hashed = database::queries::proofs::HashedProofSecret::new(secret).unwrap();
    let hashed_debug = format!("{hashed:?}");
    assert!(hashed_debug.contains("ProofSecret(..)"), "{hashed_debug}");
    assert!(!hashed_debug.contains("bearer-ecash-secret"));

    let empty = database::queries::BoundedBatch::<u8, 4>::try_from_vec(Vec::new()).unwrap();
    assert!(empty.is_empty());
    let at_max = database::queries::BoundedBatch::<u8, 4>::try_from_vec(vec![1, 2, 3, 4]).unwrap();
    assert_eq!(&*at_max, &[1, 2, 3, 4]);
    assert_eq!(
        database::queries::BoundedBatch::<u8, 4>::try_from_vec(vec![0; 5]),
        Err(database::queries::BatchTooLargeError { length: 5, max: 4 })
    );
    let non_empty_at_max =
        database::queries::NonEmptyBatch::<u8, 4>::try_from_vec(vec![1, 2, 3, 4]).unwrap();
    assert_eq!(&*non_empty_at_max, &[1, 2, 3, 4]);
    assert_eq!(*non_empty_at_max.first(), 1);
    assert_eq!(
        database::queries::NonEmptyBatch::<u8, 4>::try_from_vec(Vec::new()),
        Err(database::queries::NonEmptyBatchError::Empty)
    );
    assert_eq!(
        database::queries::NonEmptyBatch::<u8, 4>::try_from_vec(vec![0; 5]),
        Err(database::queries::NonEmptyBatchError::TooLarge { length: 5, max: 4 })
    );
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
    let raw_secret =
        database::queries::proofs::ProofSecret::try_from("secret-alpha".to_owned()).unwrap();
    let hashed = database::queries::proofs::HashedProofSecret::new(raw_secret).unwrap();
    let hashed_secret = hashed.hashed_secret();
    let blinded_message = cashu::blind(b"secret-alpha", &blinding).unwrap();
    let signed = cashu::sign_with_dleq(&secret_key, &blinded_message).unwrap();
    let blinded_signature = signed.blinded_signature;
    let dleq = signed.dleq;
    let signature =
        cashu::unblind(&blinded_signature, &blinding, &secret_key.public_key()).unwrap();
    let amount = database::queries::Denomination::new(8).unwrap();
    let witness =
        database::queries::proofs::ProofWitness::try_from("{\"signatures\":[\"aa\"]}".to_owned())
            .unwrap();

    let new_proof = database::queries::proofs::NewSpentProof {
        secret: hashed,
        keyset_row_id: keyset.id(),
        amount,
        signature,
        witness: Some(witness.clone()),
    };
    let new_signature = database::queries::blind_signatures::NewBlindSignature::new(
        &keyset,
        blinded_message,
        amount,
        signed,
    );
    let proof_batch = database::queries::NonEmptyBatch::try_from_vec(vec![new_proof]).unwrap();
    let signature_batch =
        database::queries::NonEmptyBatch::try_from_vec(vec![new_signature]).unwrap();

    let request_digest = database::queries::RequestDigest::new([0xab; 32]);
    assert_eq!(format!("{request_digest:?}"), "RequestDigest(..)");

    database
        .write(async |connection| {
            database::queries::proofs::insert_spent(connection, &proof_batch, Some(request_digest))
                .await?;
            database::queries::proofs::bump_state_versions(connection, &[hashed_secret]).await?;
            database::queries::proofs::bump_state_versions(connection, &[hashed_secret]).await?;
            database::queries::blind_signatures::insert_batch(
                connection,
                &signature_batch,
                database::queries::blind_signatures::SignatureQuote::Swap,
                Some(request_digest),
            )
            .await
        })
        .await
        .unwrap();

    let proof_query = database::queries::BoundedBatch::try_from_vec(vec![hashed_secret]).unwrap();
    let signature_query =
        database::queries::BoundedBatch::try_from_vec(vec![blinded_message]).unwrap();

    let (found_proofs, found_signatures, audited_proofs, state_versions) = database
        .read(async |connection| {
            let found_proofs =
                database::queries::proofs::find_by_hashed_secrets(connection, &proof_query).await?;
            let found_signatures = database::queries::blind_signatures::find_by_blinded_messages(
                connection,
                &signature_query,
            )
            .await?;
            let audited_proofs = database::queries::proofs::list_for_audit(
                connection,
                None,
                database::queries::proofs::BATCH_MAX,
            )
            .await?;
            let state_versions =
                database::queries::proofs::find_state_versions(connection, &[hashed_secret])
                    .await?;
            Ok((found_proofs, found_signatures, audited_proofs, state_versions))
        })
        .await
        .unwrap();

    assert_eq!(found_proofs.len(), 1);
    assert_eq!(found_proofs[0].hashed_secret(), hashed_secret);
    assert_eq!(found_proofs[0].keyset_row_id(), keyset.id());
    assert_eq!(found_proofs[0].amount(), amount);
    assert_eq!(found_proofs[0].signature(), signature);
    assert!(matches!(
        found_proofs[0].state(),
        database::queries::proofs::ProofState::Spent { witness: Some(found_witness), .. }
            if found_witness == &witness && found_witness.as_str() == "{\"signatures\":[\"aa\"]}"
    ));
    assert_eq!(found_proofs[0].melt_quote_id(), None);
    assert_eq!(found_proofs[0].request_digest(), Some(request_digest));
    assert_eq!(state_versions, vec![(hashed_secret, 2)]);

    assert_eq!(audited_proofs.rows().len(), 1);
    assert_eq!(audited_proofs.rows()[0].hashed_secret, hashed_secret);
    assert_eq!(audited_proofs.rows()[0].secret.as_str(), "secret-alpha");
    assert_eq!(audited_proofs.rows()[0].signature, signature);

    assert_eq!(found_signatures.len(), 1);
    assert_eq!(found_signatures[0].blinded_message(), blinded_message);
    assert_eq!(found_signatures[0].keyset_id(), keyset_id_v2);
    assert_eq!(found_signatures[0].amount(), amount);
    assert_eq!(found_signatures[0].blinded_signature(), blinded_signature);
    assert_eq!(found_signatures[0].dleq(), dleq);
    assert_eq!(found_signatures[0].mint_quote_id(), None);
    assert_eq!(found_signatures[0].melt_quote_id(), None);
    assert_eq!(found_signatures[0].request_digest(), Some(request_digest));

    let duplicate_proof = database
        .write(async |connection| {
            database::queries::proofs::insert_spent(connection, &proof_batch, None).await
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
                &signature_batch,
                database::queries::blind_signatures::SignatureQuote::Swap,
                None,
            )
            .await
        })
        .await
        .unwrap_err();
    assert_eq!(
        duplicate_signature.unique_violation_constraint(),
        Some(database::queries::blind_signatures::BLINDED_MESSAGES_PRIMARY_KEY_CONSTRAINT)
    );

    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);

    let unspent_hashed = cashu::hash_to_curve(b"unspent-secret-alpha").unwrap();
    let pending_hashed = cashu::hash_to_curve(b"pending-secret-alpha").unwrap();
    let melt_quote_id: i64 = client
        .query_one(
            "INSERT INTO melt_quotes (
               quote_sha256, unit, amount, fee_reserve, request, payment_hash,
               created_at, expires_at, pending_at, pay_message_id, state_version
             ) VALUES (
               decode(repeat('ee', 32), 'hex'), 'sat', 8, 2, 'lnbc80n1p0dtest',
               decode(repeat('ef', 32), 'hex'),
               now(), now() + INTERVAL '15 minutes', now(), 1, 1
             )
             RETURNING id",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    client
        .execute(
            "INSERT INTO proofs (
               hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at,
               melt_quote_id
             ) VALUES ($1::bytea, $2, 8, 'pending-secret-alpha', $3::bytea, now(), NULL, $4)",
            &[
                &pending_hashed.to_compressed_bytes().as_slice(),
                &*keyset.id(),
                &signature.to_compressed_bytes().as_slice(),
                &melt_quote_id,
            ],
        )
        .await
        .unwrap();
    let unspent_batch =
        database::queries::NonEmptyBatch::try_from_vec(vec![unspent_hashed]).unwrap();
    let pending_batch =
        database::queries::NonEmptyBatch::try_from_vec(vec![pending_hashed]).unwrap();
    let mixed_batch =
        database::queries::NonEmptyBatch::try_from_vec(vec![pending_hashed, hashed_secret])
            .unwrap();
    let (unspent_any, pending_any, mixed_any) = database
        .read(async |connection| {
            let unspent_any =
                database::queries::proofs::any_spent(connection, &unspent_batch).await?;
            let pending_any =
                database::queries::proofs::any_spent(connection, &pending_batch).await?;
            let mixed_any = database::queries::proofs::any_spent(connection, &mixed_batch).await?;
            Ok((unspent_any, pending_any, mixed_any))
        })
        .await
        .unwrap();
    assert!(!unspent_any);
    assert!(!pending_any);
    assert!(mixed_any);

    let pending_query =
        database::queries::BoundedBatch::try_from_vec(vec![pending_hashed]).unwrap();
    let pending_rows = database
        .read(async |connection| {
            database::queries::proofs::find_by_hashed_secrets(connection, &pending_query).await
        })
        .await
        .unwrap();
    assert_eq!(pending_rows.len(), 1);
    assert_eq!(pending_rows[0].melt_quote_id().map(|id| *id), Some(melt_quote_id));

    let mint_quote_digest = database::queries::mint_quotes::QuoteDigest::from_uuidv7(
        database::types::Uuidv7::new(database_runtime::testing::transaction_at(
            time::OffsetDateTime::from_unix_timestamp(1_762_600_000).unwrap(),
        )),
    );
    let mint_quote = database
        .write(async |connection| {
            database::queries::mint_quotes::create(
                connection,
                mint_quote_digest,
                database::queries::keysets::MintUnit::Sat,
                database::types::PositiveBigint::try_from(8).unwrap(),
                None,
                None,
                std::time::Duration::from_mins(10),
            )
            .await
        })
        .await
        .unwrap();
    let melt_quote_digest = database::queries::mint_quotes::QuoteDigest::from_uuidv7(
        database::types::Uuidv7::new(database_runtime::testing::transaction_at(
            time::OffsetDateTime::from_unix_timestamp(1_762_600_001).unwrap(),
        )),
    );
    let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(melt_invoice) =
        database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0meltq".to_owned())
            .unwrap()
            .into_kind()
    else {
        panic!("expected fixed invoice");
    };
    let melt_request = database::queries::melt_quotes::MeltRequest::Fixed(melt_invoice);
    let melt_quote = database
        .write(async |connection| {
            database::queries::melt_quotes::create(
                connection,
                melt_quote_digest,
                database::queries::keysets::MintUnit::Sat,
                database::types::PositiveBigint::try_from(8).unwrap(),
                database::types::NonNegativeBigint::try_from(0).unwrap(),
                &melt_request,
                database::queries::mint_quotes::PaymentHash::new([0xcd; 32]),
                connection.now().get() + std::time::Duration::from_mins(10),
            )
            .await
        })
        .await
        .unwrap();
    let mint_blinded = cashu::blind(b"mint-sig-secret", &blinding).unwrap();
    let melt_blinded = cashu::blind(b"melt-sig-secret", &blinding).unwrap();
    let mint_sig = database::queries::blind_signatures::NewBlindSignature::new(
        &keyset,
        mint_blinded,
        amount,
        cashu::sign_with_dleq(&secret_key, &mint_blinded).unwrap(),
    );
    let melt_sig = database::queries::blind_signatures::NewBlindSignature::new(
        &keyset,
        melt_blinded,
        amount,
        cashu::sign_with_dleq(&secret_key, &melt_blinded).unwrap(),
    );
    client
        .execute(
            "INSERT INTO blinded_messages (blinded_message) VALUES ($1::bytea)",
            &[&melt_blinded.to_compressed_bytes().as_slice()],
        )
        .await
        .unwrap();
    let mint_sig_batch = database::queries::NonEmptyBatch::try_from_vec(vec![mint_sig]).unwrap();
    let melt_sig_batch = database::queries::NonEmptyBatch::try_from_vec(vec![melt_sig]).unwrap();
    database
        .write(async |connection| {
            database::queries::blind_signatures::insert_batch(
                connection,
                &mint_sig_batch,
                database::queries::blind_signatures::SignatureQuote::Mint(mint_quote.core().id()),
                None,
            )
            .await?;
            database::queries::blind_signatures::insert_batch(
                connection,
                &melt_sig_batch,
                database::queries::blind_signatures::SignatureQuote::Melt(melt_quote.id()),
                None,
            )
            .await
        })
        .await
        .unwrap();
    let mint_melt_query =
        database::queries::BoundedBatch::try_from_vec(vec![mint_blinded, melt_blinded]).unwrap();
    let mint_melt_sigs = database
        .read(async |connection| {
            database::queries::blind_signatures::find_by_blinded_messages(
                connection,
                &mint_melt_query,
            )
            .await
        })
        .await
        .unwrap();
    let found_mint_sig =
        mint_melt_sigs.iter().find(|sig| sig.blinded_message() == mint_blinded).unwrap();
    assert_eq!(found_mint_sig.mint_quote_id(), Some(mint_quote.core().id()));
    assert_eq!(found_mint_sig.melt_quote_id(), None);
    let found_melt_sig =
        mint_melt_sigs.iter().find(|sig| sig.blinded_message() == melt_blinded).unwrap();
    assert_eq!(found_melt_sig.mint_quote_id(), None);
    assert_eq!(found_melt_sig.melt_quote_id(), Some(melt_quote.id()));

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
    let valid_hashed_query =
        database::queries::BoundedBatch::try_from_vec(vec![valid_hashed]).unwrap();
    let corrupted_point_read = database
        .read(async |connection| {
            database::queries::proofs::find_by_hashed_secrets(connection, &valid_hashed_query).await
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

    let audit_corrupted = database
        .read(async |connection| {
            database::queries::proofs::list_for_audit(
                connection,
                None,
                database::queries::proofs::BATCH_MAX,
            )
            .await
        })
        .await
        .unwrap_err();
    assert!(
        matches!(
            audit_corrupted,
            database::Error::Query(diesel::result::Error::DeserializationError(_))
        ),
        "{audit_corrupted:?}"
    );
    assert!(
        format!("{audit_corrupted:?}").contains("a cashu_point that is invalid"),
        "{audit_corrupted:?}"
    );

    let valid_blinded = cashu::hash_to_curve(b"off-curve-blinded-signature").unwrap();
    client
        .execute(
            "INSERT INTO blinded_messages (blinded_message) VALUES ($1::bytea)",
            &[&valid_blinded.to_compressed_bytes().as_slice()],
        )
        .await
        .unwrap();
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
    let valid_blinded_query =
        database::queries::BoundedBatch::try_from_vec(vec![valid_blinded]).unwrap();
    let off_curve_read = database
        .read(async |connection| {
            database::queries::blind_signatures::find_by_blinded_messages(
                connection,
                &valid_blinded_query,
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
    assert_eq!(balances[0].issued_satoshis(), 32);
    assert_eq!(balances[0].spent_satoshis(), 16);
    assert_eq!(
        balances[0].outstanding(),
        database::queries::blind_signatures::OutstandingBalance::Solvent(16)
    );

    let excess_hashed = cashu::hash_to_curve(b"excess-spent-proof").unwrap();
    client
        .execute(
            "INSERT INTO proofs (
               hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at
             ) VALUES ($1::bytea, $2, 64, 'excess-spent-proof', $3::bytea, now(), now())",
            &[
                &excess_hashed.to_compressed_bytes().as_slice(),
                &*keyset.id(),
                &signature.to_compressed_bytes().as_slice(),
            ],
        )
        .await
        .unwrap();
    let insolvent_balances = database
        .read(async |connection| {
            database::queries::blind_signatures::outstanding_by_keyset(connection).await
        })
        .await
        .unwrap();
    assert_eq!(insolvent_balances[0].issued_satoshis(), 32);
    assert_eq!(insolvent_balances[0].spent_satoshis(), 80);
    assert_eq!(
        insolvent_balances[0].outstanding(),
        database::queries::blind_signatures::OutstandingBalance::SpentExceedsIssued {
            excess_satoshis: 48,
        }
    );

    let mut odd_y_bytes = excess_hashed.to_compressed_bytes();
    odd_y_bytes[0] = 0x03;
    let odd_y_error = client
        .execute(
            "INSERT INTO proof_state_versions (hashed_secret, state_version)
             VALUES ($1::bytea, 1)",
            &[&odd_y_bytes.as_slice()],
        )
        .await
        .unwrap_err();
    assert_eq!(
        odd_y_error.as_db_error().and_then(tokio_postgres::error::DbError::constraint),
        Some("proof_state_versions_hashed_secret_even_y")
    );

    let pending_digest_hashed = cashu::hash_to_curve(b"pending-with-digest").unwrap();
    let pending_digest_error = client
        .execute(
            "INSERT INTO proofs (
               hashed_secret, keyset_id, amount, secret, signature, seen_at, melt_quote_id,
               request_digest
             ) VALUES ($1::bytea, $2, 1, 'pending-with-digest', $3::bytea, now(), $4, $5::bytea)",
            &[
                &pending_digest_hashed.to_compressed_bytes().as_slice(),
                &*keyset.id(),
                &signature.to_compressed_bytes().as_slice(),
                &*melt_quote.id(),
                &[0xaa_u8; 32].as_slice(),
            ],
        )
        .await
        .unwrap_err();
    assert_eq!(
        pending_digest_error.as_db_error().and_then(tokio_postgres::error::DbError::constraint),
        Some("proofs_request_digest_swap_only")
    );

    let melt_sig_digest_error = client
        .execute(
            "UPDATE blind_signatures SET request_digest = $1::bytea WHERE melt_quote_id = $2",
            &[&[0xbb_u8; 32].as_slice(), &*melt_quote.id()],
        )
        .await
        .unwrap_err();
    assert_eq!(
        melt_sig_digest_error.as_db_error().and_then(tokio_postgres::error::DbError::constraint),
        Some("blind_signatures_request_digest_not_melt")
    );

    let unpaid_melt_digest_error = client
        .execute(
            "UPDATE melt_quotes SET request_digest = $1::bytea WHERE id = $2",
            &[&[0xcc_u8; 32].as_slice(), &*melt_quote.id()],
        )
        .await
        .unwrap_err();
    assert_eq!(
        unpaid_melt_digest_error.as_db_error().and_then(tokio_postgres::error::DbError::constraint),
        Some("melt_quotes_request_digest_pending_or_paid")
    );

    client
        .batch_execute(
            "ALTER DOMAIN cashu_denomination DROP CONSTRAINT cashu_denomination_power_of_two;
             UPDATE proofs SET amount = 3 WHERE secret = 'secret-alpha'",
        )
        .await
        .unwrap();
    let corrupted_denomination = database
        .read(async |connection| {
            database::queries::proofs::find_by_hashed_secrets(connection, &proof_query).await
        })
        .await
        .unwrap_err();
    assert!(
        matches!(
            corrupted_denomination,
            database::Error::Query(diesel::result::Error::DeserializationError(_))
        ),
        "{corrupted_denomination:?}"
    );
    assert!(
        format!("{corrupted_denomination:?}").contains("a cashu_denomination that is invalid"),
        "{corrupted_denomination:?}"
    );
}
