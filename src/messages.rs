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

impl crate::outbox::Outside for features::samples::Created {
    const TRANSACTIONS: database::Budget = database::Budget::of(0);

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "a stand-in for a call outside, which a copy's handler awaits"
    )]
    async fn handle(
        _context: crate::outbox::Context,
        id: crate::outbox::MessageId,
        created: Self,
    ) -> Result<(), crate::outbox::Error> {
        let public_id = created.public_id;
        tracing::info!(message.id = %*id, sample.public_id = %public_id, "a sample was created");
        Ok(())
    }
}

impl crate::outbox::Outside for features::mint::InvoiceRequested {
    const TRANSACTIONS: database::Budget = database::Budget::of(2);

    async fn handle(
        context: crate::outbox::Context,
        id: crate::outbox::MessageId,
        requested: Self,
    ) -> Result<(), crate::outbox::Error> {
        let quote_digest = requested.quote_digest;
        let pool = context.database.pool();
        let (amount_satoshis, memo, expiry_seconds) =
            match features::mint::pending_invoice(&pool, quote_digest).await? {
                features::mint::PendingInvoiceOutcome::Pending {
                    amount,
                    description,
                    remaining_expiry_seconds,
                } => (amount, description, remaining_expiry_seconds),
                features::mint::PendingInvoiceOutcome::AlreadyHasInvoice
                | features::mint::PendingInvoiceOutcome::Expired
                | features::mint::PendingInvoiceOutcome::NotFound => return Ok(()),
            };
        let created = context
            .lightning
            .add_invoice(crate::lightning::InvoiceRequest { amount_satoshis, memo, expiry_seconds })
            .await?;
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
    crate::outbox::Handler::outside::<features::samples::Created>(),
    crate::outbox::Handler::outside::<features::mint::InvoiceRequested>(),
    crate::outbox::Handler::outside::<features::melt::PayRequested>(),
];

pub static ADDRESSES: &[crate::outbox::Address] = &[
    features::samples::Created::ADDRESS,
    features::mint::InvoiceRequested::ADDRESS,
    features::melt::PayRequested::ADDRESS,
];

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
}
