use features::outbox::Message as _;

const PAY_REQUEST_CAP: std::time::Duration = std::time::Duration::from_secs(4);

const _: () =
    assert!(PAY_REQUEST_CAP.as_secs() < database::queries::outbox::HANDLING_MAX.as_secs());

#[derive(Debug)]
struct PreimageMismatchError;

impl std::fmt::Display for PreimageMismatchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("lightning node returned preimage that does not match payment hash")
    }
}

impl std::error::Error for PreimageMismatchError {}

impl crate::outbox::Outside for features::mint::InvoiceRequested {
    const TRANSACTIONS: database::Budget = database::Budget::of(2);

    async fn handle(
        context: crate::outbox::Context,
        id: crate::outbox::MessageId,
        requested: Self,
    ) -> Result<(), crate::outbox::Error> {
        let quote_digest = requested.quote_digest;
        let pool = context.database.pool();
        let (amount_satoshis, memo, expires_at) =
            match features::mint::pending_invoice(&pool, quote_digest).await? {
                features::mint::PendingInvoiceOutcome::Pending {
                    amount,
                    description,
                    expires_at,
                } => (amount, description, expires_at),
                features::mint::PendingInvoiceOutcome::AlreadyHasInvoice
                | features::mint::PendingInvoiceOutcome::Expired
                | features::mint::PendingInvoiceOutcome::NotFound => return Ok(()),
            };
        let created = match context
            .lightning
            .add_invoice(crate::lightning::InvoiceRequest { amount_satoshis, memo, expires_at })
            .await?
        {
            crate::lightning::AddInvoiceOutcome::Created(created) => created,
            crate::lightning::AddInvoiceOutcome::Expired => {
                tracing::info!(
                    message.id = %*id,
                    outcome = "expired",
                    "mint invoice request expired before AddInvoice"
                );
                return Ok(());
            },
        };
        let recorded = features::mint::record_invoice(
            &pool,
            quote_digest,
            created.request,
            created.payment_hash,
        )
        .await?;
        match recorded {
            features::mint::RecordInvoiceOutcome::Recorded(_) => {
                tracing::info!(
                    message.id = %*id,
                    outcome = "recorded",
                    "mint invoice requested"
                );
            },
            features::mint::RecordInvoiceOutcome::AlreadyHasInvoice(_) => {
                tracing::info!(
                    message.id = %*id,
                    outcome = "already_has_invoice",
                    "mint invoice requested"
                );
            },
            features::mint::RecordInvoiceOutcome::NotFound => {
                tracing::warn!(
                    message.id = %*id,
                    outcome = "not_found",
                    "mint invoice requested for unknown quote"
                );
            },
        }
        Ok(())
    }
}

impl crate::outbox::Outside for features::melt::PayRequested {
    const TRANSACTIONS: database::Budget = database::Budget::of(2);

    async fn handle(
        context: crate::outbox::Context,
        id: crate::outbox::MessageId,
        requested: Self,
    ) -> Result<(), crate::outbox::Error> {
        let quote_digest =
            database::queries::mint_quotes::QuoteDigest::from_hex(&requested.quote_digest_hex)?;
        let pool = context.database.pool();
        let payment =
            match features::melt::pending_payment(&pool, quote_digest, requested.state_version)
                .await?
            {
                features::melt::PendingPaymentOutcome::Pending(payment) => payment,
                features::melt::PendingPaymentOutcome::NotPending
                | features::melt::PendingPaymentOutcome::NotFound => return Ok(()),
            };
        match context.lightning.track_payment(payment.payment_hash).await? {
            crate::lightning::PaymentState::Succeeded { preimage, fee_paid_satoshis } => {
                let outcome = features::melt::settled(
                    &pool,
                    &context.mint_keys,
                    quote_digest,
                    preimage,
                    fee_paid_satoshis,
                )
                .await?;
                return handle_settle_outcome(id, &outcome);
            },
            crate::lightning::PaymentState::InFlight => {
                tracing::info!(
                    message.id = %*id,
                    "melt payment already in flight; leaving to settle-pending-melts"
                );
                return Ok(());
            },
            crate::lightning::PaymentState::Unknown
            | crate::lightning::PaymentState::Failed { .. } => {},
        }
        match context
            .lightning
            .pay_invoice(crate::lightning::PayInvoiceRequest {
                request: payment.request,
                payment_hash: payment.payment_hash,
                fee_limit_satoshis: payment.fee_reserve,
                timeout: PAY_REQUEST_CAP,
            })
            .await?
        {
            crate::lightning::PaymentOutcome::Succeeded { preimage, fee_paid_satoshis } => {
                let outcome = features::melt::settled(
                    &pool,
                    &context.mint_keys,
                    quote_digest,
                    preimage,
                    fee_paid_satoshis,
                )
                .await?;
                handle_settle_outcome(id, &outcome)?;
            },
            crate::lightning::PaymentOutcome::Failed => {
                let outcome =
                    features::melt::failed(&pool, quote_digest, payment.state_version).await?;
                tracing::info!(
                    message.id = %*id,
                    failed = matches!(outcome, features::melt::FailOutcome::Failed { .. }),
                    "melt payment failed"
                );
            },
            crate::lightning::PaymentOutcome::InFlight => {
                tracing::info!(
                    message.id = %*id,
                    "melt payment still in flight after cap; leaving to settle-pending-melts"
                );
            },
        }
        Ok(())
    }
}

fn handle_settle_outcome(
    id: crate::outbox::MessageId,
    outcome: &features::melt::SettleOutcome,
) -> Result<(), crate::outbox::Error> {
    match outcome {
        features::melt::SettleOutcome::Settled { change_count, .. } => {
            tracing::info!(message.id = %*id, change_count, "melt payment settled");
            Ok(())
        },
        features::melt::SettleOutcome::PreimageMismatch => {
            tracing::error!(
                message.id = %*id,
                "lightning node returned preimage that does not match melt payment hash"
            );
            Err(Box::new(PreimageMismatchError))
        },
        features::melt::SettleOutcome::AlreadySettled
        | features::melt::SettleOutcome::NotPending
        | features::melt::SettleOutcome::NotFound => {
            tracing::debug!(message.id = %*id, "melt payment already resolved");
            Ok(())
        },
    }
}

pub static HANDLERS: &[crate::outbox::Handler] = &[
    crate::outbox::Handler::outside::<features::mint::InvoiceRequested>(),
    crate::outbox::Handler::outside::<features::melt::PayRequested>(),
];

pub static ADDRESSES: &[crate::outbox::Address] =
    &[features::mint::InvoiceRequested::ADDRESS, features::melt::PayRequested::ADDRESS];

#[cfg(test)]
mod tests {
    #[test]
    fn handle_settle_outcome_returns_error_only_on_preimage_mismatch() {
        let id =
            crate::outbox::MessageId::new(database::types::PositiveBigint::try_from(1).unwrap());
        assert!(
            crate::messages::handle_settle_outcome(
                id,
                &features::melt::SettleOutcome::PreimageMismatch
            )
            .is_err()
        );
        assert!(
            crate::messages::handle_settle_outcome(
                id,
                &features::melt::SettleOutcome::AlreadySettled
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn invoice_requested_computes_expiry_at_call_time_and_skips_expired_quotes() {
        use crate::outbox::Outside as _;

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
                "messages-test",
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
        let context = crate::outbox::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
        };

        let features::mint::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            features::mint::quote(&pool, database::queries::keysets::MintUnit::Sat, 21, None, None),
        )
        .await
        .unwrap() else {
            panic!("expected quoted outcome");
        };

        let delayed_now = time::OffsetDateTime::from_unix_timestamp(START_UNIX + 25).unwrap();
        current.store(START_UNIX + 25, std::sync::atomic::Ordering::SeqCst);
        lightning.set_now(Some(delayed_now));
        let id =
            crate::outbox::MessageId::new(database::types::PositiveBigint::try_from(1).unwrap());
        database::within(
            features::mint::InvoiceRequested::TRANSACTIONS,
            features::mint::InvoiceRequested::handle(
                context.clone(),
                id,
                features::mint::InvoiceRequested { quote_digest: quote.core().quote_digest() },
            ),
        )
        .await
        .unwrap();

        let expiry = lightning.last_invoice_expiry_seconds().unwrap();
        let expected = i64::try_from(
            features::mint::QUOTE_LIFE.as_secs()
                - 25
                - crate::lightning::UNARY_RPC_TIMEOUT.as_secs(),
        )
        .unwrap();
        assert_eq!(expiry, expected);
        assert!(
            delayed_now.unix_timestamp()
                + i64::try_from(crate::lightning::UNARY_RPC_TIMEOUT.as_secs()).unwrap()
                + expiry
                <= quote.core().expires_at().unix_timestamp()
        );
        let found =
            database::within(database::Budget::of(1), features::mint::find_quote(&pool, quote_id))
                .await
                .unwrap();
        assert!(matches!(
            found,
            features::mint::FindQuoteOutcome::Found(found)
                if matches!(*found, database::queries::mint_quotes::MintQuote::Unpaid(_))
        ));

        let features::mint::QuoteOutcome::Quoted { quote_id: near_expiry_id, quote: near_expiry } =
            database::within(
                database::Budget::of(1),
                features::mint::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    42,
                    None,
                    None,
                ),
            )
            .await
            .unwrap()
        else {
            panic!("expected quoted outcome");
        };
        let two_seconds_before_expiry =
            near_expiry.core().expires_at() - time::Duration::seconds(2);
        current
            .store(two_seconds_before_expiry.unix_timestamp(), std::sync::atomic::Ordering::SeqCst);
        lightning.set_now(Some(two_seconds_before_expiry));
        let id_two =
            crate::outbox::MessageId::new(database::types::PositiveBigint::try_from(2).unwrap());
        database::within(
            features::mint::InvoiceRequested::TRANSACTIONS,
            features::mint::InvoiceRequested::handle(
                context,
                id_two,
                features::mint::InvoiceRequested {
                    quote_digest: near_expiry.core().quote_digest(),
                },
            ),
        )
        .await
        .unwrap();

        let still_awaiting = database::within(
            database::Budget::of(1),
            features::mint::find_quote(&pool, near_expiry_id),
        )
        .await
        .unwrap();
        assert!(matches!(
            still_awaiting,
            features::mint::FindQuoteOutcome::Found(found)
                if matches!(*found, database::queries::mint_quotes::MintQuote::AwaitingInvoice(_))
        ));
    }
}
