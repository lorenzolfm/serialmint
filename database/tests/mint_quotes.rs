const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

#[tokio::test]
async fn mint_quote_lifecycle_and_lightning_cursor_advance_monotonically() {
    let test_database = database::testing::test_database().await;
    let fixed = time::OffsetDateTime::from_unix_timestamp(1_762_600_000).unwrap();
    let clock = std::sync::Arc::new(move || fixed);
    let database = database::testing::pool_with_clock(
        test_database.url(),
        std::num::NonZeroU16::new(2).unwrap(),
        CONNECTION_WAIT_MAX,
        clock,
    )
    .unwrap();

    let quote_uuid = database::types::Uuidv7::new(database_runtime::testing::transaction_at(fixed));
    let digest = database::queries::mint_quotes::QuoteDigest::from_uuidv7(quote_uuid);
    assert_eq!(format!("{digest:?}"), "QuoteDigest(..)");
    let parsed_digest =
        database::queries::mint_quotes::QuoteDigest::from_hex(&digest.to_hex()).unwrap();
    assert_eq!(parsed_digest, digest);
    let mixed_case = "aB".repeat(32);
    assert_eq!(
        database::queries::mint_quotes::QuoteDigest::from_hex(&mixed_case),
        Err(database::queries::mint_quotes::InvalidQuoteDigestError)
    );
    assert_eq!(
        database::queries::mint_quotes::PaymentHash::from_hex(&mixed_case),
        Err(database::queries::mint_quotes::InvalidPaymentHash)
    );
    let sample_hash = database::queries::mint_quotes::PaymentHash::new([0xab; 32]);
    assert_eq!(
        database::queries::mint_quotes::PaymentHash::from_hex(&sample_hash.to_hex()),
        Ok(sample_hash)
    );
    assert_eq!(
        database::queries::mint_quotes::PaymentHash::from_hex("not-hex"),
        Err(database::queries::mint_quotes::InvalidPaymentHash)
    );
    assert_eq!(
        database::queries::mint_quotes::InvalidPaymentHash.to_string(),
        "is not 64 lowercase hexadecimal characters"
    );

    let amount = database::types::PositiveBigint::try_from(100).unwrap();
    let description =
        database::queries::mint_quotes::QuoteDescription::new("espresso".to_owned()).unwrap();
    let pubkey = cashu::SecretKey::from_bytes(&[0x33; 32]).unwrap().public_key();
    let created = database
        .write(async move |connection| {
            database::queries::mint_quotes::create(
                connection,
                digest,
                database::queries::keysets::MintUnit::Sat,
                amount,
                Some(&description),
                Some(pubkey),
                std::time::Duration::from_mins(10),
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(created.core().quote_digest(), digest);
    assert_eq!(created.core().amount().get(), 100);
    assert_eq!(
        created.core().description().map(database::queries::mint_quotes::QuoteDescription::as_str),
        Some("espresso")
    );
    assert_eq!(created.core().pubkey(), Some(pubkey));
    assert_eq!(created.core().updated_at(), fixed);
    assert_eq!(database::queries::mint_quotes::MintQuote::from(created.clone()).invoice(), None);

    let invoice =
        database::queries::mint_quotes::Bolt11Invoice::new("lnbc1000n1p0testq".to_owned()).unwrap();
    let payment_hash = database::queries::mint_quotes::PaymentHash::new([0xab; 32]);
    assert_eq!(format!("{payment_hash:?}"), format!("PaymentHash({})", "ab".repeat(32)));
    let created_for_invoice = created.clone();
    let invoice_clone = invoice.clone();
    let with_invoice = database
        .write(async move |connection| {
            database::queries::mint_quotes::record_invoice(
                connection,
                &created_for_invoice,
                &invoice_clone,
                payment_hash,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(with_invoice.invoice().request(), &invoice);
    assert_eq!(with_invoice.invoice().payment_hash(), payment_hash);
    assert!(
        with_invoice.core().updated_at().unix_timestamp()
            > created.core().updated_at().unix_timestamp()
    );

    let found_by_hash = database
        .read(async move |connection| {
            database::queries::mint_quotes::find_by_payment_hashes(connection, &[payment_hash])
                .await
        })
        .await
        .unwrap();
    assert_eq!(
        found_by_hash,
        vec![database::queries::mint_quotes::MintQuote::from(with_invoice.clone())]
    );
    assert_eq!(found_by_hash[0].core().pubkey(), Some(pubkey));
    assert_eq!(
        found_by_hash[0]
            .invoice()
            .map(database::queries::mint_quotes::MintQuoteInvoice::payment_hash),
        Some(payment_hash)
    );

    let with_invoice_for_paid = with_invoice.clone();
    let paid = database
        .write(async move |connection| {
            let updates = database::queries::NonEmptyBatch::try_from_vec(vec![(
                &with_invoice_for_paid,
                amount,
            )])
            .unwrap();
            database::queries::mint_quotes::mark_paid(connection, &updates).await
        })
        .await
        .unwrap();
    let [paid] = <[_; 1]>::try_from(paid).unwrap();
    assert_eq!(paid.invoice(), with_invoice.invoice());
    assert_eq!(paid.amount_paid().get(), 100);
    assert_eq!(paid.mintable_amount().get(), 100);
    assert!(
        paid.core().updated_at().unix_timestamp()
            > with_invoice.core().updated_at().unix_timestamp()
    );

    let partial_amount = database::types::PositiveBigint::try_from(40).unwrap();
    let paid_for_partial = paid.clone();
    let partial_outcome = database
        .write(async move |connection| {
            database::queries::mint_quotes::record_issuance(
                connection,
                &paid_for_partial,
                partial_amount,
            )
            .await
        })
        .await
        .unwrap();
    let database::queries::mint_quotes::RecordedIssuance::Partial(partial) = partial_outcome else {
        panic!("expected partial issuance: {partial_outcome:?}");
    };
    assert_eq!(partial.amount_issued(), 40);
    assert_eq!(partial.mintable_amount().get(), 60);
    assert!(
        partial.core().updated_at().unix_timestamp() > paid.core().updated_at().unix_timestamp()
    );

    let partial_for_full = partial.clone();
    let full_outcome = database
        .write(async move |connection| {
            database::queries::mint_quotes::record_issuance(connection, &partial_for_full, amount)
                .await
        })
        .await
        .unwrap();
    let database::queries::mint_quotes::RecordedIssuance::Full(full) = full_outcome else {
        panic!("expected full issuance: {full_outcome:?}");
    };
    assert_eq!(full.invoice(), with_invoice.invoice());
    assert_eq!(full.amount_issued().get(), 100);
    assert!(
        full.core().updated_at().unix_timestamp() > partial.core().updated_at().unix_timestamp()
    );

    let found_by_digest = database
        .read(async move |connection| {
            database::queries::mint_quotes::find_by_digest(connection, digest).await
        })
        .await
        .unwrap();
    assert_eq!(found_by_digest, Some(database::queries::mint_quotes::MintQuote::from(full)));
    assert_eq!(
        found_by_digest
            .as_ref()
            .unwrap()
            .invoice()
            .map(database::queries::mint_quotes::MintQuoteInvoice::payment_hash),
        Some(payment_hash)
    );

    let initial_cursor = database
        .read(async |connection| database::queries::lightning_cursor::read(connection).await)
        .await
        .unwrap();
    assert!(initial_cursor.is_none());

    let five = database::types::PositiveBigint::try_from(5).unwrap();
    let moved = database
        .write(async move |connection| {
            database::queries::lightning_cursor::advance(connection, five).await
        })
        .await
        .unwrap();
    assert_eq!(moved.settle_index().get(), 5);

    let three = database::types::PositiveBigint::try_from(3).unwrap();
    let unchanged = database
        .write(async move |connection| {
            database::queries::lightning_cursor::advance(connection, three).await
        })
        .await
        .unwrap();
    assert_eq!(unchanged.settle_index().get(), 5);

    let nine = database::types::PositiveBigint::try_from(9).unwrap();
    let advanced = database
        .write(async move |connection| {
            database::queries::lightning_cursor::advance(connection, nine).await
        })
        .await
        .unwrap();
    assert_eq!(advanced.settle_index().get(), 9);

    let initial_sync = database
        .read(async |connection| {
            database::queries::lightning_cursor::read_synced_at(connection).await
        })
        .await
        .unwrap();
    assert!(initial_sync.is_none());

    let first_sync = database
        .write(async move |connection| {
            database::queries::lightning_cursor::record_synced_at(connection, fixed).await
        })
        .await
        .unwrap();
    assert_eq!(first_sync, fixed);

    let earlier = fixed - time::Duration::seconds(30);
    let unchanged_sync = database
        .write(async move |connection| {
            database::queries::lightning_cursor::record_synced_at(connection, earlier).await
        })
        .await
        .unwrap();
    assert_eq!(unchanged_sync, fixed);

    let later = fixed + time::Duration::seconds(45);
    let advanced_sync = database
        .write(async move |connection| {
            database::queries::lightning_cursor::record_synced_at(connection, later).await
        })
        .await
        .unwrap();
    assert_eq!(advanced_sync, later);

    let stored_sync = database
        .read(async |connection| {
            database::queries::lightning_cursor::read_synced_at(connection).await
        })
        .await
        .unwrap();
    assert_eq!(stored_sync, Some(later));

    let first_pubkey = cashu::Point::from_hex(
        "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
    )
    .unwrap();
    let other_pubkey = cashu::Point::from_hex(
        "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5",
    )
    .unwrap();

    let first_bind = database
        .write(async move |connection| {
            database::queries::lightning_cursor::bind_node(connection, first_pubkey).await
        })
        .await
        .unwrap();
    assert_eq!(first_bind, database::queries::lightning_cursor::NodeBinding::Recorded);

    let repeat_bind = database
        .write(async move |connection| {
            database::queries::lightning_cursor::bind_node(connection, first_pubkey).await
        })
        .await
        .unwrap();
    assert_eq!(repeat_bind, database::queries::lightning_cursor::NodeBinding::Matched);

    let mismatched_bind = database
        .write(async move |connection| {
            database::queries::lightning_cursor::bind_node(connection, other_pubkey).await
        })
        .await
        .unwrap();
    assert_eq!(
        mismatched_bind,
        database::queries::lightning_cursor::NodeBinding::Mismatch { expected: first_pubkey }
    );

    database
        .read(async |connection| {
            let node = database::queries::lightning_cursor::read_node(connection).await?;
            let cursor = database::queries::lightning_cursor::read(connection).await?;
            let sync = database::queries::lightning_cursor::read_synced_at(connection).await?;
            assert_eq!(node, Some(first_pubkey));
            assert_eq!(cursor, Some(advanced));
            assert_eq!(sync, Some(later));
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn concurrent_lightning_node_bindings_agree_on_one_identity() {
    let test_database = database::testing::test_database().await;
    let database = database::testing::pool(
        test_database.url(),
        std::num::NonZeroU16::new(3).unwrap(),
        CONNECTION_WAIT_MAX,
    )
    .unwrap();
    let first = cashu::SecretKey::from_bytes(&[1; 32]).unwrap().public_key();
    let other = cashu::SecretKey::from_bytes(&[2; 32]).unwrap().public_key();
    assert_ne!(first, other);
    let bind = async |key| {
        database
            .write(async move |connection| {
                database::queries::lightning_cursor::bind_node(connection, key).await
            })
            .await
            .unwrap()
    };
    let (initial, repeat, different) = tokio::join!(bind(first), bind(first), bind(other));
    let stored = database
        .read(async |connection| database::queries::lightning_cursor::read_node(connection).await)
        .await
        .unwrap()
        .unwrap();
    let mut recorded = 0;
    for (key, binding) in [(first, initial), (first, repeat), (other, different)] {
        match binding {
            database::queries::lightning_cursor::NodeBinding::Recorded => {
                assert_eq!(key, stored);
                recorded += 1;
            },
            database::queries::lightning_cursor::NodeBinding::Matched => assert_eq!(key, stored),
            database::queries::lightning_cursor::NodeBinding::Mismatch { expected } => {
                assert_ne!(key, stored);
                assert_eq!(expected, stored);
            },
        }
    }
    assert_eq!(recorded, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_lightning_cursor_first_advances_all_succeed_monotonically() {
    let test_database = database::testing::test_database().await;
    let database = database::testing::pool(
        test_database.url(),
        std::num::NonZeroU16::new(8).unwrap(),
        CONNECTION_WAIT_MAX,
    )
    .unwrap();

    let workers = 8_i64;
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(usize::try_from(workers).unwrap()));
    let mut tasks = tokio::task::JoinSet::new();
    for index in 1..=workers {
        let database = database.clone();
        let barrier = std::sync::Arc::clone(&barrier);
        let settle_index = database::types::PositiveBigint::try_from(index).unwrap();
        tasks.spawn(async move {
            barrier.wait().await;
            database
                .write(async move |connection| {
                    database::queries::lightning_cursor::advance(connection, settle_index).await
                })
                .await
                .unwrap()
        });
    }
    while let Some(result) = tasks.join_next().await {
        let cursor = result.unwrap();
        assert!(cursor.settle_index().get() >= 1);
        assert!(cursor.settle_index().get() <= u64::try_from(workers).unwrap());
    }
    let final_cursor = database
        .read(async |connection| database::queries::lightning_cursor::read(connection).await)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(final_cursor.settle_index().get(), u64::try_from(workers).unwrap());
}

#[tokio::test]
async fn a_paid_batch_keeps_its_order_and_an_already_paid_quote_rolls_it_back() {
    let test_database = database::testing::test_database().await;
    let clock_unix = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1_762_600_000));
    let clock_read = std::sync::Arc::clone(&clock_unix);
    let clock = std::sync::Arc::new(move || {
        time::OffsetDateTime::from_unix_timestamp(
            clock_read.load(std::sync::atomic::Ordering::SeqCst),
        )
        .unwrap()
    });
    let database = database::testing::pool_with_clock(
        test_database.url(),
        std::num::NonZeroU16::new(2).unwrap(),
        CONNECTION_WAIT_MAX,
        clock,
    )
    .unwrap();

    let mut unpaid_quotes = Vec::new();
    for index in 0_u8..5 {
        let now = time::OffsetDateTime::from_unix_timestamp(
            clock_unix.load(std::sync::atomic::Ordering::SeqCst),
        )
        .unwrap();
        let quote_uuid =
            database::types::Uuidv7::new(database_runtime::testing::transaction_at(now));
        let digest = database::queries::mint_quotes::QuoteDigest::from_uuidv7(quote_uuid);
        let quoted_amount =
            database::types::PositiveBigint::try_from(100 + i64::from(index) * 50).unwrap();
        let created = database
            .write(async move |connection| {
                database::queries::mint_quotes::create(
                    connection,
                    digest,
                    database::queries::keysets::MintUnit::Sat,
                    quoted_amount,
                    None,
                    None,
                    std::time::Duration::from_mins(10),
                )
                .await
            })
            .await
            .unwrap();
        let invoice = database::queries::mint_quotes::Bolt11Invoice::new(format!(
            "lnbc100n1p0test{}",
            "q".repeat(usize::from(index) + 1)
        ))
        .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([index + 1; 32]);
        let unpaid = database
            .write(async move |connection| {
                database::queries::mint_quotes::record_invoice(
                    connection,
                    &created,
                    &invoice,
                    payment_hash,
                )
                .await
            })
            .await
            .unwrap();
        unpaid_quotes.push(unpaid);
        clock_unix.fetch_add(2, std::sync::atomic::Ordering::SeqCst);
    }

    let batch_quotes = vec![
        (unpaid_quotes[3].clone(), database::types::PositiveBigint::try_from(200).unwrap()),
        (unpaid_quotes[0].clone(), database::types::PositiveBigint::try_from(75).unwrap()),
        (unpaid_quotes[1].clone(), database::types::PositiveBigint::try_from(150).unwrap()),
        (unpaid_quotes[2].clone(), database::types::PositiveBigint::try_from(120).unwrap()),
    ];
    let batch_for_write = batch_quotes.clone();
    let batch_paid = database
        .write(async move |connection| {
            let refs = database::queries::NonEmptyBatch::try_from_vec(
                batch_for_write.iter().map(|(quote, amount)| (quote, *amount)).collect(),
            )
            .unwrap();
            database::queries::mint_quotes::mark_paid(connection, &refs).await
        })
        .await
        .unwrap();
    assert_eq!(batch_paid.len(), batch_quotes.len());
    for (paid, (original, expected_amount)) in batch_paid.iter().zip(&batch_quotes) {
        assert_eq!(paid.core().id(), original.core().id());
        assert_eq!(paid.amount_paid().get(), u64::try_from(**expected_amount).unwrap());
        assert!(
            paid.core().updated_at().unix_timestamp()
                > original.core().updated_at().unix_timestamp()
        );
    }

    let stale_already_paid = unpaid_quotes[0].clone();
    let still_unpaid = unpaid_quotes[4].clone();
    let amount_ok = database::types::PositiveBigint::try_from(50).unwrap();
    let rollback_result = database
        .write(async move |connection| {
            let updates = database::queries::NonEmptyBatch::try_from_vec(vec![
                (&stale_already_paid, amount_ok),
                (&still_unpaid, amount_ok),
            ])
            .unwrap();
            database::queries::mint_quotes::mark_paid(connection, &updates).await
        })
        .await;
    assert!(matches!(
        rollback_result,
        Err(database::Error::RowCount { found: database::Found::Exactly(1), .. })
    ));

    let still_unpaid_digest = unpaid_quotes[4].core().quote_digest();
    let reloaded = database
        .read(async move |connection| {
            database::queries::mint_quotes::find_by_digest(connection, still_unpaid_digest).await
        })
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(reloaded, database::queries::mint_quotes::MintQuote::Unpaid(_)));
}

#[tokio::test]
async fn unmatched_settled_invoices_record_many_handles_batches_replays_and_conflicts() {
    let test_database = database::testing::test_database().await;
    let database = database::testing::pool(
        test_database.url(),
        std::num::NonZeroU16::new(2).unwrap(),
        CONNECTION_WAIT_MAX,
    )
    .unwrap();

    let first = database::queries::unmatched_settled_invoices::NewUnmatchedSettledInvoice {
        payment_hash: database::queries::mint_quotes::PaymentHash::new([0xbb; 32]),
        amount_paid: database::types::PositiveBigint::try_from(40).unwrap(),
        settle_index: database::types::PositiveBigint::try_from(2).unwrap(),
    };
    let second = database::queries::unmatched_settled_invoices::NewUnmatchedSettledInvoice {
        payment_hash: database::queries::mint_quotes::PaymentHash::new([0xaa; 32]),
        amount_paid: database::types::PositiveBigint::try_from(25).unwrap(),
        settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
    };

    let inserted = database
        .write(async move |connection| {
            let batch =
                database::queries::NonEmptyBatch::try_from_vec(vec![first, second]).unwrap();
            database::queries::unmatched_settled_invoices::record_many(connection, &batch).await
        })
        .await
        .unwrap();
    assert_eq!(inserted, 2);

    let replayed = database
        .write(async move |connection| {
            let batch = database::queries::NonEmptyBatch::try_from_vec(vec![first]).unwrap();
            database::queries::unmatched_settled_invoices::record_many(connection, &batch).await
        })
        .await
        .unwrap();
    assert_eq!(replayed, 0);

    let colliding_index =
        database::queries::unmatched_settled_invoices::NewUnmatchedSettledInvoice {
            payment_hash: database::queries::mint_quotes::PaymentHash::new([0xcc; 32]),
            amount_paid: database::types::PositiveBigint::try_from(15).unwrap(),
            settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
        };
    let conflict = database
        .write(async move |connection| {
            let batch =
                database::queries::NonEmptyBatch::try_from_vec(vec![colliding_index]).unwrap();
            database::queries::unmatched_settled_invoices::record_many(connection, &batch).await
        })
        .await;
    assert!(matches!(
        conflict,
        Err(database::Error::Query(diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::UniqueViolation,
            _,
        )))
    ));
}

#[tokio::test]
#[should_panic(expected = "duplicate payment_hash in unmatched_settled_invoices::record_many")]
async fn unmatched_settled_invoices_record_many_panics_on_duplicate_payment_hash_in_batch() {
    let test_database = database::testing::test_database().await;
    let database = database::testing::pool(
        test_database.url(),
        std::num::NonZeroU16::new(2).unwrap(),
        CONNECTION_WAIT_MAX,
    )
    .unwrap();
    let hash = database::queries::mint_quotes::PaymentHash::new([0xdd; 32]);
    let first = database::queries::unmatched_settled_invoices::NewUnmatchedSettledInvoice {
        payment_hash: hash,
        amount_paid: database::types::PositiveBigint::try_from(10).unwrap(),
        settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
    };
    let second = database::queries::unmatched_settled_invoices::NewUnmatchedSettledInvoice {
        payment_hash: hash,
        amount_paid: database::types::PositiveBigint::try_from(20).unwrap(),
        settle_index: database::types::PositiveBigint::try_from(2).unwrap(),
    };
    let _ = database
        .write(async move |connection| {
            let batch =
                database::queries::NonEmptyBatch::try_from_vec(vec![first, second]).unwrap();
            database::queries::unmatched_settled_invoices::record_many(connection, &batch).await
        })
        .await;
}
