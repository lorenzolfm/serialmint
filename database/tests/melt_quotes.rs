const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

#[tokio::test]
async fn melt_quotes_lifecycle_pagination_change_outputs_and_expiry_batches() {
    let test_database = database::testing::test_database().await;
    let base = time::OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap();
    let pool = database::testing::pool_with_clock(
        test_database.url(),
        std::num::NonZeroU16::MIN,
        CONNECTION_WAIT_MAX,
        std::sync::Arc::new(move || base),
    )
    .unwrap();

    let keyset = pool
        .write(async |connection| {
            let keyset_id = database::queries::keysets::KeysetIdV2::try_from(
                cashu::KeysetId::from_hex(&format!("01{}", "02".repeat(32))).unwrap(),
            )
            .unwrap();
            let fee = database::queries::keysets::InputFeePartsPerThousand::ZERO;
            database::queries::keysets::create_initial(
                connection,
                keyset_id,
                database::queries::keysets::MintUnit::Sat,
                fee,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();

    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x42; 32]);
    assert_eq!(format!("{preimage:?}"), "PaymentPreimage(..)");
    assert_eq!(
        database::queries::melt_quotes::InvalidPaymentPreimage.to_string(),
        "is not 64 lowercase hexadecimal characters"
    );
    assert_eq!(
        database::queries::mint_quotes::PaymentHash::new([0xab; 32]).to_hex(),
        "ab".repeat(32)
    );
    let payment_hash = preimage.payment_hash();
    assert!(preimage.matches(payment_hash));
    assert!(!preimage.matches(database::queries::mint_quotes::PaymentHash::new([0x11; 32])));
    assert_eq!(
        database::queries::melt_quotes::PaymentPreimage::from_hex(&preimage.to_hex()),
        Ok(preimage)
    );
    assert_eq!(
        database::queries::melt_quotes::PaymentPreimage::from_hex(&"aB".repeat(32)),
        Err(database::queries::melt_quotes::InvalidPaymentPreimage)
    );

    let invoice =
        database::queries::mint_quotes::Bolt11Invoice::new("lnbc100n1p0testmelt".to_owned())
            .unwrap();
    let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(fixed_invoice) =
        invoice.into_kind()
    else {
        panic!("expected fixed invoice");
    };
    let fixed_request = database::queries::melt_quotes::MeltRequest::Fixed(fixed_invoice);
    let digest_a = database::queries::mint_quotes::QuoteDigest::from_hex(&"11".repeat(32)).unwrap();
    let digest_b = database::queries::mint_quotes::QuoteDigest::from_hex(&"22".repeat(32)).unwrap();
    let digest_c = database::queries::mint_quotes::QuoteDigest::from_hex(&"33".repeat(32)).unwrap();
    let amount = database::types::PositiveBigint::try_from(100).unwrap();
    let fee_reserve = database::types::NonNegativeBigint::try_from(2).unwrap();

    let request_a = fixed_request.clone();
    let quote_a = pool
        .write(async move |connection| {
            let now = connection.now().get();
            database::queries::melt_quotes::create(
                connection,
                digest_a,
                database::queries::keysets::MintUnit::Sat,
                amount,
                fee_reserve,
                &request_a,
                payment_hash,
                now + time::Duration::minutes(10),
                now + time::Duration::hours(1),
            )
            .await
        })
        .await
        .unwrap();
    let request_b = fixed_request.clone();
    let quote_b = pool
        .write(async move |connection| {
            let now = connection.now().get();
            database::queries::melt_quotes::create(
                connection,
                digest_b,
                database::queries::keysets::MintUnit::Sat,
                amount,
                fee_reserve,
                &request_b,
                database::queries::mint_quotes::PaymentHash::new([0x77; 32]),
                now + time::Duration::minutes(10),
                now + time::Duration::hours(1),
            )
            .await
        })
        .await
        .unwrap();
    let quote_c = pool
        .write(async move |connection| {
            let now = connection.now().get();
            database::queries::melt_quotes::create(
                connection,
                digest_c,
                database::queries::keysets::MintUnit::Sat,
                amount,
                fee_reserve,
                &fixed_request,
                database::queries::mint_quotes::PaymentHash::new([0x88; 32]),
                now + time::Duration::seconds(30),
                now + time::Duration::seconds(30),
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(quote_a.state(), database::queries::melt_quotes::MeltQuoteState::Unpaid);
    assert_eq!(quote_a.state_version(), 0);
    assert_eq!(quote_a.request(), "lnbc100n1p0testmelt");
    assert_eq!(quote_a.invoice_expires_at(), Some(base + time::Duration::hours(1)));
    assert_eq!(quote_c.invoice_expires_at(), Some(base + time::Duration::seconds(30)));
    let active_while_unpaid = pool
        .read(async move |connection| {
            database::queries::melt_quotes::find_active_by_payment_hash(connection, payment_hash)
                .await
        })
        .await
        .unwrap();
    assert_eq!(active_while_unpaid, None);

    let pay_message_b = database::queries::outbox::MessageId::new(
        database::types::PositiveBigint::try_from(10).unwrap(),
    );
    let pay_message_a = database::queries::outbox::MessageId::new(
        database::types::PositiveBigint::try_from(11).unwrap(),
    );
    let request_digest = database::queries::RequestDigest::new([0xcd; 32]);
    let pending_b = pool
        .write(async move |connection| {
            database::queries::melt_quotes::mark_pending(
                connection,
                &quote_b,
                pay_message_b,
                Some(request_digest),
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        pending_b.state(),
        database::queries::melt_quotes::MeltQuoteState::Pending { pay_message_id, .. }
            if pay_message_id == pay_message_b
    ));
    assert_eq!(pending_b.pay_message_id(), Some(pay_message_b));
    assert_eq!(pending_b.state_version(), 1);
    assert_eq!(pending_b.request_digest(), Some(request_digest));

    let later_pool = database::testing::pool_with_clock(
        test_database.url(),
        std::num::NonZeroU16::MIN,
        CONNECTION_WAIT_MAX,
        std::sync::Arc::new(move || base + time::Duration::seconds(5)),
    )
    .unwrap();
    let pending_a = later_pool
        .write(async move |connection| {
            let marked = database::queries::melt_quotes::mark_pending(
                connection,
                &quote_a,
                pay_message_a,
                None,
            )
            .await?
            .unwrap();
            let cleared = database::queries::melt_quotes::clear_pending(
                connection,
                &marked,
                database::queries::melt_quotes::UnpaidCause::Failed,
            )
            .await?
            .unwrap();
            database::queries::melt_quotes::mark_pending(connection, &cleared, pay_message_a, None)
                .await
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending_a.state_version(), 3);
    assert!(pending_a.pending_at().unwrap() > pending_b.pending_at().unwrap());
    assert!(*pending_a.id() < *pending_b.id());
    let active_while_pending = later_pool
        .read(async move |connection| {
            database::queries::melt_quotes::find_active_by_payment_hash(connection, payment_hash)
                .await
        })
        .await
        .unwrap();
    assert_eq!(
        active_while_pending.as_ref().map(database::queries::melt_quotes::MeltQuote::id),
        Some(pending_a.id())
    );

    let cursor = database::queries::melt_quotes::PendingMeltCursor {
        pending_at: pending_b.pending_at().unwrap(),
        id: database::types::PositiveBigint::try_from(*pending_b.id()).unwrap(),
    };
    let (all_pending, second_half, older_first, older_all, older_after) = later_pool
        .read(async move |connection| {
            let all = database::queries::melt_quotes::list_pending_page(connection, None).await?;
            let rest =
                database::queries::melt_quotes::list_pending_page(connection, Some(cursor)).await?;
            let before = base + time::Duration::seconds(10);
            let limit = std::num::NonZeroU16::new(2).unwrap();
            let older_first = database::queries::melt_quotes::list_pending_older_than(
                connection,
                before,
                None,
                std::num::NonZeroU16::MIN,
            )
            .await?;
            let older_all = database::queries::melt_quotes::list_pending_older_than(
                connection, before, None, limit,
            )
            .await?;
            let older_after = database::queries::melt_quotes::list_pending_older_than(
                connection,
                before,
                Some(cursor),
                limit,
            )
            .await?;
            Ok((all.into_rows(), rest.into_rows(), older_first, older_all, older_after))
        })
        .await
        .unwrap();
    assert_eq!(all_pending.len(), 2);
    for (listed, quote) in all_pending.iter().zip([&pending_b, &pending_a]) {
        assert_eq!(listed.id(), quote.id());
        assert_eq!(listed.quote_digest(), quote.quote_digest());
        assert_eq!(listed.unit(), quote.unit());
        assert_eq!(listed.amount(), quote.amount());
        assert_eq!(listed.fee_reserve(), quote.fee_reserve());
        assert_eq!(listed.payment_hash(), quote.payment_hash());
        assert_eq!(listed.created_at(), quote.created_at());
        assert_eq!(listed.expires_at(), quote.expires_at());
        assert_eq!(Some(listed.pending_at()), quote.pending_at());
        assert_eq!(Some(listed.pay_message_id()), quote.pay_message_id());
        assert_eq!(listed.state_version(), quote.state_version());
    }
    assert_eq!(second_half.len(), 1);
    assert_eq!(second_half[0].id(), pending_a.id());
    let ids = |page: &database::Page<database::queries::melt_quotes::PendingMeltQuote>| {
        page.rows()
            .iter()
            .map(database::queries::melt_quotes::PendingMeltQuote::id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&older_first), [pending_b.id()]);
    assert!(older_first.more_after().is_some());
    assert_eq!(ids(&older_all), [pending_b.id(), pending_a.id()]);
    assert!(older_all.more_after().is_none());
    assert_eq!(ids(&older_after), [pending_a.id()]);
    assert!(older_after.more_after().is_none());

    let point_one = cashu::hash_to_curve(b"change-slot-1").unwrap();
    let point_two = cashu::hash_to_curve(b"change-slot-2").unwrap();
    let quote_a_id = pending_a.id();
    let keyset_row_id = keyset.id();
    later_pool
        .write(async move |connection| {
            database::queries::melt_quotes::insert_change_outputs(
                connection,
                quote_a_id,
                &[
                    database::queries::melt_quotes::NewChangeOutput {
                        slot: 2,
                        blinded_message: point_two,
                        keyset_row_id,
                    },
                    database::queries::melt_quotes::NewChangeOutput {
                        slot: 1,
                        blinded_message: point_one,
                        keyset_row_id,
                    },
                ],
            )
            .await
        })
        .await
        .unwrap();

    let ordered_outputs = later_pool
        .read(async move |connection| {
            database::queries::melt_quotes::find_change_outputs_by_melt_quote(
                connection, quote_a_id,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(ordered_outputs.len(), 2);
    assert_eq!(ordered_outputs[0].slot(), 1);
    assert_eq!(ordered_outputs[0].blinded_message(), point_one);
    assert_eq!(ordered_outputs[1].slot(), 2);
    assert_eq!(ordered_outputs[1].blinded_message(), point_two);

    let matched_change = later_pool
        .read(async move |connection| {
            database::queries::melt_quotes::find_change_outputs_by_blinded_messages(
                connection,
                &[point_one, point_two],
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(matched_change.len(), 2);

    let pending_b_for_stale = pending_b.clone();
    let cleared_b = later_pool
        .write(async move |connection| {
            database::queries::melt_quotes::clear_pending(
                connection,
                &pending_b,
                database::queries::melt_quotes::UnpaidCause::PaymentUnavailable,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cleared_b.state(), database::queries::melt_quotes::MeltQuoteState::Unpaid);
    assert_eq!(cleared_b.state_version(), 2);
    assert_eq!(cleared_b.request_digest(), None);
    assert!(cleared_b.payment_unavailable());

    let stale_clear = later_pool
        .write(async move |connection| {
            database::queries::melt_quotes::clear_pending(
                connection,
                &pending_b_for_stale,
                database::queries::melt_quotes::UnpaidCause::Failed,
            )
            .await
        })
        .await
        .unwrap();
    assert!(stale_clear.is_none());

    let future_pool = database::testing::pool_with_clock(
        test_database.url(),
        std::num::NonZeroU16::MIN,
        CONNECTION_WAIT_MAX,
        std::sync::Arc::new(move || base + time::Duration::minutes(2)),
    )
    .unwrap();
    let paid_a = future_pool
        .write(async move |connection| {
            let fee_paid = database::types::NonNegativeBigint::try_from(5).unwrap();
            database::queries::melt_quotes::mark_paid(connection, &pending_a, fee_paid, preimage)
                .await
        })
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        paid_a.state(),
        database::queries::melt_quotes::MeltQuoteState::Paid { fee_paid: 5, .. }
    ));
    assert!(paid_a.paid_at().unwrap() > paid_a.pending_at().unwrap());
    assert_eq!(paid_a.preimage(), Some(preimage));
    assert_eq!(paid_a.fee_paid(), Some(5));
    assert_eq!(paid_a.state_version(), 4);

    let active_while_paid = future_pool
        .read(async move |connection| {
            database::queries::melt_quotes::find_active_by_payment_hash(connection, payment_hash)
                .await
        })
        .await
        .unwrap();
    assert_eq!(
        active_while_paid.as_ref().map(database::queries::melt_quotes::MeltQuote::id),
        Some(paid_a.id())
    );
    let deleted = future_pool
        .write(async move |connection| {
            let now = connection.now().get();
            database::queries::melt_quotes::delete_unpaid_expired_before(
                connection,
                now,
                std::num::NonZeroU16::new(10).unwrap(),
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(deleted, 1);

    let remaining = future_pool
        .read(async move |connection| {
            database::queries::melt_quotes::find_by_digests(
                connection,
                &[digest_a, digest_b, digest_c],
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(remaining.len(), 2);
    assert!(remaining.iter().all(|quote| quote.id() != quote_c.id()));
    assert_eq!(paid_a.amountless_amount_milli_satoshis(), None);

    for raw in [
        "lnbc1p0amtless",
        "lntb1p0amtless",
        "lnbcrt1p0amtless",
        "lntbs1p0amtless",
        "lnsb1p0amtless",
    ] {
        let parsed = database::queries::mint_quotes::Bolt11Invoice::new(raw.to_owned()).unwrap();
        assert!(matches!(
            parsed.into_kind(),
            database::queries::mint_quotes::Bolt11InvoiceKind::Amountless(_)
        ));
    }
    for raw in ["lnbc1n1p0testmelt", "lnbc11p0testmelt"] {
        let parsed = database::queries::mint_quotes::Bolt11Invoice::new(raw.to_owned()).unwrap();
        assert!(matches!(
            parsed.into_kind(),
            database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(_)
        ));
    }
    let database::queries::mint_quotes::Bolt11InvoiceKind::Amountless(amountless_invoice) =
        database::queries::mint_quotes::Bolt11Invoice::new("lnbcrt1p0amtless".to_owned())
            .unwrap()
            .into_kind()
    else {
        panic!("expected amountless invoice");
    };
    let digest_d = database::queries::mint_quotes::QuoteDigest::from_hex(&"44".repeat(32)).unwrap();
    let amount_milli_satoshis = database::types::PositiveBigint::try_from(100_000).unwrap();
    let amountless_request = database::queries::melt_quotes::MeltRequest::Amountless {
        invoice: amountless_invoice,
        amount_milli_satoshis,
    };
    let quote_d = future_pool
        .write(async move |connection| {
            let now = connection.now().get();
            database::queries::melt_quotes::create(
                connection,
                digest_d,
                database::queries::keysets::MintUnit::Sat,
                amount,
                fee_reserve,
                &amountless_request,
                database::queries::mint_quotes::PaymentHash::new([0x99; 32]),
                now + time::Duration::minutes(10),
                now + time::Duration::hours(1),
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(quote_d.amount(), 100);
    assert_eq!(quote_d.amountless_amount_milli_satoshis(), Some(amount_milli_satoshis));
    let reloaded_d = future_pool
        .read(async move |connection| {
            database::queries::melt_quotes::find_by_digest(connection, digest_d).await
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reloaded_d.amountless_amount_milli_satoshis(), Some(amount_milli_satoshis));
}

#[tokio::test]
async fn delete_change_outputs_and_after_slot_release_blinded_messages() {
    let test_database = database::testing::test_database().await;
    let base = time::OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap();
    let pool = database::testing::pool_with_clock(
        test_database.url(),
        std::num::NonZeroU16::MIN,
        CONNECTION_WAIT_MAX,
        std::sync::Arc::new(move || base),
    )
    .unwrap();

    let keyset = pool
        .write(async |connection| {
            let keyset_id = database::queries::keysets::KeysetIdV2::try_from(
                cashu::KeysetId::from_hex(&format!("01{}", "03".repeat(32))).unwrap(),
            )
            .unwrap();
            database::queries::keysets::create_initial(
                connection,
                keyset_id,
                database::queries::keysets::MintUnit::Sat,
                database::queries::keysets::InputFeePartsPerThousand::ZERO,
            )
            .await
        })
        .await
        .unwrap()
        .unwrap();

    let invoice =
        database::queries::mint_quotes::Bolt11Invoice::new("lnbc100n1p0testdelete".to_owned())
            .unwrap();
    let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(fixed_invoice) =
        invoice.into_kind()
    else {
        panic!("expected fixed invoice");
    };
    let fixed_request = database::queries::melt_quotes::MeltRequest::Fixed(fixed_invoice);
    let amount = database::types::PositiveBigint::try_from(100).unwrap();
    let fee_reserve = database::types::NonNegativeBigint::try_from(2).unwrap();

    let request_one = fixed_request.clone();
    let quote_one = pool
        .write(async move |connection| {
            let now = connection.now().get();
            database::queries::melt_quotes::create(
                connection,
                database::queries::mint_quotes::QuoteDigest::from_hex(&"a1".repeat(32)).unwrap(),
                database::queries::keysets::MintUnit::Sat,
                amount,
                fee_reserve,
                &request_one,
                database::queries::mint_quotes::PaymentHash::new([0xa1; 32]),
                now + time::Duration::minutes(10),
                now + time::Duration::hours(1),
            )
            .await
        })
        .await
        .unwrap();
    let quote_two = pool
        .write(async move |connection| {
            let now = connection.now().get();
            database::queries::melt_quotes::create(
                connection,
                database::queries::mint_quotes::QuoteDigest::from_hex(&"b2".repeat(32)).unwrap(),
                database::queries::keysets::MintUnit::Sat,
                amount,
                fee_reserve,
                &fixed_request,
                database::queries::mint_quotes::PaymentHash::new([0xb2; 32]),
                now + time::Duration::minutes(10),
                now + time::Duration::hours(1),
            )
            .await
        })
        .await
        .unwrap();

    let quote_one_id = quote_one.id();
    let quote_two_id = quote_two.id();
    let keyset_row_id = keyset.id();
    let output = |slot, label: &[u8]| database::queries::melt_quotes::NewChangeOutput {
        slot,
        blinded_message: cashu::hash_to_curve(label).unwrap(),
        keyset_row_id,
    };
    let first = output(1, b"delete-change-slot-1");
    let second = output(2, b"delete-change-slot-2");
    let third = output(3, b"delete-change-slot-3");
    let outputs = [third, first, second];
    let other_outputs: Vec<_> = (1..=database::queries::melt_quotes::CHANGE_OUTPUTS_MAX)
        .map(|slot| output(slot, &slot.to_be_bytes()))
        .collect();

    pool.write(async |connection| {
        database::queries::melt_quotes::insert_change_outputs(connection, quote_one_id, &outputs)
            .await?;
        database::queries::melt_quotes::insert_change_outputs(
            connection,
            quote_two_id,
            &other_outputs,
        )
        .await
    })
    .await
    .unwrap();

    let kept_all = pool
        .write(async move |connection| {
            database::queries::melt_quotes::delete_change_outputs_after_slot(
                connection,
                quote_two_id,
                database::queries::melt_quotes::CHANGE_OUTPUTS_MAX,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(kept_all, 0);

    let trimmed = pool
        .write(async move |connection| {
            database::queries::melt_quotes::delete_change_outputs_after_slot(
                connection,
                quote_one_id,
                2,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(trimmed, 1);

    let trimmed_again = pool
        .write(async move |connection| {
            database::queries::melt_quotes::delete_change_outputs_after_slot(
                connection,
                quote_one_id,
                2,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(trimmed_again, 0);

    let remaining_after_trim = pool
        .read(async move |connection| {
            database::queries::melt_quotes::find_change_outputs_by_melt_quote(
                connection,
                quote_one_id,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(remaining_after_trim.len(), 2);
    assert_eq!(remaining_after_trim[0].slot(), 1);
    assert_eq!(remaining_after_trim[0].blinded_message(), first.blinded_message);
    assert_eq!(remaining_after_trim[1].slot(), 2);
    assert_eq!(remaining_after_trim[1].blinded_message(), second.blinded_message);

    pool.write(async move |connection| {
        database::queries::melt_quotes::insert_change_outputs(connection, quote_one_id, &[third])
            .await
    })
    .await
    .unwrap();

    let deleted_zero_keep = pool
        .write(async move |connection| {
            database::queries::melt_quotes::delete_change_outputs_after_slot(
                connection,
                quote_one_id,
                0,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(deleted_zero_keep, 3);

    let remaining_after_zero_keep = pool
        .read(async move |connection| {
            database::queries::melt_quotes::find_change_outputs_by_melt_quote(
                connection,
                quote_one_id,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(remaining_after_zero_keep, Vec::new());

    pool.write(async move |connection| {
        database::queries::melt_quotes::insert_change_outputs(connection, quote_one_id, &outputs)
            .await
    })
    .await
    .unwrap();

    let deleted_all = pool
        .write(async move |connection| {
            database::queries::melt_quotes::delete_change_outputs(connection, quote_one_id).await
        })
        .await
        .unwrap();
    assert_eq!(deleted_all, 3);

    let deleted_empty = pool
        .write(async move |connection| {
            database::queries::melt_quotes::delete_change_outputs(connection, quote_one_id).await
        })
        .await
        .unwrap();
    assert_eq!(deleted_empty, 0);

    pool.write(async move |connection| {
        database::queries::melt_quotes::insert_change_outputs(connection, quote_one_id, &outputs)
            .await
    })
    .await
    .unwrap();

    let other_quote_outputs = pool
        .read(async move |connection| {
            database::queries::melt_quotes::find_change_outputs_by_melt_quote(
                connection,
                quote_two_id,
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(other_quote_outputs.len(), other_outputs.len());
    for (actual, expected) in other_quote_outputs.iter().zip(other_outputs) {
        assert_eq!(actual.slot(), expected.slot);
        assert_eq!(actual.blinded_message(), expected.blinded_message);
    }
}

#[tokio::test]
async fn has_pending_by_pay_message_id_tracks_pending_state_transitions() {
    let test_database = database::testing::test_database().await;
    let pool = database::testing::pool(
        test_database.url(),
        std::num::NonZeroU16::MIN,
        CONNECTION_WAIT_MAX,
    )
    .unwrap();
    let digest_a = database::queries::mint_quotes::QuoteDigest::from_hex(&"61".repeat(32)).unwrap();
    let digest_b = database::queries::mint_quotes::QuoteDigest::from_hex(&"62".repeat(32)).unwrap();
    let payment_hash_a = database::queries::mint_quotes::PaymentHash::new([0x71; 32]);
    let payment_hash_b = database::queries::mint_quotes::PaymentHash::new([0x72; 32]);
    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x81; 32]);
    let amount = database::types::PositiveBigint::try_from(100).unwrap();
    let fee_reserve = database::types::NonNegativeBigint::try_from(2).unwrap();
    let invoice =
        database::queries::mint_quotes::Bolt11Invoice::new("lnbc100n1p0testpend".to_owned())
            .unwrap();
    let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(fixed_invoice) =
        invoice.into_kind()
    else {
        panic!("expected fixed invoice");
    };
    let request = database::queries::melt_quotes::MeltRequest::Fixed(fixed_invoice);
    let message_a = database::queries::outbox::MessageId::new(
        database::types::PositiveBigint::try_from(501).unwrap(),
    );
    let message_b = database::queries::outbox::MessageId::new(
        database::types::PositiveBigint::try_from(502).unwrap(),
    );
    let unknown_message = database::queries::outbox::MessageId::new(
        database::types::PositiveBigint::try_from(999).unwrap(),
    );

    let (pending_a, pending_b) = pool
        .write(async move |connection| {
            let now = connection.now().get();
            let quote_a = database::queries::melt_quotes::create(
                connection,
                digest_a,
                database::queries::keysets::MintUnit::Sat,
                amount,
                fee_reserve,
                &request,
                payment_hash_a,
                now + time::Duration::minutes(10),
                now + time::Duration::hours(1),
            )
            .await?;
            let quote_b = database::queries::melt_quotes::create(
                connection,
                digest_b,
                database::queries::keysets::MintUnit::Sat,
                amount,
                fee_reserve,
                &request,
                payment_hash_b,
                now + time::Duration::minutes(10),
                now + time::Duration::hours(1),
            )
            .await?;
            let pending_a =
                database::queries::melt_quotes::mark_pending(connection, &quote_a, message_a, None)
                    .await?
                    .unwrap();
            let pending_b =
                database::queries::melt_quotes::mark_pending(connection, &quote_b, message_b, None)
                    .await?
                    .unwrap();
            Ok((pending_a, pending_b))
        })
        .await
        .unwrap();

    let before = pool
        .read(async move |connection| {
            let a = database::queries::melt_quotes::has_pending_by_pay_message_id(
                connection, message_a,
            )
            .await?;
            let b = database::queries::melt_quotes::has_pending_by_pay_message_id(
                connection, message_b,
            )
            .await?;
            let missing = database::queries::melt_quotes::has_pending_by_pay_message_id(
                connection,
                unknown_message,
            )
            .await?;
            Ok((a, b, missing))
        })
        .await
        .unwrap();
    assert_eq!(before, (true, true, false));

    pool.write(async move |connection| {
        let fee_paid = database::types::NonNegativeBigint::try_from(1).unwrap();
        let paid =
            database::queries::melt_quotes::mark_paid(connection, &pending_a, fee_paid, preimage)
                .await?;
        assert!(paid.is_some());
        let cleared = database::queries::melt_quotes::clear_pending(
            connection,
            &pending_b,
            database::queries::melt_quotes::UnpaidCause::Failed,
        )
        .await?;
        assert!(cleared.is_some());
        Ok(())
    })
    .await
    .unwrap();

    let after = pool
        .read(async move |connection| {
            let a = database::queries::melt_quotes::has_pending_by_pay_message_id(
                connection, message_a,
            )
            .await?;
            let b = database::queries::melt_quotes::has_pending_by_pay_message_id(
                connection, message_b,
            )
            .await?;
            Ok((a, b))
        })
        .await
        .unwrap();
    assert_eq!(after, (false, false));
}
