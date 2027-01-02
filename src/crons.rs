pub const PURGE_BATCH_ROWS_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(1000).unwrap();

pub const EXPIRE_QUOTES_BATCHES_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(25).unwrap();

pub const PRUNE_EXPIRED_OUTBOX_BATCHES_MAX: std::num::NonZeroU16 =
    std::num::NonZeroU16::new(25).unwrap();

pub const EXPIRED_OUTBOX_RETENTION: time::Duration = time::Duration::hours(24);

const _: () = assert!(EXPIRED_OUTBOX_RETENTION.is_positive());

pub const EXPIRE_ENROLMENTS: crate::cron::Cron = crate::cron::Cron::new(
    "expire-totp-enrolments",
    std::time::Duration::from_mins(1),
    std::time::Duration::from_secs(30),
    true,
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
    true,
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
    true,
    database::Budget::of(2),
    |context, stop| {
        Box::pin(async move {
            if stop.is_closed() {
                return Ok(crate::cron::JobEnd::Interrupted);
            }
            let outcome = match settle_mint_invoices_once(&context).await? {
                MintInvoicesSettled::Fresh { cursor, synced_at } => {
                    tracing::debug!(
                        cursor,
                        %synced_at,
                        "skipped the LND settlement poll while the sync watermark is fresh"
                    );
                    return Ok(crate::cron::JobEnd::Finished);
                },
                MintInvoicesSettled::Reconciled(outcome) => outcome,
            };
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

pub const SETTLE_SYNC_FRESH_MAX: std::time::Duration = std::time::Duration::from_secs(55);

pub const SETTLE_FULL_RECONCILE_INTERVAL: std::time::Duration = std::time::Duration::from_mins(15);

const _: () = assert!(!SETTLE_SYNC_FRESH_MAX.is_zero());
const _: () =
    assert!(crate::settlement::SYNC_HEARTBEAT.as_nanos() < SETTLE_SYNC_FRESH_MAX.as_nanos());
const _: () = assert!(
    SETTLE_SYNC_FRESH_MAX.as_nanos() < SETTLE_MINT_INVOICES.interval().get().as_nanos(),
    "a poll's own watermark is stale by the next slot, so a dead subscriber skips no poll after it"
);
const _: () = assert!(
    SETTLE_MINT_INVOICES.interval().get().as_secs() < SETTLE_FULL_RECONCILE_INTERVAL.as_secs()
);
const _: () = assert!(
    features::mint::QUOTE_PURGE_GRACE.as_nanos()
        > SETTLE_FULL_RECONCILE_INTERVAL.as_nanos()
            + SETTLE_MINT_INVOICES.interval().get().as_nanos()
            + SETTLE_MINT_INVOICES.timeout().get().as_nanos(),
    "a full reconcile runs between a quote's expiry and its purge, even if the stream stalls"
);
const _: () = assert!(
    SETTLE_FULL_RECONCILE_INTERVAL
        .as_secs()
        .is_multiple_of(SETTLE_MINT_INVOICES.interval().get().as_secs())
);

fn settlement_sync_is_fresh(
    read_at: time::OffsetDateTime,
    synced_at: time::OffsetDateTime,
) -> bool {
    (read_at - synced_at).unsigned_abs() <= SETTLE_SYNC_FRESH_MAX
}

fn is_full_reconcile_slot(read_at: time::OffsetDateTime) -> bool {
    let window_secs = i64::try_from(SETTLE_FULL_RECONCILE_INTERVAL.as_secs())
        .unwrap_or_else(|_| unreachable!("SETTLE_FULL_RECONCILE_INTERVAL fits in i64"));
    let slot_secs = i64::try_from(SETTLE_MINT_INVOICES.interval().get().as_secs())
        .unwrap_or_else(|_| unreachable!("SETTLE_MINT_INVOICES interval fits in i64"));
    read_at.unix_timestamp().rem_euclid(window_secs) < slot_secs
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum MintInvoicesSettled {
    Fresh { cursor: u64, synced_at: time::OffsetDateTime },
    Reconciled(features::mint::PaidOutcome),
}

pub async fn settle_mint_invoices_once(
    context: &crate::cron::Context,
) -> Result<MintInvoicesSettled, crate::cron::Error> {
    let pool = context.database.pool();
    let snapshot = features::mint::read_cursor(&pool).await?;
    if let Some(synced_at) = snapshot.synced_at
        && settlement_sync_is_fresh(snapshot.read_at, synced_at)
        && !is_full_reconcile_slot(snapshot.read_at)
    {
        return Ok(MintInvoicesSettled::Fresh { cursor: snapshot.settle_index, synced_at });
    }
    let outcome = reconcile_mint_invoices_from(&pool, &context.lightning, snapshot).await?;
    Ok(MintInvoicesSettled::Reconciled(outcome))
}

#[cfg(feature = "testing")]
pub async fn reconcile_mint_invoices_once(
    context: &crate::cron::Context,
) -> Result<features::mint::PaidOutcome, crate::cron::Error> {
    let pool = context.database.pool();
    let snapshot = features::mint::read_cursor(&pool).await?;
    reconcile_mint_invoices_from(&pool, &context.lightning, snapshot).await
}

async fn reconcile_mint_invoices_from(
    pool: &database::Pool,
    lightning: &std::sync::Arc<dyn crate::lightning::Lightning>,
    snapshot: features::mint::CursorSnapshot,
) -> Result<features::mint::PaidOutcome, crate::cron::Error> {
    let sync = lightning.settled_invoices_after(snapshot.settle_index).await?;
    assert!(
        sync.invoices.len() <= features::mint::SETTLED_BATCH_MAX,
        "lightning backend returned {} settled invoices, exceeding SETTLED_BATCH_MAX",
        sync.invoices.len()
    );
    let synced_at = sync.caught_up.then_some(snapshot.read_at);
    let outcome = features::mint::paid(pool, sync.invoices, synced_at).await?;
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

pub const PENDING_TRACK_CONCURRENCY_MAX: std::num::NonZeroU16 =
    std::num::NonZeroU16::new(16).unwrap();

#[derive(Debug)]
pub struct PendingMeltsCursor(
    std::sync::Mutex<Option<database::queries::melt_quotes::PendingMeltCursor>>,
);

impl PendingMeltsCursor {
    #[must_use]
    pub const fn starting_after(
        after: Option<database::queries::melt_quotes::PendingMeltCursor>,
    ) -> Self {
        Self(std::sync::Mutex::new(after))
    }

    #[must_use]
    pub fn load(&self) -> Option<database::queries::melt_quotes::PendingMeltCursor> {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn store(&self, after: Option<database::queries::melt_quotes::PendingMeltCursor>) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = after;
    }
}

static PENDING_MELTS_CURSOR: PendingMeltsCursor = PendingMeltsCursor::starting_after(None);

pub const SETTLE_PENDING_MELTS: crate::cron::Cron = crate::cron::Cron::new(
    "settle-pending-melts",
    std::time::Duration::from_secs(10),
    std::time::Duration::from_secs(30),
    true,
    database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
    |context, stop| {
        Box::pin(async move {
            let checked = settle_pending_melts_once(
                &context,
                &stop,
                features::melt::PENDING_SETTLE_AGE,
                &PENDING_MELTS_CURSOR,
            )
            .await?;
            let has_more = PENDING_MELTS_CURSOR.load().is_some();
            match (checked.settled, checked.failed, has_more) {
                (0, 0, false) => {
                    tracing::debug!(
                        still_pending = checked.still_pending,
                        has_more,
                        "checked pending melts"
                    );
                },
                (0, 0, true) => {
                    tracing::warn!(
                        still_pending = checked.still_pending,
                        has_more,
                        "checked pending melts; continuing to next page"
                    );
                },
                (settled, failed, _) => {
                    tracing::info!(
                        settled,
                        failed,
                        still_pending = checked.still_pending,
                        has_more,
                        "reconciled pending melts"
                    );
                },
            }
            Ok(checked.end)
        })
    },
);

const _: () =
    assert!(PENDING_TRACK_CONCURRENCY_MAX.get() <= features::melt::PENDING_SETTLE_BATCH_MAX.get());
const _: () = {
    let waves = features::melt::PENDING_SETTLE_BATCH_MAX
        .get()
        .div_ceil(PENDING_TRACK_CONCURRENCY_MAX.get());
    let [low, high] = waves.to_le_bytes();
    let Some(total) = crate::lightning::TRACK_PAYMENT_TIMEOUT_MAX
        .checked_mul(u32::from_le_bytes([low, high, 0, 0]))
    else {
        panic!("pending melt tracking timeout overflowed");
    };
    assert!(total.as_nanos() < SETTLE_PENDING_MELTS.timeout().get().as_nanos());
};

fn settle_pending_melts_spawn(
    in_flight: &mut tokio::task::JoinSet<(
        features::melt::PendingMelt,
        Result<crate::lightning::PaymentState, crate::lightning::LightningError>,
    )>,
    lightning: &std::sync::Arc<dyn crate::lightning::Lightning>,
    melt: features::melt::PendingMelt,
) {
    use tracing::Instrument as _;

    assert!(in_flight.len() < usize::from(PENDING_TRACK_CONCURRENCY_MAX.get()));
    let lightning = std::sync::Arc::clone(lightning);
    let span = tracing::Span::current();
    in_flight.spawn(
        async move {
            let tracked = lightning.track_payment(melt.quote.payment_hash()).await;
            (melt, tracked)
        }
        .instrument(span),
    );
    assert!(in_flight.len() <= usize::from(PENDING_TRACK_CONCURRENCY_MAX.get()));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReconcileFailure {
    ConfirmedFailed { created_at: time::OffsetDateTime },
    DeadOutboxNotFound,
}

pub async fn settle_pending_melts_once(
    context: &crate::cron::Context,
    stop: &stop::Stop,
    minimum_age: std::time::Duration,
    cursor: &PendingMeltsCursor,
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
    let after = cursor.load();
    let features::melt::PendingMeltsPage { melts, next_after } =
        features::melt::stale_pending_melts(
            &pool,
            minimum_age,
            after,
            features::melt::PENDING_SETTLE_BATCH_MAX,
        )
        .await?;
    let pending_count = melts.len();
    assert!(pending_count <= usize::from(features::melt::PENDING_SETTLE_BATCH_MAX.get()));
    if next_after.is_some() {
        assert_eq!(pending_count, usize::from(features::melt::PENDING_SETTLE_BATCH_MAX.get()));
        assert_ne!(next_after, after, "a page that has more moves the cursor");
    }
    if stop.is_closed() {
        return Ok(PendingMeltsChecked {
            settled: 0,
            failed: 0,
            still_pending: 0,
            end: crate::cron::JobEnd::Interrupted,
        });
    }
    cursor.store(next_after);
    let mut pending = melts.into_iter();
    let mut in_flight = tokio::task::JoinSet::new();
    for melt in pending.by_ref().take(usize::from(PENDING_TRACK_CONCURRENCY_MAX.get())) {
        settle_pending_melts_spawn(&mut in_flight, &context.lightning, melt);
    }
    let mut settled = 0_usize;
    let mut failed = 0_usize;
    let mut still_pending = 0_usize;
    for _ in 0..pending_count {
        assert!(stop.is_closed() || !in_flight.is_empty());
        assert!(in_flight.len() <= usize::from(PENDING_TRACK_CONCURRENCY_MAX.get()));
        let joined = tokio::select! {
            biased;
            () = stop.closed() => {
                in_flight.shutdown().await;
                cursor.store(after);
                return Ok(PendingMeltsChecked {
                    settled,
                    failed,
                    still_pending,
                    end: crate::cron::JobEnd::Interrupted,
                });
            },
            joined = in_flight.join_next() => joined,
        };
        let Some(joined) = joined else {
            unreachable!("in_flight was non-empty before join_next");
        };
        let (melt, tracked) = match joined.map_err(tokio::task::JoinError::try_into_panic) {
            Ok(outcome) => outcome,
            Err(Ok(panicked)) => std::panic::resume_unwind(panicked),
            Err(Err(cancelled)) => {
                unreachable!("pending melt tracking task cancelled: {cancelled}")
            },
        };
        if !stop.is_closed()
            && let Some(next_melt) = pending.next()
        {
            settle_pending_melts_spawn(&mut in_flight, &context.lightning, next_melt);
        }
        let quote = &melt.quote;
        let reconcile = match (tracked, melt.outbox_state) {
            (Ok(crate::lightning::PaymentState::Succeeded { preimage, fee_paid_satoshis }), _) => {
                match features::melt::settled(
                    &pool,
                    &context.mint_keys,
                    quote.quote_digest(),
                    preimage,
                    fee_paid_satoshis,
                )
                .await?
                {
                    features::melt::SettleOutcome::Settled { .. } => settled += 1,
                    features::melt::SettleOutcome::PreimageMismatch => {
                        tracing::error!(
                            payment_hash = %quote.payment_hash().to_hex(),
                            "node returned mismatched preimage for pending melt"
                        );
                        still_pending += 1;
                    },
                    features::melt::SettleOutcome::AlreadySettled
                    | features::melt::SettleOutcome::NotPending
                    | features::melt::SettleOutcome::NotFound => {},
                }
                None
            },
            (Ok(crate::lightning::PaymentState::Failed { created_at }), _) => {
                match crate::lightning::classify_failed_payment(created_at, quote.pending_at()) {
                    crate::lightning::FailedPaymentOrigin::CurrentAttempt { created_at } => {
                        Some(ReconcileFailure::ConfirmedFailed { created_at })
                    },
                    crate::lightning::FailedPaymentOrigin::PredatesAttempt { created_at } => {
                        tracing::warn!(
                            payment_hash = %quote.payment_hash().to_hex(),
                            created_at = %created_at,
                            pending_at = %quote.pending_at(),
                            "node reported a failed payment older than pending_at; \
                             leaving melt pending"
                        );
                        still_pending += 1;
                        None
                    },
                    crate::lightning::FailedPaymentOrigin::MissingTimestamp => {
                        tracing::warn!(
                            payment_hash = %quote.payment_hash().to_hex(),
                            "node reported a failed payment with no creation time; \
                             leaving melt pending"
                        );
                        still_pending += 1;
                        None
                    },
                }
            },
            (
                Ok(crate::lightning::PaymentState::NotFound),
                database::queries::outbox::MessageState::Dead { .. },
            ) => Some(ReconcileFailure::DeadOutboxNotFound),
            (
                Ok(
                    crate::lightning::PaymentState::InFlight
                    | crate::lightning::PaymentState::NotFound,
                ),
                _,
            ) => {
                still_pending += 1;
                None
            },
            (Err(error), _) => {
                tracing::warn!(
                    payment_hash = %quote.payment_hash().to_hex(),
                    error = %error,
                    "tracking pending melt failed; leaving melt pending"
                );
                still_pending += 1;
                None
            },
        };
        if let Some(reason) = reconcile {
            match reason {
                ReconcileFailure::ConfirmedFailed { created_at } => {
                    assert!(
                        created_at >= quote.pending_at(),
                        "confirmed melt failure must not predate pending_at"
                    );
                },
                ReconcileFailure::DeadOutboxNotFound => {
                    assert!(
                        matches!(
                            melt.outbox_state,
                            database::queries::outbox::MessageState::Dead { .. }
                        ),
                        "unknown payment unlock requires a dead outbox message"
                    );
                },
            }
            match features::melt::reconcile_failed(&pool, &melt).await? {
                features::melt::FailOutcome::Failed { .. } => {
                    if matches!(reason, ReconcileFailure::DeadOutboxNotFound) {
                        tracing::warn!(
                            payment_hash = %quote.payment_hash().to_hex(),
                            reason = "dead_outbox_unknown_payment",
                            "unlocked pending melt after outbox died and LND found no payment"
                        );
                    }
                    failed += 1;
                },
                features::melt::FailOutcome::DispatchInProgress
                | features::melt::FailOutcome::DispatchChanged => still_pending += 1,
                features::melt::FailOutcome::AlreadyPaid
                | features::melt::FailOutcome::NotPending
                | features::melt::FailOutcome::NotFound => {},
            }
        }
    }
    assert!(in_flight.is_empty());
    assert!(pending.next().is_none());
    assert!(settled + failed + still_pending <= pending_count);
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
    std::time::Duration::from_mins(1),
    true,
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

pub const PRUNE_EXPIRED_OUTBOX: crate::cron::Cron = crate::cron::Cron::new(
    "prune-expired-outbox",
    std::time::Duration::from_hours(1),
    std::time::Duration::from_mins(1),
    true,
    database::Budget::of(PRUNE_EXPIRED_OUTBOX_BATCHES_MAX.get()),
    |context, stop| {
        Box::pin(async move {
            let deleted = prune_expired_outbox_once(&context, &stop).await?;
            match deleted.rows {
                0 => {
                    tracing::debug!("checked expired outbox messages");
                },
                rows => {
                    tracing::info!(rows, "pruned expired outbox messages");
                },
            }
            Ok(deleted.end)
        })
    },
);

pub async fn prune_expired_outbox_once(
    context: &crate::cron::Context,
    stop: &stop::Stop,
) -> Result<crate::cron::Deleted, crate::cron::Error> {
    let batch = || {
        context.database.write(async |connection| {
            let now = connection.now().get();
            let cutoff = now - EXPIRED_OUTBOX_RETENTION;
            assert!(cutoff < now, "expired outbox cutoff {cutoff} is not before {now}");
            database::queries::outbox::delete_expired_before(
                connection,
                cutoff,
                PURGE_BATCH_ROWS_MAX,
            )
            .await
        })
    };
    Ok(crate::cron::delete_in_batches(
        stop,
        PURGE_BATCH_ROWS_MAX,
        PRUNE_EXPIRED_OUTBOX_BATCHES_MAX,
        batch,
    )
    .await?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct SolvencyChecked {
    pub total_outstanding_satoshis: u64,
    pub total_liabilities_satoshis: u64,
    pub channel_balance_satoshis: u64,
    pub channel_limbo_satoshis: u64,
    pub total_reserves_satoshis: u64,
    pub deficit_satoshis: u64,
    pub uncovered_deficit_satoshis: u64,
    pub ledger_anomalies: u64,
    pub solvent: bool,
    pub end: crate::cron::JobEnd,
}

pub const CHECK_SOLVENCY: crate::cron::Cron = crate::cron::Cron::new(
    "check-solvency",
    std::time::Duration::from_mins(5),
    std::time::Duration::from_secs(30),
    true,
    database::Budget::of(1),
    |context, _stop| {
        Box::pin(async move {
            let checked = check_solvency_once(&context).await?;
            if !checked.solvent {
                return Err(format!(
                    "mint is insolvent: deficit_satoshis={}, ledger_anomalies={}, \
                     uncovered_deficit_satoshis={}",
                    checked.deficit_satoshis,
                    checked.ledger_anomalies,
                    checked.uncovered_deficit_satoshis,
                )
                .into());
            }
            assert_eq!(checked.uncovered_deficit_satoshis, 0);
            assert_eq!(checked.ledger_anomalies, 0);
            Ok(checked.end)
        })
    },
);

struct SolvencyMetrics {
    outstanding: opentelemetry::metrics::Gauge<u64>,
    total_liabilities: opentelemetry::metrics::Gauge<u64>,
    channel_balance: opentelemetry::metrics::Gauge<u64>,
    channel_limbo: opentelemetry::metrics::Gauge<u64>,
    total_reserves: opentelemetry::metrics::Gauge<u64>,
    deficit: opentelemetry::metrics::Gauge<u64>,
    uncovered_deficit: opentelemetry::metrics::Gauge<u64>,
    ledger_anomalies: opentelemetry::metrics::Gauge<u64>,
    solvent: opentelemetry::metrics::Gauge<u64>,
    reserve_check_errors: opentelemetry::metrics::Counter<u64>,
    paying_account_balance: opentelemetry::metrics::Gauge<u64>,
    paying_account_check_errors: opentelemetry::metrics::Counter<u64>,
    liabilities_max: opentelemetry::metrics::Gauge<u64>,
}

impl SolvencyMetrics {
    fn new(meter: &opentelemetry::metrics::Meter) -> Self {
        Self {
            outstanding: meter
                .u64_gauge("serialmint.outstanding_satoshis")
                .with_unit("sat")
                .with_description("Outstanding ecash per keyset")
                .build(),
            total_liabilities: meter
                .u64_gauge("serialmint.total_liabilities_satoshis")
                .with_unit("sat")
                .with_description("Total mint liabilities including quotes")
                .build(),
            channel_balance: meter
                .u64_gauge("serialmint.channel_balance_satoshis")
                .with_unit("sat")
                .with_description("Local Lightning channel balance reported by LND")
                .build(),
            channel_limbo: meter
                .u64_gauge("serialmint.channel_limbo_satoshis")
                .with_unit("sat")
                .with_description("Timelocked closing channel balance reported by LND")
                .build(),
            total_reserves: meter
                .u64_gauge("serialmint.total_reserves_satoshis")
                .with_unit("sat")
                .with_description("Local channel and confirmed on-chain reserves")
                .build(),
            deficit: meter
                .u64_gauge("serialmint.solvency.deficit_satoshis")
                .with_unit("sat")
                .with_description("Shortfall of liquid reserves below total mint liabilities")
                .build(),
            uncovered_deficit: meter
                .u64_gauge("serialmint.solvency.uncovered_deficit_satoshis")
                .with_unit("sat")
                .with_description(
                    "Shortfall of liquid and limbo reserves below total mint liabilities",
                )
                .build(),
            ledger_anomalies: meter
                .u64_gauge("serialmint.solvency.ledger_anomalies")
                .with_unit("{keyset}")
                .with_description("Keysets where spent proofs exceed issued signatures")
                .build(),
            solvent: meter
                .u64_gauge("serialmint.solvency.solvent")
                .with_unit("{state}")
                .with_description("Whether the mint is solvent (1) or insolvent (0)")
                .build(),
            reserve_check_errors: meter
                .u64_counter("serialmint.solvency.reserve_check_errors")
                .with_unit("{error}")
                .with_description("Failed LND reserve balance checks during solvency cron")
                .build(),
            paying_account_balance: meter
                .u64_gauge("serialmint.paying_account.balance_satoshis")
                .with_unit("sat")
                .with_description("Remaining paying account balance reported by litd")
                .build(),
            paying_account_check_errors: meter
                .u64_counter("serialmint.paying_account.check_errors")
                .with_unit("{error}")
                .with_description("Failed paying account balance checks during solvency cron")
                .build(),
            liabilities_max: meter
                .u64_gauge("serialmint.liabilities_max_satoshis")
                .with_unit("sat")
                .with_description("Configured MINT_LIABILITIES_MAX cap")
                .build(),
        }
    }
}

fn solvency_metrics() -> &'static SolvencyMetrics {
    static METRICS: std::sync::LazyLock<SolvencyMetrics> = std::sync::LazyLock::new(|| {
        let meter = opentelemetry::global::meter(env!("CARGO_PKG_NAME"));
        SolvencyMetrics::new(&meter)
    });
    &METRICS
}

pub async fn check_solvency_once(
    context: &crate::cron::Context,
) -> Result<SolvencyChecked, crate::cron::Error> {
    check_solvency_once_with_metrics(context, solvency_metrics()).await
}

async fn check_solvency_once_with_metrics(
    context: &crate::cron::Context,
    metrics: &SolvencyMetrics,
) -> Result<SolvencyChecked, crate::cron::Error> {
    let pool = context.database.pool();
    let (report, balances, paying_account) = tokio::join!(
        features::solvency::report(&pool),
        context.lightning.reserve_balances(),
        features::solvency::paying_account_status(context.paying_account.as_deref()),
    );
    let report = report?;

    match paying_account {
        features::solvency::PayingAccountStatus::Available { satoshis } => {
            metrics.paying_account_balance.record(satoshis, &[]);
        },
        features::solvency::PayingAccountStatus::Unavailable => {
            metrics.paying_account_check_errors.add(1, &[]);
        },
        features::solvency::PayingAccountStatus::Unset => {},
    }
    if let Some(liabilities_max) = context.mint_limits.liabilities_max() {
        metrics.liabilities_max.record(liabilities_max.get(), &[]);
    }

    let ledger_anomalies = u64::try_from(report.ledger_anomalies.len())
        .unwrap_or_else(|_| unreachable!("ledger anomalies count fits in u64"));
    metrics.ledger_anomalies.record(ledger_anomalies, &[]);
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

    let evaluated = balances.and_then(|balances| report.evaluate(balances));
    let evaluation = evaluated.inspect_err(|error| {
        let reason = match error {
            features::solvency::ReserveBalanceError::Unavailable(_) => "unavailable",
            features::solvency::ReserveBalanceError::WalletUnavailable {
                channel_local_satoshis,
                ..
            } => {
                metrics.channel_balance.record(*channel_local_satoshis, &[]);
                "wallet_unavailable"
            },
        };
        metrics.reserve_check_errors.add(1, &[opentelemetry::KeyValue::new("reason", reason)]);
    })?;

    let reserves = evaluation.reserves();
    let total_reserves_satoshis = evaluation.total_reserves_satoshis();
    let deficit_satoshis = evaluation.deficit_satoshis();
    let uncovered_deficit_satoshis = evaluation.uncovered_deficit_satoshis();
    let solvent = evaluation.is_solvent();
    assert!(uncovered_deficit_satoshis <= deficit_satoshis);

    for keyset in &report.keysets {
        metrics.outstanding.record(
            keyset.outstanding_satoshis,
            &[
                opentelemetry::KeyValue::new("keyset.id", keyset.keyset_id.to_hex()),
                opentelemetry::KeyValue::new("keyset.unit", keyset.unit.as_str()),
            ],
        );
    }
    metrics.total_liabilities.record(report.total_liabilities_satoshis, &[]);
    metrics.channel_balance.record(reserves.channel_local_satoshis, &[]);
    metrics.channel_limbo.record(reserves.channel_limbo_satoshis, &[]);
    metrics.total_reserves.record(total_reserves_satoshis, &[]);
    metrics.deficit.record(deficit_satoshis, &[]);
    metrics.uncovered_deficit.record(uncovered_deficit_satoshis, &[]);
    metrics.solvent.record(u64::from(solvent), &[]);

    macro_rules! log_solvency {
        ($level:ident, $report:expr, $evaluation:expr, $($rest:tt)+) => {{
            let report: &features::solvency::SolvencyReport = &$report;
            let evaluation: &features::solvency::SolvencyEvaluation = &$evaluation;
            tracing::event!(
                tracing::Level::$level,
                total_outstanding_satoshis = report.total_outstanding_satoshis,
                paid_unminted_satoshis = report.paid_unminted_satoshis,
                pending_melt_amount_satoshis = report.pending_melt_amount_satoshis,
                pending_melt_fee_reserve_satoshis = report.pending_melt_fee_reserve_satoshis,
                total_liabilities_satoshis = report.total_liabilities_satoshis,
                total_reserves_satoshis = evaluation.total_reserves_satoshis(),
                channel_limbo_satoshis = evaluation.reserves().channel_limbo_satoshis,
                $($rest)+
            );
        }};
    }

    match evaluation.status() {
        features::solvency::SolvencyStatus::LimboCovered { deficit_satoshis } => {
            log_solvency!(
                WARN,
                report,
                evaluation,
                deficit_satoshis = deficit_satoshis.get(),
                uncovered_deficit_satoshis = 0_u64,
                "mint liquid reserves below liabilities, covered by channel limbo balance"
            );
        },
        features::solvency::SolvencyStatus::Solvent => {
            log_solvency!(DEBUG, report, evaluation, "mint solvency check passed");
        },
        features::solvency::SolvencyStatus::Insolvent {
            deficit_satoshis,
            uncovered_deficit_satoshis,
        } => {
            log_solvency!(
                ERROR,
                report,
                evaluation,
                deficit_satoshis,
                uncovered_deficit_satoshis,
                ledger_anomalies,
                "mint solvency check failed"
            );
        },
    }
    Ok(SolvencyChecked {
        total_outstanding_satoshis: report.total_outstanding_satoshis,
        total_liabilities_satoshis: report.total_liabilities_satoshis,
        channel_balance_satoshis: reserves.channel_local_satoshis,
        channel_limbo_satoshis: reserves.channel_limbo_satoshis,
        total_reserves_satoshis,
        deficit_satoshis,
        uncovered_deficit_satoshis,
        ledger_anomalies,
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
    PRUNE_EXPIRED_OUTBOX,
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
        assert_eq!(crate::crons::SETTLE_PENDING_MELTS.transactions(), database::Budget::of(101));
        assert_eq!(crate::crons::EXPIRE_QUOTES.key().get(), "expire-quotes");
        assert_eq!(
            crate::crons::EXPIRE_QUOTES.interval().get(),
            std::time::Duration::from_hours(1)
        );
        assert_eq!(crate::crons::EXPIRE_QUOTES.timeout().get(), std::time::Duration::from_mins(1));
        assert_eq!(crate::crons::EXPIRE_QUOTES.transactions(), database::Budget::of(50));
        assert_eq!(crate::crons::PRUNE_EXPIRED_OUTBOX.key().get(), "prune-expired-outbox");
        assert_eq!(
            crate::crons::PRUNE_EXPIRED_OUTBOX.interval().get(),
            std::time::Duration::from_hours(1)
        );
        assert_eq!(
            crate::crons::PRUNE_EXPIRED_OUTBOX.timeout().get(),
            std::time::Duration::from_mins(1)
        );
        assert_eq!(crate::crons::PRUNE_EXPIRED_OUTBOX.transactions(), database::Budget::of(25));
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
        let schedule = crate::cron::Schedule::new(crate::crons::CRONS).unwrap();
        assert_eq!(schedule.crons().len(), 8);
        assert!(schedule.crons().iter().all(|cron| cron.default_enabled()));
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
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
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
        let crate::crons::MintInvoicesSettled::Reconciled(pre_sync) = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap() else {
            panic!("expected a reconcile");
        };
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

        let crate::crons::MintInvoicesSettled::Reconciled(credited) = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap() else {
            panic!("expected a reconcile");
        };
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
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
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

        let crate::crons::MintInvoicesSettled::Reconciled(first) = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap() else {
            panic!("expected a reconcile");
        };
        assert_eq!(first.cursor, Some(u64::try_from(features::mint::SETTLED_BATCH_MAX).unwrap()));

        let blocked_purge = database::within(
            database::Budget::of(crate::crons::EXPIRE_QUOTES_BATCHES_MAX.get() * 2),
            crate::crons::expire_quotes_once(&context, &stop),
        )
        .await
        .unwrap();
        assert_eq!(blocked_purge.mint_quotes, 0);

        let crate::crons::MintInvoicesSettled::Reconciled(second) = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap() else {
            panic!("expected a reconcile");
        };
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

    #[test]
    fn settlement_sync_freshness_and_full_reconcile_slots_match_boundaries() {
        let base = time::OffsetDateTime::from_unix_timestamp(1_762_600_500).unwrap();
        let fresh_secs = i64::try_from(crate::crons::SETTLE_SYNC_FRESH_MAX.as_secs()).unwrap();
        assert!(crate::crons::settlement_sync_is_fresh(base, base));
        for sign in [-1, 1] {
            let at_bound = base + time::Duration::seconds(sign * fresh_secs);
            let past_bound = base + time::Duration::seconds(sign * (fresh_secs + 1));
            assert!(crate::crons::settlement_sync_is_fresh(base, at_bound));
            assert!(!crate::crons::settlement_sync_is_fresh(base, past_bound));
        }

        let window_secs =
            i64::try_from(crate::crons::SETTLE_FULL_RECONCILE_INTERVAL.as_secs()).unwrap();
        let slot_secs =
            i64::try_from(crate::crons::SETTLE_MINT_INVOICES.interval().get().as_secs()).unwrap();
        let aligned = time::OffsetDateTime::from_unix_timestamp(1_762_600_500).unwrap();
        assert_eq!(aligned.unix_timestamp().rem_euclid(window_secs), 0);
        assert!(crate::crons::is_full_reconcile_slot(aligned));
        assert!(crate::crons::is_full_reconcile_slot(
            aligned + time::Duration::seconds(slot_secs - 1),
        ));
        assert!(!crate::crons::is_full_reconcile_slot(
            aligned + time::Duration::seconds(slot_secs),
        ));
        assert!(!crate::crons::is_full_reconcile_slot(
            aligned + time::Duration::seconds(window_secs - 1),
        ));
        assert!(crate::crons::is_full_reconcile_slot(
            aligned + time::Duration::seconds(window_secs),
        ));
    }

    #[tokio::test]
    async fn settle_mint_invoices_skips_when_fresh_falls_back_when_stale_and_reconciles_on_slot() {
        use crate::lightning::Lightning as _;

        let window_secs =
            i64::try_from(crate::crons::SETTLE_FULL_RECONCILE_INTERVAL.as_secs()).unwrap();
        let aligned_unix = 1_762_600_500_i64;
        assert_eq!(aligned_unix.rem_euclid(window_secs), 0);
        let non_slot_unix = aligned_unix + 120;

        let test_database = database::testing::test_database().await;
        let current = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(non_slot_unix));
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
                "crons-short-circuit-test",
                std::num::NonZeroU16::new(4).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
        lightning.set_now(Some(time::OffsetDateTime::from_unix_timestamp(non_slot_unix).unwrap()));
        let cloned_lightning = std::sync::Arc::clone(&lightning);
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = cloned_lightning;
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: std::sync::Arc::clone(&lightning_client),
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };

        let (sub_stop, sub_guard) = stop::new();
        let sub_task = tokio::spawn(crate::settlement::run(
            crate::settlement::Subscriber::new()
                .with_retry_after(std::time::Duration::from_millis(60))
                .with_open_wait_max(std::time::Duration::from_millis(120))
                .with_sync_heartbeat(std::time::Duration::from_millis(80)),
            database.clone(),
            lightning_client,
            sub_stop,
        ));

        let synced = tokio::time::timeout(std::time::Duration::from_secs(5), async {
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
        assert_eq!(synced.unix_timestamp(), non_slot_unix);

        let skipped = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap();
        assert_eq!(
            skipped,
            crate::crons::MintInvoicesSettled::Fresh { cursor: 0, synced_at: synced }
        );
        assert_eq!(lightning.settled_poll_calls(), 0);

        let next_slot_unix = aligned_unix + window_secs;
        current.store(next_slot_unix, std::sync::atomic::Ordering::SeqCst);
        let fresh_in_slot = time::OffsetDateTime::from_unix_timestamp(next_slot_unix - 10).unwrap();
        let _ = database::within(
            database::Budget::of(1),
            features::mint::record_settlement_sync(&pool, fresh_in_slot),
        )
        .await
        .unwrap();

        let crate::crons::MintInvoicesSettled::Reconciled(backstop) = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap() else {
            panic!("expected a reconcile");
        };
        assert_eq!((backstop.credited, backstop.unmatched, backstop.cursor), (0, 0, None));
        assert_eq!(lightning.settled_poll_calls(), 1);

        drop(sub_guard);
        tokio::time::timeout(std::time::Duration::from_secs(5), sub_task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();

        let quote_unix = next_slot_unix + 120;
        current.store(quote_unix, std::sync::atomic::Ordering::SeqCst);
        lightning.set_now(Some(time::OffsetDateTime::from_unix_timestamp(quote_unix).unwrap()));

        let features::mint::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            features::mint::quote(&pool, database::queries::keysets::MintUnit::Sat, 33, None, None),
        )
        .await
        .unwrap() else {
            panic!("expected quoted outcome");
        };
        let crate::lightning::AddInvoiceOutcome::Created(created) = lightning
            .add_invoice(crate::lightning::InvoiceRequest {
                amount_satoshis: database::types::PositiveBigint::try_from(33).unwrap(),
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
        assert_eq!(lightning.settle(created.payment_hash), 1);

        let crate::crons::MintInvoicesSettled::Reconciled(fallback) = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap() else {
            panic!("expected a reconcile");
        };
        assert_eq!((fallback.credited, fallback.unmatched, fallback.cursor), (1, 0, Some(1)));
        assert_eq!(lightning.settled_poll_calls(), 2);

        let after_fallback =
            database::within(database::Budget::of(1), features::mint::read_cursor(&pool))
                .await
                .unwrap();
        assert_eq!(after_fallback.settle_index, 1);
        assert_eq!(
            after_fallback.synced_at,
            Some(time::OffsetDateTime::from_unix_timestamp(quote_unix).unwrap())
        );
        assert!(matches!(
            database::within(database::Budget::of(1), features::mint::find_quote(&pool, quote_id))
                .await
                .unwrap(),
            features::mint::FindQuoteOutcome::Found(found)
                if matches!(*found, database::queries::mint_quotes::MintQuote::Paid(_))
        ));

        let slot_secs =
            i64::try_from(crate::crons::SETTLE_MINT_INVOICES.interval().get().as_secs()).unwrap();
        current.store(quote_unix + slot_secs, std::sync::atomic::Ordering::SeqCst);
        let next_poll = database::within(
            database::Budget::of(2),
            crate::crons::settle_mint_invoices_once(&context),
        )
        .await
        .unwrap();
        assert!(matches!(next_poll, crate::crons::MintInvoicesSettled::Reconciled(_)));
        assert_eq!(lightning.settled_poll_calls(), 3);
    }

    #[derive(Clone)]
    enum TrackPlan {
        Immediate(crate::lightning::PaymentState),
        Delayed { delay: std::time::Duration, state: crate::lightning::PaymentState },
        Gated { gate: tokio::sync::watch::Receiver<bool>, state: crate::lightning::PaymentState },
        Hang,
        GatedPanic { gate: tokio::sync::watch::Receiver<bool>, message: &'static str },
    }

    struct StubLightning {
        plans: std::collections::HashMap<database::queries::mint_quotes::PaymentHash, TrackPlan>,
        reserves: std::sync::Mutex<
            Option<
                Result<features::solvency::LndBalances, features::solvency::ReserveBalanceError>,
            >,
        >,
        in_flight: std::sync::atomic::AtomicUsize,
        peak_in_flight: std::sync::atomic::AtomicUsize,
        started: tokio::sync::watch::Sender<usize>,
        cancelled: tokio::sync::watch::Sender<usize>,
        reserves_asked: tokio::sync::Notify,
    }

    impl StubLightning {
        fn new(
            plans: std::collections::HashMap<
                database::queries::mint_quotes::PaymentHash,
                TrackPlan,
            >,
        ) -> Self {
            let (started, _started_rx) = tokio::sync::watch::channel(0);
            let (cancelled, _cancelled_rx) = tokio::sync::watch::channel(0);
            Self {
                plans,
                reserves: std::sync::Mutex::new(None),
                in_flight: std::sync::atomic::AtomicUsize::new(0),
                peak_in_flight: std::sync::atomic::AtomicUsize::new(0),
                started,
                cancelled,
                reserves_asked: tokio::sync::Notify::new(),
            }
        }

        fn with_reserves(
            reserves: Result<
                features::solvency::LndBalances,
                features::solvency::ReserveBalanceError,
            >,
        ) -> Self {
            let stub = Self::new(std::collections::HashMap::new());
            stub.set_reserves(reserves);
            stub
        }

        fn set_reserves(
            &self,
            reserves: Result<
                features::solvency::LndBalances,
                features::solvency::ReserveBalanceError,
            >,
        ) {
            *self.reserves.lock().unwrap() = Some(reserves);
        }

        fn peak_in_flight(&self) -> usize {
            self.peak_in_flight.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn started(&self) -> usize {
            *self.started.borrow()
        }

        fn cancelled(&self) -> usize {
            *self.cancelled.borrow()
        }

        async fn wait_started(&self, target: usize) {
            let mut receiver = self.started.subscribe();
            receiver.wait_for(|count| *count >= target).await.unwrap();
        }

        async fn wait_cancelled(&self, target: usize) {
            let mut receiver = self.cancelled.subscribe();
            receiver.wait_for(|count| *count >= target).await.unwrap();
        }
    }

    struct TrackGuard<'client> {
        lightning: &'client StubLightning,
        completed: bool,
    }

    impl Drop for TrackGuard<'_> {
        fn drop(&mut self) {
            self.lightning.in_flight.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            if !self.completed {
                self.lightning.cancelled.send_modify(|count| *count += 1);
            }
        }
    }

    impl features::solvency::ReserveBalance for StubLightning {
        fn reserve_balances(&self) -> features::solvency::ReserveBalanceFuture<'_> {
            let reserves = self.reserves.lock().unwrap().clone().expect("unused in melt test");
            Box::pin(async move {
                self.reserves_asked.notify_one();
                reserves
            })
        }
    }

    impl crate::lightning::Lightning for StubLightning {
        fn add_invoice<'client>(
            &'client self,
            _request: crate::lightning::InvoiceRequest,
        ) -> std::pin::Pin<
            Box<
                dyn Future<
                        Output = Result<
                            crate::lightning::AddInvoiceOutcome,
                            crate::lightning::LightningError,
                        >,
                    > + Send
                    + 'client,
            >,
        > {
            Box::pin(async {
                Err(crate::lightning::LightningError::Rpc("unused in melt test".to_owned()))
            })
        }

        fn settled_invoices_after<'client>(
            &'client self,
            _settle_index: u64,
        ) -> std::pin::Pin<
            Box<
                dyn Future<
                        Output = Result<
                            crate::lightning::SettledInvoices,
                            crate::lightning::LightningError,
                        >,
                    > + Send
                    + 'client,
            >,
        > {
            Box::pin(async {
                Err(crate::lightning::LightningError::Rpc("unused in melt test".to_owned()))
            })
        }

        fn track_payment<'client>(
            &'client self,
            payment_hash: database::queries::mint_quotes::PaymentHash,
        ) -> std::pin::Pin<
            Box<
                dyn Future<
                        Output = Result<
                            crate::lightning::PaymentState,
                            crate::lightning::LightningError,
                        >,
                    > + Send
                    + 'client,
            >,
        > {
            Box::pin(async move {
                let active = self.in_flight.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                let mut guard = TrackGuard { lightning: self, completed: false };
                self.peak_in_flight.fetch_max(active, std::sync::atomic::Ordering::SeqCst);
                self.started.send_modify(|count| *count += 1);
                let outcome = match self.plans.get(&payment_hash).cloned() {
                    Some(TrackPlan::Immediate(state)) => Ok(state),
                    Some(TrackPlan::Delayed { delay, state }) => {
                        tokio::time::sleep(delay).await;
                        Ok(state)
                    },
                    Some(TrackPlan::Gated { mut gate, state }) => {
                        gate.wait_for(|released| *released).await.unwrap();
                        Ok(state)
                    },
                    Some(TrackPlan::Hang) => std::future::pending().await,
                    Some(TrackPlan::GatedPanic { mut gate, message }) => {
                        gate.wait_for(|released| *released).await.unwrap();
                        panic!("{message}");
                    },
                    None => panic!("missing tracking plan for {payment_hash:?}"),
                };
                guard.completed = true;
                outcome
            })
        }

        fn pay_invoice<'client>(
            &'client self,
            _request: crate::lightning::PayInvoiceRequest,
        ) -> std::pin::Pin<
            Box<
                dyn Future<
                        Output = Result<
                            crate::lightning::PaymentOutcome,
                            crate::lightning::LightningError,
                        >,
                    > + Send
                    + 'client,
            >,
        > {
            Box::pin(async {
                Err(crate::lightning::LightningError::Rpc("unused in melt test".to_owned()))
            })
        }

        fn subscribe_settled<'client>(
            &'client self,
            _settle_index: u64,
        ) -> std::pin::Pin<
            Box<
                dyn Future<
                        Output = Result<
                            crate::lightning::SettledStream,
                            crate::lightning::LightningError,
                        >,
                    > + Send
                    + 'client,
            >,
        > {
            Box::pin(async {
                Err(crate::lightning::LightningError::Rpc("unused in melt test".to_owned()))
            })
        }

        fn node_info<'client>(
            &'client self,
        ) -> std::pin::Pin<
            Box<
                dyn Future<
                        Output = Result<
                            features::melt::LightningNodeInfo,
                            crate::lightning::LightningError,
                        >,
                    > + Send
                    + 'client,
            >,
        > {
            Box::pin(async {
                Err(crate::lightning::LightningError::Rpc("unused in melt test".to_owned()))
            })
        }

        fn node_liveness<'client>(
            &'client self,
        ) -> std::pin::Pin<
            Box<
                dyn Future<
                        Output = Result<
                            crate::lightning::NodeLiveness,
                            crate::lightning::LightningError,
                        >,
                    > + Send
                    + 'client,
            >,
        > {
            Box::pin(async {
                Err(crate::lightning::LightningError::Rpc("unused in melt test".to_owned()))
            })
        }
    }

    fn test_melt_invoice(
        preimage: database::queries::melt_quotes::PaymentPreimage,
        timestamp_seconds: u64,
    ) -> String {
        use bitcoin::hashes::Hash as _;

        let secp = bitcoin::secp256k1::Secp256k1::new();
        let secret_key = bitcoin::secp256k1::SecretKey::from_slice(&[0x33; 32]).unwrap();
        let payment_hash =
            bitcoin::hashes::sha256::Hash::from_slice(preimage.payment_hash().as_bytes()).unwrap();
        lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Regtest)
            .description("pending melt test".to_owned())
            .payment_hash(payment_hash)
            .payment_secret(lightning_invoice::PaymentSecret([0x55; 32]))
            .duration_since_epoch(std::time::Duration::from_secs(timestamp_seconds))
            .expiry_time(std::time::Duration::from_hours(1))
            .min_final_cltv_expiry_delta(144)
            .amount_milli_satoshis(10_000)
            .build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &secret_key))
            .unwrap()
            .to_string()
    }

    fn test_proof(
        mint_keys: &features::keysets::MintKeys,
        keyset: &database::queries::keysets::ActiveKeyset,
        amount: u64,
        label: &str,
    ) -> features::swap::ProofInput {
        let derived = mint_keys.active_keyset_for(keyset).unwrap();
        let amount = database::queries::Denomination::new(amount).unwrap();
        let secret_key = derived.secret_key(amount);
        let secret_text = format!("cron-melt-proof-{label}");
        let secret = database::queries::proofs::ProofSecret::try_from(secret_text.clone()).unwrap();
        let hashed_secret = cashu::hash_to_curve(secret_text.as_bytes()).unwrap();
        let signature = cashu::sign(secret_key, &hashed_secret);
        features::swap::ProofInput {
            amount,
            keyset_id: keyset.keyset_id().get(),
            secret,
            signature,
            witness: None,
        }
    }

    struct SeededMelt {
        quote_id: features::melt::MeltQuoteId,
        payment_hash: database::queries::mint_quotes::PaymentHash,
        preimage: database::queries::melt_quotes::PaymentPreimage,
    }

    async fn seed_pending_melts(
        pool: &database::Pool,
        mint_keys: &std::sync::Arc<features::keysets::MintKeys>,
        current: &std::sync::atomic::AtomicI64,
        start_unix: i64,
        count: usize,
    ) -> Vec<SeededMelt> {
        let booted =
            database::within(database::Budget::of(1), features::keysets::boot(pool, mint_keys))
                .await
                .unwrap();
        let features::keysets::BootOutcome::CreatedInitial(keyset) = booted else {
            panic!("expected CreatedInitial keyset");
        };
        let node_info = crate::lightning::FakeLightning::new().node_info_snapshot();
        let mut seeded = Vec::with_capacity(count);
        for index in 0..count {
            let offset = i64::try_from(index).unwrap();
            let now = start_unix + offset;
            current.store(now, std::sync::atomic::Ordering::SeqCst);
            let mut preimage_bytes = [0x40_u8; 32];
            let index_u64 = u64::try_from(index + 1).unwrap();
            preimage_bytes[24..32].copy_from_slice(&index_u64.to_be_bytes());
            let preimage = database::queries::melt_quotes::PaymentPreimage::new(preimage_bytes);
            let payment_hash = preimage.payment_hash();
            let invoice = test_melt_invoice(preimage, u64::try_from(now).unwrap());
            let features::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
                database::Budget::of(1),
                features::melt::quote(
                    pool,
                    database::queries::keysets::MintUnit::Sat,
                    invoice,
                    None,
                    &node_info,
                ),
            )
            .await
            .unwrap() else {
                panic!("expected quoted melt outcome");
            };
            let proof_8 = test_proof(mint_keys, &keyset, 8, &format!("{index}-8"));
            let proof_4 = test_proof(mint_keys, &keyset, 4, &format!("{index}-4"));
            let sent = database::within(
                database::Budget::of(2),
                features::melt::melt(
                    pool,
                    mint_keys,
                    quote_id,
                    features::swap::SwapBatch::try_from_vec(vec![proof_8, proof_4]).unwrap(),
                    features::swap::QueryBatch::try_from_vec(Vec::new()).unwrap(),
                ),
            )
            .await
            .unwrap();
            assert!(matches!(sent, features::melt::MeltOutcome::Sent { .. }));
            seeded.push(SeededMelt { quote_id, payment_hash, preimage });
        }
        let stale_unix = start_unix
            + i64::try_from(count).unwrap()
            + i64::try_from(features::melt::PENDING_SETTLE_AGE.as_secs()).unwrap()
            + 30;
        current.store(stale_unix, std::sync::atomic::Ordering::SeqCst);
        seeded
    }

    #[tokio::test]
    async fn pending_melts_settle_behind_stalled_payments_within_concurrency_cap() {
        const START_UNIX: i64 = 1_762_700_000;
        const STALLED_COUNT: usize = 4;
        const HEALTHY_COUNT: usize = 16;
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
                "crons-melt-fanout-test",
                std::num::NonZeroU16::new(4).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let melts = seed_pending_melts(
            &pool,
            &mint_keys,
            &current,
            START_UNIX,
            STALLED_COUNT + HEALTHY_COUNT,
        )
        .await;

        let (release_tx, release_rx) = tokio::sync::watch::channel(false);
        let mut plans = std::collections::HashMap::new();
        for (index, melt) in melts.iter().enumerate() {
            if index < STALLED_COUNT {
                plans.insert(
                    melt.payment_hash,
                    TrackPlan::Gated {
                        gate: release_rx.clone(),
                        state: crate::lightning::PaymentState::InFlight,
                    },
                );
            } else {
                plans.insert(
                    melt.payment_hash,
                    TrackPlan::Delayed {
                        delay: std::time::Duration::from_millis(25),
                        state: crate::lightning::PaymentState::Succeeded {
                            preimage: melt.preimage,
                            fee_paid_satoshis: 1,
                        },
                    },
                );
            }
        }
        let lightning = std::sync::Arc::new(StubLightning::new(plans));
        let cloned_lightning = std::sync::Arc::clone(&lightning);
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = cloned_lightning;
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();

        let task = tokio::spawn(async move {
            database::within(
                database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
                crate::crons::settle_pending_melts_once(
                    &context,
                    &stop,
                    features::melt::PENDING_SETTLE_AGE,
                    &crate::crons::PendingMeltsCursor::starting_after(None),
                ),
            )
            .await
        });

        let healthy_ids: Vec<features::melt::MeltQuoteId> =
            melts[STALLED_COUNT..].iter().map(|melt| melt.quote_id).collect();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let mut all_paid = true;
                for quote_id in &healthy_ids {
                    let found = database::within(
                        database::Budget::of(1),
                        features::melt::find_quote(&pool, *quote_id),
                    )
                    .await
                    .unwrap();
                    let is_paid = matches!(
                        found,
                        features::melt::FindQuoteOutcome::Found(snapshot)
                            if matches!(
                                snapshot.quote.state(),
                                database::queries::melt_quotes::MeltQuoteState::Paid { .. }
                            )
                    );
                    if !is_paid {
                        all_paid = false;
                        break;
                    }
                }
                if all_paid {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert!(!task.is_finished());
        let peak = lightning.peak_in_flight();
        assert!(peak > 1, "expected concurrent tracking, observed peak {peak}");
        assert!(
            peak <= usize::from(crate::crons::PENDING_TRACK_CONCURRENCY_MAX.get()),
            "peak concurrency {peak} exceeded cap {}",
            crate::crons::PENDING_TRACK_CONCURRENCY_MAX
        );

        release_tx.send(true).unwrap();
        let checked = task.await.unwrap().unwrap();
        assert_eq!(
            checked,
            crate::crons::PendingMeltsChecked {
                settled: HEALTHY_COUNT,
                failed: 0,
                still_pending: STALLED_COUNT,
                end: crate::cron::JobEnd::Finished,
            }
        );
    }

    #[tokio::test]
    async fn stop_cancels_in_flight_pending_melt_tracking_tasks() {
        const START_UNIX: i64 = 1_762_710_000;
        const STALLED_COUNT: usize = 4;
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
                "crons-melt-cancel-test",
                std::num::NonZeroU16::new(2).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let melts =
            seed_pending_melts(&pool, &mint_keys, &current, START_UNIX, STALLED_COUNT).await;

        let plans = melts.iter().map(|melt| (melt.payment_hash, TrackPlan::Hang)).collect();
        let lightning = std::sync::Arc::new(StubLightning::new(plans));
        let cloned_lightning = std::sync::Arc::clone(&lightning);
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = cloned_lightning;
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, guard) = stop::new();

        let task = tokio::spawn(async move {
            database::within(
                database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
                crate::crons::settle_pending_melts_once(
                    &context,
                    &stop,
                    features::melt::PENDING_SETTLE_AGE,
                    &crate::crons::PendingMeltsCursor::starting_after(None),
                ),
            )
            .await
        });

        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            lightning.wait_started(STALLED_COUNT),
        )
        .await
        .unwrap();

        drop(guard);
        let checked = tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            checked,
            crate::crons::PendingMeltsChecked {
                settled: 0,
                failed: 0,
                still_pending: 0,
                end: crate::cron::JobEnd::Interrupted,
            }
        );
        assert_eq!(lightning.cancelled(), STALLED_COUNT);
    }

    #[tokio::test]
    async fn panicking_pending_melt_tracker_unwinds_and_cancels_siblings() {
        const START_UNIX: i64 = 1_762_715_000;
        let concurrency_max = usize::from(crate::crons::PENDING_TRACK_CONCURRENCY_MAX.get());
        let total_melts = concurrency_max + 2;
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
                "crons-melt-panic-test",
                std::num::NonZeroU16::new(2).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let melts = seed_pending_melts(&pool, &mint_keys, &current, START_UNIX, total_melts).await;

        let (panic_tx, panic_rx) = tokio::sync::watch::channel(false);
        let mut plans = std::collections::HashMap::new();
        for (index, melt) in melts.iter().enumerate() {
            if index == 0 {
                plans.insert(
                    melt.payment_hash,
                    TrackPlan::GatedPanic { gate: panic_rx.clone(), message: "tracker exploded" },
                );
            } else {
                plans.insert(melt.payment_hash, TrackPlan::Hang);
            }
        }
        let lightning = std::sync::Arc::new(StubLightning::new(plans));
        let cloned_lightning = std::sync::Arc::clone(&lightning);
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = cloned_lightning;
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();

        let task = tokio::spawn(async move {
            database::within(
                database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
                crate::crons::settle_pending_melts_once(
                    &context,
                    &stop,
                    features::melt::PENDING_SETTLE_AGE,
                    &crate::crons::PendingMeltsCursor::starting_after(None),
                ),
            )
            .await
        });

        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            lightning.wait_started(concurrency_max),
        )
        .await
        .unwrap();

        panic_tx.send(true).unwrap();
        let join_error = tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap_err();
        assert!(join_error.is_panic());
        assert_eq!(lightning.started(), concurrency_max);
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            lightning.wait_cancelled(concurrency_max),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn stalled_pending_melts_are_tracked_at_the_same_time() {
        const START_UNIX: i64 = 1_762_720_000;
        const STALLED_COUNT: usize = 8;
        const HEALTHY_COUNT: usize = 4;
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
                "crons-melt-overlap-test",
                std::num::NonZeroU16::new(2).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let melts = seed_pending_melts(
            &pool,
            &mint_keys,
            &current,
            START_UNIX,
            STALLED_COUNT + HEALTHY_COUNT,
        )
        .await;

        let (release_tx, release_rx) = tokio::sync::watch::channel(false);
        let mut plans = std::collections::HashMap::new();
        for (index, melt) in melts.iter().enumerate() {
            if index < STALLED_COUNT {
                plans.insert(
                    melt.payment_hash,
                    TrackPlan::Gated {
                        gate: release_rx.clone(),
                        state: crate::lightning::PaymentState::InFlight,
                    },
                );
            } else {
                plans.insert(
                    melt.payment_hash,
                    TrackPlan::Immediate(crate::lightning::PaymentState::Succeeded {
                        preimage: melt.preimage,
                        fee_paid_satoshis: 1,
                    }),
                );
            }
        }
        let lightning = std::sync::Arc::new(StubLightning::new(plans));
        let cloned_lightning = std::sync::Arc::clone(&lightning);
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = cloned_lightning;
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();

        let task = tokio::spawn(async move {
            database::within(
                database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
                crate::crons::settle_pending_melts_once(
                    &context,
                    &stop,
                    features::melt::PENDING_SETTLE_AGE,
                    &crate::crons::PendingMeltsCursor::starting_after(None),
                ),
            )
            .await
        });

        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            lightning.wait_started(STALLED_COUNT + HEALTHY_COUNT),
        )
        .await
        .expect("every payment is tracked while the stalled ones still wait");
        assert!(!task.is_finished());
        assert!(lightning.peak_in_flight() >= STALLED_COUNT);

        release_tx.send(true).unwrap();
        let checked = task.await.unwrap().unwrap();
        assert_eq!(
            checked,
            crate::crons::PendingMeltsChecked {
                settled: HEALTHY_COUNT,
                failed: 0,
                still_pending: STALLED_COUNT,
                end: crate::cron::JobEnd::Finished,
            }
        );
    }

    #[tokio::test]
    async fn stale_not_found_and_failed_results_cannot_unlock_a_changed_dispatch() {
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
                "crons-melt-retry-test",
                std::num::NonZeroU16::MIN,
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let failed = crate::lightning::PaymentState::Failed {
            created_at: Some(time::OffsetDateTime::from_unix_timestamp(START_UNIX + 4).unwrap()),
        };
        let not_found = crate::lightning::PaymentState::NotFound;
        let states = [not_found, not_found, failed, failed];
        let melts =
            seed_pending_melts(&database.pool(), &mint_keys, &current, START_UNIX, states.len())
                .await;
        let (release, gate) = tokio::sync::watch::channel(false);
        let plans = melts
            .iter()
            .zip(states)
            .map(|(melt, state)| {
                (melt.payment_hash, TrackPlan::Gated { gate: gate.clone(), state })
            })
            .collect();
        let lightning = std::sync::Arc::new(StubLightning::new(plans));
        let context = crate::cron::Context {
            database,
            lightning: lightning.clone(),
            mint_keys,
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();
        let (pg, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let pg_task = tokio::spawn(connection);
        let bury = "UPDATE outbox SET dead_at = now(), attempts = tries_max,
                        last_error = 'exhausted', revivals = revivals + $2::integer
                    WHERE id = (SELECT pay_message_id FROM melt_quotes WHERE payment_hash = $1)";
        let revived = [
            melts[0].payment_hash.as_bytes().as_slice(),
            melts[2].payment_hash.as_bytes().as_slice(),
        ];
        for hash in revived {
            assert_eq!(pg.execute(bury, &[&hash, &0]).await.unwrap(), 1);
        }
        let exhausted = melts[1].payment_hash.as_bytes().as_slice();
        let finished = melts[3].payment_hash.as_bytes().as_slice();

        let cursor = crate::crons::PendingMeltsCursor::starting_after(None);
        let reconcile = || {
            database::within(
                database::Budget::of(5),
                crate::crons::settle_pending_melts_once(
                    &context,
                    &stop,
                    features::melt::PENDING_SETTLE_AGE,
                    &cursor,
                ),
            )
        };
        let retry = async {
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                lightning.wait_started(states.len()),
            )
            .await
            .unwrap();
            for hash in revived {
                assert_eq!(pg.execute(bury, &[&hash, &1]).await.unwrap(), 1);
            }
            assert_eq!(pg.execute(bury, &[&exhausted, &0]).await.unwrap(), 1);
            let finish = "DELETE FROM outbox WHERE id = (
                SELECT pay_message_id FROM melt_quotes WHERE payment_hash = $1
            )";
            assert_eq!(pg.execute(finish, &[&finished]).await.unwrap(), 1);
            release.send(true).unwrap();
        };
        let (stale, ()) = tokio::join!(reconcile(), retry);
        let stale = stale.unwrap();
        assert_eq!(stale.failed, 0);
        assert_eq!(stale.still_pending, states.len());

        let fresh = reconcile().await.unwrap();
        assert_eq!(fresh.failed, states.len());
        assert_eq!(fresh.still_pending, 0);
        drop(pg);
        pg_task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn settle_pending_melts_unlocks_dead_outbox_unknown_and_preserves_live_or_inflight() {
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
                "crons-dead-outbox-test",
                std::num::NonZeroU16::new(2).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let features::keysets::BootOutcome::CreatedInitial(keyset) =
            database::within(database::Budget::of(1), features::keysets::boot(&pool, &mint_keys))
                .await
                .unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = lightning.clone();
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();

        let node_info = lightning.node_info_snapshot();
        let create_pending = |seed_byte: u8, label: &'static str| {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            async move {
                let preimage =
                    database::queries::melt_quotes::PaymentPreimage::new([seed_byte; 32]);
                let invoice = test_melt_invoice(preimage, u64::try_from(START_UNIX).unwrap());
                let features::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
                    database::Budget::of(1),
                    features::melt::quote(
                        &pool,
                        database::queries::keysets::MintUnit::Sat,
                        invoice,
                        None,
                        &node_info,
                    ),
                )
                .await
                .unwrap() else {
                    panic!("expected Quoted");
                };
                let proof = test_proof(&mint_keys, &keyset, 16, label);
                let hashed_secret = cashu::hash_to_curve(proof.secret.as_str().as_bytes()).unwrap();
                let features::melt::MeltOutcome::Sent { quote } = database::within(
                    database::Budget::of(2),
                    features::melt::melt(
                        &pool,
                        &mint_keys,
                        quote_id,
                        features::swap::SwapBatch::try_from_vec(vec![proof]).unwrap(),
                        features::swap::QueryBatch::try_from_vec(Vec::new()).unwrap(),
                    ),
                )
                .await
                .unwrap() else {
                    panic!("expected Sent");
                };
                let database::queries::melt_quotes::MeltQuoteState::Pending {
                    pay_message_id, ..
                } = quote.state()
                else {
                    panic!("expected Pending");
                };
                (quote_id, preimage.payment_hash(), pay_message_id, hashed_secret)
            }
        };

        let (dead_unknown_id, _dead_unknown_hash, dead_unknown_msg, dead_unknown_y) =
            create_pending(0x61, "dead-unknown").await;
        let (live_unknown_id, _live_unknown_hash, _live_unknown_msg, live_unknown_y) =
            create_pending(0x62, "live-unknown").await;
        let (dead_inflight_id, dead_inflight_hash, dead_inflight_msg, dead_inflight_y) =
            create_pending(0x63, "dead-inflight").await;
        let (finished_unknown_id, _, finished_unknown_msg, finished_unknown_y) =
            create_pending(0x64, "finished-unknown").await;

        lightning.set_tracked_payment(dead_inflight_hash, crate::lightning::PaymentState::InFlight);

        let (pg, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let pg_task = tokio::spawn(async move {
            let _ = connection.await;
        });
        for msg_id in [*dead_unknown_msg, *dead_inflight_msg] {
            pg.execute(
                "UPDATE outbox SET dead_at = now(), attempts = tries_max, \
                 last_error = 'exhausted' WHERE id = $1",
                &[&msg_id],
            )
            .await
            .unwrap();
        }
        pg.execute("DELETE FROM outbox WHERE id = $1", &[&*finished_unknown_msg]).await.unwrap();
        drop(pg);
        pg_task.abort();

        current.store(
            START_UNIX + i64::try_from(features::melt::PENDING_SETTLE_AGE.as_secs()).unwrap() + 5,
            std::sync::atomic::Ordering::SeqCst,
        );

        let checked = database::within(
            database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
            crate::crons::settle_pending_melts_once(
                &context,
                &stop,
                features::melt::PENDING_SETTLE_AGE,
                &crate::crons::PendingMeltsCursor::starting_after(None),
            ),
        )
        .await
        .unwrap();
        assert_eq!(checked.settled, 0);
        assert_eq!(checked.failed, 1);
        assert_eq!(checked.still_pending, 3);

        let features::melt::FindQuoteOutcome::Found(dead_unknown) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, dead_unknown_id),
        )
        .await
        .unwrap() else {
            panic!("expected dead_unknown Found");
        };
        assert!(matches!(
            dead_unknown.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Unpaid
        ));

        let features::melt::FindQuoteOutcome::Found(live_unknown) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, live_unknown_id),
        )
        .await
        .unwrap() else {
            panic!("expected live_unknown Found");
        };
        assert!(matches!(
            live_unknown.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Pending { .. }
        ));

        let features::melt::FindQuoteOutcome::Found(dead_inflight) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, dead_inflight_id),
        )
        .await
        .unwrap() else {
            panic!("expected dead_inflight Found");
        };
        assert!(matches!(
            dead_inflight.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Pending { .. }
        ));

        let features::melt::FindQuoteOutcome::Found(finished_unknown) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, finished_unknown_id),
        )
        .await
        .unwrap() else {
            panic!("expected finished_unknown Found");
        };
        assert!(matches!(
            finished_unknown.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Pending { .. }
        ));

        let states = database::within(
            database::Budget::of(1),
            features::swap::check_state(
                &pool,
                features::swap::CheckStateBatch::try_from_vec(vec![
                    dead_unknown_y,
                    live_unknown_y,
                    dead_inflight_y,
                    finished_unknown_y,
                ])
                .unwrap(),
            ),
        )
        .await
        .unwrap();
        assert_eq!(states[0].state, features::swap::TokenState::Unspent);
        assert_eq!(states[1].state, features::swap::TokenState::Pending);
        assert_eq!(states[2].state, features::swap::TokenState::Pending);
        assert_eq!(states[3].state, features::swap::TokenState::Pending);
    }

    #[tokio::test]
    async fn settle_pending_melts_fails_closed_on_missing_or_pre_pending_failure_timestamps() {
        const START_UNIX: i64 = 1_762_650_000;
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
                "crons-fail-closed-ts-test",
                std::num::NonZeroU16::new(2).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let features::keysets::BootOutcome::CreatedInitial(keyset) =
            database::within(database::Budget::of(1), features::keysets::boot(&pool, &mint_keys))
                .await
                .unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let lightning = std::sync::Arc::new(crate::lightning::FakeLightning::new());
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = lightning.clone();
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();
        let node_info = lightning.node_info_snapshot();
        let create_pending = |seed_byte: u8, label: &'static str| {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            async move {
                let preimage =
                    database::queries::melt_quotes::PaymentPreimage::new([seed_byte; 32]);
                let invoice = test_melt_invoice(preimage, u64::try_from(START_UNIX).unwrap());
                let features::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
                    database::Budget::of(1),
                    features::melt::quote(
                        &pool,
                        database::queries::keysets::MintUnit::Sat,
                        invoice,
                        None,
                        &node_info,
                    ),
                )
                .await
                .unwrap() else {
                    panic!("expected Quoted");
                };
                let proof = test_proof(&mint_keys, &keyset, 16, label);
                let hashed_secret = cashu::hash_to_curve(proof.secret.as_str().as_bytes()).unwrap();
                let features::melt::MeltOutcome::Sent { quote } = database::within(
                    database::Budget::of(2),
                    features::melt::melt(
                        &pool,
                        &mint_keys,
                        quote_id,
                        features::swap::SwapBatch::try_from_vec(vec![proof]).unwrap(),
                        features::swap::QueryBatch::try_from_vec(Vec::new()).unwrap(),
                    ),
                )
                .await
                .unwrap() else {
                    panic!("expected Sent");
                };
                let database::queries::melt_quotes::MeltQuoteState::Pending {
                    pay_message_id, ..
                } = quote.state()
                else {
                    panic!("expected Pending");
                };
                (quote_id, preimage.payment_hash(), pay_message_id, hashed_secret)
            }
        };

        let (missing_id, missing_hash, missing_msg, missing_y) =
            create_pending(0x71, "missing-ts").await;
        let (dead_stale_id, dead_stale_hash, dead_stale_msg, dead_stale_y) =
            create_pending(0x72, "stale-1ns").await;
        let (finished_stale_id, finished_stale_hash, finished_stale_msg, finished_stale_y) =
            create_pending(0x73, "stale-1s").await;
        let (exact_id, exact_hash, exact_msg, exact_y) = create_pending(0x74, "exact-ts").await;
        let (after_id, after_hash, after_msg, after_y) = create_pending(0x75, "after-ts").await;

        let pending_at = time::OffsetDateTime::from_unix_timestamp(START_UNIX).unwrap();
        lightning.set_tracked_payment(
            missing_hash,
            crate::lightning::PaymentState::Failed { created_at: None },
        );
        lightning.set_tracked_payment(
            dead_stale_hash,
            crate::lightning::PaymentState::Failed {
                created_at: Some(pending_at - time::Duration::nanoseconds(1)),
            },
        );
        lightning.set_tracked_payment(
            finished_stale_hash,
            crate::lightning::PaymentState::Failed {
                created_at: Some(pending_at - time::Duration::seconds(1)),
            },
        );
        lightning.set_tracked_payment(
            exact_hash,
            crate::lightning::PaymentState::Failed { created_at: Some(pending_at) },
        );
        lightning.set_tracked_payment(
            after_hash,
            crate::lightning::PaymentState::Failed {
                created_at: Some(pending_at + time::Duration::seconds(1)),
            },
        );

        let (pg, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let pg_task = tokio::spawn(connection);
        for msg_id in [*missing_msg, *dead_stale_msg] {
            let updated = pg
                .execute(
                    "UPDATE outbox SET dead_at = now(), attempts = tries_max, \
                     last_error = 'exhausted' WHERE id = $1",
                    &[&msg_id],
                )
                .await
                .unwrap();
            assert_eq!(updated, 1);
        }
        for msg_id in [*finished_stale_msg, *exact_msg, *after_msg] {
            let deleted = pg.execute("DELETE FROM outbox WHERE id = $1", &[&msg_id]).await.unwrap();
            assert_eq!(deleted, 1);
        }
        drop(pg);
        pg_task.await.unwrap().unwrap();

        current.store(
            START_UNIX + i64::try_from(features::melt::PENDING_SETTLE_AGE.as_secs()).unwrap() + 5,
            std::sync::atomic::Ordering::SeqCst,
        );

        let checked = database::within(
            database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
            crate::crons::settle_pending_melts_once(
                &context,
                &stop,
                features::melt::PENDING_SETTLE_AGE,
                &crate::crons::PendingMeltsCursor::starting_after(None),
            ),
        )
        .await
        .unwrap();
        assert_eq!(checked.settled, 0);
        assert_eq!(checked.failed, 2);
        assert_eq!(checked.still_pending, 3);

        for pending_id in [missing_id, dead_stale_id, finished_stale_id] {
            let features::melt::FindQuoteOutcome::Found(found) = database::within(
                database::Budget::of(1),
                features::melt::find_quote(&pool, pending_id),
            )
            .await
            .unwrap() else {
                panic!("expected pending quote Found");
            };
            assert!(matches!(
                found.quote.state(),
                database::queries::melt_quotes::MeltQuoteState::Pending { .. }
            ));
        }

        for unpaid_id in [exact_id, after_id] {
            let features::melt::FindQuoteOutcome::Found(found) = database::within(
                database::Budget::of(1),
                features::melt::find_quote(&pool, unpaid_id),
            )
            .await
            .unwrap() else {
                panic!("expected unpaid quote Found");
            };
            assert!(matches!(
                found.quote.state(),
                database::queries::melt_quotes::MeltQuoteState::Unpaid
            ));
        }

        let states = database::within(
            database::Budget::of(1),
            features::swap::check_state(
                &pool,
                features::swap::CheckStateBatch::try_from_vec(vec![
                    missing_y,
                    dead_stale_y,
                    finished_stale_y,
                    exact_y,
                    after_y,
                ])
                .unwrap(),
            ),
        )
        .await
        .unwrap();
        assert_eq!(states[0].state, features::swap::TokenState::Pending);
        assert_eq!(states[1].state, features::swap::TokenState::Pending);
        assert_eq!(states[2].state, features::swap::TokenState::Pending);
        assert_eq!(states[3].state, features::swap::TokenState::Unspent);
        assert_eq!(states[4].state, features::swap::TokenState::Unspent);
    }

    #[tokio::test]
    async fn pending_melts_paginate_past_unresolved_batch_and_wrap_around() {
        const START_UNIX: i64 = 1_762_730_000;
        let batch_max = usize::from(features::melt::PENDING_SETTLE_BATCH_MAX.get());
        let total_melts = batch_max + 1;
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
                "crons-melt-pagination-test",
                std::num::NonZeroU16::new(4).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let melts = seed_pending_melts(&pool, &mint_keys, &current, START_UNIX, total_melts).await;

        let mut plans = std::collections::HashMap::new();
        for (index, melt) in melts.iter().enumerate() {
            if index < batch_max {
                let state = if index % 2 == 0 {
                    crate::lightning::PaymentState::InFlight
                } else {
                    crate::lightning::PaymentState::NotFound
                };
                plans.insert(melt.payment_hash, TrackPlan::Immediate(state));
            } else {
                plans.insert(
                    melt.payment_hash,
                    TrackPlan::Immediate(crate::lightning::PaymentState::Succeeded {
                        preimage: melt.preimage,
                        fee_paid_satoshis: 1,
                    }),
                );
            }
        }
        let lightning = std::sync::Arc::new(StubLightning::new(plans));
        let cloned_lightning = std::sync::Arc::clone(&lightning);
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = cloned_lightning;
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();

        let cursor = crate::crons::PendingMeltsCursor::starting_after(None);
        let first = database::within(
            database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
            crate::crons::settle_pending_melts_once(
                &context,
                &stop,
                features::melt::PENDING_SETTLE_AGE,
                &cursor,
            ),
        )
        .await
        .unwrap();
        assert_eq!(first.settled, 0);
        assert_eq!(first.failed, 0);
        assert_eq!(first.still_pending, batch_max);
        assert_eq!(first.end, crate::cron::JobEnd::Finished);
        assert!(cursor.load().is_some());

        let second = database::within(
            database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
            crate::crons::settle_pending_melts_once(
                &context,
                &stop,
                features::melt::PENDING_SETTLE_AGE,
                &cursor,
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            second,
            crate::crons::PendingMeltsChecked {
                settled: 1,
                failed: 0,
                still_pending: 0,
                end: crate::cron::JobEnd::Finished,
            }
        );
        assert_eq!(cursor.load(), None);

        let features::melt::FindQuoteOutcome::Found(newest) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, melts[batch_max].quote_id),
        )
        .await
        .unwrap() else {
            panic!("expected newest quote Found");
        };
        assert!(matches!(
            newest.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Paid { .. }
        ));

        let wrapped = database::within(
            database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
            crate::crons::settle_pending_melts_once(
                &context,
                &stop,
                features::melt::PENDING_SETTLE_AGE,
                &cursor,
            ),
        )
        .await
        .unwrap();
        assert_eq!(wrapped.settled, 0);
        assert_eq!(wrapped.failed, 0);
        assert_eq!(wrapped.still_pending, batch_max);
        assert_eq!(cursor.load(), None, "a last page that is full has nothing after it");
        assert_eq!(wrapped.end, crate::cron::JobEnd::Finished);
    }

    #[tokio::test]
    async fn stop_preserves_pending_melt_cursor_without_skipping_rows() {
        const START_UNIX: i64 = 1_762_740_000;
        let batch_max = usize::from(features::melt::PENDING_SETTLE_BATCH_MAX.get());
        let total_melts = batch_max + 1;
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
                "crons-melt-stop-cursor-test",
                std::num::NonZeroU16::new(4).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let melts = seed_pending_melts(&pool, &mint_keys, &current, START_UNIX, total_melts).await;

        let mut hang_plans = std::collections::HashMap::new();
        for (index, melt) in melts.iter().enumerate() {
            if index < batch_max {
                hang_plans.insert(
                    melt.payment_hash,
                    TrackPlan::Immediate(crate::lightning::PaymentState::InFlight),
                );
            } else {
                hang_plans.insert(melt.payment_hash, TrackPlan::Hang);
            }
        }
        let hanging_lightning = std::sync::Arc::new(StubLightning::new(hang_plans));
        let cloned_hanging = std::sync::Arc::clone(&hanging_lightning);
        let hanging_client: std::sync::Arc<dyn crate::lightning::Lightning> = cloned_hanging;
        let hanging_context = crate::cron::Context {
            database: database.clone(),
            lightning: hanging_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (run_stop, _run_guard) = stop::new();

        let cursor = std::sync::Arc::new(crate::crons::PendingMeltsCursor::starting_after(None));
        let first = database::within(
            database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
            crate::crons::settle_pending_melts_once(
                &hanging_context,
                &run_stop,
                features::melt::PENDING_SETTLE_AGE,
                &cursor,
            ),
        )
        .await
        .unwrap();
        assert_eq!(first.still_pending, batch_max);
        let after_first = cursor.load();
        assert!(after_first.is_some());

        let (interrupt_stop, interrupt_guard) = stop::new();
        let interrupted_context = hanging_context.clone();
        let interrupted_cursor = std::sync::Arc::clone(&cursor);
        let interrupted_task = tokio::spawn(async move {
            database::within(
                database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
                crate::crons::settle_pending_melts_once(
                    &interrupted_context,
                    &interrupt_stop,
                    features::melt::PENDING_SETTLE_AGE,
                    &interrupted_cursor,
                ),
            )
            .await
        });

        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            hanging_lightning.wait_started(batch_max + 1),
        )
        .await
        .unwrap();
        drop(interrupt_guard);

        let interrupted = tokio::time::timeout(std::time::Duration::from_secs(2), interrupted_task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            interrupted,
            crate::crons::PendingMeltsChecked {
                settled: 0,
                failed: 0,
                still_pending: 0,
                end: crate::cron::JobEnd::Interrupted,
            }
        );

        assert_eq!(cursor.load(), after_first);

        let mut settle_plans = std::collections::HashMap::new();
        for (index, melt) in melts.iter().enumerate() {
            if index < batch_max {
                settle_plans.insert(
                    melt.payment_hash,
                    TrackPlan::Immediate(crate::lightning::PaymentState::InFlight),
                );
            } else {
                settle_plans.insert(
                    melt.payment_hash,
                    TrackPlan::Immediate(crate::lightning::PaymentState::Succeeded {
                        preimage: melt.preimage,
                        fee_paid_satoshis: 1,
                    }),
                );
            }
        }
        let settling_lightning: std::sync::Arc<dyn crate::lightning::Lightning> =
            std::sync::Arc::new(StubLightning::new(settle_plans));
        let settling_context = crate::cron::Context {
            database: database.clone(),
            lightning: settling_lightning,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let resumed = database::within(
            database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
            crate::crons::settle_pending_melts_once(
                &settling_context,
                &run_stop,
                features::melt::PENDING_SETTLE_AGE,
                &cursor,
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            resumed,
            crate::crons::PendingMeltsChecked {
                settled: 1,
                failed: 0,
                still_pending: 0,
                end: crate::cron::JobEnd::Finished,
            }
        );
        assert_eq!(cursor.load(), None);
    }

    #[tokio::test]
    async fn a_page_whose_run_panics_does_not_hold_back_the_next_page() {
        const START_UNIX: i64 = 1_762_750_000;
        let batch_max = usize::from(features::melt::PENDING_SETTLE_BATCH_MAX.get());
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
                "crons-melt-panicked-page-test",
                std::num::NonZeroU16::new(4).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            clock,
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let melts =
            seed_pending_melts(&pool, &mint_keys, &current, START_UNIX, batch_max + 1).await;

        let (_release_tx, release_rx) = tokio::sync::watch::channel(true);
        let mut plans: std::collections::HashMap<_, _> = melts
            .iter()
            .map(|melt| {
                let state = crate::lightning::PaymentState::InFlight;
                (melt.payment_hash, TrackPlan::Immediate(state))
            })
            .collect();
        plans.insert(
            melts[0].payment_hash,
            TrackPlan::GatedPanic { gate: release_rx, message: "poisoned melt" },
        );
        plans.insert(
            melts[batch_max].payment_hash,
            TrackPlan::Immediate(crate::lightning::PaymentState::Succeeded {
                preimage: melts[batch_max].preimage,
                fee_paid_satoshis: 1,
            }),
        );
        let context = crate::cron::Context {
            database: database.clone(),
            lightning: std::sync::Arc::new(StubLightning::new(plans)),
            mint_keys,
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let cursor = std::sync::Arc::new(crate::crons::PendingMeltsCursor::starting_after(None));
        let (stop, _guard) = stop::new();

        let (panicked_context, panicked_stop, panicked_cursor) =
            (context.clone(), stop.clone(), std::sync::Arc::clone(&cursor));
        let panicked = tokio::spawn(async move {
            database::within(
                database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
                crate::crons::settle_pending_melts_once(
                    &panicked_context,
                    &panicked_stop,
                    features::melt::PENDING_SETTLE_AGE,
                    &panicked_cursor,
                ),
            )
            .await
        })
        .await
        .unwrap_err();
        assert!(panicked.is_panic());
        assert!(cursor.load().is_some());

        let next = database::within(
            database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
            crate::crons::settle_pending_melts_once(
                &context,
                &stop,
                features::melt::PENDING_SETTLE_AGE,
                &cursor,
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            next,
            crate::crons::PendingMeltsChecked {
                settled: 1,
                failed: 0,
                still_pending: 0,
                end: crate::cron::JobEnd::Finished,
            }
        );
        assert_eq!(cursor.load(), None);
    }

    struct MetricHarness {
        exporter: opentelemetry_sdk::metrics::InMemoryMetricExporter,
        provider: opentelemetry_sdk::metrics::SdkMeterProvider,
        metrics: crate::crons::SolvencyMetrics,
    }

    impl MetricHarness {
        fn new() -> Self {
            use opentelemetry::metrics::MeterProvider as _;

            let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
            let reader =
                opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
            let provider =
                opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
            let meter = provider.meter("serialmint");
            let metrics = crate::crons::SolvencyMetrics::new(&meter);
            Self { exporter, provider, metrics }
        }

        fn collect(self) -> Vec<opentelemetry_sdk::metrics::data::ResourceMetrics> {
            self.provider.force_flush().unwrap();
            let collected = self.exporter.get_finished_metrics().unwrap();
            self.provider.shutdown().unwrap();
            collected
        }
    }

    fn gauge_points(
        collected: &[opentelemetry_sdk::metrics::data::ResourceMetrics],
        name: &str,
    ) -> Vec<(u64, std::collections::BTreeMap<String, String>)> {
        let Some(last) = collected.last() else {
            return Vec::new();
        };
        last.scope_metrics()
            .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
            .filter(|metric| metric.name() == name)
            .flat_map(|metric| {
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                    opentelemetry_sdk::metrics::data::MetricData::Gauge(gauge),
                ) = metric.data()
                else {
                    panic!("{name} must be a u64 gauge");
                };
                gauge
                    .data_points()
                    .map(|point| {
                        let attrs = point
                            .attributes()
                            .map(|kv| (kv.key.as_str().to_owned(), kv.value.as_str().into_owned()))
                            .collect();
                        (point.value(), attrs)
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn counter_points(
        collected: &[opentelemetry_sdk::metrics::data::ResourceMetrics],
        name: &str,
    ) -> Vec<(u64, std::collections::BTreeMap<String, String>)> {
        let Some(last) = collected.last() else {
            return Vec::new();
        };
        last.scope_metrics()
            .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
            .filter(|metric| metric.name() == name)
            .flat_map(|metric| {
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                    opentelemetry_sdk::metrics::data::MetricData::Sum(sum),
                ) = metric.data()
                else {
                    panic!("{name} must be a u64 counter");
                };
                sum.data_points()
                    .map(|point| {
                        let attrs = point
                            .attributes()
                            .map(|kv| (kv.key.as_str().to_owned(), kv.value.as_str().into_owned()))
                            .collect();
                        (point.value(), attrs)
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    async fn setup_solvency_context(
        reserves: Result<features::solvency::LndBalances, features::solvency::ReserveBalanceError>,
    ) -> (
        database::testing::TestDatabase,
        crate::cron::Context,
        std::sync::Arc<StubLightning>,
        database::queries::keysets::ActiveKeyset,
        cashu::Point,
    ) {
        let test_database = database::testing::test_database().await;
        let (database, _close) = database_runtime::Database::build_with_budgeting(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "crons-solvency-test",
                std::num::NonZeroU16::new(2).unwrap(),
                database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            ),
            database::Budgeting::Required,
        );
        let pool = database.pool();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let features::keysets::BootOutcome::CreatedInitial(keyset) =
            database::within(database::Budget::of(1), features::keysets::boot(&pool, &mint_keys))
                .await
                .unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let derived = mint_keys.active_keyset_for(&keyset).unwrap();
        let amount = database::queries::Denomination::new(16).unwrap();
        let blinding = cashu::Scalar::from_bytes(&[0x33; cashu::SCALAR_BYTES]).unwrap();
        let blinded = cashu::blind(b"cron-solvency-secret", &blinding).unwrap();
        let signed = cashu::sign_with_dleq(derived.secret_key(amount), &blinded).unwrap();
        let signature_point = signed.blinded_signature;
        let new_signature = database::queries::blind_signatures::NewBlindSignature::new(
            &keyset, blinded, amount, signed,
        );
        let batch = database::queries::NonEmptyBatch::try_from_vec(vec![new_signature]).unwrap();
        database::within(
            database::Budget::of(1),
            database.write(async |connection| {
                database::queries::blind_signatures::insert_batch(
                    connection,
                    &batch,
                    database::queries::blind_signatures::SignatureQuote::Swap,
                    None,
                )
                .await
            }),
        )
        .await
        .unwrap();

        let lightning = std::sync::Arc::new(StubLightning::with_reserves(reserves));
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = lightning.clone();
        let context = crate::cron::Context {
            database,
            lightning: lightning_client,
            mint_keys,
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        (test_database, context, lightning, keyset, signature_point)
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum CapturedValue {
        U64(u64),
        Str(String),
        Debug(String),
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct CapturedEvent {
        level: tracing::Level,
        message: String,
        fields: std::collections::BTreeMap<String, CapturedValue>,
    }

    fn event_fields(
        entries: &[(&str, CapturedValue)],
    ) -> std::collections::BTreeMap<String, CapturedValue> {
        let mut fields = std::collections::BTreeMap::new();
        for (key, value) in entries {
            let previous = fields.insert((*key).to_owned(), value.clone());
            assert!(previous.is_none(), "duplicate expected tracing field `{key}`");
        }
        assert_eq!(fields.len(), entries.len());
        fields
    }

    #[derive(Clone)]
    struct EventCapture {
        events: std::sync::Arc<std::sync::Mutex<Vec<CapturedEvent>>>,
    }

    impl EventCapture {
        fn new() -> Self {
            Self { events: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())) }
        }

        fn subscriber(&self) -> impl tracing::Subscriber + Send + Sync {
            use tracing_subscriber::layer::SubscriberExt as _;

            tracing_subscriber::registry().with(self.clone())
        }

        fn events(&self) -> Vec<CapturedEvent> {
            self.events.lock().unwrap().clone()
        }
    }

    #[derive(Default)]
    struct EventRecorder {
        message: Option<String>,
        fields: std::collections::BTreeMap<String, CapturedValue>,
    }

    impl EventRecorder {
        fn record_field(&mut self, field: &tracing::field::Field, value: CapturedValue) {
            assert_ne!(field.name(), "message");
            let previous = self.fields.insert(field.name().to_owned(), value);
            assert!(previous.is_none(), "duplicate tracing field `{}`", field.name());
        }

        fn record_message(&mut self, message: String) {
            let previous = self.message.replace(message);
            assert!(previous.is_none(), "duplicate tracing event message");
        }
    }

    impl tracing::field::Visit for EventRecorder {
        fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
            self.record_field(field, CapturedValue::U64(value));
        }

        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            if field.name() == "message" {
                self.record_message(value.to_owned());
            } else {
                self.record_field(field, CapturedValue::Str(value.to_owned()));
            }
        }

        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            let formatted = format!("{value:?}");
            if field.name() == "message" {
                self.record_message(formatted);
            } else {
                self.record_field(field, CapturedValue::Debug(formatted));
            }
        }
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for EventCapture {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if event.metadata().target() != "serialmint::crons" {
                return;
            }
            let mut recorder = EventRecorder::default();
            event.record(&mut recorder);
            let message = recorder.message.expect("captured tracing event must record a message");
            self.events.lock().unwrap().push(CapturedEvent {
                level: *event.metadata().level(),
                message,
                fields: recorder.fields,
            });
        }
    }

    #[tokio::test]
    async fn check_solvency_emits_metrics_and_fails_cron_on_deficit_or_ledger_anomaly() {
        use tracing::instrument::WithSubscriber as _;

        let solvent_reserves = features::solvency::LndBalances {
            channel_local_satoshis: 10,
            onchain_confirmed_satoshis: 10,
            ..features::solvency::LndBalances::default()
        };
        let (test_database, context, lightning, keyset, signature_point) =
            setup_solvency_context(Ok(solvent_reserves)).await;
        let (stop, _guard) = stop::new();

        let harness = MetricHarness::new();
        let solvent_events = EventCapture::new();
        let checked = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &harness.metrics),
        )
        .with_subscriber(solvent_events.subscriber())
        .await
        .unwrap();
        assert!(checked.solvent);
        assert_eq!(checked.deficit_satoshis, 0);
        assert_eq!(checked.uncovered_deficit_satoshis, 0);
        assert_eq!(checked.channel_limbo_satoshis, 0);
        assert_eq!(checked.ledger_anomalies, 0);
        assert_eq!(checked.total_liabilities_satoshis, 16);
        assert_eq!(checked.total_reserves_satoshis, 20);
        assert_eq!(
            solvent_events.events(),
            vec![CapturedEvent {
                level: tracing::Level::DEBUG,
                message: "mint solvency check passed".to_owned(),
                fields: event_fields(&[
                    ("total_outstanding_satoshis", CapturedValue::U64(16)),
                    ("paid_unminted_satoshis", CapturedValue::U64(0)),
                    ("pending_melt_amount_satoshis", CapturedValue::U64(0)),
                    ("pending_melt_fee_reserve_satoshis", CapturedValue::U64(0)),
                    ("total_liabilities_satoshis", CapturedValue::U64(16)),
                    ("total_reserves_satoshis", CapturedValue::U64(20)),
                    ("channel_limbo_satoshis", CapturedValue::U64(0)),
                ]),
            }]
        );
        let collected = harness.collect();
        let outstanding = gauge_points(&collected, "serialmint.outstanding_satoshis");
        assert_eq!(outstanding.len(), 1);
        assert_eq!(outstanding[0].0, 16);
        assert_eq!(
            outstanding[0].1.get("keyset.id").map(String::as_str),
            Some(keyset.keyset_id().to_hex().as_str())
        );
        assert_eq!(outstanding[0].1.get("keyset.unit").map(String::as_str), Some("sat"));
        assert_eq!(gauge_points(&collected, "serialmint.total_liabilities_satoshis")[0].0, 16);
        assert_eq!(gauge_points(&collected, "serialmint.channel_balance_satoshis")[0].0, 10);
        assert_eq!(gauge_points(&collected, "serialmint.channel_limbo_satoshis")[0].0, 0);
        assert_eq!(gauge_points(&collected, "serialmint.total_reserves_satoshis")[0].0, 20);
        assert_eq!(gauge_points(&collected, "serialmint.solvency.deficit_satoshis")[0].0, 0);
        assert_eq!(
            gauge_points(&collected, "serialmint.solvency.uncovered_deficit_satoshis")[0].0,
            0
        );
        assert_eq!(gauge_points(&collected, "serialmint.solvency.ledger_anomalies")[0].0, 0);
        assert_eq!(gauge_points(&collected, "serialmint.solvency.solvent")[0].0, 1);
        assert_eq!(
            counter_points(&collected, "serialmint.solvency.reserve_check_errors"),
            Vec::new()
        );

        assert_eq!(
            crate::crons::CHECK_SOLVENCY.run_caught(context.clone(), stop.clone()).await,
            database::queries::cron_runs::Ended::Success
        );

        lightning.set_reserves(Ok(features::solvency::LndBalances {
            channel_local_satoshis: 10,
            channel_limbo_satoshis: 6,
            onchain_confirmed_satoshis: 0,
            ..features::solvency::LndBalances::default()
        }));
        let limbo_harness = MetricHarness::new();
        let limbo_events = EventCapture::new();
        let limbo_checked = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &limbo_harness.metrics),
        )
        .with_subscriber(limbo_events.subscriber())
        .await
        .unwrap();
        assert!(limbo_checked.solvent);
        assert_eq!(limbo_checked.total_reserves_satoshis, 10);
        assert_eq!(limbo_checked.channel_limbo_satoshis, 6);
        assert_eq!(limbo_checked.deficit_satoshis, 6);
        assert_eq!(limbo_checked.uncovered_deficit_satoshis, 0);
        assert_eq!(
            limbo_events.events(),
            vec![CapturedEvent {
                level: tracing::Level::WARN,
                message: "mint liquid reserves below liabilities, covered by channel limbo balance"
                    .to_owned(),
                fields: event_fields(&[
                    ("total_outstanding_satoshis", CapturedValue::U64(16)),
                    ("paid_unminted_satoshis", CapturedValue::U64(0)),
                    ("pending_melt_amount_satoshis", CapturedValue::U64(0)),
                    ("pending_melt_fee_reserve_satoshis", CapturedValue::U64(0)),
                    ("total_liabilities_satoshis", CapturedValue::U64(16)),
                    ("total_reserves_satoshis", CapturedValue::U64(10)),
                    ("channel_limbo_satoshis", CapturedValue::U64(6)),
                    ("deficit_satoshis", CapturedValue::U64(6)),
                    ("uncovered_deficit_satoshis", CapturedValue::U64(0)),
                ]),
            }]
        );
        let limbo_collected = limbo_harness.collect();
        assert_eq!(gauge_points(&limbo_collected, "serialmint.channel_limbo_satoshis")[0].0, 6);
        assert_eq!(gauge_points(&limbo_collected, "serialmint.solvency.deficit_satoshis")[0].0, 6);
        assert_eq!(
            gauge_points(&limbo_collected, "serialmint.solvency.uncovered_deficit_satoshis")[0].0,
            0
        );
        assert_eq!(gauge_points(&limbo_collected, "serialmint.solvency.solvent")[0].0, 1);
        assert_eq!(
            crate::crons::CHECK_SOLVENCY.run_caught(context.clone(), stop.clone()).await,
            database::queries::cron_runs::Ended::Success
        );

        lightning.set_reserves(Ok(features::solvency::LndBalances {
            channel_local_satoshis: 10,
            channel_limbo_satoshis: 2,
            onchain_confirmed_satoshis: 0,
            ..features::solvency::LndBalances::default()
        }));
        let deficit_harness = MetricHarness::new();
        let deficit_events = EventCapture::new();
        let deficit_checked = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &deficit_harness.metrics),
        )
        .with_subscriber(deficit_events.subscriber())
        .await
        .unwrap();
        assert!(!deficit_checked.solvent);
        assert_eq!(deficit_checked.deficit_satoshis, 6);
        assert_eq!(deficit_checked.uncovered_deficit_satoshis, 4);
        assert_eq!(deficit_checked.channel_limbo_satoshis, 2);
        assert_eq!(deficit_checked.ledger_anomalies, 0);
        assert_eq!(
            deficit_events.events(),
            vec![CapturedEvent {
                level: tracing::Level::ERROR,
                message: "mint solvency check failed".to_owned(),
                fields: event_fields(&[
                    ("total_outstanding_satoshis", CapturedValue::U64(16)),
                    ("paid_unminted_satoshis", CapturedValue::U64(0)),
                    ("pending_melt_amount_satoshis", CapturedValue::U64(0)),
                    ("pending_melt_fee_reserve_satoshis", CapturedValue::U64(0)),
                    ("total_liabilities_satoshis", CapturedValue::U64(16)),
                    ("total_reserves_satoshis", CapturedValue::U64(10)),
                    ("channel_limbo_satoshis", CapturedValue::U64(2)),
                    ("deficit_satoshis", CapturedValue::U64(6)),
                    ("uncovered_deficit_satoshis", CapturedValue::U64(4)),
                    ("ledger_anomalies", CapturedValue::U64(0)),
                ]),
            }]
        );
        let deficit_collected = deficit_harness.collect();
        assert_eq!(gauge_points(&deficit_collected, "serialmint.channel_limbo_satoshis")[0].0, 2);
        assert_eq!(
            gauge_points(&deficit_collected, "serialmint.solvency.deficit_satoshis")[0].0,
            6
        );
        assert_eq!(
            gauge_points(&deficit_collected, "serialmint.solvency.uncovered_deficit_satoshis")[0].0,
            4
        );
        assert_eq!(
            gauge_points(&deficit_collected, "serialmint.solvency.ledger_anomalies")[0].0,
            0
        );
        assert_eq!(gauge_points(&deficit_collected, "serialmint.solvency.solvent")[0].0, 0);

        assert_eq!(
            crate::crons::CHECK_SOLVENCY.run_caught(context.clone(), stop.clone()).await,
            database::queries::cron_runs::Ended::Failure(
                database::queries::cron_runs::CronError::cut(
                    "mint is insolvent: deficit_satoshis=6, ledger_anomalies=0, \
                     uncovered_deficit_satoshis=4"
                )
            )
        );

        let (pg, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let pg_task = tokio::spawn(connection);
        let excess_hashed = cashu::hash_to_curve(b"cron-solvency-excess-spent").unwrap();
        pg.execute(
            "INSERT INTO proofs (
               hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at
             ) VALUES ($1::bytea, $2, 64, 'cron-solvency-excess-spent', $3::bytea, now(), now())",
            &[
                &excess_hashed.to_compressed_bytes().as_slice(),
                &*keyset.id(),
                &signature_point.to_compressed_bytes().as_slice(),
            ],
        )
        .await
        .unwrap();
        drop(pg);
        pg_task.await.unwrap().unwrap();

        lightning.set_reserves(Ok(features::solvency::LndBalances {
            channel_local_satoshis: 100,
            onchain_confirmed_satoshis: 0,
            ..features::solvency::LndBalances::default()
        }));
        let anomaly_harness = MetricHarness::new();
        let anomaly_checked = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &anomaly_harness.metrics),
        )
        .await
        .unwrap();
        assert!(!anomaly_checked.solvent);
        assert_eq!(anomaly_checked.deficit_satoshis, 0);
        assert_eq!(anomaly_checked.ledger_anomalies, 1);
        let anomaly_collected = anomaly_harness.collect();
        assert_eq!(
            gauge_points(&anomaly_collected, "serialmint.solvency.deficit_satoshis")[0].0,
            0
        );
        assert_eq!(
            gauge_points(&anomaly_collected, "serialmint.solvency.ledger_anomalies")[0].0,
            1
        );
        assert_eq!(gauge_points(&anomaly_collected, "serialmint.solvency.solvent")[0].0, 0);

        assert_eq!(
            crate::crons::CHECK_SOLVENCY.run_caught(context.clone(), stop.clone()).await,
            database::queries::cron_runs::Ended::Failure(
                database::queries::cron_runs::CronError::cut(
                    "mint is insolvent: deficit_satoshis=0, ledger_anomalies=1, \
                     uncovered_deficit_satoshis=0"
                )
            )
        );

        let (pg, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let pg_task = tokio::spawn(connection);
        pg.execute(
            "INSERT INTO mint_quotes (
                quote_sha256, unit, amount, created_at, expires_at, updated_at,
                request, payment_hash, amount_paid, amount_issued, paid_at, issued_at
            ) VALUES (
                decode(repeat('ab', 32), 'hex'), 'sat', 20, now(), now() + interval '1 hour',
                now(), 'lnbcrt20n1p000000q', decode(repeat('cd', 32), 'hex'),
                20, 0, now(), NULL
            )",
            &[],
        )
        .await
        .unwrap();
        pg.execute(
            "INSERT INTO melt_quotes (
                quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                created_at, expires_at, pending_at, pay_message_id, paid_at, fee_paid,
                preimage, state_version
            ) VALUES (
                decode(repeat('ef', 32), 'hex'), 'sat', 11, 3, 'lnbcrt11n1p000000q',
                decode(repeat('fe', 32), 'hex'), now(), now() + interval '1 hour',
                now(), 1, NULL, NULL, NULL, 1
            )",
            &[],
        )
        .await
        .unwrap();
        drop(pg);
        pg_task.await.unwrap().unwrap();

        lightning.set_reserves(Ok(features::solvency::LndBalances {
            channel_local_satoshis: 0,
            channel_limbo_satoshis: 20,
            onchain_confirmed_satoshis: 0,
            ..features::solvency::LndBalances::default()
        }));
        let anomalous_limbo_harness = MetricHarness::new();
        let anomalous_limbo_events = EventCapture::new();
        let anomalous_limbo_checked = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(
                &context,
                &anomalous_limbo_harness.metrics,
            ),
        )
        .with_subscriber(anomalous_limbo_events.subscriber())
        .await
        .unwrap();
        assert!(!anomalous_limbo_checked.solvent);
        assert_eq!(anomalous_limbo_checked.deficit_satoshis, 20);
        assert_eq!(anomalous_limbo_checked.uncovered_deficit_satoshis, 0);
        assert_eq!(anomalous_limbo_checked.ledger_anomalies, 1);
        let keyset_hex = keyset.keyset_id().to_hex();
        assert_eq!(
            anomalous_limbo_events.events(),
            vec![
                CapturedEvent {
                    level: tracing::Level::ERROR,
                    message: "mint ledger anomaly detected: spent proofs exceed issued signatures"
                        .to_owned(),
                    fields: event_fields(&[
                        ("keyset_id", CapturedValue::Debug(keyset_hex)),
                        ("unit", CapturedValue::Str("sat".to_owned())),
                        ("issued_satoshis", CapturedValue::U64(16)),
                        ("spent_satoshis", CapturedValue::U64(64)),
                        ("excess_spent_satoshis", CapturedValue::U64(48)),
                    ]),
                },
                CapturedEvent {
                    level: tracing::Level::ERROR,
                    message: "mint solvency check failed".to_owned(),
                    fields: event_fields(&[
                        ("total_outstanding_satoshis", CapturedValue::U64(0)),
                        ("paid_unminted_satoshis", CapturedValue::U64(20)),
                        ("pending_melt_amount_satoshis", CapturedValue::U64(11)),
                        ("pending_melt_fee_reserve_satoshis", CapturedValue::U64(3)),
                        ("total_liabilities_satoshis", CapturedValue::U64(20)),
                        ("total_reserves_satoshis", CapturedValue::U64(0)),
                        ("channel_limbo_satoshis", CapturedValue::U64(20)),
                        ("deficit_satoshis", CapturedValue::U64(20)),
                        ("uncovered_deficit_satoshis", CapturedValue::U64(0)),
                        ("ledger_anomalies", CapturedValue::U64(1)),
                    ]),
                },
            ]
        );
        assert_eq!(
            crate::crons::CHECK_SOLVENCY.run_caught(context.clone(), stop).await,
            database::queries::cron_runs::Ended::Failure(
                database::queries::cron_runs::CronError::cut(
                    "mint is insolvent: deficit_satoshis=20, ledger_anomalies=1, \
                     uncovered_deficit_satoshis=0"
                )
            )
        );

        lightning.set_reserves(Err(features::solvency::ReserveBalanceError::Unavailable(
            "lnd offline".to_owned(),
        )));
        let offline_harness = MetricHarness::new();
        let offline_error = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &offline_harness.metrics),
        )
        .await
        .unwrap_err();
        assert_eq!(offline_error.to_string(), "lnd offline");
        let offline_collected = offline_harness.collect();
        assert_eq!(
            gauge_points(&offline_collected, "serialmint.solvency.ledger_anomalies")[0].0,
            1
        );
        assert_eq!(gauge_points(&offline_collected, "serialmint.solvency.solvent"), Vec::new());
    }

    #[tokio::test]
    async fn check_solvency_records_reserve_check_errors_without_stale_evaluation_gauges() {
        let (_test_database, context, lightning, _keyset, _signature) = setup_solvency_context(
            Err(features::solvency::ReserveBalanceError::Unavailable("lnd offline".to_owned())),
        )
        .await;

        let unavailable_harness = MetricHarness::new();
        let err = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &unavailable_harness.metrics),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("lnd offline"), "{err}");
        let unavailable_collected = unavailable_harness.collect();
        let unavailable_errors =
            counter_points(&unavailable_collected, "serialmint.solvency.reserve_check_errors");
        assert_eq!(unavailable_errors.len(), 1);
        assert_eq!(unavailable_errors[0].0, 1);
        assert_eq!(unavailable_errors[0].1.get("reason").map(String::as_str), Some("unavailable"));
        for gauge in [
            "serialmint.outstanding_satoshis",
            "serialmint.total_liabilities_satoshis",
            "serialmint.channel_balance_satoshis",
            "serialmint.channel_limbo_satoshis",
            "serialmint.total_reserves_satoshis",
            "serialmint.solvency.deficit_satoshis",
            "serialmint.solvency.uncovered_deficit_satoshis",
            "serialmint.solvency.solvent",
        ] {
            assert_eq!(gauge_points(&unavailable_collected, gauge), Vec::new(), "{gauge}");
        }
        assert_eq!(
            gauge_points(&unavailable_collected, "serialmint.solvency.ledger_anomalies")[0].0,
            0
        );

        lightning.set_reserves(Err(features::solvency::ReserveBalanceError::WalletUnavailable {
            channel_local_satoshis: 42,
            message: "wallet permission denied".to_owned(),
        }));
        let wallet_harness = MetricHarness::new();
        let wallet_err = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &wallet_harness.metrics),
        )
        .await
        .unwrap_err();
        assert!(wallet_err.to_string().contains("wallet permission denied"), "{wallet_err}");
        let wallet_collected = wallet_harness.collect();
        let wallet_errors =
            counter_points(&wallet_collected, "serialmint.solvency.reserve_check_errors");
        assert_eq!(wallet_errors.len(), 1);
        assert_eq!(wallet_errors[0].0, 1);
        assert_eq!(
            wallet_errors[0].1.get("reason").map(String::as_str),
            Some("wallet_unavailable")
        );
        assert_eq!(gauge_points(&wallet_collected, "serialmint.channel_balance_satoshis")[0].0, 42);
        for gauge in [
            "serialmint.outstanding_satoshis",
            "serialmint.total_liabilities_satoshis",
            "serialmint.channel_limbo_satoshis",
            "serialmint.total_reserves_satoshis",
            "serialmint.solvency.deficit_satoshis",
            "serialmint.solvency.uncovered_deficit_satoshis",
            "serialmint.solvency.solvent",
        ] {
            assert_eq!(gauge_points(&wallet_collected, gauge), Vec::new(), "{gauge}");
        }

        lightning.set_reserves(Ok(features::solvency::LndBalances {
            channel_local_satoshis: u64::MAX,
            onchain_confirmed_satoshis: 1,
            ..features::solvency::LndBalances::default()
        }));
        let overflow_harness = MetricHarness::new();
        let overflow_error = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &overflow_harness.metrics),
        )
        .await
        .unwrap_err();
        assert_eq!(overflow_error.to_string(), "LND reserve total exceeds u64");
        let overflow_collected = overflow_harness.collect();
        let overflow_errors =
            counter_points(&overflow_collected, "serialmint.solvency.reserve_check_errors");
        assert_eq!(overflow_errors.len(), 1);
        assert_eq!(overflow_errors[0].0, 1);
        assert_eq!(overflow_errors[0].1.get("reason").map(String::as_str), Some("unavailable"));
    }

    #[tokio::test]
    async fn check_solvency_asks_lnd_while_the_database_still_works_on_the_report() {
        let reserves = features::solvency::LndBalances {
            channel_local_satoshis: 16,
            ..features::solvency::LndBalances::default()
        };
        let (test_database, context, lightning, _keyset, _signature) =
            setup_solvency_context(Ok(reserves)).await;
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client
            .batch_execute("BEGIN; LOCK TABLE keyset_balance_deltas IN ACCESS EXCLUSIVE MODE")
            .await
            .unwrap();

        let harness = MetricHarness::new();
        let check = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &harness.metrics),
        );
        let release = async {
            let asked = lightning.reserves_asked.notified();
            tokio::time::timeout(std::time::Duration::from_secs(10), asked).await.unwrap();
            client.batch_execute("COMMIT").await.unwrap();
        };
        let (checked, ()) = tokio::join!(check, release);

        assert!(checked.unwrap().solvent);
    }

    #[tokio::test]
    async fn check_solvency_reports_the_database_error_and_no_metric_when_lnd_fails_too() {
        let (test_database, context, _lightning, _keyset, _signature) = setup_solvency_context(
            Err(features::solvency::ReserveBalanceError::Unavailable("lnd offline".to_owned())),
        )
        .await;
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client
            .batch_execute("ALTER TABLE keyset_balance_deltas RENAME TO keyset_balance_deltas_gone")
            .await
            .unwrap();

        let harness = MetricHarness::new();
        let error = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &harness.metrics),
        )
        .await
        .unwrap_err();

        assert!(error.downcast_ref::<database::Error>().is_some(), "{error}");
        let collected = harness.collect();
        assert_eq!(gauge_points(&collected, "serialmint.solvency.ledger_anomalies"), Vec::new());
        assert_eq!(
            counter_points(&collected, "serialmint.solvency.reserve_check_errors"),
            Vec::new()
        );
    }

    struct StubPayingAccount {
        result: std::sync::Mutex<Result<u64, features::solvency::ReserveBalanceError>>,
    }

    impl StubPayingAccount {
        fn new(result: Result<u64, features::solvency::ReserveBalanceError>) -> Self {
            Self { result: std::sync::Mutex::new(result) }
        }

        fn set(&self, result: Result<u64, features::solvency::ReserveBalanceError>) {
            *self.result.lock().unwrap() = result;
        }
    }

    impl features::solvency::PayingAccount for StubPayingAccount {
        fn balance_satoshis(&self) -> features::solvency::PayingAccountFuture<'_> {
            let result = self.result.lock().unwrap().clone();
            Box::pin(async move { result })
        }
    }

    #[tokio::test]
    async fn check_solvency_emits_paying_account_and_liabilities_max_metrics() {
        let reserves = features::solvency::LndBalances {
            channel_local_satoshis: 20,
            ..features::solvency::LndBalances::default()
        };
        let (_test_database, mut context, lightning, _keyset, _signature) =
            setup_solvency_context(Ok(reserves)).await;
        let (stop, _guard) = stop::new();

        let unset_harness = MetricHarness::new();
        let unset_checked = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &unset_harness.metrics),
        )
        .await
        .unwrap();
        assert!(unset_checked.solvent);
        let unset_collected = unset_harness.collect();
        assert_eq!(
            gauge_points(&unset_collected, "serialmint.paying_account.balance_satoshis"),
            Vec::new()
        );
        assert_eq!(
            counter_points(&unset_collected, "serialmint.paying_account.check_errors"),
            Vec::new()
        );
        assert_eq!(
            gauge_points(&unset_collected, "serialmint.liabilities_max_satoshis"),
            Vec::new()
        );

        let account = std::sync::Arc::new(StubPayingAccount::new(Ok(50_000)));
        context.paying_account = Some(account.clone());
        context.mint_limits = features::mint::MintLimits::DEFAULT
            .with_liabilities_max(std::num::NonZeroU64::new(100_000));

        let configured_harness = MetricHarness::new();
        let configured_checked = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &configured_harness.metrics),
        )
        .await
        .unwrap();
        assert!(configured_checked.solvent);
        let configured_collected = configured_harness.collect();
        assert_eq!(
            gauge_points(&configured_collected, "serialmint.paying_account.balance_satoshis")[0].0,
            50_000
        );
        assert_eq!(
            counter_points(&configured_collected, "serialmint.paying_account.check_errors"),
            Vec::new()
        );
        assert_eq!(
            gauge_points(&configured_collected, "serialmint.liabilities_max_satoshis")[0].0,
            100_000
        );

        lightning.set_reserves(Err(features::solvency::ReserveBalanceError::Unavailable(
            "lnd offline".to_owned(),
        )));
        let offline_harness = MetricHarness::new();
        let offline_error = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &offline_harness.metrics),
        )
        .await
        .unwrap_err();
        assert_eq!(offline_error.to_string(), "lnd offline");
        let offline_collected = offline_harness.collect();
        assert_eq!(
            gauge_points(&offline_collected, "serialmint.paying_account.balance_satoshis")[0].0,
            50_000
        );
        assert_eq!(
            gauge_points(&offline_collected, "serialmint.liabilities_max_satoshis")[0].0,
            100_000
        );

        lightning.set_reserves(Ok(reserves));
        account.set(Err(features::solvency::ReserveBalanceError::Unavailable(
            "litd unreachable".to_owned(),
        )));
        let unavailable_harness = MetricHarness::new();
        let unavailable_checked = database::within(
            database::Budget::of(1),
            crate::crons::check_solvency_once_with_metrics(&context, &unavailable_harness.metrics),
        )
        .await
        .unwrap();
        assert!(unavailable_checked.solvent);
        let unavailable_collected = unavailable_harness.collect();
        assert_eq!(
            gauge_points(&unavailable_collected, "serialmint.paying_account.balance_satoshis"),
            Vec::new()
        );
        let check_errors =
            counter_points(&unavailable_collected, "serialmint.paying_account.check_errors");
        assert_eq!(check_errors.len(), 1);
        assert_eq!(check_errors[0].0, 1);
        assert_eq!(
            gauge_points(&unavailable_collected, "serialmint.liabilities_max_satoshis")[0].0,
            100_000
        );
        assert_eq!(gauge_points(&unavailable_collected, "serialmint.solvency.solvent")[0].0, 1);
        assert_eq!(
            crate::crons::CHECK_SOLVENCY.run_caught(context, stop).await,
            database::queries::cron_runs::Ended::Success
        );
    }

    #[tokio::test]
    async fn prune_expired_outbox_deletes_old_expired_rows_and_keeps_recent_dead_and_live() {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(5)).unwrap();
        let options =
            database_runtime::PoolOptions::new("test", std::num::NonZeroU16::new(2).unwrap(), wait);
        let (database, _close) = database_runtime::Database::build_with_budgeting(
            test_database.database_url(),
            options,
            database::Budgeting::WhenScoped,
        );
        let pool = database.pool();
        let lightning: std::sync::Arc<dyn crate::lightning::Lightning> =
            std::sync::Arc::new(crate::lightning::FakeLightning::new());
        let context = crate::cron::Context {
            database: database.clone(),
            lightning,
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();

        let address = database::queries::outbox::Address::new("mint-invoice-requested");
        let payload =
            database::queries::outbox::Payload::new(serde_json::json!({"ok": true})).unwrap();
        let ttl = database::queries::outbox::TimeToLive::new(std::time::Duration::from_secs(5));
        let (old_expired_1, old_expired_2, recent_expired, dead_id, live_id) = pool
            .write(async move |connection| {
                let old_1 = database::queries::outbox::send(
                    connection,
                    address,
                    &payload,
                    database::queries::outbox::Kind::Expiring(ttl),
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                let old_2 = database::queries::outbox::send(
                    connection,
                    address,
                    &payload,
                    database::queries::outbox::Kind::Expiring(ttl),
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                let recent = database::queries::outbox::send(
                    connection,
                    address,
                    &payload,
                    database::queries::outbox::Kind::Expiring(ttl),
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                let dead = database::queries::outbox::send(
                    connection,
                    address,
                    &payload,
                    database::queries::outbox::Kind::Lasting,
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                let live = database::queries::outbox::send(
                    connection,
                    address,
                    &payload,
                    database::queries::outbox::Kind::Lasting,
                    database::queries::outbox::Policy::DEFAULT,
                    database::queries::outbox::Concurrency::Concurrent,
                )
                .await?;
                Ok((old_1, old_2, recent, dead, live))
            })
            .await
            .unwrap();

        let (pg, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let pg_task = tokio::spawn(connection);
        pg.execute(
            "UPDATE outbox \
             SET created_at = now() - interval '30 hours', \
                 available_at = now() - interval '30 hours', \
                 expires_at = now() - interval '29 hours', \
                 expired_at = now() - interval '25 hours' \
             WHERE id = ANY($1)",
            &[&vec![*old_expired_1, *old_expired_2]],
        )
        .await
        .unwrap();
        pg.execute(
            "UPDATE outbox \
             SET created_at = now() - interval '2 hours', \
                 available_at = now() - interval '2 hours', \
                 expires_at = now() - interval '1 hour', \
                 expired_at = now() - interval '1 hour' \
             WHERE id = $1",
            &[&*recent_expired],
        )
        .await
        .unwrap();
        pg.execute(
            "UPDATE outbox \
             SET dead_at = now(), attempts = tries_max, last_error = 'boom' \
             WHERE id = $1",
            &[&*dead_id],
        )
        .await
        .unwrap();

        let deleted = database::within(
            crate::crons::PRUNE_EXPIRED_OUTBOX.transactions(),
            crate::crons::prune_expired_outbox_once(&context, &stop),
        )
        .await
        .unwrap();
        assert_eq!(deleted.rows, 2);
        assert_eq!(deleted.end, crate::cron::JobEnd::Finished);

        let states = pool
            .read(async move |connection| {
                database::queries::outbox::message_states(
                    connection,
                    &[old_expired_1, old_expired_2, recent_expired, dead_id, live_id],
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(
            states.get(&old_expired_1),
            Some(&database::queries::outbox::MessageState::Finished)
        );
        assert_eq!(
            states.get(&old_expired_2),
            Some(&database::queries::outbox::MessageState::Finished)
        );
        assert_eq!(
            states.get(&recent_expired),
            Some(&database::queries::outbox::MessageState::Expired)
        );
        assert_eq!(
            states.get(&dead_id),
            Some(&database::queries::outbox::MessageState::Dead { revivals: 0 })
        );
        assert_eq!(states.get(&live_id), Some(&database::queries::outbox::MessageState::Live));

        drop(pg);
        pg_task.await.unwrap().unwrap();
    }
}
