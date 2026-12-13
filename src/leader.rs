const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) async fn lead(
    samples_database: database_runtime::Database,
    outbox_database: database_runtime::Database,
    settlement_database: database_runtime::Database,
    lightning: std::sync::Arc<dyn cashu_mint::lightning::Lightning>,
    sessions: database_runtime::Sessions,
    outbox_addresses: Vec<cashu_mint::outbox::Address>,
    draining: stop::Draining,
    stop: stop::Stop,
) -> Result<(), stop::Error> {
    let acquired = 'acquire: loop {
        let acquired = tokio::select! {
            biased;
            () = draining.begun() => break 'acquire std::ops::ControlFlow::Break(()),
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
    tasks.spawn("samples gauge", |stop| async move {
        samples_gauge(samples_database, stop).await;
        Ok(())
    });
    tasks.spawn("outbox gauge", |stop| async move {
        cashu_mint::outbox::gauge(outbox_database, outbox_addresses, stop).await;
        Ok(())
    });
    tasks.spawn("mint settlement", |stop| {
        cashu_mint::settlement::run(
            cashu_mint::settlement::Subscriber::new(),
            settlement_database,
            lightning,
            stop,
        )
    });
    let cut_short = tokio::select! {
        () = stop.closed() => None,
        failure = tasks.failure() => Some(failure.to_string()),
        lost = held.lost() => Some(lost.to_string()),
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

    let errors: Vec<String> = cut_short.into_iter().chain(failures).collect();
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ").into()) }
}

async fn samples_gauge(database: database_runtime::Database, stop: stop::Stop) {
    let gauge = opentelemetry::global::meter(env!("CARGO_PKG_NAME"))
        .u64_gauge("cashu_mint.samples")
        .with_unit("{sample}")
        .with_description("The samples that the database holds, by state, from the leader alone")
        .build();
    loop {
        let read = database::within(
            database::Budget::of(1),
            database.read(async |connection| {
                database::queries::samples::count_by_state(connection).await
            }),
        );
        let counted = tokio::select! {
            () = stop.closed() => return,
            counted = read => counted,
        };
        match counted {
            Ok(database::queries::samples::Counts { active, archived }) => {
                gauge.record(active, &[opentelemetry::KeyValue::new("sample.state", "active")]);
                gauge.record(archived, &[opentelemetry::KeyValue::new("sample.state", "archived")]);
            },
            Err(error) => tracing::warn!(%error, "the samples weren't counted"),
        }
        tokio::select! {
            () = stop.closed() => return,
            () = tokio::time::sleep(telemetry::METRICS_INTERVAL) => {},
        }
    }
}

#[cfg(test)]
mod tests {
    const CONNECTION_WAIT_MAX: database::WaitTimeout =
        database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

    const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

    async fn wait_for_subscribers(
        lightning: &cashu_mint::lightning::FakeLightning,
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
        use cashu_mint::lightning::Lightning as _;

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
        let lightning_a = std::sync::Arc::new(cashu_mint::lightning::FakeLightning::new());
        let lightning_b = std::sync::Arc::new(cashu_mint::lightning::FakeLightning::new());

        let tasks_a = stop::Tasks::new();
        let (draining_a, drain_a) = stop::Draining::within(&tasks_a);
        let (stop_a, guard_a) = stop::new();
        let first_cloned = std::sync::Arc::clone(&lightning_a);
        let first_lightning: std::sync::Arc<dyn cashu_mint::lightning::Lightning> = first_cloned;
        let leader_a = tokio::spawn(crate::leader::lead(
            database.clone(),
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
        let second_lightning: std::sync::Arc<dyn cashu_mint::lightning::Lightning> = second_cloned;
        let leader_b = tokio::spawn(crate::leader::lead(
            database.clone(),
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
        let created = lightning_a
            .add_invoice(cashu_mint::lightning::InvoiceRequest {
                amount_satoshis: database::types::PositiveBigint::try_from(21).unwrap(),
                memo: None,
                expiry_seconds: database::types::PositiveBigint::try_from(600).unwrap(),
            })
            .await
            .unwrap();
        let recorded = database::within(
            database::Budget::of(1),
            features::mint::record_invoice(
                &pool,
                quote.quote_digest(),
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
                        .unwrap();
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
}
