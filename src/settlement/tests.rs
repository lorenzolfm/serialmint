const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

const STREAMS: std::num::NonZeroUsize = std::num::NonZeroUsize::new(16).unwrap();

const FAST_RETRY: std::time::Duration = std::time::Duration::from_millis(60);

const FAST_OPEN_WAIT: std::time::Duration = std::time::Duration::from_millis(120);

const FAST_HEARTBEAT: std::time::Duration = std::time::Duration::from_millis(80);

async fn setup()
-> (database::testing::TestDatabase, database_runtime::Database, database_runtime::Sessions) {
    let test_database = database::testing::test_database().await;
    let (database, _close_pool) = database_runtime::Database::build(
        test_database.database_url(),
        database_runtime::PoolOptions::new(
            "settlement-test",
            std::num::NonZeroU16::new(4).unwrap(),
            CONNECTION_WAIT_MAX,
        ),
    );
    let (sessions, _close_sessions) = database_runtime::Sessions::new(test_database.database_url());
    (test_database, database, sessions)
}

async fn create_unpaid_quote(
    database: &database_runtime::Database,
    lightning: &crate::lightning::FakeLightning,
    amount: u64,
) -> (
    features::mint::QuoteId,
    database::queries::mint_quotes::QuoteDigest,
    database::queries::mint_quotes::PaymentHash,
) {
    use crate::lightning::Lightning as _;

    let pool = database.pool();
    let features::mint::QuoteOutcome::Quoted { quote_id, quote } = database::within(
        database::Budget::of(1),
        features::mint::quote(&pool, database::queries::keysets::MintUnit::Sat, amount, None, None),
    )
    .await
    .unwrap() else {
        panic!("expected quoted outcome");
    };
    let crate::lightning::AddInvoiceOutcome::Created(created) = lightning
        .add_invoice(crate::lightning::InvoiceRequest {
            amount_satoshis: database::types::PositiveBigint::try_from(
                i64::try_from(amount).unwrap(),
            )
            .unwrap(),
            memo: None,
            expires_at: quote.core().expires_at(),
        })
        .await
        .unwrap()
    else {
        panic!("expected created invoice");
    };
    let recorded = database::within(
        database::Budget::of(1),
        features::mint::record_invoice(
            &pool,
            quote.core().quote_digest(),
            created.request,
            created.payment_hash,
        ),
    )
    .await
    .unwrap();
    assert!(matches!(recorded, features::mint::RecordInvoiceOutcome::Recorded(_)));
    (quote_id, quote.core().quote_digest(), created.payment_hash)
}

async fn read_cursor(database: &database_runtime::Database) -> u64 {
    let pool = database.pool();
    database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
        .await
        .unwrap()
        .settle_index
}

async fn find_quote(
    database: &database_runtime::Database,
    quote_id: features::mint::QuoteId,
) -> database::queries::mint_quotes::MintQuote {
    let pool = database.pool();
    let features::mint::FindQuoteOutcome::Found(quote) =
        database::within(database::Budget::of(1), features::mint::find_quote(&pool, quote_id))
            .await
            .unwrap()
    else {
        panic!("quote not found");
    };
    *quote
}

async fn wait_for_cursor(database: &database_runtime::Database, expected: u64) {
    let waited = tokio::time::timeout(WAIT_MAX, async {
        while read_cursor(database).await < expected {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        waited.is_ok(),
        "cursor stayed at {}, expected at least {expected}",
        read_cursor(database).await
    );
}

async fn wait_for_subscribers(lightning: &crate::lightning::FakeLightning, expected: usize) {
    let waited = tokio::time::timeout(WAIT_MAX, async {
        while lightning.subscriber_count() != expected {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        waited.is_ok(),
        "subscribers stayed at {}, expected {expected}",
        lightning.subscriber_count()
    );
}

async fn wait_for_watch_listener(url: &str) {
    let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let waited = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let count: i64 = client
                .query_one(
                    "SELECT count(*) FROM pg_stat_activity
                     WHERE application_name = 'watch listener' AND datname = current_database()",
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            if count >= 1 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(waited.is_ok(), "watch listener did not connect in time");
}

fn as_lightning(
    lightning: &std::sync::Arc<crate::lightning::FakeLightning>,
) -> std::sync::Arc<dyn crate::lightning::Lightning> {
    std::sync::Arc::<crate::lightning::FakeLightning>::clone(lightning)
}

#[test]
fn subscriber_defaults_and_bounds_match_contract() {
    let default = crate::settlement::Subscriber::default();
    assert_eq!(default, crate::settlement::Subscriber::new());
    assert_eq!(default.retry_after(), crate::settlement::RETRY_AFTER);
    assert_eq!(default.open_wait_max(), crate::settlement::OPEN_WAIT_MAX);
    assert_eq!(default.sync_heartbeat(), crate::settlement::SYNC_HEARTBEAT);
    let custom = default
        .with_retry_after(FAST_RETRY)
        .with_open_wait_max(FAST_OPEN_WAIT)
        .with_sync_heartbeat(FAST_HEARTBEAT);
    assert_eq!(custom.retry_after(), FAST_RETRY);
    assert_eq!(custom.open_wait_max(), FAST_OPEN_WAIT);
    assert_eq!(custom.sync_heartbeat(), FAST_HEARTBEAT);
    let least = default
        .with_retry_after(crate::settlement::RETRY_AFTER_MIN)
        .with_open_wait_max(crate::settlement::OPEN_WAIT_MIN)
        .with_sync_heartbeat(crate::settlement::SYNC_HEARTBEAT_MIN);
    assert_eq!(least.retry_after(), crate::settlement::RETRY_AFTER_MIN);
    assert_eq!(least.open_wait_max(), crate::settlement::OPEN_WAIT_MIN);
    assert_eq!(least.sync_heartbeat(), crate::settlement::SYNC_HEARTBEAT_MIN);
    let most = default
        .with_retry_after(crate::settlement::RETRY_AFTER_MAX)
        .with_open_wait_max(crate::settlement::OPEN_WAIT_MAX)
        .with_sync_heartbeat(crate::settlement::SYNC_HEARTBEAT_MAX);
    assert_eq!(most.retry_after(), crate::settlement::RETRY_AFTER_MAX);
    assert_eq!(most.open_wait_max(), crate::settlement::OPEN_WAIT_MAX);
    assert_eq!(most.sync_heartbeat(), crate::settlement::SYNC_HEARTBEAT_MAX);

    let now = tokio::time::Instant::now();
    assert!(crate::settlement::pause_ended(now, now));
    assert!(crate::settlement::pause_ended(now, now + std::time::Duration::from_millis(1)));
    assert!(!crate::settlement::pause_ended(now + std::time::Duration::from_millis(1), now));

    let first = features::mint::SettledInvoice {
        payment_hash: database::queries::mint_quotes::PaymentHash::new([0x11; 32]),
        amount_paid_satoshis: database::types::NonNegativeBigint::try_from(10).unwrap(),
        settle_index: database::types::PositiveBigint::try_from(2).unwrap(),
    };
    let second = features::mint::SettledInvoice {
        payment_hash: database::queries::mint_quotes::PaymentHash::new([0x22; 32]),
        amount_paid_satoshis: database::types::NonNegativeBigint::try_from(20).unwrap(),
        settle_index: database::types::PositiveBigint::try_from(5).unwrap(),
    };
    let mut batch = crate::settlement::SettledBatch::new(first);
    assert_eq!(batch.len(), 1);
    assert_eq!(batch.max_settle_index(), 2);
    batch.push(second);
    assert_eq!(batch.len(), 2);
    assert_eq!(batch.max_settle_index(), 5);
    assert_eq!(batch.into_non_empty().into_vec(), vec![first, second]);
}

#[tokio::test]
async fn settled_invoice_turns_quote_paid_and_notifies_mint_quote_watch_without_cron() {
    let (test_database, database, sessions) = setup().await;
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());

    let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
    let mint_quote_watch = builder.hub::<features::mint::MintQuoteWatch>();
    let watches = builder.build();
    let (watch_stop, watch_guard) = stop::new();
    let watch_task = tokio::spawn(crate::watch::run(
        watches,
        features::operational_controls::ControlsCache::default(),
        database.clone(),
        sessions,
        watch_stop,
    ));
    wait_for_watch_listener(test_database.url()).await;

    let (quote_id, digest, payment_hash) = create_unpaid_quote(&database, &lightning, 42).await;
    let pool = database.pool();
    let crate::watch::Opened::Watching { first, mut watcher } =
        database::within(database::Budget::of(1), mint_quote_watch.open(&pool, digest))
            .await
            .unwrap()
    else {
        panic!("expected watching mint quote");
    };
    assert!(matches!(first, database::queries::mint_quotes::MintQuote::Unpaid(_)));

    let (sub_stop, sub_guard) = stop::new();
    let sub_task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new(),
        database.clone(),
        as_lightning(&lightning),
        sub_stop,
    ));
    wait_for_subscribers(&lightning, 1).await;

    let settled_at = tokio::time::Instant::now();
    assert_eq!(lightning.settle(payment_hash), 1);
    let next = tokio::time::timeout(std::time::Duration::from_secs(2), watcher.next())
        .await
        .unwrap()
        .unwrap();
    let elapsed = settled_at.elapsed();
    assert!(
        elapsed < crate::crons::SETTLE_MINT_INVOICES.interval().get(),
        "settlement took {elapsed:?}, expected well below backstop cron interval"
    );
    let database::queries::mint_quotes::MintQuote::Paid(paid) = next else {
        panic!("expected Paid quote from MintQuoteWatch, got {next:?}");
    };
    assert_eq!(paid.amount_paid().get(), 42);
    assert_eq!(read_cursor(&database).await, 1);
    assert_eq!(lightning.subscribe_cursors(), vec![0]);
    assert!(matches!(
        find_quote(&database, quote_id).await,
        database::queries::mint_quotes::MintQuote::Paid(_)
    ));

    drop(sub_guard);
    tokio::time::timeout(WAIT_MAX, sub_task).await.unwrap().unwrap().unwrap();
    drop(watch_guard);
    tokio::time::timeout(WAIT_MAX, watch_task).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn burst_beyond_settled_batch_max_credits_all_in_bounded_batches() {
    let (_test_database, database, _sessions) = setup().await;
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());

    let total = features::mint::SETTLED_BATCH_MAX + 5;
    let mut quotes = Vec::with_capacity(total);
    for _ in 0..total {
        let (quote_id, _, payment_hash) = create_unpaid_quote(&database, &lightning, 10).await;
        lightning.settle(payment_hash);
        quotes.push(quote_id);
    }

    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new()
            .with_retry_after(FAST_RETRY)
            .with_open_wait_max(FAST_OPEN_WAIT),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));

    let expected_cursor = u64::try_from(total).unwrap();
    wait_for_cursor(&database, expected_cursor).await;
    assert_eq!(read_cursor(&database).await, expected_cursor);
    for quote_id in quotes {
        let database::queries::mint_quotes::MintQuote::Paid(paid) =
            find_quote(&database, quote_id).await
        else {
            panic!("expected Paid quote");
        };
        assert_eq!(paid.amount_paid().get(), 10);
    }

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn stream_drop_and_rpc_failure_pause_resubscribe_from_db_cursor_without_loss_or_duplicates() {
    let (_test_database, database, _sessions) = setup().await;
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    let (quote_one, _, hash_one) = create_unpaid_quote(&database, &lightning, 11).await;
    let (quote_two, _, hash_two) = create_unpaid_quote(&database, &lightning, 22).await;
    let (quote_three, _, hash_three) = create_unpaid_quote(&database, &lightning, 33).await;

    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new()
            .with_retry_after(FAST_RETRY)
            .with_open_wait_max(FAST_OPEN_WAIT),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    wait_for_subscribers(&lightning, 1).await;

    assert_eq!(lightning.settle(hash_one), 1);
    wait_for_cursor(&database, 1).await;

    let dropped_at = tokio::time::Instant::now();
    lightning.drop_streams();
    assert_eq!(lightning.settle(hash_two), 2);
    wait_for_cursor(&database, 2).await;
    assert!(
        dropped_at.elapsed() >= FAST_RETRY / 2,
        "expected retry pause after stream drop, elapsed {:?}",
        dropped_at.elapsed()
    );
    assert_eq!(lightning.subscribe_cursors(), vec![0, 1]);

    let failed_at = tokio::time::Instant::now();
    lightning.fail_streams("stream reset");
    assert_eq!(lightning.settle(hash_three), 3);
    wait_for_cursor(&database, 3).await;
    assert!(
        failed_at.elapsed() >= FAST_RETRY / 2,
        "expected retry pause after stream RPC error, elapsed {:?}",
        failed_at.elapsed()
    );
    assert_eq!(lightning.subscribe_cursors(), vec![0, 1, 2]);

    for (quote_id, expected_amount) in [(quote_one, 11), (quote_two, 22), (quote_three, 33)] {
        let database::queries::mint_quotes::MintQuote::Paid(paid) =
            find_quote(&database, quote_id).await
        else {
            panic!("expected Paid quote");
        };
        assert_eq!(paid.amount_paid().get(), expected_amount);
    }
    assert_eq!(read_cursor(&database).await, 3);

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn stalled_open_and_out_of_order_streams_pause_resubscribe_and_preserve_all_settlements() {
    let (_test_database, database, _sessions) = setup().await;
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    let (quote_one, _, hash_one) = create_unpaid_quote(&database, &lightning, 15).await;
    let (quote_two, _, hash_two) = create_unpaid_quote(&database, &lightning, 25).await;
    let (quote_three, _, hash_three) = create_unpaid_quote(&database, &lightning, 35).await;
    let (quote_four, _, hash_four) = create_unpaid_quote(&database, &lightning, 45).await;

    lightning.stall_next_subscribe();
    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new()
            .with_retry_after(FAST_RETRY)
            .with_open_wait_max(FAST_OPEN_WAIT),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    wait_for_subscribers(&lightning, 1).await;
    assert_eq!(lightning.subscribe_cursors(), vec![0, 0]);

    assert_eq!(lightning.settle(hash_one), 1);
    wait_for_cursor(&database, 1).await;

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
    wait_for_subscribers(&lightning, 0).await;

    assert_eq!(lightning.settle(hash_two), 2);
    assert_eq!(lightning.settle(hash_three), 3);
    lightning.out_of_order_next_subscribe();

    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new()
            .with_retry_after(FAST_RETRY)
            .with_open_wait_max(FAST_OPEN_WAIT),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    wait_for_cursor(&database, 3).await;
    assert_eq!(lightning.subscribe_cursors(), vec![0, 0, 1, 1]);
    for (quote_id, expected_amount) in [(quote_one, 15), (quote_two, 25), (quote_three, 35)] {
        let database::queries::mint_quotes::MintQuote::Paid(paid) =
            find_quote(&database, quote_id).await
        else {
            panic!("expected Paid quote");
        };
        assert_eq!(paid.amount_paid().get(), expected_amount);
    }

    lightning.push_raw_invoice(features::mint::SettledInvoice {
        payment_hash: hash_two,
        amount_paid_satoshis: database::types::NonNegativeBigint::try_from(25).unwrap(),
        settle_index: database::types::PositiveBigint::try_from(2).unwrap(),
    });
    let reconnected = tokio::time::timeout(WAIT_MAX, async {
        while lightning.subscribe_cursors().len() < 5 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(reconnected.is_ok(), "did not reconnect after live out-of-order invoice");
    assert_eq!(lightning.subscribe_cursors(), vec![0, 0, 1, 1, 3]);

    assert_eq!(lightning.settle(hash_four), 4);
    wait_for_cursor(&database, 4).await;
    let database::queries::mint_quotes::MintQuote::Paid(paid_four) =
        find_quote(&database, quote_four).await
    else {
        panic!("expected Paid quote four");
    };
    assert_eq!(paid_four.amount_paid().get(), 45);
    assert_eq!(read_cursor(&database).await, 4);

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn stop_ends_subscriber_promptly_while_listening_paused_or_stalled() {
    let (_test_database, database, _sessions) = setup().await;

    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new(),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    wait_for_subscribers(&lightning, 1).await;
    let stopped_at = tokio::time::Instant::now();
    drop(guard);
    tokio::time::timeout(std::time::Duration::from_secs(2), task).await.unwrap().unwrap().unwrap();
    assert!(stopped_at.elapsed() < std::time::Duration::from_secs(1));

    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    lightning.fail_next_subscribe("temporarily unavailable");
    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new().with_retry_after(std::time::Duration::from_mins(1)),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    let attempted = tokio::time::timeout(WAIT_MAX, async {
        while lightning.subscribe_cursors().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(attempted.is_ok());
    assert_eq!(lightning.subscriber_count(), 0);
    let stopped_at = tokio::time::Instant::now();
    drop(guard);
    tokio::time::timeout(std::time::Duration::from_secs(2), task).await.unwrap().unwrap().unwrap();
    assert!(stopped_at.elapsed() < std::time::Duration::from_secs(1));

    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    lightning.stall_next_subscribe();
    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new(),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    let attempted = tokio::time::timeout(WAIT_MAX, async {
        while lightning.subscribe_cursors().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(attempted.is_ok());
    assert_eq!(lightning.subscriber_count(), 0);
    let stopped_at = tokio::time::Instant::now();
    drop(guard);
    tokio::time::timeout(std::time::Duration::from_secs(2), task).await.unwrap().unwrap().unwrap();
    assert!(stopped_at.elapsed() < std::time::Duration::from_secs(1));
}

#[tokio::test]
async fn backstop_cron_credits_settlements_while_subscriber_is_down_and_reconnect_skips_them() {
    let (_test_database, database, _sessions) = setup().await;
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    let (quote_one, _, hash_one) = create_unpaid_quote(&database, &lightning, 19).await;
    let (quote_two, _, hash_two) = create_unpaid_quote(&database, &lightning, 29).await;
    let (quote_three, _, hash_three) = create_unpaid_quote(&database, &lightning, 39).await;

    assert_eq!(lightning.settle(hash_one), 1);
    assert_eq!(lightning.settle(hash_two), 2);

    let cron_context = crate::cron::Context {
        database: database.clone(),
        lightning: as_lightning(&lightning),
        mint_keys: std::sync::Arc::new(
            features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
        ),
        paying_account: None,
        mint_limits: features::mint::MintLimits::DEFAULT,
    };
    let crate::crons::MintInvoicesSettled::Reconciled(outcome) = database::within(
        database::Budget::of(2),
        crate::crons::settle_mint_invoices_once(&cron_context),
    )
    .await
    .unwrap() else {
        panic!("expected a reconcile");
    };
    assert_eq!((outcome.credited, outcome.unmatched, outcome.cursor), (2, 0, Some(2)));
    assert!(matches!(
        find_quote(&database, quote_one).await,
        database::queries::mint_quotes::MintQuote::Paid(_)
    ));
    assert!(matches!(
        find_quote(&database, quote_two).await,
        database::queries::mint_quotes::MintQuote::Paid(_)
    ));

    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new()
            .with_retry_after(FAST_RETRY)
            .with_open_wait_max(FAST_OPEN_WAIT),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    wait_for_subscribers(&lightning, 1).await;
    assert_eq!(lightning.subscribe_cursors(), vec![2]);

    assert_eq!(lightning.settle(hash_three), 3);
    wait_for_cursor(&database, 3).await;
    let database::queries::mint_quotes::MintQuote::Paid(paid_three) =
        find_quote(&database, quote_three).await
    else {
        panic!("expected Paid quote three");
    };
    assert_eq!(paid_three.amount_paid().get(), 39);

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn subscriber_records_sync_watermark_when_idle_allowing_purge_past_grace() {
    let (test_database, database, _sessions) = setup().await;
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    let (quote_id, _, _) = create_unpaid_quote(&database, &lightning, 13).await;

    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(
            "UPDATE mint_quotes
                SET created_at = now() - INTERVAL '2 hours',
                    expires_at = now() - INTERVAL '1 hour',
                    updated_at = now() - INTERVAL '2 hours'
              WHERE paid_at IS NULL",
        )
        .await
        .unwrap();

    let cron_context = crate::cron::Context {
        database: database.clone(),
        lightning: as_lightning(&lightning),
        mint_keys: std::sync::Arc::new(
            features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
        ),
        paying_account: None,
        mint_limits: features::mint::MintLimits::DEFAULT,
    };
    let (purge_stop, _purge_guard) = stop::new();
    let before_subscriber = database::within(
        database::Budget::of(crate::crons::EXPIRE_QUOTES_BATCHES_MAX.get() * 2),
        crate::crons::expire_quotes_once(&cron_context, &purge_stop),
    )
    .await
    .unwrap();
    assert_eq!(before_subscriber.mint_quotes, 0);

    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new()
            .with_retry_after(FAST_RETRY)
            .with_open_wait_max(FAST_OPEN_WAIT),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    wait_for_subscribers(&lightning, 1).await;

    let synced = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let count: i64 = client
                .query_one("SELECT count(*) FROM lightning_settlement_sync", &[])
                .await
                .unwrap()
                .get(0);
            if count == 1 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(synced.is_ok(), "subscriber did not record sync watermark");

    let after_subscriber = database::within(
        database::Budget::of(crate::crons::EXPIRE_QUOTES_BATCHES_MAX.get() * 2),
        crate::crons::expire_quotes_once(&cron_context, &purge_stop),
    )
    .await
    .unwrap();
    assert_eq!(after_subscriber.mint_quotes, 1);
    let pool = database.pool();
    assert!(matches!(
        database::within(database::Budget::of(1), features::mint::find_quote(&pool, quote_id))
            .await
            .unwrap(),
        features::mint::FindQuoteOutcome::NotFound
    ));

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
}

struct ListeningMetrics {
    exporter: opentelemetry_sdk::metrics::InMemoryMetricExporter,
    meters: opentelemetry_sdk::metrics::SdkMeterProvider,
}

impl ListeningMetrics {
    fn install() -> Self {
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());
        Self { exporter, meters }
    }

    fn values(&self) -> Vec<u64> {
        self.meters.force_flush().unwrap();
        let finished = self.exporter.get_finished_metrics().unwrap();
        let metrics = finished
            .last()
            .into_iter()
            .flat_map(opentelemetry_sdk::metrics::data::ResourceMetrics::scope_metrics)
            .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics);
        metrics
            .filter(|metric| metric.name() == "serialmint.settlement.listening")
            .flat_map(|metric| {
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                    opentelemetry_sdk::metrics::data::MetricData::Gauge(gauge),
                ) = metric.data()
                else {
                    panic!("serialmint.settlement.listening is a gauge of whole numbers");
                };
                gauge.data_points().map(opentelemetry_sdk::metrics::data::GaugeDataPoint::value)
            })
            .collect()
    }

    async fn wait_for(&self, expected: u64) {
        let waited = tokio::time::timeout(WAIT_MAX, async {
            while self.values() != [expected] {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(waited.is_ok(), "listening stayed at {:?}, expected {expected}", self.values());
    }
}

#[tokio::test]
async fn the_listening_gauge_is_one_on_a_stream_and_zero_paused_or_stopped() {
    let metrics = ListeningMetrics::install();

    let (_test_database, database, _sessions) = setup().await;
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    lightning.stall_next_subscribe();
    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new()
            .with_retry_after(std::time::Duration::from_secs(1))
            .with_open_wait_max(FAST_OPEN_WAIT),
        database,
        as_lightning(&lightning),
        stop,
    ));
    metrics.wait_for(0).await;
    assert_eq!(lightning.subscriber_count(), 0);
    metrics.wait_for(1).await;
    assert_eq!(lightning.subscriber_count(), 1);

    lightning.fail_streams("stream reset");
    metrics.wait_for(0).await;
    metrics.wait_for(1).await;

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
    assert_eq!(metrics.values(), [0]);
}

#[tokio::test]
async fn idle_listening_subscriber_periodically_advances_synced_at_via_liveness_heartbeat() {
    let (_test_database, database, _sessions) = setup().await;
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    let pool = database.pool();
    let heartbeat = std::time::Duration::from_secs(2);
    let quiet_window = std::time::Duration::from_millis(100);

    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new()
            .with_retry_after(FAST_RETRY)
            .with_open_wait_max(FAST_OPEN_WAIT)
            .with_sync_heartbeat(heartbeat),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    wait_for_subscribers(&lightning, 1).await;

    let first_sync = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let snapshot =
                database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
                    .await
                    .unwrap();
            if let Some(synced_at) = snapshot.synced_at {
                return synced_at;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    tokio::time::sleep(quiet_window).await;
    assert_eq!(lightning.node_liveness_calls(), 0);

    let second_sync = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let snapshot =
                database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
                    .await
                    .unwrap();
            if let Some(synced_at) = snapshot.synced_at
                && synced_at > first_sync
            {
                return synced_at;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    tokio::time::sleep(quiet_window).await;
    assert_eq!(lightning.node_liveness_calls(), 1);

    let third_sync = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let snapshot =
                database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
                    .await
                    .unwrap();
            if let Some(synced_at) = snapshot.synced_at
                && synced_at > second_sync
            {
                return synced_at;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert!(second_sync > first_sync);
    assert!(third_sync > second_sync);
    assert!(lightning.node_liveness_calls() >= 2);
    assert_eq!(read_cursor(&database).await, 0);
    assert_eq!(lightning.subscribe_cursors(), vec![0]);

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn failed_liveness_probe_does_not_advance_synced_at_and_pauses_subscriber() {
    let test_database = database::testing::test_database().await;
    let current = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1_762_600_000));
    let current_for_clock = std::sync::Arc::clone(&current);
    let clock = std::sync::Arc::new(move || {
        time::OffsetDateTime::from_unix_timestamp(
            current_for_clock.load(std::sync::atomic::Ordering::SeqCst),
        )
        .unwrap()
    });
    let (database, _close_pool) = database_runtime::Database::build_with_clock(
        test_database.database_url(),
        database_runtime::PoolOptions::new(
            "settlement-liveness-test",
            std::num::NonZeroU16::new(4).unwrap(),
            CONNECTION_WAIT_MAX,
        ),
        clock,
        database::Budgeting::Required,
    );
    let pool = database.pool();
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());

    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new()
            .with_retry_after(std::time::Duration::from_secs(10))
            .with_open_wait_max(FAST_OPEN_WAIT)
            .with_sync_heartbeat(FAST_HEARTBEAT),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    wait_for_subscribers(&lightning, 1).await;

    let initial_sync = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let snapshot =
                database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
                    .await
                    .unwrap();
            if let Some(synced_at) = snapshot.synced_at {
                return synced_at;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    lightning.set_node_liveness_error(crate::lightning::LightningError::Rpc(
        "transport dead".to_owned(),
    ));
    current.fetch_add(120, std::sync::atomic::Ordering::SeqCst);

    let paused = tokio::time::timeout(WAIT_MAX, async {
        while lightning.subscriber_count() != 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(paused.is_ok(), "subscriber did not pause after failed GetInfo liveness check");
    assert!(lightning.node_liveness_calls() >= 1);

    let after = database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
        .await
        .unwrap();
    assert_eq!(after.synced_at, Some(initial_sync));

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
}

#[derive(Clone, Default)]
struct WarningCapture(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl WarningCapture {
    fn subscriber(&self) -> impl tracing::Subscriber + Send + Sync {
        use tracing_subscriber::layer::SubscriberExt as _;

        tracing_subscriber::registry().with(self.clone())
    }

    fn messages(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

struct MessageVisitor(Option<String>);

impl tracing::field::Visit for MessageVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.0 = Some(value.to_owned());
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = Some(format!("{value:?}"));
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for WarningCapture {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if *event.metadata().level() != tracing::Level::WARN
            || event.metadata().target() != "serialmint::settlement"
        {
            return;
        }
        let mut visitor = MessageVisitor(None);
        event.record(&mut visitor);
        if let Some(message) = visitor.0 {
            self.0.lock().unwrap().push(message);
        }
    }
}

#[tokio::test]
async fn unsynced_heartbeat_keeps_subscriber_listening_and_advances_synced_at() {
    use tracing::instrument::WithSubscriber as _;

    let metrics = ListeningMetrics::install();
    let warnings = WarningCapture::default();
    let (_test_database, database, _sessions) = setup().await;
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    let pool = database.pool();

    let (stop, guard) = stop::new();
    let task = tokio::spawn(
        crate::settlement::run(
            crate::settlement::Subscriber::new()
                .with_retry_after(FAST_RETRY)
                .with_open_wait_max(FAST_OPEN_WAIT)
                .with_sync_heartbeat(FAST_HEARTBEAT),
            database.clone(),
            as_lightning(&lightning),
            stop,
        )
        .with_subscriber(warnings.subscriber()),
    );
    wait_for_subscribers(&lightning, 1).await;
    metrics.wait_for(1).await;

    let initial_sync = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let snapshot =
                database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
                    .await
                    .unwrap();
            if let Some(synced_at) = snapshot.synced_at {
                return synced_at;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let first_heartbeat_sync = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let snapshot =
                database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
                    .await
                    .unwrap();
            if let Some(synced_at) = snapshot.synced_at
                && synced_at > initial_sync
            {
                return synced_at;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(lightning.node_liveness_calls() >= 1);
    assert_eq!(warnings.messages(), Vec::<String>::new());

    let lag_warning = "LND is lagging the chain tip; keeping settlement subscription active";
    let calls_before_lag = lightning.node_liveness_calls();
    lightning.set_chain_sync(crate::lightning::ChainSync::Lagging);

    let warned = tokio::time::timeout(WAIT_MAX, async {
        while !warnings.messages().iter().any(|message| message.contains(lag_warning)) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(warned.is_ok(), "subscriber did not warn while LND lagged chain tip");

    let sync_while_lagging =
        database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
            .await
            .unwrap()
            .synced_at
            .unwrap();

    let lagging_sync = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let snapshot =
                database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
                    .await
                    .unwrap();
            if let Some(synced_at) = snapshot.synced_at
                && synced_at > sync_while_lagging
            {
                return synced_at;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert!(sync_while_lagging >= first_heartbeat_sync);
    assert!(lagging_sync > sync_while_lagging);
    assert!(lightning.node_liveness_calls() > calls_before_lag);
    assert_eq!(lightning.subscriber_count(), 1);
    assert_eq!(lightning.subscribe_cursors(), vec![0]);
    assert_eq!(metrics.values(), [1]);

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
    assert_eq!(metrics.values(), [0]);
}

#[tokio::test]
async fn heartbeat_transport_timeout_and_invalid_response_pause_and_drop_listening_gauge() {
    enum FailureMode {
        Transport,
        Timeout,
        InvalidResponse,
    }

    let metrics = ListeningMetrics::install();
    let (_test_database, database, _sessions) = setup().await;

    for mode in [FailureMode::Transport, FailureMode::Timeout, FailureMode::InvalidResponse] {
        let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
        let (stop, guard) = stop::new();
        let task = tokio::spawn(crate::settlement::run(
            crate::settlement::Subscriber::new()
                .with_retry_after(std::time::Duration::from_secs(10))
                .with_open_wait_max(FAST_OPEN_WAIT)
                .with_sync_heartbeat(FAST_HEARTBEAT),
            database.clone(),
            as_lightning(&lightning),
            stop,
        ));
        wait_for_subscribers(&lightning, 1).await;
        metrics.wait_for(1).await;

        match mode {
            FailureMode::Transport => {
                lightning.set_node_liveness_error(crate::lightning::LightningError::Rpc(
                    "GetInfo failed (Unavailable: transport dead)".to_owned(),
                ));
            },
            FailureMode::Timeout => {
                lightning.stall_node_liveness();
            },
            FailureMode::InvalidResponse => {
                lightning.set_node_liveness_error(
                    crate::lightning::LightningError::InvalidResponse(
                        "GetInfo invalid identity_pubkey".to_owned(),
                    ),
                );
            },
        }

        let paused = tokio::time::timeout(WAIT_MAX, async {
            while lightning.subscriber_count() != 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(paused.is_ok(), "subscriber did not pause after heartbeat failure");
        assert!(lightning.node_liveness_calls() >= 1);
        metrics.wait_for(0).await;

        drop(guard);
        tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
    }
}

#[tokio::test]
async fn silent_stream_never_advances_synced_at_or_purges_unpaid_quote_past_grace() {
    use crate::lightning::Lightning as _;

    const START_UNIX: i64 = 1_762_600_000;
    let test_database = database::testing::test_database().await;
    let current = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(START_UNIX));
    let current_for_clock = std::sync::Arc::clone(&current);
    let clock = std::sync::Arc::new(move || {
        time::OffsetDateTime::from_unix_timestamp(
            current_for_clock.load(std::sync::atomic::Ordering::SeqCst),
        )
        .unwrap()
    });
    let (database, _close_pool) = database_runtime::Database::build_with_clock(
        test_database.database_url(),
        database_runtime::PoolOptions::new(
            "settlement-silent-test",
            std::num::NonZeroU16::new(4).unwrap(),
            CONNECTION_WAIT_MAX,
        ),
        clock,
        database::Budgeting::Required,
    );
    let pool = database.pool();
    let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
    lightning.set_now(Some(time::OffsetDateTime::from_unix_timestamp(START_UNIX).unwrap()));

    let (older_quote_id, _older_digest, older_payment_hash) =
        create_unpaid_quote(&database, &lightning, 42).await;
    let quote_life_secs = i64::try_from(features::mint::QUOTE_LIFE.as_secs()).unwrap();
    let grace_secs = i64::try_from(features::mint::QUOTE_PURGE_GRACE.as_secs()).unwrap();
    let expires_unix = START_UNIX + quote_life_secs;
    let expires_at = time::OffsetDateTime::from_unix_timestamp(expires_unix).unwrap();
    let amount = database::types::PositiveBigint::try_from(10).unwrap();
    for _ in 0..150 {
        let outcome = lightning
            .add_invoice(crate::lightning::InvoiceRequest {
                amount_satoshis: amount,
                memo: None,
                expires_at,
            })
            .await
            .unwrap();
        assert!(matches!(outcome, crate::lightning::AddInvoiceOutcome::Created(_)));
    }

    current.store(expires_unix + grace_secs + 300, std::sync::atomic::Ordering::SeqCst);
    lightning.silent_next_subscribe();

    let (stop, guard) = stop::new();
    let task = tokio::spawn(crate::settlement::run(
        crate::settlement::Subscriber::new()
            .with_retry_after(FAST_RETRY)
            .with_open_wait_max(FAST_OPEN_WAIT)
            .with_sync_heartbeat(FAST_HEARTBEAT),
        database.clone(),
        as_lightning(&lightning),
        stop,
    ));
    wait_for_subscribers(&lightning, 1).await;

    let heartbeats = tokio::time::timeout(WAIT_MAX, async {
        while lightning.node_liveness_calls() < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(heartbeats.is_ok(), "silent subscriber did not run liveness heartbeats");

    let snapshot = database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
        .await
        .unwrap();
    assert_eq!(snapshot.synced_at, None);

    let batch = std::num::NonZeroU16::new(100).unwrap();
    let deleted = database::within(
        database::Budget::of(1),
        features::mint::delete_expired_unpaid_batch(&pool, batch),
    )
    .await
    .unwrap();
    assert_eq!(deleted, 0);
    assert!(matches!(
        find_quote(&database, older_quote_id).await,
        database::queries::mint_quotes::MintQuote::Unpaid(_)
    ));

    assert_eq!(lightning.settle(older_payment_hash), 1);
    wait_for_cursor(&database, 1).await;
    assert!(matches!(
        find_quote(&database, older_quote_id).await,
        database::queries::mint_quotes::MintQuote::Paid(_)
    ));

    let synced_after_delivery = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let snapshot =
                database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
                    .await
                    .unwrap();
            if let Some(synced_at) = snapshot.synced_at {
                return synced_at;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(synced_after_delivery.unix_timestamp() >= expires_unix + grace_secs + 300);

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
}
