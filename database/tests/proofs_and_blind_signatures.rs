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

    let (found_proofs, found_signatures, state_versions) = database
        .read(async |connection| {
            let found_proofs =
                database::queries::proofs::find_by_hashed_secrets(connection, &proof_query).await?;
            let found_signatures = database::queries::blind_signatures::find_by_blinded_messages(
                connection,
                &signature_query,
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
    assert!(
        format!("{corrupted_point_read:?}").contains("a cashu_point that is invalid"),
        "{corrupted_point_read:?}"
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
             ALTER TABLE proofs DISABLE TRIGGER proofs_spent_kept_update;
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

#[tokio::test]
async fn balance_deltas_stay_exact_under_concurrent_serializable_writes() {
    let test_database = database::testing::test_database().await;
    let pool_size = std::num::NonZeroU16::new(16).unwrap();
    let (database, _close) = database_runtime::Database::build_with_budgeting(
        test_database.database_url(),
        database_runtime::PoolOptions::new("test", pool_size, CONNECTION_WAIT_MAX),
        database::Budgeting::WhenScoped,
    );
    let pool = std::sync::Arc::new(database.pool());

    let seed = cashu::testing::seed();
    let unit = cashu::Unit::parse("sat").unwrap();
    let mut public_keys = std::collections::BTreeMap::new();
    let mut secret_keys = std::collections::BTreeMap::new();
    for value in [1_u64, 2, 4, 8] {
        let amount = std::num::NonZeroU64::new(value).unwrap();
        let secret_key = seed.derive_secret_key(unit, 0, amount).unwrap();
        public_keys.insert(amount, secret_key.public_key());
        secret_keys.insert(value, secret_key);
    }
    let keyset_keys = cashu::KeysetKeys::new(public_keys).unwrap();
    let keyset_id = cashu::KeysetId::derive_v2(&keyset_keys, unit, 0, None);
    let keyset_id_v2 = database::queries::keysets::KeysetIdV2::try_from(keyset_id).unwrap();
    let keyset = pool
        .write(async |connection| {
            database::queries::keysets::create_initial(
                connection,
                keyset_id_v2,
                database::queries::keysets::MintUnit::Sat,
                database::queries::keysets::InputFeePartsPerThousand::ZERO,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();

    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);

    let mint_tasks = 6_u64;
    let swap_tasks = 6_u64;
    let settled_melt_tasks = 4_u64;
    let cancelled_melt_tasks = 2_u64;
    let reader_tasks = 2_u64;
    let compactor_tasks = 1_u64;
    let total_tasks = usize::try_from(
        mint_tasks
            + swap_tasks
            + settled_melt_tasks
            + cancelled_melt_tasks
            + reader_tasks
            + compactor_tasks,
    )
    .unwrap();
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(total_tasks));
    let secret_keys = std::sync::Arc::new(secret_keys);
    let mut join_set = tokio::task::JoinSet::new();

    for task_index in 0..mint_tasks {
        let pool = std::sync::Arc::clone(&pool);
        let barrier = std::sync::Arc::clone(&barrier);
        let secret_keys = std::sync::Arc::clone(&secret_keys);
        join_set.spawn(async move {
            let quote_digest = database::queries::mint_quotes::QuoteDigest::from_uuidv7(
                database::types::Uuidv7::new(database_runtime::testing::transaction_at(
                    time::OffsetDateTime::from_unix_timestamp(
                        1_762_601_000 + i64::try_from(task_index).unwrap(),
                    )
                    .unwrap(),
                )),
            );
            let quote = pool
                .write(async move |connection| {
                    database::queries::mint_quotes::create(
                        connection,
                        quote_digest,
                        database::queries::keysets::MintUnit::Sat,
                        database::types::PositiveBigint::try_from(15).unwrap(),
                        None,
                        None,
                        std::time::Duration::from_mins(10),
                    )
                    .await
                })
                .await
                .unwrap();

            let mut signatures = Vec::new();
            for (slot, value) in [1_u64, 2, 4, 8].into_iter().enumerate() {
                let mut scalar_bytes = [0x11_u8; cashu::SCALAR_BYTES];
                scalar_bytes[0] = u8::try_from(task_index + 1).unwrap();
                scalar_bytes[1] = u8::try_from(slot + 1).unwrap();
                let blinding = cashu::Scalar::from_bytes(&scalar_bytes).unwrap();
                let secret = format!("mint-{task_index}-{slot}");
                let blinded = cashu::blind(secret.as_bytes(), &blinding).unwrap();
                let signed = cashu::sign_with_dleq(&secret_keys[&value], &blinded).unwrap();
                let denomination = database::queries::Denomination::new(value).unwrap();
                signatures.push(database::queries::blind_signatures::NewBlindSignature::new(
                    &keyset,
                    blinded,
                    denomination,
                    signed,
                ));
            }
            let batch = database::queries::NonEmptyBatch::try_from_vec(signatures).unwrap();
            let quote_id = quote.core().id();
            barrier.wait().await;
            pool.write(async move |connection| {
                database::queries::blind_signatures::insert_batch(
                    connection,
                    &batch,
                    database::queries::blind_signatures::SignatureQuote::Mint(quote_id),
                    None,
                )
                .await
            })
            .await
            .unwrap();
        });
    }

    for task_index in 0..swap_tasks {
        let pool = std::sync::Arc::clone(&pool);
        let barrier = std::sync::Arc::clone(&barrier);
        let secret_keys = std::sync::Arc::clone(&secret_keys);
        join_set.spawn(async move {
            let mut proofs = Vec::new();
            let mut signatures = Vec::new();
            let amount = database::queries::Denomination::new(4).unwrap();
            for slot in 0..2_u8 {
                let mut scalar_bytes = [0x22_u8; cashu::SCALAR_BYTES];
                scalar_bytes[0] = u8::try_from(task_index + 1).unwrap();
                scalar_bytes[1] = slot + 1;
                let blinding = cashu::Scalar::from_bytes(&scalar_bytes).unwrap();
                let in_secret_text = format!("swap-in-{task_index}-{slot}");
                let in_secret =
                    database::queries::proofs::ProofSecret::try_from(in_secret_text.clone())
                        .unwrap();
                let hashed = database::queries::proofs::HashedProofSecret::new(in_secret).unwrap();
                let in_blinded = cashu::blind(in_secret_text.as_bytes(), &blinding).unwrap();
                let in_signed = cashu::sign_with_dleq(&secret_keys[&4], &in_blinded).unwrap();
                let signature = cashu::unblind(
                    &in_signed.blinded_signature,
                    &blinding,
                    &secret_keys[&4].public_key(),
                )
                .unwrap();
                proofs.push(database::queries::proofs::NewSpentProof {
                    secret: hashed,
                    keyset_row_id: keyset.id(),
                    amount,
                    signature,
                    witness: None,
                });

                let out_secret = format!("swap-out-{task_index}-{slot}");
                let out_blinded = cashu::blind(out_secret.as_bytes(), &blinding).unwrap();
                let out_signed = cashu::sign_with_dleq(&secret_keys[&4], &out_blinded).unwrap();
                signatures.push(database::queries::blind_signatures::NewBlindSignature::new(
                    &keyset,
                    out_blinded,
                    amount,
                    out_signed,
                ));
            }
            let proof_batch = database::queries::NonEmptyBatch::try_from_vec(proofs).unwrap();
            let sig_batch = database::queries::NonEmptyBatch::try_from_vec(signatures).unwrap();
            barrier.wait().await;
            pool.write(async move |connection| {
                database::queries::proofs::insert_spent(connection, &proof_batch, None).await?;
                database::queries::blind_signatures::insert_batch(
                    connection,
                    &sig_batch,
                    database::queries::blind_signatures::SignatureQuote::Swap,
                    None,
                )
                .await
            })
            .await
            .unwrap();
        });
    }

    for task_index in 0..(settled_melt_tasks + cancelled_melt_tasks) {
        let pool = std::sync::Arc::clone(&pool);
        let barrier = std::sync::Arc::clone(&barrier);
        let secret_keys = std::sync::Arc::clone(&secret_keys);
        let url = test_database.url().to_owned();
        let settle = task_index < settled_melt_tasks;
        join_set.spawn(async move {
            let quote_digest = database::queries::mint_quotes::QuoteDigest::from_uuidv7(
                database::types::Uuidv7::new(database_runtime::testing::transaction_at(
                    time::OffsetDateTime::from_unix_timestamp(
                        1_762_602_000 + i64::try_from(task_index).unwrap(),
                    )
                    .unwrap(),
                )),
            );
            let suffix = char::from(b"qpzry9x8gf2tvdw0"[usize::try_from(task_index).unwrap()]);
            let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice) =
                database::queries::mint_quotes::Bolt11Invoice::new(format!(
                    "lnbc80n1p0meltq{suffix}"
                ))
                .unwrap()
                .into_kind()
            else {
                panic!("expected fixed invoice");
            };
            let request = database::queries::melt_quotes::MeltRequest::Fixed(invoice);
            let mut payment_hash = [0xaa_u8; 32];
            payment_hash[0] = u8::try_from(task_index + 1).unwrap();
            let quote = pool
                .write(async move |connection| {
                    database::queries::melt_quotes::create(
                        connection,
                        quote_digest,
                        database::queries::keysets::MintUnit::Sat,
                        database::types::PositiveBigint::try_from(14).unwrap(),
                        database::types::NonNegativeBigint::try_from(2).unwrap(),
                        &request,
                        database::queries::mint_quotes::PaymentHash::new(payment_hash),
                        connection.now().get() + std::time::Duration::from_mins(10),
                        connection.now().get() + std::time::Duration::from_mins(10),
                    )
                    .await
                })
                .await
                .unwrap();

            let mut proofs = Vec::new();
            let amount = database::queries::Denomination::new(8).unwrap();
            for slot in 0..2_u8 {
                let mut scalar_bytes = [0x33_u8; cashu::SCALAR_BYTES];
                scalar_bytes[0] = u8::try_from(task_index + 1).unwrap();
                scalar_bytes[1] = slot + 1;
                let blinding = cashu::Scalar::from_bytes(&scalar_bytes).unwrap();
                let secret_text = format!("melt-in-{task_index}-{slot}");
                let secret =
                    database::queries::proofs::ProofSecret::try_from(secret_text.clone()).unwrap();
                let hashed = database::queries::proofs::HashedProofSecret::new(secret).unwrap();
                let blinded = cashu::blind(secret_text.as_bytes(), &blinding).unwrap();
                let signed = cashu::sign_with_dleq(&secret_keys[&8], &blinded).unwrap();
                let signature = cashu::unblind(
                    &signed.blinded_signature,
                    &blinding,
                    &secret_keys[&8].public_key(),
                )
                .unwrap();
                proofs.push(database::queries::proofs::NewSpentProof {
                    secret: hashed,
                    keyset_row_id: keyset.id(),
                    amount,
                    signature,
                    witness: None,
                });
            }

            let change_blinding =
                cashu::Scalar::from_bytes(&[0x44_u8; cashu::SCALAR_BYTES]).unwrap();
            let change_blinded =
                cashu::blind(format!("melt-change-{task_index}").as_bytes(), &change_blinding)
                    .unwrap();
            let change_amount = database::queries::Denomination::new(2).unwrap();
            let change_signed = cashu::sign_with_dleq(&secret_keys[&2], &change_blinded).unwrap();
            let change_sig = database::queries::blind_signatures::NewBlindSignature::new(
                &keyset,
                change_blinded,
                change_amount,
                change_signed,
            );
            let change_batch =
                database::queries::NonEmptyBatch::try_from_vec(vec![change_sig]).unwrap();

            if settle {
                let (task_client, task_conn) =
                    tokio_postgres::connect(&url, tokio_postgres::NoTls).await.unwrap();
                tokio::spawn(task_conn);
                task_client
                    .execute(
                        "INSERT INTO blinded_messages (blinded_message) VALUES ($1::bytea)",
                        &[&change_blinded.to_compressed_bytes().as_slice()],
                    )
                    .await
                    .unwrap();
            }

            let quote_id = quote.id();
            let proofs = database::queries::NonEmptyBatch::try_from_vec(proofs).unwrap();
            let proof_count = proofs.len();
            barrier.wait().await;
            pool.write(async move |connection| {
                database::queries::proofs::insert_pending(connection, quote_id, &proofs).await
            })
            .await
            .unwrap();

            if settle {
                pool.write(async move |connection| {
                    let spent_at = connection.now().get();
                    database::queries::proofs::mark_spent_by_melt_quote(
                        connection,
                        quote_id,
                        spent_at,
                        proof_count,
                    )
                    .await?;
                    database::queries::blind_signatures::insert_batch(
                        connection,
                        &change_batch,
                        database::queries::blind_signatures::SignatureQuote::Melt(quote_id),
                        None,
                    )
                    .await
                })
                .await
                .unwrap();
            } else {
                let deleted = pool
                    .write(async move |connection| {
                        database::queries::proofs::delete_pending_by_melt_quote(
                            connection, quote_id,
                        )
                        .await
                    })
                    .await
                    .unwrap();
                assert_eq!(deleted, proof_count);
            }
        });
    }

    for _ in 0..reader_tasks {
        let pool = std::sync::Arc::clone(&pool);
        let barrier = std::sync::Arc::clone(&barrier);
        join_set.spawn(async move {
            barrier.wait().await;
            for _ in 0..4 {
                let balances = pool
                    .read(async |connection| {
                        database::queries::blind_signatures::outstanding_by_keyset(connection).await
                    })
                    .await
                    .unwrap();
                assert_eq!(balances.len(), 1);
            }
        });
    }

    for _ in 0..compactor_tasks {
        let pool = std::sync::Arc::clone(&pool);
        let barrier = std::sync::Arc::clone(&barrier);
        join_set.spawn(async move {
            barrier.wait().await;
            for _ in 0..4 {
                let compacted = pool
                    .write(async |connection| {
                        database::queries::blind_signatures::compact_balance_deltas(connection, 4)
                            .await
                    })
                    .await
                    .unwrap();
                assert!(compacted <= 1);
            }
        });
    }

    while let Some(result) = join_set.join_next().await {
        result.unwrap();
    }

    let expected_issued_concurrent = mint_tasks * 15 + swap_tasks * 8 + settled_melt_tasks * 2;
    let expected_spent = swap_tasks * 8 + settled_melt_tasks * 16;

    let balances = pool
        .read(async |connection| {
            database::queries::blind_signatures::outstanding_by_keyset(connection).await
        })
        .await
        .unwrap();
    assert_eq!(balances.len(), 1);
    assert_eq!(balances[0].issued_satoshis(), expected_issued_concurrent);
    assert_eq!(balances[0].spent_satoshis(), expected_spent);

    for step in 0..3_u8 {
        let mut scalar_bytes = [0x55_u8; cashu::SCALAR_BYTES];
        scalar_bytes[0] = step + 1;
        let blinding = cashu::Scalar::from_bytes(&scalar_bytes).unwrap();
        let secret = format!("post-concurrent-mint-{step}");
        let blinded = cashu::blind(secret.as_bytes(), &blinding).unwrap();
        let signed = cashu::sign_with_dleq(&secret_keys[&1], &blinded).unwrap();
        let denomination = database::queries::Denomination::new(1).unwrap();
        let signature = database::queries::blind_signatures::NewBlindSignature::new(
            &keyset,
            blinded,
            denomination,
            signed,
        );
        let batch = database::queries::NonEmptyBatch::try_from_vec(vec![signature]).unwrap();
        pool.write(async move |connection| {
            database::queries::blind_signatures::insert_batch(
                connection,
                &batch,
                database::queries::blind_signatures::SignatureQuote::Swap,
                None,
            )
            .await
        })
        .await
        .unwrap();
    }

    let expected_issued = expected_issued_concurrent + 3;

    let exact_issued: i64 = client
        .query_one(
            "SELECT COALESCE(SUM(amount), 0)::BIGINT FROM blind_signatures WHERE keyset_id = $1",
            &[&*keyset.id()],
        )
        .await
        .unwrap()
        .get(0);
    let exact_spent: i64 = client
        .query_one(
            "SELECT COALESCE(SUM(amount), 0)::BIGINT FROM proofs
             WHERE keyset_id = $1 AND spent_at IS NOT NULL",
            &[&*keyset.id()],
        )
        .await
        .unwrap()
        .get(0);
    let delta_count_before: i64 = client
        .query_one(
            "SELECT COUNT(*) FROM keyset_balance_deltas WHERE keyset_id = $1",
            &[&*keyset.id()],
        )
        .await
        .unwrap()
        .get(0);

    assert_eq!(u64::try_from(exact_issued).unwrap(), expected_issued);
    assert_eq!(u64::try_from(exact_spent).unwrap(), expected_spent);
    assert!(delta_count_before >= 4, "delta_count_before={delta_count_before}");

    let compacted_partial = pool
        .write(async |connection| {
            database::queries::blind_signatures::compact_balance_deltas(
                connection,
                database::queries::blind_signatures::COMPACT_BATCH_ROWS_MIN,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(compacted_partial, 1);

    let delta_count_partial: i64 = client
        .query_one(
            "SELECT COUNT(*) FROM keyset_balance_deltas WHERE keyset_id = $1",
            &[&*keyset.id()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(delta_count_partial, delta_count_before - 1);

    let balances_partial = pool
        .read(async |connection| {
            database::queries::blind_signatures::outstanding_by_keyset(connection).await
        })
        .await
        .unwrap();
    assert_eq!(balances_partial.len(), 1);
    assert_eq!(balances_partial[0].issued_satoshis(), expected_issued);
    assert_eq!(balances_partial[0].spent_satoshis(), expected_spent);

    let compacted_full = pool
        .write(async |connection| {
            database::queries::blind_signatures::compact_balance_deltas(
                connection,
                database::queries::blind_signatures::COMPACT_BATCH_ROWS_MAX,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(compacted_full, 1);

    let delta_count_after: i64 = client
        .query_one(
            "SELECT COUNT(*) FROM keyset_balance_deltas WHERE keyset_id = $1",
            &[&*keyset.id()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(delta_count_after, 1);

    let compacted_second = pool
        .write(async |connection| {
            database::queries::blind_signatures::compact_balance_deltas(
                connection,
                database::queries::blind_signatures::COMPACT_BATCH_ROWS_MAX,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(compacted_second, 0);

    let balances_after = pool
        .read(async |connection| {
            database::queries::blind_signatures::outstanding_by_keyset(connection).await
        })
        .await
        .unwrap();
    assert_eq!(balances_after.len(), 1);
    assert_eq!(balances_after[0].issued_satoshis(), expected_issued);
    assert_eq!(balances_after[0].spent_satoshis(), expected_spent);
}

#[tokio::test]
async fn keyset_balance_deltas_guards_reject_illegal_mutations() {
    let test_database = database::testing::test_database().await;
    let pool_size = std::num::NonZeroU16::new(4).unwrap();
    let (database, _close) = database_runtime::Database::build_with_budgeting(
        test_database.database_url(),
        database_runtime::PoolOptions::new("test", pool_size, CONNECTION_WAIT_MAX),
        database::Budgeting::WhenScoped,
    );
    let pool = database.pool();

    let seed = cashu::testing::seed();
    let unit = cashu::Unit::parse("sat").unwrap();
    let amount_8 = std::num::NonZeroU64::new(8).unwrap();
    let secret_key = seed.derive_secret_key(unit, 0, amount_8).unwrap();
    let mut public_keys = std::collections::BTreeMap::new();
    public_keys.insert(amount_8, secret_key.public_key());
    let keyset_keys = cashu::KeysetKeys::new(public_keys).unwrap();
    let keyset_id = cashu::KeysetId::derive_v2(&keyset_keys, unit, 0, None);
    let keyset_id_v2 = database::queries::keysets::KeysetIdV2::try_from(keyset_id).unwrap();
    let keyset = pool
        .write(async |connection| {
            database::queries::keysets::create_initial(
                connection,
                keyset_id_v2,
                database::queries::keysets::MintUnit::Sat,
                database::queries::keysets::InputFeePartsPerThousand::ZERO,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();

    let denomination = database::queries::Denomination::new(8).unwrap();
    let blinding = cashu::Scalar::from_bytes(&[0x61_u8; cashu::SCALAR_BYTES]).unwrap();
    let blinded = cashu::blind(b"guard-issued-sig", &blinding).unwrap();
    let signed = cashu::sign_with_dleq(&secret_key, &blinded).unwrap();
    let sig_batch = database::queries::NonEmptyBatch::try_from_vec(vec![
        database::queries::blind_signatures::NewBlindSignature::new(
            &keyset,
            blinded,
            denomination,
            signed,
        ),
    ])
    .unwrap();

    let spent_secret =
        database::queries::proofs::ProofSecret::try_from("guard-spent-proof".to_owned()).unwrap();
    let spent_hashed = database::queries::proofs::HashedProofSecret::new(spent_secret).unwrap();
    let spent_blinded = cashu::blind(b"guard-spent-proof", &blinding).unwrap();
    let spent_signed = cashu::sign_with_dleq(&secret_key, &spent_blinded).unwrap();
    let spent_sig =
        cashu::unblind(&spent_signed.blinded_signature, &blinding, &secret_key.public_key())
            .unwrap();
    let spent_batch = database::queries::NonEmptyBatch::try_from_vec(vec![
        database::queries::proofs::NewSpentProof {
            secret: spent_hashed,
            keyset_row_id: keyset.id(),
            amount: denomination,
            signature: spent_sig,
            witness: None,
        },
    ])
    .unwrap();

    let quote_digest = database::queries::mint_quotes::QuoteDigest::from_uuidv7(
        database::types::Uuidv7::new(database_runtime::testing::transaction_at(
            time::OffsetDateTime::from_unix_timestamp(1_762_603_000).unwrap(),
        )),
    );
    let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice) =
        database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0guardq".to_owned())
            .unwrap()
            .into_kind()
    else {
        panic!("expected fixed invoice");
    };
    let melt_request = database::queries::melt_quotes::MeltRequest::Fixed(invoice);
    let melt_quote = pool
        .write(async |connection| {
            database::queries::melt_quotes::create(
                connection,
                quote_digest,
                database::queries::keysets::MintUnit::Sat,
                database::types::PositiveBigint::try_from(8).unwrap(),
                database::types::NonNegativeBigint::try_from(0).unwrap(),
                &melt_request,
                database::queries::mint_quotes::PaymentHash::new([0xbb_u8; 32]),
                connection.now().get() + std::time::Duration::from_mins(10),
                connection.now().get() + std::time::Duration::from_mins(10),
            )
            .await
        })
        .await
        .unwrap();

    let pending_secret =
        database::queries::proofs::ProofSecret::try_from("guard-pending-proof".to_owned()).unwrap();
    let pending_hashed = database::queries::proofs::HashedProofSecret::new(pending_secret).unwrap();
    let pending_batch = database::queries::NonEmptyBatch::try_from_vec(vec![
        database::queries::proofs::NewSpentProof {
            secret: pending_hashed,
            keyset_row_id: keyset.id(),
            amount: denomination,
            signature: spent_sig,
            witness: None,
        },
    ])
    .unwrap();

    pool.write(async |connection| {
        database::queries::blind_signatures::insert_batch(
            connection,
            &sig_batch,
            database::queries::blind_signatures::SignatureQuote::Swap,
            None,
        )
        .await?;
        database::queries::proofs::insert_spent(connection, &spent_batch, None).await?;
        database::queries::proofs::insert_pending(connection, melt_quote.id(), &pending_batch).await
    })
    .await
    .unwrap();

    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);

    let alt_hashed = cashu::hash_to_curve(b"guard-alt-hashed-secret").unwrap();
    let alt_hex = hex_encode(&alt_hashed.to_compressed_bytes());
    let keyset_row_id = *keyset.id();

    let refusals = [
        (
            "zero delta row",
            format!(
                "INSERT INTO keyset_balance_deltas (keyset_id, issued_satoshis, spent_satoshis)
                 VALUES ({keyset_row_id}, 0, 0)"
            ),
            "keyset_balance_deltas_nonzero",
        ),
        (
            "compaction batch_limit below 2",
            "SELECT compact_keyset_balance_deltas(1)".to_owned(),
            "compact_keyset_balance_deltas_batch_limit",
        ),
        (
            "update blind_signatures",
            "UPDATE blind_signatures SET amount = 16".to_owned(),
            "blind_signatures_kept",
        ),
        (
            "delete blind_signatures",
            "DELETE FROM blind_signatures".to_owned(),
            "blind_signatures_kept",
        ),
        (
            "truncate blind_signatures",
            "TRUNCATE blind_signatures".to_owned(),
            "blind_signatures_kept",
        ),
        (
            "unspend spent proof",
            format!(
                "UPDATE proofs SET spent_at = NULL, melt_quote_id = {}
                 WHERE secret = 'guard-spent-proof'",
                *melt_quote.id()
            ),
            "proofs_spent_kept",
        ),
        (
            "mutate spent proof amount",
            "UPDATE proofs SET amount = 16 WHERE secret = 'guard-spent-proof'".to_owned(),
            "proofs_spent_kept",
        ),
        (
            "mutate pending proof hashed_secret",
            format!(
                "UPDATE proofs SET hashed_secret = decode('{alt_hex}', 'hex'), spent_at = now()
                 WHERE secret = 'guard-pending-proof'"
            ),
            "proofs_spent_kept",
        ),
        (
            "delete spent proof",
            "DELETE FROM proofs WHERE secret = 'guard-spent-proof'".to_owned(),
            "proofs_spent_kept",
        ),
        ("truncate proofs with spent rows", "TRUNCATE proofs".to_owned(), "proofs_spent_kept"),
    ];

    for (label, statement, expected_constraint) in refusals {
        let error = client.batch_execute(&statement).await.unwrap_err();
        let db_error = error.as_db_error().unwrap_or_else(|| {
            panic!("{label}: expected database error, got {error:?}");
        });
        assert_eq!(
            db_error.code(),
            &tokio_postgres::error::SqlState::CHECK_VIOLATION,
            "{label}: unexpected sqlstate {db_error:?}"
        );
        assert_eq!(
            db_error.constraint(),
            Some(expected_constraint),
            "{label}: unexpected constraint {db_error:?}"
        );
    }

    let deleted_pending = pool
        .write(async |connection| {
            database::queries::proofs::delete_pending_by_melt_quote(connection, melt_quote.id())
                .await
        })
        .await
        .unwrap();
    assert_eq!(deleted_pending, 1);

    let balances = pool
        .read(async |connection| {
            database::queries::blind_signatures::outstanding_by_keyset(connection).await
        })
        .await
        .unwrap();
    assert_eq!(balances.len(), 1);
    assert_eq!(balances[0].issued_satoshis(), 8);
    assert_eq!(balances[0].spent_satoshis(), 8);
}

#[tokio::test]
async fn find_states_by_hashed_secrets_covers_all_states_and_matches_full_lookup() {
    let (_test_database, database) = setup().await;
    let seed = cashu::testing::seed();
    let unit = cashu::Unit::parse("sat").unwrap();
    let eight = std::num::NonZeroU64::new(8).unwrap();
    let secret_key = seed.derive_secret_key(unit, 0, eight).unwrap();
    let mut public_keys = std::collections::BTreeMap::new();
    public_keys.insert(eight, secret_key.public_key());
    let keyset_keys = cashu::KeysetKeys::new(public_keys).unwrap();
    let keyset_id = cashu::KeysetId::derive_v2(&keyset_keys, unit, 0, None);
    let keyset_id_v2 = database::queries::keysets::KeysetIdV2::try_from(keyset_id).unwrap();
    let keyset = database
        .write(async |connection| {
            database::queries::keysets::create_initial(
                connection,
                keyset_id_v2,
                database::queries::keysets::MintUnit::Sat,
                database::queries::keysets::InputFeePartsPerThousand::ZERO,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();

    let empty_batch = database::queries::BoundedBatch::<
        cashu::Point,
        { database::queries::proofs::BATCH_MAX_USIZE },
    >::try_from_vec(Vec::new())
    .unwrap();
    let empty_states = database
        .read(async |connection| {
            database::queries::proofs::find_states_by_hashed_secrets(connection, &empty_batch).await
        })
        .await
        .unwrap();
    assert_eq!(empty_states, Vec::new());

    let blinding = cashu::Scalar::from_bytes(&[9_u8; cashu::SCALAR_BYTES]).unwrap();
    let amount = database::queries::Denomination::new(8).unwrap();

    let spent_with_witness_secret = database::queries::proofs::HashedProofSecret::new(
        database::queries::proofs::ProofSecret::try_from("state-spent-witness".to_owned()).unwrap(),
    )
    .unwrap();
    let spent_without_witness_secret = database::queries::proofs::HashedProofSecret::new(
        database::queries::proofs::ProofSecret::try_from("state-spent-plain".to_owned()).unwrap(),
    )
    .unwrap();
    let pending_secret = database::queries::proofs::HashedProofSecret::new(
        database::queries::proofs::ProofSecret::try_from("state-pending".to_owned()).unwrap(),
    )
    .unwrap();
    let missing_hashed = cashu::hash_to_curve(b"state-missing").unwrap();

    let make_sig = |msg: &[u8]| {
        let blinded = cashu::blind(msg, &blinding).unwrap();
        let signed = cashu::sign_with_dleq(&secret_key, &blinded).unwrap();
        cashu::unblind(&signed.blinded_signature, &blinding, &secret_key.public_key()).unwrap()
    };
    let witness =
        database::queries::proofs::ProofWitness::try_from("{\"signatures\":[\"bb\"]}".to_owned())
            .unwrap();

    let spent_with_witness_hashed = spent_with_witness_secret.hashed_secret();
    let spent_without_witness_hashed = spent_without_witness_secret.hashed_secret();
    let pending_hashed = pending_secret.hashed_secret();

    let spent_batch = database::queries::NonEmptyBatch::try_from_vec(vec![
        database::queries::proofs::NewSpentProof {
            secret: spent_with_witness_secret,
            keyset_row_id: keyset.id(),
            amount,
            signature: make_sig(b"state-spent-witness"),
            witness: Some(witness.clone()),
        },
        database::queries::proofs::NewSpentProof {
            secret: spent_without_witness_secret,
            keyset_row_id: keyset.id(),
            amount,
            signature: make_sig(b"state-spent-plain"),
            witness: None,
        },
    ])
    .unwrap();

    let quote_digest = database::queries::mint_quotes::QuoteDigest::from_uuidv7(
        database::types::Uuidv7::new(database_runtime::testing::transaction_at(
            time::OffsetDateTime::from_unix_timestamp(1_762_604_000).unwrap(),
        )),
    );
    let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice) =
        database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0stateq".to_owned())
            .unwrap()
            .into_kind()
    else {
        panic!("expected fixed invoice");
    };
    let melt_request = database::queries::melt_quotes::MeltRequest::Fixed(invoice);
    let melt_quote = database
        .write(async |connection| {
            database::queries::melt_quotes::create(
                connection,
                quote_digest,
                database::queries::keysets::MintUnit::Sat,
                database::types::PositiveBigint::try_from(8).unwrap(),
                database::types::NonNegativeBigint::try_from(0).unwrap(),
                &melt_request,
                database::queries::mint_quotes::PaymentHash::new([0xbc_u8; 32]),
                connection.now().get() + std::time::Duration::from_mins(10),
                connection.now().get() + std::time::Duration::from_mins(10),
            )
            .await
        })
        .await
        .unwrap();

    let pending_batch = database::queries::NonEmptyBatch::try_from_vec(vec![
        database::queries::proofs::NewSpentProof {
            secret: pending_secret,
            keyset_row_id: keyset.id(),
            amount,
            signature: make_sig(b"state-pending"),
            witness: None,
        },
    ])
    .unwrap();

    database
        .write(async |connection| {
            database::queries::proofs::insert_spent(connection, &spent_batch, None).await?;
            database::queries::proofs::insert_pending(connection, melt_quote.id(), &pending_batch)
                .await
        })
        .await
        .unwrap();

    let missing_only = database::queries::BoundedBatch::<
        cashu::Point,
        { database::queries::proofs::CHECK_STATE_BATCH_MAX_USIZE },
    >::try_from_vec(vec![missing_hashed])
    .unwrap();
    let missing_rows = database
        .read(async |connection| {
            database::queries::proofs::find_states_by_hashed_secrets(connection, &missing_only)
                .await
        })
        .await
        .unwrap();
    assert_eq!(missing_rows, Vec::new());

    let mixed_batch = database::queries::BoundedBatch::try_from_vec(vec![
        missing_hashed,
        pending_hashed,
        spent_without_witness_hashed,
        spent_with_witness_hashed,
    ])
    .unwrap();
    let (projected, full) = database
        .read(async |connection| {
            let projected =
                database::queries::proofs::find_states_by_hashed_secrets(connection, &mixed_batch)
                    .await?;
            let full =
                database::queries::proofs::find_by_hashed_secrets(connection, &mixed_batch).await?;
            Ok((projected, full))
        })
        .await
        .unwrap();

    assert_eq!(projected.len(), 3);
    assert_eq!(full.len(), 3);

    let projected_map: std::collections::HashMap<
        cashu::Point,
        database::queries::proofs::ProofState,
    > = projected.into_iter().map(|row| (row.hashed_secret(), row.state().clone())).collect();
    let full_map: std::collections::HashMap<cashu::Point, database::queries::proofs::ProofState> =
        full.into_iter().map(|row| (row.hashed_secret(), row.state().clone())).collect();

    assert_eq!(projected_map, full_map);
    assert!(!projected_map.contains_key(&missing_hashed));
    assert_eq!(
        projected_map.get(&pending_hashed),
        Some(&database::queries::proofs::ProofState::Pending)
    );
    assert!(matches!(
        projected_map.get(&spent_without_witness_hashed),
        Some(database::queries::proofs::ProofState::Spent { witness: None, .. })
    ));
    assert!(matches!(
        projected_map.get(&spent_with_witness_hashed),
        Some(database::queries::proofs::ProofState::Spent { witness: Some(found), .. })
            if found == &witness
    ));
}

#[tokio::test]
async fn find_states_by_hashed_secrets_loads_more_than_batch_max_stored_rows() {
    const STORED_COUNT: usize = database::queries::proofs::BATCH_MAX_USIZE * 2;
    const _: () = assert!(STORED_COUNT > database::queries::proofs::BATCH_MAX_USIZE);
    const _: () = assert!(STORED_COUNT < database::queries::proofs::CHECK_STATE_BATCH_MAX_USIZE);

    let (_test_database, database) = setup().await;
    let seed = cashu::testing::seed();
    let unit = cashu::Unit::parse("sat").unwrap();
    let eight = std::num::NonZeroU64::new(8).unwrap();
    let secret_key = seed.derive_secret_key(unit, 0, eight).unwrap();
    let mut public_keys = std::collections::BTreeMap::new();
    public_keys.insert(eight, secret_key.public_key());
    let keyset_keys = cashu::KeysetKeys::new(public_keys).unwrap();
    let keyset_id = cashu::KeysetId::derive_v2(&keyset_keys, unit, 0, None);
    let keyset_id_v2 = database::queries::keysets::KeysetIdV2::try_from(keyset_id).unwrap();
    let keyset = database
        .write(async |connection| {
            database::queries::keysets::create_initial(
                connection,
                keyset_id_v2,
                database::queries::keysets::MintUnit::Sat,
                database::queries::keysets::InputFeePartsPerThousand::ZERO,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();

    let amount = database::queries::Denomination::new(8).unwrap();
    let blinding = cashu::Scalar::from_bytes(&[11_u8; cashu::SCALAR_BYTES]).unwrap();
    let mut expected_stored = std::collections::HashSet::with_capacity(STORED_COUNT);
    let mut queried = Vec::with_capacity(database::queries::proofs::CHECK_STATE_BATCH_MAX_USIZE);

    for chunk_index in 0..2_usize {
        let mut proofs = Vec::with_capacity(database::queries::proofs::BATCH_MAX_USIZE);
        for offset in 0..database::queries::proofs::BATCH_MAX_USIZE {
            let index = chunk_index * database::queries::proofs::BATCH_MAX_USIZE + offset;
            let raw_secret = format!("large-state-spent-{index}");
            let blinded = cashu::blind(raw_secret.as_bytes(), &blinding).unwrap();
            let signed = cashu::sign_with_dleq(&secret_key, &blinded).unwrap();
            let signature =
                cashu::unblind(&signed.blinded_signature, &blinding, &secret_key.public_key())
                    .unwrap();
            let hashed_secret = database::queries::proofs::HashedProofSecret::new(
                database::queries::proofs::ProofSecret::try_from(raw_secret).unwrap(),
            )
            .unwrap();
            assert!(expected_stored.insert(hashed_secret.hashed_secret()));
            queried.push(hashed_secret.hashed_secret());
            proofs.push(database::queries::proofs::NewSpentProof {
                secret: hashed_secret,
                keyset_row_id: keyset.id(),
                amount,
                signature,
                witness: None,
            });
        }
        let batch = database::queries::NonEmptyBatch::try_from_vec(proofs).unwrap();
        database
            .write(async |connection| {
                database::queries::proofs::insert_spent(connection, &batch, None).await
            })
            .await
            .unwrap();
    }

    let missing_count = database::queries::proofs::CHECK_STATE_BATCH_MAX_USIZE - STORED_COUNT;
    for index in 0..missing_count {
        queried
            .push(cashu::hash_to_curve(format!("large-state-missing-{index}").as_bytes()).unwrap());
    }
    assert_eq!(queried.len(), database::queries::proofs::CHECK_STATE_BATCH_MAX_USIZE);

    let full_batch = database::queries::BoundedBatch::<
        cashu::Point,
        { database::queries::proofs::CHECK_STATE_BATCH_MAX_USIZE },
    >::try_from_vec(queried)
    .unwrap();
    let loaded = database
        .read(async |connection| {
            database::queries::proofs::find_states_by_hashed_secrets(connection, &full_batch).await
        })
        .await
        .unwrap();

    assert_eq!(loaded.len(), STORED_COUNT);
    let loaded_points: std::collections::HashSet<cashu::Point> = loaded
        .into_iter()
        .map(|row| {
            assert!(matches!(row.state(), database::queries::proofs::ProofState::Spent { .. }));
            row.hashed_secret()
        })
        .collect();
    assert_eq!(loaded_points, expected_stored);
}

#[tokio::test]
async fn unused_keyset_indexes_are_absent_and_melt_settlement_uses_hot_updates() {
    let (test_database, database) = setup().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);

    let dropped_indexes: &[&str] = &[
        "proofs_keyset_id",
        "proofs_keyset_spent_amount",
        "blind_signatures_keyset_id",
        "blind_signatures_keyset_amount",
        "melt_change_outputs_keyset_id",
    ];
    let present: Vec<String> = client
        .query(
            "SELECT indexname
             FROM pg_indexes
             WHERE schemaname = 'public' AND indexname = ANY($1)
             ORDER BY indexname",
            &[&dropped_indexes],
        )
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get::<_, String>(0))
        .collect();
    assert_eq!(present, Vec::<String>::new());

    let seed = cashu::testing::seed();
    let unit = cashu::Unit::parse("sat").unwrap();
    let eight = std::num::NonZeroU64::new(8).unwrap();
    let secret_key = seed.derive_secret_key(unit, 0, eight).unwrap();
    let mut public_keys = std::collections::BTreeMap::new();
    public_keys.insert(eight, secret_key.public_key());
    let keyset_keys = cashu::KeysetKeys::new(public_keys).unwrap();
    let keyset_id = cashu::KeysetId::derive_v2(&keyset_keys, unit, 0, None);
    let keyset_id_v2 = database::queries::keysets::KeysetIdV2::try_from(keyset_id).unwrap();
    let keyset = database
        .write(async |connection| {
            database::queries::keysets::create_initial(
                connection,
                keyset_id_v2,
                database::queries::keysets::MintUnit::Sat,
                database::queries::keysets::InputFeePartsPerThousand::ZERO,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();

    let quote_digest = database::queries::mint_quotes::QuoteDigest::from_uuidv7(
        database::types::Uuidv7::new(database_runtime::testing::transaction_at(
            time::OffsetDateTime::from_unix_timestamp(1_762_605_000).unwrap(),
        )),
    );
    let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice) =
        database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0htupdq".to_owned())
            .unwrap()
            .into_kind()
    else {
        panic!("expected fixed invoice");
    };
    let melt_request = database::queries::melt_quotes::MeltRequest::Fixed(invoice);
    let melt_quote = database
        .write(async |connection| {
            let expires_at = connection.now().get() + std::time::Duration::from_mins(10);
            database::queries::melt_quotes::create(
                connection,
                quote_digest,
                database::queries::keysets::MintUnit::Sat,
                database::types::PositiveBigint::try_from(8).unwrap(),
                database::types::NonNegativeBigint::try_from(0).unwrap(),
                &melt_request,
                database::queries::mint_quotes::PaymentHash::new([0xcd_u8; 32]),
                expires_at,
                expires_at,
            )
            .await
        })
        .await
        .unwrap();

    let blinding = cashu::Scalar::from_bytes(&[19_u8; cashu::SCALAR_BYTES]).unwrap();
    let blinded = cashu::blind(b"hot-update-pending-secret", &blinding).unwrap();
    let signed = cashu::sign_with_dleq(&secret_key, &blinded).unwrap();
    let signature =
        cashu::unblind(&signed.blinded_signature, &blinding, &secret_key.public_key()).unwrap();
    let pending_secret = database::queries::proofs::HashedProofSecret::new(
        database::queries::proofs::ProofSecret::try_from("hot-update-pending-secret".to_owned())
            .unwrap(),
    )
    .unwrap();
    let pending_batch = database::queries::NonEmptyBatch::try_from_vec(vec![
        database::queries::proofs::NewSpentProof {
            secret: pending_secret,
            keyset_row_id: keyset.id(),
            amount: database::queries::Denomination::new(8).unwrap(),
            signature,
            witness: None,
        },
    ])
    .unwrap();

    database
        .write(async |connection| {
            database::queries::proofs::insert_pending(connection, melt_quote.id(), &pending_batch)
                .await
        })
        .await
        .unwrap();

    database
        .write(async |connection| {
            let now = connection.now().get();
            database::queries::proofs::mark_spent_by_melt_quote(connection, melt_quote.id(), now, 1)
                .await
        })
        .await
        .unwrap();
    drop(database);

    let (updates, hot_updates) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let row = client
                .query_one(
                    "SELECT n_tup_upd, n_tup_hot_upd
                     FROM pg_stat_user_tables
                     WHERE relname = 'proofs'",
                    &[],
                )
                .await
                .unwrap();
            let updates: i64 = row.get(0);
            let hot_updates: i64 = row.get(1);
            if updates > 0 {
                return (updates, hot_updates);
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the closed pool reports its updates of proofs");
    assert_eq!(updates, 1);
    assert_eq!(hot_updates, 1, "an index on proofs covers spent_at, so settlement is not HOT");
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}
