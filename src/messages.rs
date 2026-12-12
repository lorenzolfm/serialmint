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

pub static HANDLERS: &[crate::outbox::Handler] = &[
    crate::outbox::Handler::outside::<features::samples::Created>(),
    crate::outbox::Handler::outside::<features::mint::InvoiceRequested>(),
];
