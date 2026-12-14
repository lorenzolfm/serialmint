pub const PURGE_BATCH_ROWS_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(1000).unwrap();

pub const EXPIRE_QUOTES_BATCHES_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(25).unwrap();

pub const EXPIRE_ENROLMENTS: crate::cron::Cron = crate::cron::Cron::new(
    "expire-totp-enrolments",
    std::time::Duration::from_mins(1),
    std::time::Duration::from_secs(30),
    database::Budget::of(1),
    |context, _stop| {
        Box::pin(async move {
            let expired = features::admin_totp::expire_enrolments(&context.database.pool()).await?;
            tracing::info!(expired, "ended the TOTP enrolments past their life");
            Ok(crate::cron::JobEnd::Finished)
        })
    },
);

pub const EXPIRE_CHALLENGES: crate::cron::Cron = crate::cron::Cron::new(
    "expire-passkey-challenges",
    std::time::Duration::from_mins(1),
    std::time::Duration::from_secs(30),
    database::Budget::of(1),
    |context, _stop| {
        Box::pin(async move {
            let expired =
                features::admin_passkeys::expire_challenges(&context.database.pool()).await?;
            tracing::info!(expired, "deleted the passkey challenges past their life");
            Ok(crate::cron::JobEnd::Finished)
        })
    },
);

pub const SETTLE_MINT_INVOICES: crate::cron::Cron = crate::cron::Cron::new(
    "settle-mint-invoices",
    std::time::Duration::from_mins(1),
    std::time::Duration::from_secs(10),
    database::Budget::of(2),
    |context, stop| {
        Box::pin(async move {
            if stop.is_closed() {
                return Ok(crate::cron::JobEnd::Interrupted);
            }
            let outcome = settle_mint_invoices_once(&context).await?;
            match outcome.credited {
                0 => {
                    tracing::debug!(cursor = ?outcome.cursor, "checked settled mint invoices");
                },
                credited => {
                    tracing::info!(
                        credited,
                        cursor = ?outcome.cursor,
                        "settled mint invoices"
                    );
                },
            }
            Ok(crate::cron::JobEnd::Finished)
        })
    },
);

pub async fn settle_mint_invoices_once(
    context: &crate::cron::Context,
) -> Result<features::mint::PaidOutcome, crate::cron::Error> {
    let pool = context.database.pool();
    let snapshot = features::mint::read_cursor(&pool).await?;
    let sync = context.lightning.settled_invoices_after(snapshot.settle_index).await?;
    assert!(
        sync.invoices.len() <= features::mint::SETTLED_BATCH_MAX,
        "lightning backend returned {} settled invoices, exceeding SETTLED_BATCH_MAX",
        sync.invoices.len()
    );
    let synced_at = sync.caught_up.then_some(snapshot.read_at);
    let outcome = features::mint::paid(&pool, sync.invoices, synced_at).await?;
    if let Some(new_cursor) = outcome.cursor {
        assert!(new_cursor >= snapshot.settle_index, "lightning cursor moved backwards");
    }
    Ok(outcome)
}

const _: () = assert!(
    crate::lightning::SETTLED_SYNC_TIMEOUT_MAX.as_nanos()
        < SETTLE_MINT_INVOICES.timeout().get().as_nanos()
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct PendingMeltsChecked {
    pub settled: usize,
    pub failed: usize,
    pub still_pending: usize,
    pub end: crate::cron::JobEnd,
}

pub const SETTLE_PENDING_MELTS: crate::cron::Cron = crate::cron::Cron::new(
    "settle-pending-melts",
    std::time::Duration::from_secs(10),
    std::time::Duration::from_secs(30),
    database::Budget::of(1 + features::melt::PENDING_SETTLE_BATCH_MAX.get()),
    |context, stop| {
        Box::pin(async move {
            let checked =
                settle_pending_melts_once(&context, &stop, features::melt::PENDING_SETTLE_AGE)
                    .await?;
            match (checked.settled, checked.failed) {
                (0, 0) => {
                    tracing::debug!(still_pending = checked.still_pending, "checked pending melts");
                },
                (settled, failed) => {
                    tracing::info!(
                        settled,
                        failed,
                        still_pending = checked.still_pending,
                        "reconciled pending melts"
                    );
                },
            }
            Ok(checked.end)
        })
    },
);

pub async fn settle_pending_melts_once(
    context: &crate::cron::Context,
    stop: &stop::Stop,
    minimum_age: std::time::Duration,
) -> Result<PendingMeltsChecked, crate::cron::Error> {
    if stop.is_closed() {
        return Ok(PendingMeltsChecked {
            settled: 0,
            failed: 0,
            still_pending: 0,
            end: crate::cron::JobEnd::Interrupted,
        });
    }
    let pool = context.database.pool();
    let pending = features::melt::stale_pending_melts(
        &pool,
        minimum_age,
        features::melt::PENDING_SETTLE_BATCH_MAX,
    )
    .await?;
    let mut settled = 0_usize;
    let mut failed = 0_usize;
    let mut still_pending = 0_usize;
    for melt in pending {
        if stop.is_closed() {
            return Ok(PendingMeltsChecked {
                settled,
                failed,
                still_pending,
                end: crate::cron::JobEnd::Interrupted,
            });
        }
        match context.lightning.track_payment(melt.payment_hash).await {
            Ok(crate::lightning::PaymentState::Succeeded { preimage, fee_paid_satoshis }) => {
                match features::melt::settled(
                    &pool,
                    &context.mint_keys,
                    melt.quote_digest,
                    preimage,
                    fee_paid_satoshis,
                )
                .await?
                {
                    features::melt::SettleOutcome::Settled { .. } => settled += 1,
                    features::melt::SettleOutcome::PreimageMismatch => {
                        tracing::error!(
                            payment_hash = %melt.payment_hash.to_hex(),
                            "node returned mismatched preimage for pending melt"
                        );
                        still_pending += 1;
                    },
                    features::melt::SettleOutcome::AlreadySettled
                    | features::melt::SettleOutcome::NotPending
                    | features::melt::SettleOutcome::NotFound => {},
                }
            },
            Ok(crate::lightning::PaymentState::Failed { created_at }) => {
                if created_at.is_some_and(|at| at + time::Duration::seconds(5) < melt.pending_at) {
                    tracing::warn!(
                        payment_hash = %melt.payment_hash.to_hex(),
                        "node reported a failed payment older than pending_at; leaving melt pending"
                    );
                    still_pending += 1;
                } else {
                    match features::melt::reconcile_failed(
                        &pool,
                        melt.quote_digest,
                        melt.state_version,
                    )
                    .await?
                    {
                        features::melt::FailOutcome::Failed { .. } => failed += 1,
                        features::melt::FailOutcome::DispatchInProgress => still_pending += 1,
                        features::melt::FailOutcome::AlreadyPaid
                        | features::melt::FailOutcome::NotPending
                        | features::melt::FailOutcome::NotFound => {},
                    }
                }
            },
            Ok(
                crate::lightning::PaymentState::InFlight | crate::lightning::PaymentState::Unknown,
            ) => {
                still_pending += 1;
            },
            Err(error) => {
                tracing::warn!(
                    payment_hash = %melt.payment_hash.to_hex(),
                    error = %error,
                    "tracking pending melt failed; leaving melt pending"
                );
                still_pending += 1;
            },
        }
    }
    Ok(PendingMeltsChecked { settled, failed, still_pending, end: crate::cron::JobEnd::Finished })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct ExpiredQuotesDeleted {
    pub mint_quotes: u64,
    pub melt_quotes: u64,
    pub end: crate::cron::JobEnd,
}

pub const EXPIRE_QUOTES: crate::cron::Cron = crate::cron::Cron::new(
    "expire-quotes",
    std::time::Duration::from_hours(1),
    std::time::Duration::from_secs(60),
    database::Budget::of(EXPIRE_QUOTES_BATCHES_MAX.get() * 2),
    |context, stop| {
        Box::pin(async move {
            let deleted = expire_quotes_once(&context, &stop).await?;
            match (deleted.mint_quotes, deleted.melt_quotes) {
                (0, 0) => {
                    tracing::debug!("checked expired unpaid quotes");
                },
                (mint_quotes, melt_quotes) => {
                    tracing::info!(mint_quotes, melt_quotes, "deleted expired unpaid quotes");
                },
            }
            Ok(deleted.end)
        })
    },
);

pub async fn expire_quotes_once(
    context: &crate::cron::Context,
    stop: &stop::Stop,
) -> Result<ExpiredQuotesDeleted, crate::cron::Error> {
    let mint_batch = || {
        let pool = context.database.pool();
        let batch = PURGE_BATCH_ROWS_MAX;
        async move { features::mint::delete_expired_unpaid_batch(&pool, batch).await }
    };
    let mint_deleted = crate::cron::delete_in_batches(
        stop,
        PURGE_BATCH_ROWS_MAX,
        EXPIRE_QUOTES_BATCHES_MAX,
        mint_batch,
    )
    .await?;
    if mint_deleted.end == crate::cron::JobEnd::Interrupted {
        return Ok(ExpiredQuotesDeleted {
            mint_quotes: mint_deleted.rows,
            melt_quotes: 0,
            end: crate::cron::JobEnd::Interrupted,
        });
    }
    let melt_batch = || {
        context.database.write(async |connection| {
            let now = connection.now().get();
            database::queries::melt_quotes::delete_unpaid_expired_before(
                connection,
                now,
                PURGE_BATCH_ROWS_MAX,
            )
            .await
        })
    };
    let melt_deleted = crate::cron::delete_in_batches(
        stop,
        PURGE_BATCH_ROWS_MAX,
        EXPIRE_QUOTES_BATCHES_MAX,
        melt_batch,
    )
    .await?;
    Ok(ExpiredQuotesDeleted {
        mint_quotes: mint_deleted.rows,
        melt_quotes: melt_deleted.rows,
        end: melt_deleted.end,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct SolvencyChecked {
    pub total_outstanding_satoshis: u64,
    pub channel_balance_satoshis: u64,
    pub solvent: bool,
    pub end: crate::cron::JobEnd,
}

pub const CHECK_SOLVENCY: crate::cron::Cron = crate::cron::Cron::new(
    "check-solvency",
    std::time::Duration::from_mins(5),
    std::time::Duration::from_secs(30),
    database::Budget::of(1),
    |context, _stop| {
        Box::pin(async move {
            let checked = check_solvency_once(&context).await?;
            Ok(checked.end)
        })
    },
);

struct SolvencyMetrics {
    outstanding_satoshis: opentelemetry::metrics::Gauge<u64>,
    channel_balance_satoshis: opentelemetry::metrics::Gauge<u64>,
}

fn solvency_metrics() -> &'static SolvencyMetrics {
    static METRICS: std::sync::OnceLock<SolvencyMetrics> = std::sync::OnceLock::new();
    METRICS.get_or_init(|| {
        let meter = opentelemetry::global::meter(env!("CARGO_PKG_NAME"));
        SolvencyMetrics {
            outstanding_satoshis: meter
                .u64_gauge("serialmint.outstanding_satoshis")
                .with_unit("sat")
                .with_description("Outstanding ecash per keyset")
                .build(),
            channel_balance_satoshis: meter
                .u64_gauge("serialmint.channel_balance_satoshis")
                .with_unit("sat")
                .with_description("Local Lightning channel balance reported by LND")
                .build(),
        }
    })
}

pub async fn check_solvency_once(
    context: &crate::cron::Context,
) -> Result<SolvencyChecked, crate::cron::Error> {
    let pool = context.database.pool();
    let report = features::solvency::report(&pool).await?;
    let channel_balance_satoshis = context.lightning.channel_balance_satoshis().await?;

    let metrics = solvency_metrics();
    for keyset in &report.keysets {
        metrics.outstanding_satoshis.record(
            keyset.outstanding_satoshis,
            &[
                opentelemetry::KeyValue::new("keyset.id", keyset.keyset_id.to_hex()),
                opentelemetry::KeyValue::new("keyset.unit", keyset.unit.as_str()),
            ],
        );
    }
    metrics.channel_balance_satoshis.record(channel_balance_satoshis, &[]);

    for anomaly in &report.ledger_anomalies {
        tracing::error!(
            keyset_id = %anomaly.keyset_id.to_hex(),
            unit = anomaly.unit.as_str(),
            issued_satoshis = anomaly.issued_satoshis,
            spent_satoshis = anomaly.spent_satoshis,
            excess_spent_satoshis = anomaly.excess_spent_satoshis,
            "mint ledger anomaly detected: spent proofs exceed issued signatures"
        );
    }

    let solvent = report.ledger_anomalies.is_empty()
        && channel_balance_satoshis >= report.total_outstanding_satoshis;
    if solvent {
        tracing::debug!(
            total_outstanding_satoshis = report.total_outstanding_satoshis,
            channel_balance_satoshis,
            "mint solvency check passed"
        );
    } else {
        let deficit_satoshis =
            report.total_outstanding_satoshis.saturating_sub(channel_balance_satoshis);
        tracing::error!(
            total_outstanding_satoshis = report.total_outstanding_satoshis,
            channel_balance_satoshis,
            deficit_satoshis,
            ledger_anomalies = report.ledger_anomalies.len(),
            "mint insolvency detected: channel balance is below outstanding ecash"
        );
    }
    Ok(SolvencyChecked {
        total_outstanding_satoshis: report.total_outstanding_satoshis,
        channel_balance_satoshis,
        solvent,
        end: crate::cron::JobEnd::Finished,
    })
}

pub static CRONS: &[crate::cron::Cron] = &[
    EXPIRE_ENROLMENTS,
    EXPIRE_CHALLENGES,
    SETTLE_MINT_INVOICES,
    SETTLE_PENDING_MELTS,
    EXPIRE_QUOTES,
    CHECK_SOLVENCY,
];

#[cfg(test)]
mod tests {
    #[test]
    fn mint_and_melt_crons_match_their_schedule_contracts() {
        assert_eq!(crate::crons::SETTLE_MINT_INVOICES.key().get(), "settle-mint-invoices");
        assert_eq!(
            crate::crons::SETTLE_MINT_INVOICES.interval().get(),
            std::time::Duration::from_mins(1)
        );
        assert_eq!(
            crate::crons::SETTLE_MINT_INVOICES.timeout().get(),
            std::time::Duration::from_secs(10)
        );
        assert_eq!(crate::crons::SETTLE_PENDING_MELTS.key().get(), "settle-pending-melts");
        assert_eq!(
            crate::crons::SETTLE_PENDING_MELTS.interval().get(),
            std::time::Duration::from_secs(10)
        );
        assert_eq!(
            crate::crons::SETTLE_PENDING_MELTS.timeout().get(),
            std::time::Duration::from_secs(30)
        );
        assert_eq!(crate::crons::SETTLE_PENDING_MELTS.transactions(), database::Budget::of(51));
        assert_eq!(crate::crons::EXPIRE_QUOTES.key().get(), "expire-quotes");
        assert_eq!(
            crate::crons::EXPIRE_QUOTES.interval().get(),
            std::time::Duration::from_hours(1)
        );
        assert_eq!(crate::crons::EXPIRE_QUOTES.timeout().get(), std::time::Duration::from_secs(60));
        assert_eq!(crate::crons::EXPIRE_QUOTES.transactions(), database::Budget::of(50));
        assert_eq!(crate::crons::CHECK_SOLVENCY.key().get(), "check-solvency");
        assert_eq!(
            crate::crons::CHECK_SOLVENCY.interval().get(),
            std::time::Duration::from_mins(5)
        );
        assert_eq!(
            crate::crons::CHECK_SOLVENCY.timeout().get(),
            std::time::Duration::from_secs(30)
        );
        assert_eq!(crate::crons::CHECK_SOLVENCY.transactions(), database::Budget::of(1));
    }

    #[tokio::test]
    async fn quote_paid_just_after_expiry_survives_purge_and_unpaid_purges_once_past_grace() {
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
        let (database, _close) = database_runtime::Database::build_with_clock(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "crons-test",
                std::num::NonZeroU16::new(2).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
        lightning.set_now(Some(time::OffsetDateTime::from_unix_timestamp(START_UNIX).unwrap()));
        let cloned_lightning = std::sync::Arc::clone(&lightning);
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = cloned_lightning;
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
        };
        let (stop, _guard) = stop::new();

        let create_quote = async |amount: u64| {
            let features::mint::QuoteOutcome::Quoted { quote_id, quote } = database::within(
                database::Budget::of(1),
                features::mint::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    amount,
                    None,
                    None,
                ),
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
            (quote_id, created.payment_hash)
        };

        let (paid_quote_id, paid_hash) = create_quote(21).await;
        let (unpaid_quote_id, _unpaid_hash) = create_quote(42).await;

        let quote_life_secs = i64::try_from(features::mint::QUOTE_LIFE.as_secs()).unwrap();
        let grace_secs = i64::try_from(features::mint::QUOTE_PURGE_GRACE.as_secs()).unwrap();
        let expires_unix = START_UNIX + quote_life_secs;

        current.store(expires_unix + 5, std::sync::atomic::Ordering::SeqCst);
        let pre_sync = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap();
        assert_eq!((pre_sync.credited, pre_sync.unmatched, pre_sync.cursor), (0, 0, None));

        assert_eq!(lightning.settle(paid_hash), 1);

        current.store(expires_unix + 10, std::sync::atomic::Ordering::SeqCst);
        let purge_within_grace = database::within(
            database::Budget::of(crate::crons::EXPIRE_QUOTES_BATCHES_MAX.get() * 2),
            crate::crons::expire_quotes_once(&context, &stop),
        )
        .await
        .unwrap();
        assert_eq!(purge_within_grace.mint_quotes, 0);

        current.store(expires_unix + grace_secs + 300, std::sync::atomic::Ordering::SeqCst);
        let purge_with_stale_sync = database::within(
            database::Budget::of(crate::crons::EXPIRE_QUOTES_BATCHES_MAX.get() * 2),
            crate::crons::expire_quotes_once(&context, &stop),
        )
        .await
        .unwrap();
        assert_eq!(purge_with_stale_sync.mint_quotes, 0);

        let credited = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap();
        assert_eq!((credited.credited, credited.unmatched, credited.cursor), (1, 0, Some(1)));

        let found_paid = database::within(
            database::Budget::of(1),
            features::mint::find_quote(&pool, paid_quote_id),
        )
        .await
        .unwrap();
        assert!(matches!(
            found_paid,
            features::mint::FindQuoteOutcome::Found(quote)
                if matches!(*quote, database::queries::mint_quotes::MintQuote::Paid(_))
        ));

        let purge_after_sync = database::within(
            database::Budget::of(crate::crons::EXPIRE_QUOTES_BATCHES_MAX.get() * 2),
            crate::crons::expire_quotes_once(&context, &stop),
        )
        .await
        .unwrap();
        assert_eq!(purge_after_sync.mint_quotes, 1);

        assert!(matches!(
            database::within(
                database::Budget::of(1),
                features::mint::find_quote(&pool, unpaid_quote_id),
            )
            .await
            .unwrap(),
            features::mint::FindQuoteOutcome::NotFound
        ));
        assert!(matches!(
            database::within(
                database::Budget::of(1),
                features::mint::find_quote(&pool, paid_quote_id),
            )
            .await
            .unwrap(),
            features::mint::FindQuoteOutcome::Found(quote)
                if matches!(*quote, database::queries::mint_quotes::MintQuote::Paid(_))
        ));
    }

    #[tokio::test]
    async fn partial_settle_backlog_does_not_advance_sync_watermark_for_purge() {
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
        let (database, _close) = database_runtime::Database::build_with_clock(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "crons-backlog-test",
                std::num::NonZeroU16::new(2).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
        let cloned_lightning = std::sync::Arc::clone(&lightning);
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = cloned_lightning;
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
        };
        let (stop, _guard) = stop::new();

        let features::mint::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            features::mint::quote(&pool, database::queries::keysets::MintUnit::Sat, 21, None, None),
        )
        .await
        .unwrap() else {
            panic!("expected quoted outcome");
        };

        for index in 1_u64..=u64::try_from(features::mint::SETTLED_BATCH_MAX + 5).unwrap() {
            let mut hash_bytes = [0_u8; 32];
            hash_bytes[24..32].copy_from_slice(&index.to_be_bytes());
            let _ = lightning.settle_with_amount(
                database::queries::mint_quotes::PaymentHash::new(hash_bytes),
                0,
            );
        }

        let past_grace = START_UNIX
            + i64::try_from(
                features::mint::QUOTE_LIFE.as_secs() + features::mint::QUOTE_PURGE_GRACE.as_secs(),
            )
            .unwrap()
            + 60;
        current.store(past_grace, std::sync::atomic::Ordering::SeqCst);

        let first = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap();
        assert_eq!(first.cursor, Some(u64::try_from(features::mint::SETTLED_BATCH_MAX).unwrap()));

        let blocked_purge = database::within(
            database::Budget::of(crate::crons::EXPIRE_QUOTES_BATCHES_MAX.get() * 2),
            crate::crons::expire_quotes_once(&context, &stop),
        )
        .await
        .unwrap();
        assert_eq!(blocked_purge.mint_quotes, 0);

        let second = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap();
        assert_eq!(
            second.cursor,
            Some(u64::try_from(features::mint::SETTLED_BATCH_MAX + 5).unwrap())
        );

        let allowed_purge = database::within(
            database::Budget::of(crate::crons::EXPIRE_QUOTES_BATCHES_MAX.get() * 2),
            crate::crons::expire_quotes_once(&context, &stop),
        )
        .await
        .unwrap();
        assert_eq!(allowed_purge.mint_quotes, 1);
        assert!(matches!(
            database::within(database::Budget::of(1), features::mint::find_quote(&pool, quote_id))
                .await
                .unwrap(),
            features::mint::FindQuoteOutcome::NotFound
        ));
    }
}
