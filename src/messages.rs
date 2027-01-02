use features::outbox::Message as _;

const PAY_REQUEST_CAP: std::time::Duration = std::time::Duration::from_secs(4);

const DISPATCH_SETTLE_AGE: std::time::Duration = std::time::Duration::from_mins(1);

const _: () = assert!(
    crate::lightning::TRACK_PAYMENT_TIMEOUT_MAX.as_nanos() + PAY_REQUEST_CAP.as_nanos()
        < database::queries::outbox::HANDLING_MAX.as_nanos()
);
const _: () = assert!(
    DISPATCH_SETTLE_AGE.as_nanos()
        > database::queries::outbox::HANDLING_MAX.as_nanos()
            + crate::lightning::CONNECTION_SILENCE_MAX.as_nanos()
);
const _: () =
    assert!(database::queries::outbox::CLAIM_FOR.as_nanos() >= DISPATCH_SETTLE_AGE.as_nanos());
const _: () = assert!(features::melt::PayRequested::RETRY.tries_max() > 1);

#[derive(Debug)]
struct PreimageMismatchError;

impl std::fmt::Display for PreimageMismatchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("lightning node returned preimage that does not match payment hash")
    }
}

impl std::error::Error for PreimageMismatchError {}

#[derive(Debug)]
struct DispatchUnconfirmedError;

impl std::fmt::Display for DispatchUnconfirmedError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an earlier melt payment dispatch may still reach the lightning node")
    }
}

impl std::error::Error for DispatchUnconfirmedError {}

fn earlier_dispatches_settled(
    tries: database::queries::outbox::Try,
) -> Result<(), DispatchUnconfirmedError> {
    match tries.pause_before() {
        Some(pause) if pause < DISPATCH_SETTLE_AGE => Err(DispatchUnconfirmedError),
        Some(_) | None => Ok(()),
    }
}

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
        let (payment, invoice_expired_for) =
            match features::melt::pending_payment(&pool, quote_digest, requested.state_version)
                .await?
            {
                features::melt::PendingPaymentOutcome::Pending { payment, invoice_expired_for } => {
                    (payment, invoice_expired_for)
                },
                features::melt::PendingPaymentOutcome::NotPending
                | features::melt::PendingPaymentOutcome::NotFound => return Ok(()),
            };
        if invoice_expired_for.is_some() || !delivery.is_first_delivery() {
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
                    earlier_dispatches_settled(delivery.tries)?;
                    tracing::info!(
                        message.id = %*id,
                        "melt payment already in flight; leaving to settle-pending-melts"
                    );
                    return Ok(());
                },
                tracked @ (crate::lightning::PaymentState::NotFound
                | crate::lightning::PaymentState::Failed { .. }) => {
                    if let Some(expired_for) = invoice_expired_for {
                        if !delivery.is_first_delivery() && expired_for < DISPATCH_SETTLE_AGE {
                            return Err(Box::new(DispatchUnconfirmedError));
                        }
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
                    if matches!(
                        payment.request,
                        database::queries::melt_quotes::MeltRequest::Mpp { .. }
                    ) {
                        assert!(!delivery.is_first_delivery());
                        earlier_dispatches_settled(delivery.tries)?;
                        if let crate::lightning::PaymentState::Failed { created_at } = tracked {
                            match crate::lightning::classify_failed_payment(
                                created_at,
                                payment.pending_at,
                            ) {
                                crate::lightning::FailedPaymentOrigin::CurrentAttempt {
                                    created_at,
                                } => {
                                    assert!(
                                        created_at >= payment.pending_at,
                                        "confirmed melt failure must not predate pending_at"
                                    );
                                    let outcome = features::melt::failed(
                                        &pool,
                                        quote_digest,
                                        payment.state_version,
                                    )
                                    .await?;
                                    tracing::info!(
                                        message.id = %*id,
                                        payment_hash = %payment.payment_hash.to_hex(),
                                        failed = matches!(
                                            outcome,
                                            features::melt::FailOutcome::Failed { .. }
                                        ),
                                        "melt payment failed"
                                    );
                                    return Ok(());
                                },
                                crate::lightning::FailedPaymentOrigin::MissingTimestamp => {
                                    tracing::warn!(
                                        message.id = %*id,
                                        payment_hash = %payment.payment_hash.to_hex(),
                                        "node reported a failed MPP payment with no creation \
                                         time; leaving melt pending"
                                    );
                                    return Ok(());
                                },
                                crate::lightning::FailedPaymentOrigin::PredatesAttempt {
                                    ..
                                } => {},
                            }
                        }
                    }
                    if delivery.tries.pause().is_none() {
                        return Err(Box::new(DispatchUnconfirmedError));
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
                earlier_dispatches_settled(delivery.tries)?;
                let outcome =
                    features::melt::failed(&pool, quote_digest, payment.state_version).await?;
                tracing::info!(
                    message.id = %*id,
                    payment_hash = %payment.payment_hash.to_hex(),
                    failed = matches!(outcome, features::melt::FailOutcome::Failed { .. }),
                    "melt payment failed"
                );
            },
            crate::lightning::PaymentOutcome::Unavailable => {
                if !delivery.is_first_delivery() {
                    return Err(Box::new(DispatchUnconfirmedError));
                }
                let outcome =
                    features::melt::payment_unavailable(&pool, quote_digest, payment.state_version)
                        .await?;
                tracing::warn!(
                    message.id = %*id,
                    payment_hash = %payment.payment_hash.to_hex(),
                    failed = matches!(outcome, features::melt::FailOutcome::Failed { .. }),
                    "the paying macaroon's account can't cover the melt or litd is down"
                );
            },
            crate::lightning::PaymentOutcome::InFlight => {
                earlier_dispatches_settled(delivery.tries)?;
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
    fn pay_requested_settles_the_last_dispatch_before_the_last_try() {
        use features::outbox::Message as _;

        let last = features::melt::PayRequested::RETRY.tries_max().cast_signed();
        assert_eq!(test_delivery(1, last, 0).tries.pause(), None);
        let pause = test_delivery(1, last - 1, 0).tries.pause().unwrap();
        assert!(pause >= crate::messages::DISPATCH_SETTLE_AGE);
    }

    #[test]
    fn earlier_dispatches_settle_once_the_pause_before_a_try_outlasts_them() {
        for (tries, settled) in [(1, true), (2, false), (7, false), (8, true), (12, true)] {
            assert_eq!(
                crate::messages::earlier_dispatches_settled(test_delivery(1, tries, 0).tries)
                    .is_ok(),
                settled,
                "try {tries}"
            );
        }

        let settle_age = crate::messages::DISPATCH_SETTLE_AGE;
        let almost = settle_age.checked_sub(std::time::Duration::from_millis(1)).unwrap();
        for (pause, settled) in [(almost, false), (settle_age, true)] {
            let policy = database::queries::outbox::Policy::new_or_panic(2, pause, pause);
            let retry = database::queries::outbox::Try::new(2, policy).unwrap();
            assert_eq!(
                crate::messages::earlier_dispatches_settled(retry).is_ok(),
                settled,
                "{pause:?}"
            );
        }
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
            .basic_mpp()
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
        let settle_age = i64::try_from(crate::messages::DISPATCH_SETTLE_AGE.as_secs()).unwrap();
        let not_found = crate::lightning::PaymentState::NotFound;
        let failed = crate::lightning::PaymentState::Failed { created_at: None };
        for (index, (tracked_state, tries, expired_seconds, unlocked)) in (0_u8..).zip([
            (not_found, 1, 0, true),
            (failed, 1, 0, true),
            (not_found, 2, 0, false),
            (failed, 2, 0, false),
            (not_found, 2, settle_age - 1, false),
            (not_found, 2, settle_age, true),
            (failed, 2, settle_age, true),
        ]) {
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
            assert_eq!(pending.state_version(), 1);
            lightning.set_tracked_payment(preimage.payment_hash(), tracked_state);

            current.store(START_UNIX + 120 + expired_seconds, std::sync::atomic::Ordering::SeqCst);
            let delivery = test_delivery(i64::from(index) + 1, tries, 0);
            let handled = database::within(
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
            .await;
            assert_eq!(handled.is_ok(), unlocked, "case {index}");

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
            if !unlocked {
                assert!(matches!(
                    found.quote.state(),
                    database::queries::melt_quotes::MeltQuoteState::Pending { .. }
                ));
                assert_eq!(found.quote.state_version(), 1);
                continue;
            }
            assert!(matches!(
                found.quote.state(),
                database::queries::melt_quotes::MeltQuoteState::Unpaid
            ));
            assert_eq!(found.quote.state_version(), 2);

            let states = database::within(
                database::Budget::of(1),
                features::swap::check_state(
                    &pool,
                    features::swap::CheckStateBatch::try_from_vec(vec![hashed_secret]).unwrap(),
                ),
            )
            .await
            .unwrap();
            assert_eq!(states.len(), 1);
            assert_eq!(states[0].state, features::swap::TokenState::Unspent);
        }
    }

    type TrackedOf =
        fn(database::queries::melt_quotes::PaymentPreimage) -> crate::lightning::PaymentState;

    type PaysAs = fn(
        database::queries::melt_quotes::PaymentPreimage,
    ) -> crate::lightning::FakePaymentBehavior;

    #[derive(Debug, PartialEq, Eq)]
    enum Handled {
        Paid,
        Failed,
        LeftToCron,
        Held,
    }

    #[tokio::test]
    async fn pay_requested_tracks_redeliveries_alone_and_never_repays_one_in_flight_or_paid() {
        use crate::outbox::Outside as _;

        const START_UNIX: i64 = 1_762_600_000;
        let test_database = database::testing::test_database().await;
        let clock = std::sync::Arc::new(move || {
            time::OffsetDateTime::from_unix_timestamp(START_UNIX).unwrap()
        });
        let (database, _close) = database_runtime::Database::build_with_clock(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "messages-melt-redelivery-test",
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

        let succeeded =
            |preimage| crate::lightning::PaymentState::Succeeded { preimage, fee_paid_satoshis: 1 };
        let in_flight = |_| crate::lightning::PaymentState::InFlight;
        let failed = |_| crate::lightning::PaymentState::Failed {
            created_at: Some(time::OffsetDateTime::from_unix_timestamp(START_UNIX).unwrap()),
        };
        let failed_missing_ts = |_| crate::lightning::PaymentState::Failed { created_at: None };
        let not_found = |_| crate::lightning::PaymentState::NotFound;
        let pays = |preimage| crate::lightning::FakePaymentBehavior::Succeed {
            preimage,
            fee_paid_satoshis: 1,
        };
        let fails = |_| crate::lightning::FakePaymentBehavior::Fail;
        let hangs = |_| crate::lightning::FakePaymentBehavior::HangInFlight;
        let cases: [(i16, u32, TrackedOf, PaysAs, u32, u32, Handled); 20] = [
            (1, 0, not_found, pays, 0, 1, Handled::Paid),
            (1, 0, not_found, fails, 0, 1, Handled::Failed),
            (1, 0, not_found, hangs, 0, 1, Handled::LeftToCron),
            (2, 0, succeeded, pays, 1, 0, Handled::Paid),
            (2, 0, in_flight, pays, 1, 0, Handled::Held),
            (2, 0, failed, pays, 1, 1, Handled::Paid),
            (2, 0, not_found, pays, 1, 1, Handled::Paid),
            (2, 0, not_found, fails, 1, 1, Handled::Held),
            (2, 0, not_found, hangs, 1, 1, Handled::Held),
            (7, 0, in_flight, pays, 1, 0, Handled::Held),
            (7, 0, not_found, fails, 1, 1, Handled::Held),
            (8, 0, in_flight, pays, 1, 0, Handled::LeftToCron),
            (8, 0, not_found, fails, 1, 1, Handled::Failed),
            (8, 0, not_found, hangs, 1, 1, Handled::LeftToCron),
            (1, 1, succeeded, pays, 1, 0, Handled::Paid),
            (1, 1, in_flight, pays, 1, 0, Handled::LeftToCron),
            (1, 1, failed, pays, 1, 1, Handled::Paid),
            (1, 1, not_found, pays, 1, 1, Handled::Paid),
            (1, 1, not_found, fails, 1, 1, Handled::Failed),
            (2, 1, not_found, fails, 1, 1, Handled::Held),
        ];
        let mpp_cases: [(i16, u32, TrackedOf, PaysAs, u32, u32, Handled); 8] = [
            (2, 0, not_found, pays, 1, 0, Handled::Held),
            (2, 0, failed, pays, 1, 0, Handled::Held),
            (8, 0, in_flight, pays, 1, 0, Handled::LeftToCron),
            (8, 0, succeeded, pays, 1, 0, Handled::Paid),
            (8, 0, failed, pays, 1, 0, Handled::Failed),
            (1, 1, failed, pays, 1, 0, Handled::Failed),
            (8, 0, failed_missing_ts, pays, 1, 0, Handled::LeftToCron),
            (8, 0, not_found, pays, 1, 1, Handled::Paid),
        ];
        let mpp = Some(features::melt::QuoteOption::Mpp { amount_milli_satoshis: 5_000 });
        let all = cases
            .into_iter()
            .map(|case| (None, case))
            .chain(mpp_cases.into_iter().map(|case| (mpp, case)));
        for (index, (option, (tries, revivals, tracked, behavior, tracks, payments, expected))) in
            (0_u8..).zip(all)
        {
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x81 + index; 32]);
            let tracked = tracked(preimage);
            let behavior = behavior(preimage);
            let case = format!("case {index}: try {tries}, revivals {revivals}, {tracked:?}");
            let invoice = signed_melt_invoice(preimage, u64::try_from(START_UNIX).unwrap(), 120);
            let features::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
                database::Budget::of(1),
                features::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    invoice,
                    option,
                    &node_info,
                ),
            )
            .await
            .unwrap() else {
                panic!("expected Quoted");
            };

            let proof = make_melt_proof(&mint_keys, &keyset, 16, &format!("redelivery-{index}"));
            let features::melt::MeltOutcome::Sent { quote: pending } = database::within(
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
            lightning.set_tracked_payment(preimage.payment_hash(), tracked);
            lightning.set_payment_behavior(preimage.payment_hash(), behavior);

            let handled = database::within(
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
            .await;

            assert_eq!(lightning.track_attempts(preimage.payment_hash()), tracks, "{case}");
            assert_eq!(lightning.payment_attempts(preimage.payment_hash()), payments, "{case}");
            let features::melt::FindQuoteOutcome::Found(found) = database::within(
                database::Budget::of(1),
                features::melt::find_quote(&pool, quote_id),
            )
            .await
            .unwrap() else {
                panic!("expected Found");
            };
            let actual = match (handled, found.quote.state()) {
                (Ok(()), database::queries::melt_quotes::MeltQuoteState::Paid { .. }) => {
                    Handled::Paid
                },
                (Ok(()), database::queries::melt_quotes::MeltQuoteState::Unpaid) => Handled::Failed,
                (Ok(()), database::queries::melt_quotes::MeltQuoteState::Pending { .. }) => {
                    Handled::LeftToCron
                },
                (Err(error), database::queries::melt_quotes::MeltQuoteState::Pending { .. })
                    if error.is::<crate::messages::DispatchUnconfirmedError>() =>
                {
                    Handled::Held
                },
                (handled, state) => panic!("{case}: {handled:?}, {state:?}"),
            };
            assert_eq!(actual, expected, "{case}");
        }
    }

    type ScriptedPayQueue = std::collections::VecDeque<
        Result<crate::lightning::PaymentOutcome, crate::lightning::LightningError>,
    >;

    struct ScriptedLightning {
        inner: crate::lightning::FakeLightning,
        calls: std::sync::Mutex<Vec<(&'static str, database::queries::mint_quotes::PaymentHash)>>,
        pay_queues: std::sync::Mutex<
            std::collections::HashMap<
                database::queries::mint_quotes::PaymentHash,
                ScriptedPayQueue,
            >,
        >,
    }

    impl ScriptedLightning {
        fn new() -> Self {
            Self {
                inner: crate::lightning::FakeLightning::new(),
                calls: std::sync::Mutex::new(Vec::new()),
                pay_queues: std::sync::Mutex::new(std::collections::HashMap::new()),
            }
        }

        fn push_pay_outcomes(
            &self,
            payment_hash: database::queries::mint_quotes::PaymentHash,
            outcomes: impl IntoIterator<
                Item = Result<crate::lightning::PaymentOutcome, crate::lightning::LightningError>,
            >,
        ) {
            self.pay_queues.lock().unwrap().entry(payment_hash).or_default().extend(outcomes);
        }

        fn calls_for(
            &self,
            payment_hash: database::queries::mint_quotes::PaymentHash,
        ) -> Vec<&'static str> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter_map(|(kind, hash)| (*hash == payment_hash).then_some(*kind))
                .collect()
        }
    }

    impl features::solvency::ReserveBalance for ScriptedLightning {
        fn reserve_balances(&self) -> features::solvency::ReserveBalanceFuture<'_> {
            self.inner.reserve_balances()
        }
    }

    impl crate::lightning::Lightning for ScriptedLightning {
        fn add_invoice<'client>(
            &'client self,
            request: crate::lightning::InvoiceRequest,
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
            self.inner.add_invoice(request)
        }

        fn settled_invoices_after<'client>(
            &'client self,
            settle_index: u64,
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
            self.inner.settled_invoices_after(settle_index)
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
            self.calls.lock().unwrap().push(("track", payment_hash));
            self.inner.track_payment(payment_hash)
        }

        fn pay_invoice<'client>(
            &'client self,
            request: crate::lightning::PayInvoiceRequest,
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
            let payment_hash = request.payment_hash;
            self.calls.lock().unwrap().push(("pay", payment_hash));
            let next = self
                .pay_queues
                .lock()
                .unwrap()
                .get_mut(&payment_hash)
                .and_then(std::collections::VecDeque::pop_front);
            if let Some(outcome) = next {
                match &outcome {
                    Ok(crate::lightning::PaymentOutcome::Succeeded {
                        preimage,
                        fee_paid_satoshis,
                    }) => {
                        self.inner.set_tracked_payment(
                            payment_hash,
                            crate::lightning::PaymentState::Succeeded {
                                preimage: *preimage,
                                fee_paid_satoshis: *fee_paid_satoshis,
                            },
                        );
                    },
                    Ok(crate::lightning::PaymentOutcome::InFlight) => {
                        self.inner.set_tracked_payment(
                            payment_hash,
                            crate::lightning::PaymentState::InFlight,
                        );
                    },
                    Ok(crate::lightning::PaymentOutcome::Failed) => {
                        self.inner.set_tracked_payment(
                            payment_hash,
                            crate::lightning::PaymentState::Failed { created_at: None },
                        );
                    },
                    Ok(crate::lightning::PaymentOutcome::Unavailable) | Err(_) => {},
                }
                return Box::pin(std::future::ready(outcome));
            }
            self.inner.pay_invoice(request)
        }

        fn subscribe_settled<'client>(
            &'client self,
            settle_index: u64,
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
            self.inner.subscribe_settled(settle_index)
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
            self.inner.node_info()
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
            self.inner.node_liveness()
        }
    }

    async fn wait_until<T>(label: &str, mut ready: impl AsyncFnMut() -> Option<T>) -> T {
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                if let Some(value) = ready().await {
                    return value;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|elapsed| panic!("{label}: {elapsed}"))
    }

    async fn outbox_row(pg: &tokio_postgres::Client, message_id: i64) -> Option<(i16, bool, bool)> {
        pg.query_opt(
            "SELECT attempts::smallint, claim IS NOT NULL, dead_at IS NOT NULL \
             FROM outbox WHERE id = $1",
            &[&message_id],
        )
        .await
        .unwrap()
        .map(|row| (row.get(0), row.get(1), row.get(2)))
    }

    #[tokio::test]
    async fn pay_requested_retries_unconfirmed_errors_and_dead_outbox_unlocks_not_found_melt() {
        const START_UNIX: i64 = 1_762_600_000;
        const INVOICE_EXPIRY_SECS: u64 = 24 * 3_600;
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
                "messages-outbox-retry-test",
                std::num::NonZeroU16::new(8).unwrap(),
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
        let (pg, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let pg_task = tokio::spawn(async move {
            let _ = connection.await;
        });
        pg.batch_execute("SET default_transaction_isolation = 'read committed'").await.unwrap();

        let lightning = std::sync::Arc::new(ScriptedLightning::new());
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = lightning.clone();
        let node_info = lightning.inner.node_info_snapshot();

        let retry_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x91; 32]);
        let retry_hash = retry_preimage.payment_hash();
        lightning.push_pay_outcomes(
            retry_hash,
            [
                Err(crate::lightning::LightningError::Rpc(
                    "SendPaymentV2 timed out before confirming payment".to_owned(),
                )),
                Ok(crate::lightning::PaymentOutcome::Succeeded {
                    preimage: retry_preimage,
                    fee_paid_satoshis: 1,
                }),
            ],
        );

        let refused_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x94; 32]);
        let refused_hash = refused_preimage.payment_hash();
        lightning.push_pay_outcomes(
            refused_hash,
            [
                Err(crate::lightning::LightningError::Rpc(
                    "SendPaymentV2 timed out before confirming payment".to_owned(),
                )),
                Ok(crate::lightning::PaymentOutcome::Unavailable),
                Ok(crate::lightning::PaymentOutcome::Succeeded {
                    preimage: refused_preimage,
                    fee_paid_satoshis: 1,
                }),
            ],
        );

        let inflight_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x92; 32]);
        let inflight_hash = inflight_preimage.payment_hash();
        lightning
            .push_pay_outcomes(inflight_hash, [Ok(crate::lightning::PaymentOutcome::InFlight)]);

        let dead_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x93; 32]);
        let dead_hash = dead_preimage.payment_hash();
        lightning.inner.set_payment_behavior(
            dead_hash,
            crate::lightning::FakePaymentBehavior::Error(
                "SendPaymentV2 timed out opening stream".to_owned(),
            ),
        );

        let outbox = crate::outbox::Outbox::new(crate::messages::HANDLERS)
            .unwrap()
            .polling_every(std::time::Duration::from_millis(10))
            .maintaining_every(std::time::Duration::from_millis(10));
        let (sessions, _sessions_close) =
            database_runtime::Sessions::new(test_database.database_url());
        let (stop, guard) = stop::new();
        let worker = tokio::spawn(crate::outbox::run(
            outbox,
            crate::outbox::Context {
                database: database.clone(),
                lightning: std::sync::Arc::clone(&lightning_client),
                mint_keys: std::sync::Arc::clone(&mint_keys),
            },
            sessions,
            stop,
        ));

        let start_melt = |preimage: database::queries::melt_quotes::PaymentPreimage,
                          label: &str| {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let label = label.to_owned();
            async move {
                let invoice = signed_melt_invoice(
                    preimage,
                    u64::try_from(START_UNIX).unwrap(),
                    INVOICE_EXPIRY_SECS,
                );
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
                let proof = make_melt_proof(&mint_keys, &keyset, 16, &label);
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
                (quote_id, *pay_message_id, hashed_secret)
            }
        };

        let (retry_quote_id, retry_msg_id, _) = start_melt(retry_preimage, "retry-timeout").await;
        wait_until("first retry attempt recorded", async || {
            matches!(outbox_row(&pg, retry_msg_id).await, Some((1, false, false))).then_some(())
        })
        .await;
        assert_eq!(lightning.calls_for(retry_hash), vec!["pay"]);

        let _ = current.fetch_add(15, std::sync::atomic::Ordering::SeqCst);
        wait_until("retry melt finished", async || {
            outbox_row(&pg, retry_msg_id).await.is_none().then_some(())
        })
        .await;
        assert_eq!(lightning.calls_for(retry_hash), vec!["pay", "track", "pay"]);
        let features::melt::FindQuoteOutcome::Found(retry_found) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, retry_quote_id),
        )
        .await
        .unwrap() else {
            panic!("expected retry quote Found");
        };
        assert!(matches!(
            retry_found.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Paid { .. }
        ));

        let (refused_quote_id, refused_msg_id, _) =
            start_melt(refused_preimage, "refused-after-timeout").await;
        for attempts in 1..=2 {
            wait_until("unconfirmed dispatch kept for a retry", async || {
                (outbox_row(&pg, refused_msg_id).await == Some((attempts, false, false)))
                    .then_some(())
            })
            .await;
            let _ = current.fetch_add(900, std::sync::atomic::Ordering::SeqCst);
        }
        wait_until("refused melt finished", async || {
            outbox_row(&pg, refused_msg_id).await.is_none().then_some(())
        })
        .await;
        let refused_calls = vec!["pay", "track", "pay", "track", "pay"];
        assert_eq!(lightning.calls_for(refused_hash), refused_calls);
        let features::melt::FindQuoteOutcome::Found(refused_found) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, refused_quote_id),
        )
        .await
        .unwrap() else {
            panic!("expected refused quote Found");
        };
        assert!(matches!(
            refused_found.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Paid { .. }
        ));

        let cron_context = crate::cron::Context {
            database: database.clone(),
            lightning: std::sync::Arc::clone(&lightning_client),
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (cron_stop, _cron_guard) = stop::new();
        let settle_pending_melts = async || {
            database::within(
                database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
                crate::crons::settle_pending_melts_once(
                    &cron_context,
                    &cron_stop,
                    features::melt::PENDING_SETTLE_AGE,
                    &crate::crons::PendingMeltsCursor::starting_after(None),
                ),
            )
            .await
            .unwrap()
        };
        let token_state = async |hashed_secret| {
            let mut states = database::within(
                database::Budget::of(1),
                features::swap::check_state(
                    &pool,
                    features::swap::CheckStateBatch::try_from_vec(vec![hashed_secret]).unwrap(),
                ),
            )
            .await
            .unwrap();
            assert_eq!(states.len(), 1);
            states.remove(0).state
        };

        for (seed, label, second_dispatch) in [
            (0x95, "failed-after-timeout", crate::lightning::PaymentOutcome::Failed),
            (0x96, "in-flight-after-timeout", crate::lightning::PaymentOutcome::InFlight),
        ] {
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([seed; 32]);
            let hash = preimage.payment_hash();
            let timed_out = crate::lightning::LightningError::Rpc(
                "SendPaymentV2 timed out before confirming payment".to_owned(),
            );
            lightning.push_pay_outcomes(hash, [Err(timed_out), Ok(second_dispatch)]);
            let (quote_id, msg_id, hashed_secret) = start_melt(preimage, label).await;
            wait_until("first dispatch timed out", async || {
                (outbox_row(&pg, msg_id).await == Some((1, false, false))).then_some(())
            })
            .await;
            let _ = current.fetch_add(20, std::sync::atomic::Ordering::SeqCst);
            wait_until("second dispatch answered", async || {
                matches!(outbox_row(&pg, msg_id).await, None | Some((2, false, false)))
                    .then_some(())
            })
            .await;
            assert_eq!(lightning.calls_for(hash), vec!["pay", "track", "pay"], "{label}");

            let failed_at = time::OffsetDateTime::from_unix_timestamp(
                current.load(std::sync::atomic::Ordering::SeqCst),
            )
            .unwrap();
            lightning.inner.set_tracked_payment(
                hash,
                crate::lightning::PaymentState::Failed { created_at: Some(failed_at) },
            );
            let _ = settle_pending_melts().await;
            assert_eq!(
                token_state(hashed_secret).await,
                features::swap::TokenState::Pending,
                "{label}: the first dispatch may still reach the lightning node"
            );

            lightning.inner.set_tracked_payment(
                hash,
                crate::lightning::PaymentState::Succeeded { preimage, fee_paid_satoshis: 1 },
            );
            let _ = current.fetch_add(900, std::sync::atomic::Ordering::SeqCst);
            wait_until("late payment settled", async || {
                outbox_row(&pg, msg_id).await.is_none().then_some(())
            })
            .await;
            let features::melt::FindQuoteOutcome::Found(found) = database::within(
                database::Budget::of(1),
                features::melt::find_quote(&pool, quote_id),
            )
            .await
            .unwrap() else {
                panic!("{label}: expected Found");
            };
            assert!(
                matches!(
                    found.quote.state(),
                    database::queries::melt_quotes::MeltQuoteState::Paid { .. }
                ),
                "{label}"
            );
            assert!(
                matches!(
                    token_state(hashed_secret).await,
                    features::swap::TokenState::Spent { .. }
                ),
                "{label}"
            );
        }

        let (inflight_quote_id, inflight_msg_id, _) =
            start_melt(inflight_preimage, "confirmed-inflight").await;
        wait_until("confirmed inflight outbox finished", async || {
            outbox_row(&pg, inflight_msg_id).await.is_none().then_some(())
        })
        .await;
        assert_eq!(lightning.calls_for(inflight_hash), vec!["pay"]);

        let (dead_quote_id, dead_msg_id, dead_y) = start_melt(dead_preimage, "dead-timeout").await;
        let max_tries = database::queries::outbox::Policy::DEFAULT.tries_max().cast_signed();
        wait_until("dead melt exhausted all retries", async || {
            match outbox_row(&pg, dead_msg_id).await {
                Some((attempts, false, true)) => {
                    assert_eq!(attempts, max_tries);
                    Some(())
                },
                Some((_, false, false)) => {
                    let _ = current.fetch_add(900, std::sync::atomic::Ordering::SeqCst);
                    None
                },
                _ => None,
            }
        })
        .await;
        let mut expected_dead_calls = vec!["pay"];
        for _ in 2..max_tries {
            expected_dead_calls.push("track");
            expected_dead_calls.push("pay");
        }
        expected_dead_calls.push("track");
        assert_eq!(lightning.calls_for(dead_hash), expected_dead_calls);

        drop(guard);
        tokio::time::timeout(std::time::Duration::from_secs(10), worker)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        drop(pg);
        pg_task.abort();

        let _ = current.fetch_add(
            i64::try_from(features::melt::PENDING_SETTLE_AGE.as_secs()).unwrap() + 5,
            std::sync::atomic::Ordering::SeqCst,
        );
        let checked = settle_pending_melts().await;
        assert_eq!(checked.settled, 0);
        assert_eq!(checked.failed, 1);
        assert_eq!(checked.still_pending, 1);

        let features::melt::FindQuoteOutcome::Found(dead_found) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, dead_quote_id),
        )
        .await
        .unwrap() else {
            panic!("expected dead quote Found");
        };
        assert!(matches!(
            dead_found.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Unpaid
        ));
        assert_eq!(token_state(dead_y).await, features::swap::TokenState::Unspent);

        let features::melt::FindQuoteOutcome::Found(inflight_found) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, inflight_quote_id),
        )
        .await
        .unwrap() else {
            panic!("expected inflight quote Found");
        };
        assert!(matches!(
            inflight_found.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Pending { .. }
        ));
    }

    #[tokio::test]
    async fn mpp_timeout_handoff_unlocks_on_cron_and_stops_failed_redelivery() {
        use crate::outbox::Outside as _;

        const START_UNIX: i64 = 1_762_700_000;
        let test_database = database::testing::test_database().await;
        let current = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(START_UNIX));
        let clock_source = std::sync::Arc::clone(&current);
        let clock = std::sync::Arc::new(move || {
            let seconds = clock_source.load(std::sync::atomic::Ordering::SeqCst);
            time::OffsetDateTime::from_unix_timestamp(seconds).unwrap()
        });
        let (database, _close) = database_runtime::Database::build_with_clock(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "messages-mpp-stop-points-test",
                std::num::NonZeroU16::new(4).unwrap(),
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
        let lightning = std::sync::Arc::new(ScriptedLightning::new());
        let lightning_client: std::sync::Arc<dyn crate::lightning::Lightning> = lightning.clone();
        let node_info = lightning.inner.node_info_snapshot();

        let inflight_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xb1; 32]);
        let inflight_hash = inflight_preimage.payment_hash();
        lightning
            .push_pay_outcomes(inflight_hash, [Ok(crate::lightning::PaymentOutcome::InFlight)]);

        let not_found_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xb2; 32]);
        let not_found_hash = not_found_preimage.payment_hash();
        lightning.push_pay_outcomes(
            not_found_hash,
            [Err(crate::lightning::LightningError::Rpc(
                "MPP payment timed out without LND payment record".to_owned(),
            ))],
        );

        let (pg, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let pg_task = tokio::spawn(async move {
            let _ = connection.await;
        });

        let context = crate::outbox::Context {
            database: database.clone(),
            lightning: std::sync::Arc::clone(&lightning_client),
            mint_keys: std::sync::Arc::clone(&mint_keys),
        };
        let outbox = crate::outbox::Outbox::new(crate::messages::HANDLERS)
            .unwrap()
            .polling_every(std::time::Duration::from_millis(10))
            .maintaining_every(std::time::Duration::from_millis(10));
        let (sessions, _sessions_close) =
            database_runtime::Sessions::new(test_database.database_url());
        let (stop, guard) = stop::new();
        let worker = tokio::spawn(crate::outbox::run(outbox, context.clone(), sessions, stop));

        let mpp = Some(features::melt::QuoteOption::Mpp { amount_milli_satoshis: 5_000 });
        let start_mpp_melt = |preimage: database::queries::melt_quotes::PaymentPreimage,
                              label: &'static str| {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            async move {
                let invoice =
                    signed_melt_invoice(preimage, u64::try_from(START_UNIX).unwrap(), 10_800);
                let features::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
                    database::Budget::of(1),
                    features::melt::quote(
                        &pool,
                        database::queries::keysets::MintUnit::Sat,
                        invoice,
                        mpp,
                        &node_info,
                    ),
                )
                .await
                .unwrap() else {
                    panic!("expected Quoted");
                };
                let proof = make_melt_proof(&mint_keys, &keyset, 16, label);
                let hashed_secret = cashu::hash_to_curve(proof.secret.as_str().as_bytes()).unwrap();
                let features::melt::MeltOutcome::Sent { quote: pending } = database::within(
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
                    pay_message_id,
                    pending_at,
                } = pending.state()
                else {
                    panic!("expected Pending");
                };
                (
                    quote_id,
                    quote.quote_digest(),
                    pending.state_version(),
                    *pay_message_id,
                    pending_at,
                    hashed_secret,
                )
            }
        };

        let (inflight_quote_id, _, _, inflight_msg_id, inflight_pending_at, inflight_y) =
            start_mpp_melt(inflight_preimage, "mpp-timeout-inflight").await;
        wait_until("mpp inflight handoff completed outbox", async || {
            outbox_row(&pg, inflight_msg_id).await.is_none().then_some(())
        })
        .await;
        assert_eq!(lightning.calls_for(inflight_hash), vec!["pay"]);

        let (not_found_quote_id, _, _, not_found_msg_id, _, not_found_y) =
            start_mpp_melt(not_found_preimage, "mpp-timeout-not-found").await;
        wait_until("mpp not-found timeout kept outbox live", async || {
            (outbox_row(&pg, not_found_msg_id).await == Some((1, false, false))).then_some(())
        })
        .await;
        assert_eq!(lightning.calls_for(not_found_hash), vec!["pay"]);

        drop(guard);
        tokio::time::timeout(std::time::Duration::from_secs(10), worker)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        drop(pg);
        pg_task.abort();

        lightning.inner.set_tracked_payment(
            inflight_hash,
            crate::lightning::PaymentState::Failed { created_at: Some(inflight_pending_at) },
        );
        let _ = current.fetch_add(
            i64::try_from(features::melt::PENDING_SETTLE_AGE.as_secs()).unwrap() + 5,
            std::sync::atomic::Ordering::SeqCst,
        );
        let cron_context = crate::cron::Context {
            database: database.clone(),
            lightning: std::sync::Arc::clone(&lightning_client),
            mint_keys: std::sync::Arc::clone(&mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (cron_stop, _cron_guard) = stop::new();
        let checked = database::within(
            database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
            crate::crons::settle_pending_melts_once(
                &cron_context,
                &cron_stop,
                features::melt::PENDING_SETTLE_AGE,
                &crate::crons::PendingMeltsCursor::starting_after(None),
            ),
        )
        .await
        .unwrap();
        assert_eq!(checked.settled, 0);
        assert_eq!(checked.failed, 1);
        assert_eq!(checked.still_pending, 1);

        let token_state = async |hashed_secret| {
            let mut states = database::within(
                database::Budget::of(1),
                features::swap::check_state(
                    &pool,
                    features::swap::CheckStateBatch::try_from_vec(vec![hashed_secret]).unwrap(),
                ),
            )
            .await
            .unwrap();
            assert_eq!(states.len(), 1);
            states.remove(0).state
        };
        let features::melt::FindQuoteOutcome::Found(inflight_found) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, inflight_quote_id),
        )
        .await
        .unwrap() else {
            panic!("expected inflight quote Found");
        };
        assert!(matches!(
            inflight_found.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Unpaid
        ));
        assert_eq!(token_state(inflight_y).await, features::swap::TokenState::Unspent);

        let features::melt::FindQuoteOutcome::Found(not_found_found) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, not_found_quote_id),
        )
        .await
        .unwrap() else {
            panic!("expected not_found quote Found");
        };
        assert!(matches!(
            not_found_found.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Pending { .. }
        ));
        assert_eq!(token_state(not_found_y).await, features::swap::TokenState::Pending);

        let stale_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xb3; 32]);
        let stale_hash = stale_preimage.payment_hash();
        let (stale_quote_id, stale_digest, stale_version, _, stale_pending_at, _) =
            start_mpp_melt(stale_preimage, "mpp-stale-failed").await;
        lightning.inner.set_tracked_payment(
            stale_hash,
            crate::lightning::PaymentState::Failed {
                created_at: Some(stale_pending_at - time::Duration::nanoseconds(1)),
            },
        );
        lightning.inner.set_payment_behavior(
            stale_hash,
            crate::lightning::FakePaymentBehavior::Succeed {
                preimage: stale_preimage,
                fee_paid_satoshis: 1,
            },
        );
        database::within(
            features::melt::PayRequested::TRANSACTIONS,
            features::melt::PayRequested::handle(
                context.clone(),
                test_delivery(901, 8, 0),
                features::melt::PayRequested {
                    quote_digest_hex: stale_digest.to_hex(),
                    state_version: stale_version,
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(lightning.calls_for(stale_hash), vec!["track", "pay"]);
        let features::melt::FindQuoteOutcome::Found(stale_found) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, stale_quote_id),
        )
        .await
        .unwrap() else {
            panic!("expected stale quote Found");
        };
        assert!(matches!(
            stale_found.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Paid { .. }
        ));

        let fresh_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xb4; 32]);
        let fresh_hash = fresh_preimage.payment_hash();
        let (fresh_quote_id, fresh_digest, fresh_version, _, fresh_pending_at, fresh_y) =
            start_mpp_melt(fresh_preimage, "mpp-fresh-failed").await;
        lightning.inner.set_tracked_payment(
            fresh_hash,
            crate::lightning::PaymentState::Failed { created_at: Some(fresh_pending_at) },
        );
        database::within(
            features::melt::PayRequested::TRANSACTIONS,
            features::melt::PayRequested::handle(
                context,
                test_delivery(902, 8, 0),
                features::melt::PayRequested {
                    quote_digest_hex: fresh_digest.to_hex(),
                    state_version: fresh_version,
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(lightning.calls_for(fresh_hash), vec!["track"]);
        let features::melt::FindQuoteOutcome::Found(fresh_found) = database::within(
            database::Budget::of(1),
            features::melt::find_quote(&pool, fresh_quote_id),
        )
        .await
        .unwrap() else {
            panic!("expected fresh quote Found");
        };
        assert!(matches!(
            fresh_found.quote.state(),
            database::queries::melt_quotes::MeltQuoteState::Unpaid
        ));
        assert_eq!(token_state(fresh_y).await, features::swap::TokenState::Unspent);
    }
}
