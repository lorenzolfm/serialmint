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
        delivery: crate::outbox::Delivery,
        requested: Self,
    ) -> Result<(), crate::outbox::Error> {
        let id = delivery.id;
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
    const TRANSACTIONS: database::Budget = database::Budget::of(3);

    async fn handle(
        context: crate::outbox::Context,
        delivery: crate::outbox::Delivery,
        requested: Self,
    ) -> Result<(), crate::outbox::Error> {
        let id = delivery.id;
        let quote_digest =
            database::queries::mint_quotes::QuoteDigest::from_hex(&requested.quote_digest_hex)?;
        let pool = context.database.pool();
        let (payment, invoice_expired) =
            match features::melt::pending_payment(&pool, quote_digest, requested.state_version)
                .await?
            {
                features::melt::PendingPaymentOutcome::Pending { payment, invoice_expired } => {
                    (payment, invoice_expired)
                },
                features::melt::PendingPaymentOutcome::NotPending
                | features::melt::PendingPaymentOutcome::NotFound => return Ok(()),
            };
        if invoice_expired || !delivery.is_first_delivery() {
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
                crate::lightning::PaymentState::NotFound
                | crate::lightning::PaymentState::Failed { .. } => {
                    if invoice_expired {
                        let outcome =
                            features::melt::failed(&pool, quote_digest, payment.state_version)
                                .await?;
                        tracing::info!(
                            message.id = %*id,
                            payment_hash = %payment.payment_hash.to_hex(),
                            failed = matches!(outcome, features::melt::FailOutcome::Failed { .. }),
                            reason = "invoice_expired",
                            "melt payment failed before dispatch"
                        );
                        return Ok(());
                    }
                },
            }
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
                    payment_hash = %payment.payment_hash.to_hex(),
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
    fn test_delivery(id: i64, tries: i16, revivals: u32) -> crate::outbox::Delivery {
        use features::outbox::Message as _;

        let id =
            crate::outbox::MessageId::new(database::types::PositiveBigint::try_from(id).unwrap());
        let tries = database::queries::outbox::Try::new(tries, features::melt::PayRequested::RETRY)
            .unwrap();
        crate::outbox::Delivery { id, tries, revivals }
    }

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
        let delivery = test_delivery(1, 1, 0);
        database::within(
            features::mint::InvoiceRequested::TRANSACTIONS,
            features::mint::InvoiceRequested::handle(
                context.clone(),
                delivery,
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
        let delivery_two = test_delivery(2, 1, 0);
        database::within(
            features::mint::InvoiceRequested::TRANSACTIONS,
            features::mint::InvoiceRequested::handle(
                context,
                delivery_two,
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

    fn signed_melt_invoice(
        preimage: database::queries::melt_quotes::PaymentPreimage,
        timestamp_seconds: u64,
        expiry_seconds: u64,
    ) -> String {
        use bitcoin::hashes::Hash as _;

        let secp = bitcoin::secp256k1::Secp256k1::new();
        let secret_key = bitcoin::secp256k1::SecretKey::from_slice(&[0x33; 32]).unwrap();
        let payment_hash =
            bitcoin::hashes::sha256::Hash::from_slice(preimage.payment_hash().as_bytes()).unwrap();
        lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Regtest)
            .description("messages melt test".to_owned())
            .amount_milli_satoshis(10_000)
            .payment_hash(payment_hash)
            .payment_secret(lightning_invoice::PaymentSecret([0x55; 32]))
            .duration_since_epoch(std::time::Duration::from_secs(timestamp_seconds))
            .expiry_time(std::time::Duration::from_secs(expiry_seconds))
            .min_final_cltv_expiry_delta(144)
            .build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &secret_key))
            .unwrap()
            .to_string()
    }

    fn make_melt_proof(
        mint_keys: &features::keysets::MintKeys,
        keyset: &database::queries::keysets::ActiveKeyset,
        amount: u64,
        label: &str,
    ) -> features::swap::ProofInput {
        let derived = mint_keys.active_keyset_for(keyset).unwrap();
        let amount = database::queries::Denomination::new(amount).unwrap();
        let secret_key = derived.secret_key(amount);
        let secret_text = format!("messages-melt-proof-{label}");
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

    #[tokio::test]
    async fn pay_requested_fails_expired_invoice_before_calling_pay_invoice() {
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
                "messages-melt-expiry-test",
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
        let context = crate::outbox::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
        };

        let node_info = lightning.node_info_snapshot();
        for (index, tracked_state) in [
            (0_u8, crate::lightning::PaymentState::NotFound),
            (1_u8, crate::lightning::PaymentState::Failed { created_at: None }),
        ] {
            current.store(START_UNIX, std::sync::atomic::Ordering::SeqCst);
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x71 + index; 32]);
            let invoice = signed_melt_invoice(preimage, u64::try_from(START_UNIX).unwrap(), 120);
            let features::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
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

            let proof = make_melt_proof(
                &mint_keys,
                &keyset,
                16,
                &format!("expired-before-dispatch-{index}"),
            );
            let hashed_secret = cashu::hash_to_curve(proof.secret.as_str().as_bytes()).unwrap();
            let features::melt::MeltOutcome::Sent { quote: pending } = database::within(
                database::Budget::of(2),
                features::melt::melt(&pool, &mint_keys, quote_id, vec![proof], Vec::new()),
            )
            .await
            .unwrap() else {
                panic!("expected Sent");
            };
            assert_eq!(pending.state_version(), 1);
            lightning.set_tracked_payment(preimage.payment_hash(), tracked_state);

            current.store(START_UNIX + 121, std::sync::atomic::Ordering::SeqCst);
            let delivery = test_delivery(i64::from(index) + 1, 1, 0);
            database::within(
                features::melt::PayRequested::TRANSACTIONS,
                features::melt::PayRequested::handle(
                    context.clone(),
                    delivery,
                    features::melt::PayRequested {
                        quote_digest_hex: quote.quote_digest().to_hex(),
                        state_version: pending.state_version(),
                    },
                ),
            )
            .await
            .unwrap();

            assert_eq!(lightning.track_attempts(preimage.payment_hash()), 1);
            assert_eq!(lightning.payment_attempts(preimage.payment_hash()), 0);
            let features::melt::FindQuoteOutcome::Found(found) = database::within(
                database::Budget::of(1),
                features::melt::find_quote(&pool, quote_id),
            )
            .await
            .unwrap() else {
                panic!("expected Found");
            };
            assert!(matches!(
                found.quote.state(),
                database::queries::melt_quotes::MeltQuoteState::Unpaid
            ));
            assert_eq!(found.quote.state_version(), 2);

            let states = database::within(
                database::Budget::of(1),
                features::swap::check_state(
                    &pool,
                    features::swap::QueryBatch::try_from_vec(vec![hashed_secret]).unwrap(),
                ),
            )
            .await
            .unwrap();
            assert_eq!(states.len(), 1);
            assert_eq!(states[0].state, features::swap::TokenState::Unspent);
        }
    }

    #[tokio::test]
    async fn pay_requested_skips_track_payment_on_fresh_unexpired_delivery() {
        use crate::outbox::Outside as _;

        const START_UNIX: i64 = 1_762_600_000;
        let test_database = database::testing::test_database().await;
        let clock = std::sync::Arc::new(move || {
            time::OffsetDateTime::from_unix_timestamp(START_UNIX).unwrap()
        });
        let (database, _close) = database_runtime::Database::build_with_clock(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "messages-melt-fresh-test",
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
        let context = crate::outbox::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
        };

        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x42; 32]);
        let invoice = signed_melt_invoice(preimage, u64::try_from(START_UNIX).unwrap(), 120);
        let node_info = lightning.node_info_snapshot();
        let features::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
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

        let proof = make_melt_proof(&mint_keys, &keyset, 16, "fresh-unexpired-delivery");
        let features::melt::MeltOutcome::Sent { quote: pending } = database::within(
            database::Budget::of(2),
            features::melt::melt(&pool, &mint_keys, quote_id, vec![proof], Vec::new()),
        )
        .await
        .unwrap() else {
            panic!("expected Sent");
        };
        lightning.set_payment_behavior(
            preimage.payment_hash(),
            crate::lightning::FakePaymentBehavior::Succeed { preimage, fee_paid_satoshis: 1 },
        );

        database::within(
            features::melt::PayRequested::TRANSACTIONS,
            features::melt::PayRequested::handle(
                context,
                test_delivery(1, 1, 0),
                features::melt::PayRequested {
                    quote_digest_hex: quote.quote_digest().to_hex(),
                    state_version: pending.state_version(),
                },
            ),
        )
        .await
        .unwrap();

        assert_eq!(lightning.track_attempts(preimage.payment_hash()), 0);
        assert_eq!(lightning.payment_attempts(preimage.payment_hash()), 1);
        let features::melt::FindQuoteOutcome::Found(found) =
            database::within(database::Budget::of(1), features::melt::find_quote(&pool, quote_id))
                .await
                .unwrap()
        else {
            panic!("expected Found");
        };
        assert!(matches!(
            found.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Paid { .. }
        ));
    }

    #[tokio::test]
    async fn pay_requested_tracks_payment_on_retry_and_revival() {
        use crate::outbox::Outside as _;

        const START_UNIX: i64 = 1_762_600_000;
        let test_database = database::testing::test_database().await;
        let clock = std::sync::Arc::new(move || {
            time::OffsetDateTime::from_unix_timestamp(START_UNIX).unwrap()
        });
        let (database, _close) = database_runtime::Database::build_with_clock(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "messages-melt-retry-revival-test",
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
        let context = crate::outbox::Context {
            database: database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&mint_keys),
        };
        let node_info = lightning.node_info_snapshot();

        for (index, tries, revivals, label) in
            [(0_u8, 2_i16, 0_u32, "retry"), (1_u8, 1_i16, 1_u32, "revival")]
        {
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x81 + index; 32]);
            let invoice = signed_melt_invoice(preimage, u64::try_from(START_UNIX).unwrap(), 120);
            let features::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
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

            let proof = make_melt_proof(&mint_keys, &keyset, 16, label);
            let features::melt::MeltOutcome::Sent { quote: pending } = database::within(
                database::Budget::of(2),
                features::melt::melt(&pool, &mint_keys, quote_id, vec![proof], Vec::new()),
            )
            .await
            .unwrap() else {
                panic!("expected Sent");
            };
            lightning.set_tracked_payment(
                preimage.payment_hash(),
                crate::lightning::PaymentState::Succeeded { preimage, fee_paid_satoshis: 1 },
            );

            database::within(
                features::melt::PayRequested::TRANSACTIONS,
                features::melt::PayRequested::handle(
                    context.clone(),
                    test_delivery(i64::from(index) + 1, tries, revivals),
                    features::melt::PayRequested {
                        quote_digest_hex: quote.quote_digest().to_hex(),
                        state_version: pending.state_version(),
                    },
                ),
            )
            .await
            .unwrap();

            assert_eq!(lightning.track_attempts(preimage.payment_hash()), 1);
            assert_eq!(lightning.payment_attempts(preimage.payment_hash()), 0);
            let features::melt::FindQuoteOutcome::Found(found) = database::within(
                database::Budget::of(1),
                features::melt::find_quote(&pool, quote_id),
            )
            .await
            .unwrap() else {
                panic!("expected Found");
            };
            assert!(matches!(
                found.quote.state(),
                database::queries::melt_quotes::MeltQuoteState::Paid { .. }
            ));
        }
    }
}
