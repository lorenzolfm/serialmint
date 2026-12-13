pub const ARCHIVED_FOR: std::time::Duration = std::time::Duration::from_hours(30 * 24);

pub const PURGE_BATCH_ROWS_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(1000).unwrap();

pub const PURGE_BATCHES_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(50).unwrap();

pub const EXPIRE_QUOTES_BATCHES_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(25).unwrap();

pub const PURGE_ARCHIVED: crate::cron::Cron = crate::cron::Cron::new(
    "purge-archived-samples",
    std::time::Duration::from_hours(1),
    std::time::Duration::from_secs(60),
    database::Budget::of(PURGE_BATCHES_MAX.get()),
    |context, stop| {
        Box::pin(async move {
            let batch = || {
                context.database.write(async |connection| {
                    let before = connection.now().get() - ARCHIVED_FOR;
                    database::queries::samples::delete_archived_before(
                        connection,
                        before,
                        PURGE_BATCH_ROWS_MAX,
                    )
                    .await
                })
            };
            let (rows_max, batches_max) = (PURGE_BATCH_ROWS_MAX, PURGE_BATCHES_MAX);
            let deleted =
                crate::cron::delete_in_batches(&stop, rows_max, batches_max, batch).await?;
            tracing::info!(purged = deleted.rows, "purged the samples archived long ago");
            Ok(deleted.end)
        })
    },
);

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
    let cursor = features::mint::read_cursor(&pool).await?;
    let settled = context.lightning.settled_invoices_after(cursor).await?;
    assert!(
        settled.len() <= features::mint::SETTLED_BATCH_MAX,
        "lightning backend returned {} settled invoices, exceeding SETTLED_BATCH_MAX",
        settled.len()
    );
    let outcome = features::mint::paid(&pool, settled).await?;
    if let Some(new_cursor) = outcome.cursor {
        assert!(new_cursor >= cursor, "lightning cursor moved backwards");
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
        context.database.write(async |connection| {
            let now = connection.now().get();
            database::queries::mint_quotes::delete_unpaid_expired_before(
                connection,
                now,
                PURGE_BATCH_ROWS_MAX,
            )
            .await
        })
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
    PURGE_ARCHIVED,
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
}
