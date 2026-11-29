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
        let quote_digest =
            database::queries::mint_quotes::QuoteDigest::from_hex(&requested.quote_digest_hex)?;
        let pool = context.database.pool();
        let (amount_satoshis, memo, expiry_seconds) =
            match features::mint::pending_invoice(&pool, quote_digest).await? {
                features::mint::PendingInvoiceOutcome::Pending {
                    amount,
                    description,
                    remaining_expiry_seconds,
                } => (amount, description.unwrap_or_default(), remaining_expiry_seconds),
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
        tracing::info!(
            message.id = %*id,
            recorded = matches!(recorded, features::mint::RecordInvoiceOutcome::Recorded(_)),
            "mint invoice requested"
        );
        Ok(())
    }
}

pub static HANDLERS: &[crate::outbox::Handler] = &[
    crate::outbox::Handler::outside::<features::samples::Created>(),
    crate::outbox::Handler::outside::<features::mint::InvoiceRequested>(),
];
