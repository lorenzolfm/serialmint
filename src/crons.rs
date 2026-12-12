pub const ARCHIVED_FOR: std::time::Duration = std::time::Duration::from_hours(30 * 24);

pub const PURGE_BATCH_ROWS_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(1000).unwrap();

pub const PURGE_BATCHES_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(50).unwrap();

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
    std::time::Duration::from_secs(2),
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

pub static CRONS: &[crate::cron::Cron] =
    &[PURGE_ARCHIVED, EXPIRE_ENROLMENTS, EXPIRE_CHALLENGES, SETTLE_MINT_INVOICES];

#[cfg(test)]
mod tests {
    #[test]
    fn settle_mint_invoices_cron_matches_its_schedule_contract() {
        assert_eq!(crate::crons::SETTLE_MINT_INVOICES.key().get(), "settle-mint-invoices");
        assert_eq!(
            crate::crons::SETTLE_MINT_INVOICES.interval().get(),
            std::time::Duration::from_secs(2)
        );
        assert_eq!(
            crate::crons::SETTLE_MINT_INVOICES.timeout().get(),
            std::time::Duration::from_secs(10)
        );
    }
}
