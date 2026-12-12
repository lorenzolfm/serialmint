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

    let amount = database::types::PositiveBigint::try_from(100).unwrap();
    let description =
        database::queries::mint_quotes::QuoteDescription::new("espresso".to_owned()).unwrap();
    let created = database
        .write(async move |connection| {
            database::queries::mint_quotes::create(
                connection,
                digest,
                database::queries::keysets::MintUnit::Sat,
                amount,
                Some(&description),
                std::time::Duration::from_mins(10),
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(created.quote_digest(), digest);
    assert_eq!(created.amount().get(), 100);
    assert_eq!(created.description(), Some("espresso"));
    assert_eq!(created.updated_at(), fixed);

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
    assert_eq!(with_invoice.request(), &invoice);
    assert_eq!(with_invoice.payment_hash(), payment_hash);
    assert!(with_invoice.updated_at().unix_timestamp() > created.updated_at().unix_timestamp());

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

    let with_invoice_for_paid = with_invoice.clone();
    let paid = database
        .write(async move |connection| {
            database::queries::mint_quotes::mark_paid(connection, &with_invoice_for_paid, amount)
                .await
        })
        .await
        .unwrap();
    assert_eq!(paid.amount_paid().get(), 100);
    assert_eq!(paid.mintable_amount().get(), 100);
    assert!(paid.updated_at().unix_timestamp() > with_invoice.updated_at().unix_timestamp());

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
    assert!(partial.updated_at().unix_timestamp() > paid.updated_at().unix_timestamp());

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
    assert_eq!(full.amount_issued().get(), 100);
    assert!(full.updated_at().unix_timestamp() > partial.updated_at().unix_timestamp());

    let found_by_digest = database
        .read(async move |connection| {
            database::queries::mint_quotes::find_by_digest(connection, digest).await
        })
        .await
        .unwrap();
    assert_eq!(found_by_digest, Some(database::queries::mint_quotes::MintQuote::from(full)));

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
