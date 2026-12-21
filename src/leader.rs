const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

enum Ended {
    Stopped,
    Failed(String),
    Lost(database_runtime::lock::Lost),
}

pub(crate) async fn lead(
    outbox_database: database_runtime::Database,
    settlement_database: database_runtime::Database,
    lightning: std::sync::Arc<dyn serialmint::lightning::Lightning>,
    sessions: database_runtime::Sessions,
    outbox_addresses: Vec<serialmint::outbox::Address>,
    draining: stop::Draining,
    stop: stop::Stop,
) -> Result<(), stop::Error> {
    loop {
        let acquired = 'acquire: loop {
            let acquired = tokio::select! {
                biased;
                () = draining.begun() => break 'acquire std::ops::ControlFlow::Break(()),
                () = stop.closed() => return Ok(()),
                acquired = sessions.acquire(database_runtime::lock::Lock::Leader) => acquired,
            };
            match acquired {
                Ok(held) => break 'acquire std::ops::ControlFlow::Continue(held),
                Err(error) => {
                    let retry_seconds = RETRY_AFTER.as_secs();
                    tracing::warn!(%error, retry_seconds, "no wait for the leader's lock");
                },
            }
            tokio::select! {
                biased;
                () = draining.begun() => break 'acquire std::ops::ControlFlow::Break(()),
                () = stop.closed() => return Ok(()),
                () = tokio::time::sleep(RETRY_AFTER) => {},
            }
        };
        let std::ops::ControlFlow::Continue(mut held) = acquired else {
            assert!(draining.has_begun(), "the wait for the leader's lock ends at the drain alone");
            stop.closed().await;
            return Ok(());
        };
        tracing::info!("leading");

        let mut tasks = stop::Tasks::new();
        let quotes_database = outbox_database.clone();
        tasks.spawn("quotes gauge", |stop| async move {
            serialmint::quotes::gauge(quotes_database, stop).await;
            Ok(())
        });
        let gauge_database = outbox_database.clone();
        let gauge_addresses = outbox_addresses.clone();
        tasks.spawn("outbox gauge", |stop| async move {
            serialmint::outbox::gauge(gauge_database, gauge_addresses, stop).await;
            Ok(())
        });
        let term_settlement_database = settlement_database.clone();
        let term_lightning = std::sync::Arc::clone(&lightning);
        tasks.spawn("mint settlement", |stop| {
            serialmint::settlement::run(
                serialmint::settlement::Subscriber::new(),
                term_settlement_database,
                term_lightning,
                stop,
            )
        });
        let ended = tokio::select! {
            () = stop.closed() => Ended::Stopped,
            failure = tasks.failure() => Ended::Failed(failure.to_string()),
            lost = held.lost() => Ended::Lost(lost),
        };
        let waited =
            tasks.stop().wait(tokio::time::Instant::now() + crate::shutdown::LEADER_WAIT).await;
        let failures: Vec<String> = match waited {
            Ok(()) => {
                tracing::info!("the leader's tasks stopped, so its lock goes");
                Vec::new()
            },
            Err(failures) => {
                tracing::warn!("not every task of the leader's stopped well, and its lock goes");
                failures.iter().map(ToString::to_string).collect()
            },
        };
        drop(held);

        match ended {
            Ended::Stopped => {
                if failures.is_empty() {
                    return Ok(());
                }
                return Err(failures.join("; ").into());
            },
            Ended::Failed(failure) => {
                let errors: Vec<String> = std::iter::once(failure).chain(failures).collect();
                return Err(errors.join("; ").into());
            },
            Ended::Lost(lost) => {
                if !failures.is_empty() {
                    let errors: Vec<String> =
                        std::iter::once(lost.to_string()).chain(failures).collect();
                    return Err(errors.join("; ").into());
                }
                if stop.is_closed() {
                    tracing::warn!(error = %lost, "the leader's lock was lost");
                    return Ok(());
                }
                if draining.has_begun() {
                    tracing::warn!(error = %lost, "the leader's lock was lost");
                    stop.closed().await;
                    return Ok(());
                }
                let retry_seconds = RETRY_AFTER.as_secs();
                tracing::warn!(
                    error = %lost,
                    retry_seconds,
                    "the leader's lock was lost, and it tries again"
                );
                tokio::select! {
                    biased;
                    () = draining.begun() => {
                        stop.closed().await;
                        return Ok(());
                    },
                    () = stop.closed() => return Ok(()),
                    () = tokio::time::sleep(RETRY_AFTER) => {},
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    const CONNECTION_WAIT_MAX: database::WaitTimeout =
        database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

    const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

    async fn wait_for_subscribers(
        lightning: &serialmint::lightning::FakeLightning,
        expected: usize,
    ) {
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

    #[tokio::test]
    async fn only_the_leader_runs_the_settlement_subscriber_and_shutdown_stops_it_promptly() {
        use serialmint::lightning::Lightning as _;

        let test_database = database::testing::test_database().await;
        let (database, _close_pool) = database_runtime::Database::build(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "leader-test",
                std::num::NonZeroU16::new(6).unwrap(),
                CONNECTION_WAIT_MAX,
            ),
        );
        let (sessions_a, _close_a) = database_runtime::Sessions::new(test_database.database_url());
        let (sessions_b, _close_b) = database_runtime::Sessions::new(test_database.database_url());
        let lightning_a = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
        let lightning_b = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());

        let tasks_a = stop::Tasks::new();
        let (draining_a, drain_a) = stop::Draining::within(&tasks_a);
        let (stop_a, guard_a) = stop::new();
        let first_cloned = std::sync::Arc::clone(&lightning_a);
        let first_lightning: std::sync::Arc<dyn serialmint::lightning::Lightning> = first_cloned;
        let leader_a = tokio::spawn(crate::leader::lead(
            database.clone(),
            database.clone(),
            first_lightning,
            sessions_a,
            Vec::new(),
            draining_a,
            stop_a,
        ));
        wait_for_subscribers(&lightning_a, 1).await;

        let tasks_b = stop::Tasks::new();
        let (draining_b, drain_b) = stop::Draining::within(&tasks_b);
        let (stop_b, guard_b) = stop::new();
        let second_cloned = std::sync::Arc::clone(&lightning_b);
        let second_lightning: std::sync::Arc<dyn serialmint::lightning::Lightning> = second_cloned;
        let leader_b = tokio::spawn(crate::leader::lead(
            database.clone(),
            database.clone(),
            second_lightning,
            sessions_b,
            Vec::new(),
            draining_b,
            stop_b,
        ));
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert_eq!(lightning_b.subscriber_count(), 0);
        assert_eq!(lightning_b.subscribe_cursors(), Vec::<u64>::new());

        let pool = database.pool();
        let features::mint::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            features::mint::quote(&pool, database::queries::keysets::MintUnit::Sat, 21, None, None),
        )
        .await
        .unwrap() else {
            panic!("expected quoted outcome");
        };
        let serialmint::lightning::AddInvoiceOutcome::Created(created) = lightning_a
            .add_invoice(serialmint::lightning::InvoiceRequest {
                amount_satoshis: database::types::PositiveBigint::try_from(21).unwrap(),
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

        assert_eq!(lightning_a.settle(created.payment_hash), 1);
        let paid = tokio::time::timeout(WAIT_MAX, async {
            loop {
                let cursor =
                    database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
                        .await
                        .unwrap()
                        .settle_index;
                if cursor >= 1 {
                    return cursor;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(paid, 1);
        let found =
            database::within(database::Budget::of(1), features::mint::find_quote(&pool, quote_id))
                .await
                .unwrap();
        assert!(matches!(
            found,
            features::mint::FindQuoteOutcome::Found(quote)
                if matches!(*quote, database::queries::mint_quotes::MintQuote::Paid(_))
        ));

        let stopped_at = tokio::time::Instant::now();
        drop(drain_a);
        drop(guard_a);
        tokio::time::timeout(std::time::Duration::from_secs(2), leader_a)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(stopped_at.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(lightning_a.subscriber_count(), 0);
        drop(tasks_a.stop());

        wait_for_subscribers(&lightning_b, 1).await;
        assert_eq!(lightning_b.subscribe_cursors(), vec![1]);

        let stopped_at = tokio::time::Instant::now();
        drop(drain_b);
        drop(guard_b);
        tokio::time::timeout(std::time::Duration::from_secs(2), leader_b)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(stopped_at.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(lightning_b.subscriber_count(), 0);
        drop(tasks_b.stop());
    }

    async fn terminate_leader_lock_session(database_url: &str) {
        let (client, connection) =
            tokio_postgres::connect(database_url, tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        let row = client
            .query_one(
                "SELECT pg_terminate_backend(pid) FROM pg_locks
                 WHERE locktype = 'advisory' AND classid = 1396916550 AND objid = 2
                   AND objsubid = 1 AND granted
                   AND database = (
                     SELECT oid FROM pg_database WHERE datname = current_database()
                   )",
                &[],
            )
            .await
            .unwrap();
        assert!(row.get::<_, bool>(0));
    }

    #[tokio::test]
    async fn reacquires_leader_lock_and_restarts_settlement_after_session_loss() {
        let test_database = database::testing::test_database().await;
        let (database, _close_pool) = database_runtime::Database::build(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "leader-reacquire-test",
                std::num::NonZeroU16::new(6).unwrap(),
                CONNECTION_WAIT_MAX,
            ),
        );
        let (sessions, _close_sessions) =
            database_runtime::Sessions::new(test_database.database_url());
        let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
        let tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let (stop, guard) = stop::new();
        let cloned = std::sync::Arc::clone(&lightning);
        let trait_lightning: std::sync::Arc<dyn serialmint::lightning::Lightning> = cloned;
        let leader = tokio::spawn(crate::leader::lead(
            database.clone(),
            database,
            trait_lightning,
            sessions,
            Vec::new(),
            draining,
            stop,
        ));
        wait_for_subscribers(&lightning, 1).await;

        terminate_leader_lock_session(test_database.url()).await;
        wait_for_subscribers(&lightning, 0).await;
        assert!(!leader.is_finished(), "leader exited instead of re-acquiring the lock");

        wait_for_subscribers(&lightning, 1).await;
        assert!(
            lightning.subscribe_cursors().len() >= 2,
            "expected settlement subscription to restart: {:?}",
            lightning.subscribe_cursors(),
        );
        assert!(!leader.is_finished());

        let stopped_at = tokio::time::Instant::now();
        drop(drain);
        drop(guard);
        tokio::time::timeout(std::time::Duration::from_secs(2), leader)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(stopped_at.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(lightning.subscriber_count(), 0);
        drop(tasks.stop());
    }

    #[tokio::test]
    async fn exits_cleanly_without_reacquiring_when_lock_is_lost_during_drain() {
        let test_database = database::testing::test_database().await;
        let (database, _close_pool) = database_runtime::Database::build(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "leader-drain-loss-test",
                std::num::NonZeroU16::new(6).unwrap(),
                CONNECTION_WAIT_MAX,
            ),
        );
        let (sessions, _close_sessions) =
            database_runtime::Sessions::new(test_database.database_url());
        let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
        let tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let (stop, guard) = stop::new();
        let cloned = std::sync::Arc::clone(&lightning);
        let trait_lightning: std::sync::Arc<dyn serialmint::lightning::Lightning> = cloned;
        let leader = tokio::spawn(crate::leader::lead(
            database.clone(),
            database,
            trait_lightning,
            sessions,
            Vec::new(),
            draining,
            stop,
        ));
        wait_for_subscribers(&lightning, 1).await;

        drop(drain);
        terminate_leader_lock_session(test_database.url()).await;
        wait_for_subscribers(&lightning, 0).await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!leader.is_finished(), "leader exited before stop closed");

        let stopped_at = tokio::time::Instant::now();
        drop(guard);
        tokio::time::timeout(std::time::Duration::from_secs(2), leader)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(stopped_at.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(lightning.subscribe_cursors().len(), 1);
        assert_eq!(lightning.subscriber_count(), 0);
        drop(tasks.stop());
    }
}
