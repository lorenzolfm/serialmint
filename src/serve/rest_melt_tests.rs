use bitcoin::hashes::Hash as _;

async fn post_json(
    served: &crate::testing::Served,
    path: &str,
    body: &serde_json::Value,
) -> (axum::http::StatusCode, serde_json::Value) {
    let request = axum::http::Request::post(path)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = served.rest(request).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    (status, json)
}

pub(super) fn blind_output(label: &str) -> (String, cashu::Scalar, cashu::Point) {
    let secret = format!("rest-melt-secret-{label}");
    let mut bytes = [0_u8; 32];
    for (slot, byte) in bytes.iter_mut().zip(label.as_bytes().iter().cycle()) {
        *slot = byte.wrapping_add(47);
    }
    bytes[0] |= 1;
    let blinding = cashu::Scalar::from_bytes(&bytes).unwrap();
    let blinded = cashu::blind(secret.as_bytes(), &blinding).unwrap();
    (secret, blinding, blinded)
}

fn signed_invoice_with_optional_amount(
    amount_satoshis: Option<u64>,
    preimage: database::queries::melt_quotes::PaymentPreimage,
) -> String {
    let secp = bitcoin::secp256k1::Secp256k1::new();
    let secret_key = bitcoin::secp256k1::SecretKey::from_slice(&[0x44; 32]).unwrap();
    let payment_hash =
        bitcoin::hashes::sha256::Hash::from_slice(preimage.payment_hash().as_bytes()).unwrap();
    let mut builder = lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Regtest)
        .description("rest melt e2e".to_owned())
        .payment_hash(payment_hash)
        .payment_secret(lightning_invoice::PaymentSecret([0x66; 32]))
        .duration_since_epoch(std::time::Duration::from_secs(2_000_000_000))
        .expiry_time(std::time::Duration::from_hours(1))
        .min_final_cltv_expiry_delta(144);
    if let Some(amount) = amount_satoshis {
        builder = builder.amount_milli_satoshis(amount * 1000);
    }
    builder.build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &secret_key)).unwrap().to_string()
}

pub(super) fn signed_invoice(
    amount_satoshis: u64,
    preimage: database::queries::melt_quotes::PaymentPreimage,
) -> String {
    signed_invoice_with_optional_amount(Some(amount_satoshis), preimage)
}

fn signed_amountless_invoice(preimage: database::queries::melt_quotes::PaymentPreimage) -> String {
    signed_invoice_with_optional_amount(None, preimage)
}

async fn mint_proof(
    served: &crate::testing::Served,
    lightning: &serialmint::lightning::FakeLightning,
    keyset_id: &str,
    public_key: &cashu::Point,
    amount: u64,
    label: &str,
) -> (String, cashu::Point) {
    let (status, quoted) = post_json(
        served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": amount, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    let quote_id = quoted["quote"].as_str().unwrap().to_owned();
    let (payment_hash, _, _) = lightning.last_invoice().unwrap();
    let settle_index = lightning.settle(payment_hash);
    assert!(settle_index > 0);
    let settled = served.settle_mint_invoices().await.unwrap();
    assert_eq!(settled.credited, 1);

    let (secret, blinding, blinded) = blind_output(label);
    let (status, minted) = post_json(
        served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "outputs": [{ "amount": amount, "id": keyset_id, "B_": blinded.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{minted}");
    let blinded_signature =
        cashu::Point::from_hex(minted["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    let signature = cashu::unblind(&blinded_signature, &blinding, public_key).unwrap();
    (secret, signature)
}

#[tokio::test]
async fn melt_end_to_end_returns_nut08_change_with_dleq_that_swaps_cleanly() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let keys_map = &keys_body["keysets"][0]["keys"];
    let public_key_16 = cashu::Point::from_hex(keys_map["16"].as_str().unwrap()).unwrap();

    let (secret_16, signature_16) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "mint-16").await;

    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x99; 32]);
    let payment_hash = preimage.payment_hash();
    assert_eq!(lightning.payment_attempts(payment_hash), 0);
    let invoice = signed_invoice(10, preimage);
    lightning.set_payment_behavior(
        payment_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed { preimage, fee_paid_satoshis: 0 },
    );

    let (status, quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    let quote_id = quoted["quote"].as_str().unwrap().to_owned();
    assert_eq!(quoted["request"], invoice);
    assert_eq!(quoted["amount"], 10);
    assert_eq!(quoted["fee_reserve"], 2);
    assert_eq!(quoted["state"], "UNPAID");
    assert_eq!(quoted["method"], "bolt11");
    assert!(quoted["payment_preimage"].is_null());

    let (change_secret_1, change_blinding_1, change_blinded_1) = blind_output("change-1");
    let (change_secret_2, change_blinding_2, change_blinded_2) = blind_output("change-2");
    let (_, _, change_blinded_3) = blind_output("change-3");
    let (status, nonzero_blank) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_16,
                "C": signature_16.to_hex(),
            }],
            "outputs": [
                { "amount": 0, "id": keyset_id, "B_": change_blinded_1.to_hex() },
                { "amount": 1, "id": keyset_id, "B_": change_blinded_2.to_hex() },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(nonzero_blank["code"], 11006);

    let (status, bad_blank_point) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_16,
                "C": signature_16.to_hex(),
            }],
            "outputs": [
                { "amount": 0, "id": keyset_id, "B_": "not-a-point" },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_blank_point,
        serde_json::json!({ "detail": "invalid cryptographic point", "code": 10000 })
    );
    assert_eq!(lightning.payment_attempts(payment_hash), 0);
    let hashed_secret_16 = cashu::hash_to_curve(secret_16.as_bytes()).unwrap();
    let (status, checked) = post_json(
        &served,
        "/v1/checkstate",
        &serde_json::json!({ "Ys": [hashed_secret_16.to_hex()] }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(checked["states"][0]["state"], "UNSPENT");
    let (status, still_unpaid) = crate::serve::rest_keysets_tests::get_json(
        &served,
        &format!("/v1/melt/quote/bolt11/{quote_id}"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(still_unpaid["state"], "UNPAID");

    let (status, melted) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_16,
                "C": signature_16.to_hex(),
            }],
            "outputs": [
                { "amount": 0, "id": keyset_id, "B_": change_blinded_1.to_hex() },
                { "amount": 0, "id": keyset_id, "B_": change_blinded_2.to_hex() },
                { "id": keyset_id, "B_": change_blinded_3.to_hex() },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted}");
    assert_eq!(melted["state"], "PAID");
    assert_eq!(melted["payment_preimage"], preimage.to_hex());

    let change_array = melted["change"].as_array().unwrap();
    assert_eq!(change_array.len(), 2);
    let mut swap_inputs = Vec::new();
    let mut change_total: u64 = 0;
    for (entry, (secret, blinding, blinded)) in change_array.iter().zip([
        (change_secret_1, change_blinding_1, change_blinded_1),
        (change_secret_2, change_blinding_2, change_blinded_2),
    ]) {
        let amount = entry["amount"].as_u64().unwrap();
        change_total += amount;
        let public_key =
            cashu::Point::from_hex(keys_map[amount.to_string()].as_str().unwrap()).unwrap();
        let blinded_signature = cashu::Point::from_hex(entry["C_"].as_str().unwrap()).unwrap();
        let dleq = cashu::DleqProof {
            e: cashu::Scalar::from_hex(entry["dleq"]["e"].as_str().unwrap()).unwrap(),
            s: cashu::Scalar::from_hex(entry["dleq"]["s"].as_str().unwrap()).unwrap(),
        };
        assert!(
            cashu::verify_dleq_blind_signature(
                cashu::BlindSignature {
                    mint_public_key: &public_key,
                    blinded_message: &blinded,
                    blinded_signature: &blinded_signature,
                },
                &dleq,
            )
            .is_ok()
        );
        let unblinded = cashu::unblind(&blinded_signature, &blinding, &public_key).unwrap();
        swap_inputs.push(serde_json::json!({
            "amount": amount,
            "id": keyset_id,
            "secret": secret,
            "C": unblinded.to_hex(),
        }));
    }
    assert_eq!(change_total, 6);

    let (status, polled) = crate::serve::rest_keysets_tests::get_json(
        &served,
        &format!("/v1/melt/quote/bolt11/{quote_id}"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(polled["state"], "PAID");
    assert_eq!(polled["payment_preimage"], preimage.to_hex());
    assert_eq!(polled["change"], melted["change"]);

    let (status, checked) = post_json(
        &served,
        "/v1/checkstate",
        &serde_json::json!({ "Ys": [hashed_secret_16.to_hex()] }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(checked["states"][0]["state"], "SPENT");

    let (_, _, swapped_4) = blind_output("swapped-change-4");
    let (status, swapped) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": swap_inputs,
            "outputs": [
                { "amount": 4, "id": keyset_id, "B_": swapped_4.to_hex() },
                { "amount": 2, "id": keyset_id, "B_": change_blinded_3.to_hex() },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{swapped}");
    assert_eq!(swapped["signatures"].as_array().unwrap().len(), 2);
    assert_eq!(lightning.payment_attempts(payment_hash), 1);

    let bogus_proof = serde_json::json!({
        "amount": 0,
        "id": keyset_id,
        "secret": "invalid",
        "C": "not-hex",
    });
    let bogus_output = serde_json::json!({
        "amount": 0,
        "id": "not-hex",
        "B_": "not-hex",
    });
    let (status, empty_inputs) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": [],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(empty_inputs["code"], 11005);

    let (status, too_many_inputs) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": vec![bogus_proof.clone(); 102],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(too_many_inputs["code"], 11014);

    let (status, at_max_inputs) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": vec![bogus_proof; 100],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(at_max_inputs["code"], 11006);

    let valid_shaped_proof = serde_json::json!({
        "amount": 16,
        "id": keyset_id,
        "secret": secret_16,
        "C": signature_16.to_hex(),
    });
    let (status, too_many_outputs) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": [valid_shaped_proof.clone()],
            "outputs": vec![bogus_output.clone(); 102],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(too_many_outputs["code"], 11015);

    let (status, at_max_outputs) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": [valid_shaped_proof],
            "outputs": vec![bogus_output; 100],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(at_max_outputs["code"], 12001);

    let (async_header_secret, async_header_sig) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "async-hdr-16").await;
    let async_header_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x9a; 32]);
    let async_header_hash = async_header_preimage.payment_hash();
    let async_header_invoice = signed_invoice(10, async_header_preimage);
    lightning.set_payment_behavior(
        async_header_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed {
            preimage: async_header_preimage,
            fee_paid_satoshis: 0,
        },
    );
    let (status, async_header_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": async_header_invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let async_header_quote_id = async_header_quoted["quote"].as_str().unwrap().to_owned();
    let async_header_request = axum::http::Request::post("/v1/melt/bolt11")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .header("prefer", "respond-async")
        .body(axum::body::Body::from(
            serde_json::json!({
                "quote": async_header_quote_id,
                "inputs": [{
                    "amount": 16,
                    "id": keyset_id,
                    "secret": async_header_secret,
                    "C": async_header_sig.to_hex(),
                }],
            })
            .to_string(),
        ))
        .unwrap();
    let response = served.rest(async_header_request).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let async_header_body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(async_header_body["state"], "PENDING");

    let (async_body_secret, async_body_sig) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "async-body-16").await;
    let async_body_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x9b; 32]);
    let async_body_hash = async_body_preimage.payment_hash();
    let async_body_invoice = signed_invoice(10, async_body_preimage);
    lightning.set_payment_behavior(
        async_body_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed {
            preimage: async_body_preimage,
            fee_paid_satoshis: 0,
        },
    );
    let (status, async_body_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": async_body_invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let async_body_quote_id = async_body_quoted["quote"].as_str().unwrap().to_owned();
    let (status, async_body_res) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": async_body_quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": async_body_secret,
                "C": async_body_sig.to_hex(),
            }],
            "prefer_async": true,
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(async_body_res["state"], "PENDING");
}

#[tokio::test]
async fn unknown_is_not_failed_and_only_definite_failure_frees_pending_proofs() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_16 =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["16"].as_str().unwrap()).unwrap();
    let (secret_16, signature_16) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "unknown-16").await;

    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x55; 32]);
    let payment_hash = preimage.payment_hash();
    let invoice = signed_invoice(10, preimage);
    lightning.set_payment_behavior(
        payment_hash,
        serialmint::lightning::FakePaymentBehavior::HangInFlight,
    );

    let (status, quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let quote_id = quoted["quote"].as_str().unwrap().to_owned();

    let request = axum::http::Request::post("/v1/melt/bolt11")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .header("prefer", "respond-async")
        .body(axum::body::Body::from(
            serde_json::json!({
                "quote": quote_id,
                "inputs": [{
                    "amount": 16,
                    "id": keyset_id,
                    "secret": secret_16,
                    "C": signature_16.to_hex(),
                }],
            })
            .to_string(),
        ))
        .unwrap();
    let response = served.rest(request).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let melted: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(status, axum::http::StatusCode::OK, "{melted}");
    assert_eq!(melted["state"], "PENDING");

    let hashed_secret = cashu::hash_to_curve(secret_16.as_bytes()).unwrap();
    let (status, checked) = post_json(
        &served,
        "/v1/checkstate",
        &serde_json::json!({ "Ys": [hashed_secret.to_hex()] }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(checked["states"][0]["state"], "PENDING");

    let (_, _, swap_output) = blind_output("blocked-swap");
    let (status, swap_error) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_16,
                "C": signature_16.to_hex(),
            }],
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": swap_output.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(swap_error["code"], 11002);

    crate::serve::rest_followups_tests::wait_for_pay_outbox_idle(
        &served,
        &lightning,
        payment_hash,
        1,
    )
    .await;

    lightning.set_channel_balance_satoshis(16);
    let pending = served.check_solvency().await.unwrap();
    assert_eq!(pending.total_outstanding_satoshis, 16);
    assert_eq!(pending.total_liabilities_satoshis, 16);
    assert!(pending.solvent);

    let check_in_flight = served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap();
    assert_eq!(check_in_flight.settled, 0);
    assert_eq!(check_in_flight.failed, 0);
    assert_eq!(check_in_flight.still_pending, 1);

    lightning.set_tracked_payment(
        payment_hash,
        serialmint::lightning::PaymentState::Failed { created_at: None },
    );
    lightning.set_track_error(payment_hash, Some("lnd temporarily unreachable".to_owned()));
    let check_error = served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap();
    assert_eq!(check_error.failed, 0);
    assert_eq!(check_error.still_pending, 1);

    lightning.set_tracked_payment(payment_hash, serialmint::lightning::PaymentState::NotFound);
    let check_unknown = served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap();
    assert_eq!(check_unknown.failed, 0);
    assert_eq!(check_unknown.still_pending, 1);

    let wrong_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xfe; 32]);
    lightning.set_tracked_payment(
        payment_hash,
        serialmint::lightning::PaymentState::Succeeded {
            preimage: wrong_preimage,
            fee_paid_satoshis: 0,
        },
    );
    let check_mismatch = served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap();
    assert_eq!(check_mismatch.settled, 0);
    assert_eq!(check_mismatch.failed, 0);
    assert_eq!(check_mismatch.still_pending, 1);

    let (status, still_pending_quote) = crate::serve::rest_keysets_tests::get_json(
        &served,
        &format!("/v1/melt/quote/bolt11/{quote_id}"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(still_pending_quote["state"], "PENDING");

    let pending_at_unix_micros: i64 = served
        .look()
        .await
        .unwrap()
        .query_one(
            "SELECT (EXTRACT(EPOCH FROM pending_at) * 1000000)::bigint
               FROM melt_quotes WHERE payment_hash = $1",
            &[&payment_hash.as_bytes().as_slice()],
        )
        .await
        .unwrap()
        .get(0);
    let pending_at =
        time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(pending_at_unix_micros) * 1000)
            .unwrap();
    lightning.set_tracked_payment(
        payment_hash,
        serialmint::lightning::PaymentState::Failed {
            created_at: Some(pending_at - time::Duration::seconds(6)),
        },
    );
    let check_stale_failed = served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap();
    assert_eq!(check_stale_failed.failed, 0);
    assert_eq!(check_stale_failed.still_pending, 1);

    lightning.set_tracked_payment(
        payment_hash,
        serialmint::lightning::PaymentState::Failed {
            created_at: Some(pending_at - time::Duration::seconds(5)),
        },
    );
    let check_failed = served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap();
    assert_eq!(check_failed.failed, 1);
    assert_eq!(check_failed.settled, 0);
    assert_eq!(check_failed.still_pending, 0);

    let released = served.check_solvency().await.unwrap();
    assert_eq!(released.total_liabilities_satoshis, pending.total_liabilities_satoshis);
    assert!(released.solvent);

    let (status, after_fail_state) = post_json(
        &served,
        "/v1/checkstate",
        &serde_json::json!({ "Ys": [hashed_secret.to_hex()] }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(after_fail_state["states"][0]["state"], "UNSPENT");

    let fail_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x66; 32]);
    let fail_hash = fail_preimage.payment_hash();
    let fail_invoice = signed_invoice(10, fail_preimage);
    lightning.set_payment_behavior(fail_hash, serialmint::lightning::FakePaymentBehavior::Fail);
    let (status, fail_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": fail_invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let fail_quote_id = fail_quoted["quote"].as_str().unwrap().to_owned();
    let (status, sync_failed) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": fail_quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_16,
                "C": signature_16.to_hex(),
            }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{sync_failed}");
    assert_eq!(sync_failed["code"], 20004);

    lightning.set_payment_behavior(
        fail_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed {
            preimage: fail_preimage,
            fee_paid_satoshis: 1,
        },
    );
    let (status, retried) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": fail_quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_16,
                "C": signature_16.to_hex(),
            }],
            "outputs": null,
            "prefer_async": null,
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{retried}");
    assert_eq!(retried["state"], "PAID");
    assert_eq!(retried["payment_preimage"], fail_preimage.to_hex());

    let (cron_secret, cron_sig) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "cron-settle-16").await;
    let cron_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x67; 32]);
    let cron_hash = cron_preimage.payment_hash();
    let cron_invoice = signed_invoice(10, cron_preimage);
    lightning
        .set_payment_behavior(cron_hash, serialmint::lightning::FakePaymentBehavior::HangInFlight);
    let (status, cron_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": cron_invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let cron_quote_id = cron_quoted["quote"].as_str().unwrap().to_owned();
    let (status, cron_pending) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": cron_quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": cron_secret,
                "C": cron_sig.to_hex(),
            }],
            "prefer_async": true,
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(cron_pending["state"], "PENDING");
    crate::serve::rest_followups_tests::wait_for_pay_outbox_idle(&served, &lightning, cron_hash, 1)
        .await;
    lightning.set_tracked_payment(
        cron_hash,
        serialmint::lightning::PaymentState::Succeeded {
            preimage: cron_preimage,
            fee_paid_satoshis: 1,
        },
    );
    let check_settled = served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap();
    assert_eq!(check_settled.settled, 1);
    assert_eq!(check_settled.failed, 0);
    assert_eq!(check_settled.still_pending, 0);
    assert_eq!(lightning.payment_attempts(cron_hash), 1);
}

#[tokio::test]
async fn rejected_payment_releases_proof_only_after_outbox_retries_run_out() {
    use features::outbox::Message as _;

    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();
    let (status, keys) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset = &keys["keysets"][0];
    let id = keyset["id"].as_str().unwrap();
    let key = cashu::Point::from_hex(keyset["keys"]["16"].as_str().unwrap()).unwrap();
    let (secret, signature) = mint_proof(&served, &lightning, id, &key, 16, "rejected").await;
    let y = cashu::hash_to_curve(secret.as_bytes()).unwrap().to_hex();
    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0xb3; 32]);
    let hash = preimage.payment_hash();
    lightning.set_payment_behavior(
        hash,
        serialmint::lightning::FakePaymentBehavior::Error("SendPaymentV2 rejected".to_owned()),
    );
    let (status, quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": signed_invoice(10, preimage), "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    let quote_id = quoted["quote"].as_str().unwrap();
    let (status, melted) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": [{ "amount": 16, "id": id, "secret": secret, "C": signature.to_hex() }],
            "prefer_async": true,
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted}");
    assert_eq!(melted["state"], "PENDING");

    let check_states = async |quote: &str, proof: &str| {
        let (status, body) = crate::serve::rest_keysets_tests::get_json(
            &served,
            &format!("/v1/melt/quote/bolt11/{quote_id}"),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK);
        assert_eq!(body["state"], quote);
        let (status, body) =
            post_json(&served, "/v1/checkstate", &serde_json::json!({ "Ys": [y] })).await;
        assert_eq!(status, axum::http::StatusCode::OK);
        assert_eq!(body["states"][0]["state"], proof);
    };
    let pg = served.look().await.unwrap();
    let payments = u32::from(features::melt::PayRequested::RETRY.tries_max()) - 1;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while lightning.payment_attempts(hash) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let live = served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap();
        assert_eq!(live.still_pending, 1);
        assert_eq!(live.failed, 0);
        check_states("PENDING", "PENDING").await;
        while pg
            .query_opt(
                "SELECT 1 FROM outbox WHERE address = 'melt-pay-requested' AND dead_at IS NULL",
                &[],
            )
            .await
            .unwrap()
            .is_some()
        {
            pg.execute(
                "UPDATE outbox SET available_at = now()
                  WHERE address = 'melt-pay-requested' AND claim IS NULL AND dead_at IS NULL
                    AND available_at > now()",
                &[],
            )
            .await
            .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(lightning.payment_attempts(hash), payments);
    let dead = pg
        .query_one(
            "SELECT last_error::text FROM outbox WHERE address = 'melt-pay-requested'
              AND attempts = tries_max AND dead_at IS NOT NULL",
            &[],
        )
        .await
        .unwrap();
    assert!(dead.get::<_, String>(0).contains("may still reach the lightning node"));
    check_states("PENDING", "PENDING").await;

    let recovered = served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap();
    assert_eq!(recovered.failed, 1);
    assert_eq!(recovered.still_pending, 0);
    check_states("UNPAID", "UNSPENT").await;
}

#[tokio::test]
async fn admin_lists_pending_melts_revives_dead_pay_requested_and_expire_quotes_cleans_unpaid() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_16 =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["16"].as_str().unwrap()).unwrap();
    let (secret_16, signature_16) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "admin-16").await;

    let mut admin =
        crate::serve::rest_keysets_tests::AdminClient::connect(served.admin_url.clone())
            .await
            .unwrap();
    let (grantor_token, _) = crate::serve::rest_keysets_tests::sign_in_and_change_password(
        &mut admin,
        &served,
        "grantor-melt@example.com",
    )
    .await;
    let (operator_token, operator_id) =
        crate::serve::rest_keysets_tests::sign_in_and_change_password(
            &mut admin,
            &served,
            "operator-melt@example.com",
        )
        .await;

    let forbidden = admin
        .list_pending_melts(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListPendingMeltsRequest { after: None },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(forbidden.code(), tonic::Code::PermissionDenied);

    for method in [
        "/serialmint.admin.v1.AdminService/ListPendingMelts",
        "/serialmint.admin.v1.AdminService/ListDeadMessages",
        "/serialmint.admin.v1.AdminService/ReviveMessage",
    ] {
        drop(
            admin
                .grant_permission(crate::serve::rest_keysets_tests::with_token(
                    crate::proto::admin::GrantPermissionRequest {
                        public_id: operator_id.clone(),
                        method: method.to_owned(),
                        expiry: Some(crate::proto::admin::grant_permission_request::Expiry::Never(
                            (),
                        )),
                        proof: Some(crate::serve::rest_keysets_tests::password_proof(
                            crate::serve::rest_keysets_tests::NEW,
                        )),
                    },
                    &grantor_token,
                ))
                .await
                .unwrap(),
        );
    }

    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0xab; 32]);
    let payment_hash = preimage.payment_hash();
    let invoice = signed_invoice(10, preimage);
    lightning.set_payment_behavior(
        payment_hash,
        serialmint::lightning::FakePaymentBehavior::Error("lnd router down".to_owned()),
    );
    let (status, quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let quote_id = quoted["quote"].as_str().unwrap().to_owned();

    let (status, melted) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_16,
                "C": signature_16.to_hex(),
            }],
            "prefer_async": true,
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted}");

    let pending_list = admin
        .list_pending_melts(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListPendingMeltsRequest { after: None },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(pending_list.melts.len(), 1);
    assert_eq!(pending_list.melts[0].amount, 10);
    assert_eq!(pending_list.melts[0].payment_hash, payment_hash.to_hex());
    assert!(pending_list.melts[0].pay_message_id > 0);
    assert_eq!(
        pending_list.melts[0].outbox_state,
        i32::from(crate::proto::admin::OutboxState::Live)
    );

    let before_epoch = admin
        .list_pending_melts(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListPendingMeltsRequest {
                after: Some(crate::proto::admin::PendingMeltCursor {
                    pending_at: Some(prost_types::Timestamp { seconds: -1, nanos: 0 }),
                    id: 1,
                }),
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(before_epoch.code(), tonic::Code::InvalidArgument);

    let at_epoch = admin
        .list_pending_melts(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListPendingMeltsRequest {
                after: Some(crate::proto::admin::PendingMeltCursor {
                    pending_at: Some(prost_types::Timestamp { seconds: 0, nanos: 0 }),
                    id: 1,
                }),
            },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(at_epoch.melts.len(), 1);

    lightning.set_tracked_payment(
        payment_hash,
        serialmint::lightning::PaymentState::Failed { created_at: None },
    );
    let dispatch_live = served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap();
    assert_eq!(dispatch_live.failed, 0);
    assert_eq!(dispatch_live.still_pending, 1);
    lightning.set_tracked_payment(payment_hash, serialmint::lightning::PaymentState::NotFound);

    let client = served.look().await.unwrap();
    let updated = client
        .execute(
            "UPDATE outbox
                SET attempts = tries_max,
                    dead_at = now(),
                    last_error = 'lnd router down',
                    claim = NULL
              WHERE address = 'melt-pay-requested' AND dead_at IS NULL",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(updated, 1);

    let pending_dead = admin
        .list_pending_melts(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListPendingMeltsRequest { after: None },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(pending_dead.melts.len(), 1);
    assert_eq!(pending_dead.melts[0].dead_revivals, Some(0));
    assert_eq!(pending_dead.melts[0].pay_message_id, pending_list.melts[0].pay_message_id);
    assert_eq!(
        pending_dead.melts[0].outbox_state,
        i32::from(crate::proto::admin::OutboxState::Dead)
    );

    let dead_list = admin
        .list_dead_messages(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListDeadMessagesRequest {
                address: Some("melt-pay-requested".to_owned()),
                after: None,
            },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(dead_list.messages.len(), 1);
    let dead_id = dead_list.messages[0].id;

    lightning.set_payment_behavior(
        payment_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed { preimage, fee_paid_satoshis: 1 },
    );
    drop(
        admin
            .revive_message(crate::serve::rest_keysets_tests::with_token(
                crate::proto::admin::ReviveMessageRequest { id: dead_id },
                &operator_token,
            ))
            .await
            .unwrap(),
    );

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let (_, polled) = crate::serve::rest_keysets_tests::get_json(
            &served,
            &format!("/v1/melt/quote/bolt11/{quote_id}"),
        )
        .await;
        if polled["state"] == "PAID" {
            assert_eq!(polled["payment_preimage"], preimage.to_hex());
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "revived melt never settled: {polled}");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    let expire_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xcd; 32]);
    let expire_invoice = signed_invoice(10, expire_preimage);
    let (status, expired_melt) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": expire_invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let expired_melt_id = expired_melt["quote"].as_str().unwrap().to_owned();
    let (status, expired_mint) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 10, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let expired_mint_id = expired_mint["quote"].as_str().unwrap().to_owned();

    client
        .batch_execute(
            "UPDATE melt_quotes
                SET created_at = now() - INTERVAL '2 hours',
                    expires_at = now() - INTERVAL '1 hour'
              WHERE pending_at IS NULL;
             UPDATE mint_quotes
                SET created_at = now() - INTERVAL '2 hours',
                    expires_at = now() - INTERVAL '1 hour',
                    updated_at = now() - INTERVAL '2 hours'
              WHERE paid_at IS NULL",
        )
        .await
        .unwrap();

    let synced = served.settle_mint_invoices().await.unwrap();
    assert_eq!((synced.credited, synced.unmatched, synced.cursor), (0, 0, None));
    let deleted = served.expire_quotes().await.unwrap();
    assert_eq!(deleted.mint_quotes, 1);
    assert_eq!(deleted.melt_quotes, 1);

    let (status, _) = crate::serve::rest_keysets_tests::get_json(
        &served,
        &format!("/v1/melt/quote/bolt11/{expired_melt_id}"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    let (status, _) = crate::serve::rest_keysets_tests::get_json(
        &served,
        &format!("/v1/mint/quote/bolt11/{expired_mint_id}"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn melt_amountless_bolt11_end_to_end_covers_quote_payment_change_failure_and_validation() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let keys_map = &keys_body["keysets"][0]["keys"];
    let public_key_16 = cashu::Point::from_hex(keys_map["16"].as_str().unwrap()).unwrap();

    let (secret_16, signature_16) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "amountless-16").await;

    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0xe1; 32]);
    let payment_hash = preimage.payment_hash();
    let amountless_invoice = signed_amountless_invoice(preimage);
    let fixed_invoice = signed_invoice(10, preimage);

    for body in [
        serde_json::json!({ "request": amountless_invoice, "unit": "sat" }),
        serde_json::json!({ "request": amountless_invoice, "unit": "sat", "options": null }),
        serde_json::json!({ "request": amountless_invoice, "unit": "sat", "options": {} }),
        serde_json::json!({
            "request": amountless_invoice,
            "unit": "sat",
            "options": { "amountless": null },
        }),
    ] {
        let (status, refused) = post_json(&served, "/v1/melt/quote/bolt11", &body).await;
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(refused["code"], 11011, "{refused}");
    }

    for amount_msat in [5_000_u64, 10_000_u64] {
        let (status, refused) = post_json(
            &served,
            "/v1/melt/quote/bolt11",
            &serde_json::json!({
                "request": fixed_invoice,
                "unit": "sat",
                "options": { "amountless": { "amount_msat": amount_msat } },
            }),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(refused["code"], 11012, "{refused}");
    }

    for out_of_range in [0_u64, 999_u64, 1_000_001_000_u64] {
        let (status, refused) = post_json(
            &served,
            "/v1/melt/quote/bolt11",
            &serde_json::json!({
                "request": amountless_invoice,
                "unit": "sat",
                "options": { "amountless": { "amount_msat": out_of_range } },
            }),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(refused["code"], 11006, "{refused}");
    }

    let (status, non_whole_sat) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({
            "request": amountless_invoice,
            "unit": "sat",
            "options": { "amountless": { "amount_msat": 1_500 } },
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::UNPROCESSABLE_ENTITY, "{non_whole_sat}");
    assert_eq!(
        non_whole_sat,
        serde_json::json!({
            "detail": "amount must be a whole multiple of 1000 msat for unit sat",
            "code": 0,
        })
    );

    let (status, unreadable_invoice) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": "not-a-bolt11", "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::UNPROCESSABLE_ENTITY, "{unreadable_invoice}");
    assert_eq!(
        unreadable_invoice,
        serde_json::json!({ "detail": "invalid bolt11 invoice", "code": 0 })
    );

    let (status, fee_quote) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({
            "request": amountless_invoice,
            "unit": "sat",
            "options": { "amountless": { "amount_msat": 250_000 } },
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{fee_quote}");
    assert_eq!(fee_quote["amount"], 250);
    assert_eq!(fee_quote["fee_reserve"], 3);
    assert_eq!(fee_quote["state"], "UNPAID");

    let (status, quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({
            "request": amountless_invoice,
            "unit": "sat",
            "options": { "amountless": { "amount_msat": 10_000 } },
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    let quote_id = quoted["quote"].as_str().unwrap().to_owned();
    assert_eq!(quoted["request"], amountless_invoice);
    assert_eq!(quoted["amount"], 10);
    assert_eq!(quoted["fee_reserve"], 2);
    assert_eq!(quoted["state"], "UNPAID");

    lightning.set_payment_behavior(payment_hash, serialmint::lightning::FakePaymentBehavior::Fail);
    let (status, failed_melt) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_16,
                "C": signature_16.to_hex(),
            }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{failed_melt}");
    assert_eq!(failed_melt["code"], 20004, "{failed_melt}");
    let database::queries::mint_quotes::Bolt11InvoiceKind::Amountless(expected_invoice) =
        database::queries::mint_quotes::Bolt11Invoice::new(amountless_invoice.clone())
            .unwrap()
            .into_kind()
    else {
        panic!("expected amountless invoice");
    };
    let expected_request = database::queries::melt_quotes::MeltRequest::Amountless {
        invoice: expected_invoice,
        amount_milli_satoshis: database::types::PositiveBigint::try_from(10_000).unwrap(),
    };
    assert_eq!(
        lightning.last_payment(payment_hash),
        Some(serialmint::lightning::FakePaymentAttempt {
            request: expected_request.clone(),
            fee_limit_satoshis: 2,
        })
    );

    let hashed_secret_16 = cashu::hash_to_curve(secret_16.as_bytes()).unwrap();
    let (status, after_fail_state) = post_json(
        &served,
        "/v1/checkstate",
        &serde_json::json!({ "Ys": [hashed_secret_16.to_hex()] }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(after_fail_state["states"][0]["state"], "UNSPENT");

    lightning.set_payment_behavior(
        payment_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed { preimage, fee_paid_satoshis: 1 },
    );
    let (change_secret_1, change_blinding_1, change_blinded_1) = blind_output("amtless-chg-1");
    let (change_secret_2, change_blinding_2, change_blinded_2) = blind_output("amtless-chg-2");
    let (_, _, change_blinded_3) = blind_output("amtless-chg-3");
    let (status, melted) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_16,
                "C": signature_16.to_hex(),
            }],
            "outputs": [
                { "amount": 0, "id": keyset_id, "B_": change_blinded_1.to_hex() },
                { "amount": 0, "id": keyset_id, "B_": change_blinded_2.to_hex() },
                { "amount": 0, "id": keyset_id, "B_": change_blinded_3.to_hex() },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted}");
    assert_eq!(melted["state"], "PAID");
    assert_eq!(melted["amount"], 10);
    assert_eq!(melted["payment_preimage"], preimage.to_hex());
    assert_eq!(lightning.payment_attempts(payment_hash), 2);
    assert_eq!(
        lightning.last_payment(payment_hash),
        Some(serialmint::lightning::FakePaymentAttempt {
            request: expected_request,
            fee_limit_satoshis: 2,
        })
    );

    let change_array = melted["change"].as_array().unwrap();
    assert_eq!(change_array.len(), 2);
    let mut swap_inputs = Vec::new();
    let mut change_total: u64 = 0;
    for (entry, (secret, blinding, blinded)) in change_array.iter().zip([
        (change_secret_1, change_blinding_1, change_blinded_1),
        (change_secret_2, change_blinding_2, change_blinded_2),
    ]) {
        let amount = entry["amount"].as_u64().unwrap();
        change_total += amount;
        let public_key =
            cashu::Point::from_hex(keys_map[amount.to_string()].as_str().unwrap()).unwrap();
        let blinded_signature = cashu::Point::from_hex(entry["C_"].as_str().unwrap()).unwrap();
        let dleq = cashu::DleqProof {
            e: cashu::Scalar::from_hex(entry["dleq"]["e"].as_str().unwrap()).unwrap(),
            s: cashu::Scalar::from_hex(entry["dleq"]["s"].as_str().unwrap()).unwrap(),
        };
        assert!(
            cashu::verify_dleq_blind_signature(
                cashu::BlindSignature {
                    mint_public_key: &public_key,
                    blinded_message: &blinded,
                    blinded_signature: &blinded_signature,
                },
                &dleq,
            )
            .is_ok()
        );
        let unblinded = cashu::unblind(&blinded_signature, &blinding, &public_key).unwrap();
        swap_inputs.push(serde_json::json!({
            "amount": amount,
            "id": keyset_id,
            "secret": secret,
            "C": unblinded.to_hex(),
        }));
    }
    assert_eq!(change_total, 5);

    let (status, polled) = crate::serve::rest_keysets_tests::get_json(
        &served,
        &format!("/v1/melt/quote/bolt11/{quote_id}"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(polled["state"], "PAID");
    assert_eq!(polled["amount"], 10);
    assert_eq!(polled["payment_preimage"], preimage.to_hex());
    assert_eq!(polled["change"], melted["change"]);

    let (_, _, swapped_4) = blind_output("amtless-swapped-4");
    let (_, _, swapped_1) = blind_output("amtless-swapped-1");
    let (status, swapped) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": swap_inputs,
            "outputs": [
                { "amount": 4, "id": keyset_id, "B_": swapped_4.to_hex() },
                { "amount": 1, "id": keyset_id, "B_": swapped_1.to_hex() },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{swapped}");
    assert_eq!(swapped["signatures"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn melt_quote_rejects_wrong_network_and_self_payment_at_intake() {
    let secp = bitcoin::secp256k1::Secp256k1::new();
    let mint_secret = bitcoin::secp256k1::SecretKey::from_slice(&[0x77; 32]).unwrap();
    let mint_pubkey = bitcoin::secp256k1::PublicKey::from_secret_key(&secp, &mint_secret);
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    lightning.set_node_info(features::melt::LightningNodeInfo {
        network: features::melt::LightningNetwork::Regtest,
        identity_pubkey: features::melt::NodePubkey::from_bytes(mint_pubkey.serialize()).unwrap(),
    });
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x88; 32]);
    let payment_hash =
        bitcoin::hashes::sha256::Hash::from_slice(preimage.payment_hash().as_bytes()).unwrap();
    let other_secret = bitcoin::secp256k1::SecretKey::from_slice(&[0x44; 32]).unwrap();

    let wrong_network =
        lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Bitcoin)
            .description("wrong network".to_owned())
            .amount_milli_satoshis(10_000)
            .payment_hash(payment_hash)
            .payment_secret(lightning_invoice::PaymentSecret([0x66; 32]))
            .duration_since_epoch(std::time::Duration::from_secs(2_000_000_000))
            .expiry_time(std::time::Duration::from_hours(1))
            .min_final_cltv_expiry_delta(144)
            .build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &other_secret))
            .unwrap()
            .to_string();

    let (status, body) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": wrong_network, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["detail"], "request: bolt11 invoice network does not match mint");

    let self_payment = lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Regtest)
        .description("self payment".to_owned())
        .payee_pub_key(mint_pubkey)
        .amount_milli_satoshis(10_000)
        .payment_hash(payment_hash)
        .payment_secret(lightning_invoice::PaymentSecret([0x66; 32]))
        .duration_since_epoch(std::time::Duration::from_secs(2_000_000_000))
        .expiry_time(std::time::Duration::from_hours(1))
        .min_final_cltv_expiry_delta(144)
        .build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &mint_secret))
        .unwrap()
        .to_string();

    let (status, body) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": self_payment, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["detail"], "request: cannot pay invoice issued by this mint");
    let pg = served.look().await.unwrap();
    let row = pg.query_one("SELECT count(*) FROM melt_quotes", &[]).await.unwrap();
    assert_eq!(row.get::<_, i64>(0), 0);
    assert_eq!(lightning.payment_attempts(preimage.payment_hash()), 0);
}

#[tokio::test]
async fn melt_accepts_large_witness_payloads_past_default_body_limit_and_refuses_oversized() {
    const DEFAULT_BODY_MAX: usize = 64 * 1024;
    const MELT_BODY_MAX: usize = 512 * 1024;

    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_2 =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["2"].as_str().unwrap()).unwrap();

    let large_witness = "w".repeat(15_000);
    let mut inputs = Vec::with_capacity(6);
    for index in 0_u8..6 {
        let (secret, signature) = mint_proof(
            &served,
            &lightning,
            &keyset_id,
            &public_key_2,
            2,
            &format!("large-melt-body-{index}"),
        )
        .await;
        inputs.push(serde_json::json!({
            "amount": 2,
            "id": keyset_id,
            "secret": secret,
            "C": signature.to_hex(),
            "witness": large_witness,
        }));
    }

    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0xab; 32]);
    let payment_hash = preimage.payment_hash();
    let invoice = signed_invoice(10, preimage);
    lightning.set_payment_behavior(
        payment_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed { preimage, fee_paid_satoshis: 0 },
    );

    let (status, quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    let quote_id = quoted["quote"].as_str().unwrap().to_owned();

    let (_, _, change_blinded) = blind_output("large-melt-change");
    let payload = serde_json::json!({
        "quote": quote_id,
        "inputs": inputs,
        "outputs": [{ "amount": 0, "id": keyset_id, "B_": change_blinded.to_hex() }],
    });
    let mut encoded = serde_json::to_vec(&payload).unwrap();
    assert!(encoded.len() > DEFAULT_BODY_MAX);
    assert!(encoded.len() <= MELT_BODY_MAX);
    encoded.resize(MELT_BODY_MAX + 1, b' ');
    let encoded = axum::body::Bytes::from(encoded);
    let post_melt = || {
        axum::http::Request::post("/v1/melt/bolt11")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
    };

    let past_default = axum::body::Bytes::from(vec![b' '; DEFAULT_BODY_MAX + 1]);
    for (builder, bytes) in [
        (post_melt(), encoded.clone()),
        (
            axum::http::Request::post("/v1/melt/quote/bolt11")
                .header(axum::http::header::CONTENT_TYPE, "application/json"),
            past_default.clone(),
        ),
        (
            axum::http::Request::get(format!("/v1/melt/quote/bolt11/{quote_id}")),
            past_default.clone(),
        ),
        (axum::http::Request::get("/v1/melt/bolt11"), past_default.clone()),
    ] {
        let request = builder.body(axum::body::Body::from(bytes)).unwrap();
        let route = format!("{} {}", request.method(), request.uri());
        let response = served.rest(request).await;
        assert_eq!(response.status(), axum::http::StatusCode::PAYLOAD_TOO_LARGE, "{route}");
        let body = axum::body::to_bytes(response.into_body(), DEFAULT_BODY_MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "detail": "request body is too large", "code": 0 }),
            "{route}"
        );
    }
    assert_eq!(lightning.payment_attempts(payment_hash), 0);

    let request = post_melt().body(axum::body::Body::from(encoded.slice(..MELT_BODY_MAX))).unwrap();
    let response = served.rest(request).await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), DEFAULT_BODY_MAX).await.unwrap();
    let melted: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(melted["state"], "PAID");
    assert_eq!(melted["payment_preimage"], preimage.to_hex());
    assert_eq!(melted["change"].as_array().unwrap().len(), 1);
    assert_eq!(lightning.payment_attempts(payment_hash), 1);

    let wrong_method = axum::http::Request::get("/v1/melt/bolt11")
        .body(axum::body::Body::from(past_default.slice(..DEFAULT_BODY_MAX)))
        .unwrap();
    let response = served.rest(wrong_method).await;
    assert_eq!(response.status(), axum::http::StatusCode::METHOD_NOT_ALLOWED);
    let body = axum::body::to_bytes(response.into_body(), DEFAULT_BODY_MAX).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({ "detail": "the route doesn't take that method", "code": 0 })
    );
}

#[tokio::test]
async fn reconcile_stuck_melt_enforces_auth_guards_and_resolves_fail_or_settle() {
    use prost::Message as _;

    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let keys_map = &keys_body["keysets"][0]["keys"];
    let public_key_16 = cashu::Point::from_hex(keys_map["16"].as_str().unwrap()).unwrap();

    let (fail_secret, fail_sig) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "reconcile-fail-16").await;
    let (settle_secret, settle_sig) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "reconcile-settle-16")
            .await;

    let mut admin =
        crate::serve::rest_keysets_tests::AdminClient::connect(served.admin_url.clone())
            .await
            .unwrap();
    let (grantor_token, _) = crate::serve::rest_keysets_tests::sign_in_and_change_password(
        &mut admin,
        &served,
        "grantor-reconcile@example.com",
    )
    .await;
    let (operator_token, operator_id) =
        crate::serve::rest_keysets_tests::sign_in_and_change_password(
            &mut admin,
            &served,
            "operator-reconcile@example.com",
        )
        .await;

    let unauth = admin
        .reconcile_stuck_melt(crate::proto::admin::ReconcileStuckMeltRequest {
            id: 1,
            expected_pay_message_id: 1,
            expected_payment_hash: "aa".repeat(32),
            reason: "test".to_owned(),
            resolution: Some(
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailDeadRevivals(0),
            ),
            proof: Some(crate::serve::rest_keysets_tests::password_proof(
                crate::serve::rest_keysets_tests::NEW,
            )),
        })
        .await
        .err()
        .unwrap();
    assert_eq!(unauth.code(), tonic::Code::Unauthenticated);

    let forbidden = admin
        .reconcile_stuck_melt(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ReconcileStuckMeltRequest {
                id: 1,
                expected_pay_message_id: 1,
                expected_payment_hash: "aa".repeat(32),
                reason: "test".to_owned(),
                resolution: Some(
                    crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailDeadRevivals(
                        0,
                    ),
                ),
                proof: Some(crate::serve::rest_keysets_tests::password_proof(
                    crate::serve::rest_keysets_tests::NEW,
                )),
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(forbidden.code(), tonic::Code::PermissionDenied);

    for method in [
        "/serialmint.admin.v1.AdminService/ListPendingMelts",
        "/serialmint.admin.v1.AdminService/ReconcileStuckMelt",
        "/serialmint.admin.v1.AdminService/ListAdminLogs",
    ] {
        drop(
            admin
                .grant_permission(crate::serve::rest_keysets_tests::with_token(
                    crate::proto::admin::GrantPermissionRequest {
                        public_id: operator_id.clone(),
                        method: method.to_owned(),
                        expiry: Some(crate::proto::admin::grant_permission_request::Expiry::Never(
                            (),
                        )),
                        proof: Some(crate::serve::rest_keysets_tests::password_proof(
                            crate::serve::rest_keysets_tests::NEW,
                        )),
                    },
                    &grantor_token,
                ))
                .await
                .unwrap(),
        );
    }

    let fail_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x31; 32]);
    let fail_hash = fail_preimage.payment_hash();
    let fail_invoice = signed_invoice(10, fail_preimage);
    lightning.set_payment_behavior(
        fail_hash,
        serialmint::lightning::FakePaymentBehavior::Error("lnd router down".to_owned()),
    );
    let (status, fail_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": fail_invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let fail_quote_uuid = fail_quoted["quote"].as_str().unwrap().to_owned();
    let fail_request = serde_json::json!({
        "quote": fail_quote_uuid,
        "inputs": [{
            "amount": 16,
            "id": keyset_id,
            "secret": fail_secret,
            "C": fail_sig.to_hex(),
        }],
        "prefer_async": true,
    });
    let (status, _) = post_json(&served, "/v1/melt/bolt11", &fail_request).await;
    assert_eq!(status, axum::http::StatusCode::OK);

    let pending = admin
        .list_pending_melts(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListPendingMeltsRequest { after: None },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(pending.melts.len(), 1);
    let fail_melt_id = pending.melts[0].id;
    assert_eq!(pending.melts[0].outbox_state, i32::from(crate::proto::admin::OutboxState::Live));

    let fail = crate::proto::admin::ReconcileStuckMeltRequest {
        id: fail_melt_id,
        expected_pay_message_id: pending.melts[0].pay_message_id,
        expected_payment_hash: fail_hash.to_hex(),
        reason: "verified failed on LND".to_owned(),
        resolution: Some(
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailDeadRevivals(0),
        ),
        proof: Some(crate::serve::rest_keysets_tests::password_proof(
            crate::serve::rest_keysets_tests::NEW,
        )),
    };
    let wrong_hash = "00".repeat(32);
    let cases = [
        (
            crate::proto::admin::ReconcileStuckMeltRequest {
                proof: Some(crate::serve::rest_keysets_tests::password_proof("wrong password!")),
                ..fail.clone()
            },
            tonic::Code::PermissionDenied,
        ),
        (
            crate::proto::admin::ReconcileStuckMeltRequest {
                reason: "   ".to_owned(),
                ..fail.clone()
            },
            tonic::Code::InvalidArgument,
        ),
        (
            crate::proto::admin::ReconcileStuckMeltRequest {
                reason: "a".repeat(1025),
                ..fail.clone()
            },
            tonic::Code::InvalidArgument,
        ),
        (
            crate::proto::admin::ReconcileStuckMeltRequest {
                reason: "a".repeat(1024),
                expected_payment_hash: wrong_hash,
                ..fail.clone()
            },
            tonic::Code::FailedPrecondition,
        ),
        (
            crate::proto::admin::ReconcileStuckMeltRequest {
                expected_pay_message_id: 0,
                ..fail.clone()
            },
            tonic::Code::InvalidArgument,
        ),
        (
            crate::proto::admin::ReconcileStuckMeltRequest { resolution: None, ..fail.clone() },
            tonic::Code::InvalidArgument,
        ),
        (
            crate::proto::admin::ReconcileStuckMeltRequest {
                resolution: Some(
                    crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                        crate::proto::admin::SettleStuckMelt {
                            preimage: "ff".repeat(32),
                            fee_paid_satoshis: Some(0),
                        },
                    ),
                ),
                ..fail.clone()
            },
            tonic::Code::InvalidArgument,
        ),
    ];
    for (request, code) in cases {
        let status = admin
            .reconcile_stuck_melt(crate::serve::rest_keysets_tests::with_token(
                request,
                &operator_token,
            ))
            .await
            .err()
            .unwrap();
        assert_eq!(status.code(), code, "{status}");
    }
    let live = admin
        .reconcile_stuck_melt(crate::serve::rest_keysets_tests::with_token(
            fail.clone(),
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(live.code(), tonic::Code::FailedPrecondition);
    assert_eq!(live.message(), handlers::grpc::admin::MELT_DISPATCH_IN_PROGRESS);

    let client = served.look().await.unwrap();
    let dead_updated = client
        .execute(
            "UPDATE outbox
                SET attempts = tries_max,
                    dead_at = now(),
                    last_error = 'lnd router down',
                    claim = NULL
              WHERE id = $1",
            &[&pending.melts[0].pay_message_id],
        )
        .await
        .unwrap();
    assert_eq!(dead_updated, 1);

    for resolution in [
        crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(()),
        crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailExpired(()),
        crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailDeadRevivals(1),
    ] {
        let stale = crate::proto::admin::ReconcileStuckMeltRequest {
            resolution: Some(resolution),
            ..fail.clone()
        };
        let status = admin
            .reconcile_stuck_melt(crate::serve::rest_keysets_tests::with_token(
                stale,
                &operator_token,
            ))
            .await
            .err()
            .unwrap();
        assert_eq!(status.code(), tonic::Code::FailedPrecondition);
        assert_eq!(status.message(), handlers::grpc::admin::MELT_ATTEMPT_CHANGED);
    }
    for fee_paid_satoshis in [None, Some(u64::MAX)] {
        let invalid = crate::proto::admin::ReconcileStuckMeltRequest {
            resolution: Some(
                crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                    crate::proto::admin::SettleStuckMelt {
                        preimage: fail_preimage.to_hex(),
                        fee_paid_satoshis,
                    },
                ),
            ),
            ..fail.clone()
        };
        let status = admin
            .reconcile_stuck_melt(crate::serve::rest_keysets_tests::with_token(
                invalid,
                &operator_token,
            ))
            .await
            .err()
            .unwrap();
        assert_eq!(status.code(), tonic::Code::InvalidArgument);
        assert!(status.message().contains("fee_paid_satoshis"));
    }
    let wrong_hash = crate::proto::admin::ReconcileStuckMeltRequest {
        expected_payment_hash: "00".repeat(32),
        ..fail.clone()
    };
    let status = admin
        .reconcile_stuck_melt(crate::serve::rest_keysets_tests::with_token(
            wrong_hash,
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(status.message(), handlers::grpc::admin::MELT_PAYMENT_HASH_MISMATCH);
    drop(
        admin
            .reconcile_stuck_melt(crate::serve::rest_keysets_tests::with_token(
                fail.clone(),
                &operator_token,
            ))
            .await
            .unwrap(),
    );

    let fail_hashed_secret = cashu::hash_to_curve(fail_secret.as_bytes()).unwrap();
    let (status, fail_checked) = post_json(
        &served,
        "/v1/checkstate",
        &serde_json::json!({ "Ys": [fail_hashed_secret.to_hex()] }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(fail_checked["states"][0]["state"], "UNSPENT");
    let (status, fail_quote_after) = crate::serve::rest_keysets_tests::get_json(
        &served,
        &format!("/v1/melt/quote/bolt11/{fail_quote_uuid}"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(fail_quote_after["state"], "UNPAID");

    let (status, _) = post_json(&served, "/v1/melt/bolt11", &fail_request).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let retried = admin
        .list_pending_melts(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListPendingMeltsRequest { after: None },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(retried.melts.len(), 1);
    let current = &retried.melts[0];
    assert_eq!(current.id, fail.id);
    assert_eq!(current.payment_hash, fail.expected_payment_hash);
    assert_ne!(current.pay_message_id, fail.expected_pay_message_id);
    let finished = client
        .execute("DELETE FROM outbox WHERE id = $1", &[&current.pay_message_id])
        .await
        .unwrap();
    assert_eq!(finished, 1);
    let stale = crate::proto::admin::ReconcileStuckMeltRequest {
        resolution: Some(
            crate::proto::admin::reconcile_stuck_melt_request::Resolution::FailFinished(()),
        ),
        ..fail.clone()
    };
    let status = admin
        .reconcile_stuck_melt(crate::serve::rest_keysets_tests::with_token(
            stale.clone(),
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(status.code(), tonic::Code::FailedPrecondition);
    assert_eq!(status.message(), handlers::grpc::admin::MELT_ATTEMPT_CHANGED);
    let retry = crate::proto::admin::ReconcileStuckMeltRequest {
        expected_pay_message_id: current.pay_message_id,
        reason: "verified retried attempt".to_owned(),
        ..stale
    };
    drop(
        admin
            .reconcile_stuck_melt(crate::serve::rest_keysets_tests::with_token(
                retry,
                &operator_token,
            ))
            .await
            .unwrap(),
    );

    let settle_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x32; 32]);
    let settle_hash = settle_preimage.payment_hash();
    let settle_invoice = signed_invoice(10, settle_preimage);
    lightning.set_payment_behavior(
        settle_hash,
        serialmint::lightning::FakePaymentBehavior::HangInFlight,
    );
    let (status, settle_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": settle_invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let settle_quote_uuid = settle_quoted["quote"].as_str().unwrap().to_owned();
    let (_, _, change_blinded_1) = blind_output("reconcile-chg-1");
    let (_, _, change_blinded_2) = blind_output("reconcile-chg-2");
    let (status, _) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": settle_quote_uuid,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": settle_secret,
                "C": settle_sig.to_hex(),
            }],
            "outputs": [
                { "amount": 0, "id": keyset_id, "B_": change_blinded_1.to_hex() },
                { "amount": 0, "id": keyset_id, "B_": change_blinded_2.to_hex() },
            ],
            "prefer_async": true,
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);

    let pending_settle = admin
        .list_pending_melts(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListPendingMeltsRequest { after: None },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(pending_settle.melts.len(), 1);
    let settle_melt_id = pending_settle.melts[0].id;

    drop(
        admin
            .reconcile_stuck_melt(crate::serve::rest_keysets_tests::with_token(
                crate::proto::admin::ReconcileStuckMeltRequest {
                    id: settle_melt_id,
                    expected_pay_message_id: pending_settle.melts[0].pay_message_id,
                    expected_payment_hash: settle_hash.to_hex(),
                    reason: "verified paid on LND".to_owned(),
                    resolution: Some(
                        crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                            crate::proto::admin::SettleStuckMelt {
                                preimage: settle_preimage.to_hex(),
                                fee_paid_satoshis: Some(1),
                            },
                        ),
                    ),
                    proof: Some(crate::serve::rest_keysets_tests::password_proof(
                        crate::serve::rest_keysets_tests::NEW,
                    )),
                },
                &operator_token,
            ))
            .await
            .unwrap(),
    );

    let settle_hashed_secret = cashu::hash_to_curve(settle_secret.as_bytes()).unwrap();
    let (status, settle_checked) = post_json(
        &served,
        "/v1/checkstate",
        &serde_json::json!({ "Ys": [settle_hashed_secret.to_hex()] }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(settle_checked["states"][0]["state"], "SPENT");
    let (status, settle_quote_after) = crate::serve::rest_keysets_tests::get_json(
        &served,
        &format!("/v1/melt/quote/bolt11/{settle_quote_uuid}"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(settle_quote_after["state"], "PAID");
    assert_eq!(settle_quote_after["payment_preimage"], settle_preimage.to_hex());
    assert_eq!(settle_quote_after["change"].as_array().unwrap().len(), 2);

    let logs = admin
        .list_admin_logs(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListAdminLogsRequest {
                page_size: Some(50),
                mutations_only: Some(true),
                ..Default::default()
            },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    let reconcile_logs: Vec<_> = logs
        .logs
        .iter()
        .filter(|entry| entry.method == "/serialmint.admin.v1.AdminService/ReconcileStuckMelt")
        .collect();
    assert!(!reconcile_logs.is_empty());
    let mut saw_fail_log = false;
    let mut saw_settle_log = false;
    for entry in reconcile_logs {
        let decoded =
            crate::proto::admin::ReconcileStuckMeltRequest::decode(entry.request_body.as_slice())
                .unwrap();
        let password_secret = crate::serve::rest_keysets_tests::NEW.as_bytes();
        assert!(
            !entry.request_body.windows(password_secret.len()).any(|w| w == password_secret),
            "step-up password leaked into admin log"
        );
        if entry.response_code != Some(0) {
            continue;
        }
        if decoded.reason == "verified failed on LND" {
            assert_eq!(decoded.expected_pay_message_id, fail.expected_pay_message_id);
            assert_eq!(decoded.id, fail_melt_id);
            assert_eq!(decoded.expected_payment_hash, fail_hash.to_hex());
            assert!(decoded.resolution == fail.resolution);
            saw_fail_log = true;
        }
        if decoded.reason == "verified paid on LND" {
            assert_eq!(decoded.id, settle_melt_id);
            assert_eq!(decoded.expected_payment_hash, settle_hash.to_hex());
            assert!(
                decoded.resolution
                    == Some(crate::proto::admin::reconcile_stuck_melt_request::Resolution::Settle(
                        crate::proto::admin::SettleStuckMelt {
                            preimage: String::new(),
                            fee_paid_satoshis: Some(1),
                        },
                    ))
            );
            saw_settle_log = true;
        }
    }
    assert!(saw_fail_log);
    assert!(saw_settle_log);
}

#[tokio::test]
async fn admin_resolves_pending_melts_with_correlation_fields_step_up_and_redacted_logs() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_16 =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["16"].as_str().unwrap()).unwrap();
    let (secret_settle, sig_settle) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "resolve-settle").await;
    let (secret_fail, sig_fail) =
        mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "resolve-fail").await;

    let mut admin =
        crate::serve::rest_keysets_tests::AdminClient::connect(served.admin_url.clone())
            .await
            .unwrap();
    let (grantor_token, _) = crate::serve::rest_keysets_tests::sign_in_and_change_password(
        &mut admin,
        &served,
        "grantor-resolve@example.com",
    )
    .await;
    let (operator_token, operator_id) =
        crate::serve::rest_keysets_tests::sign_in_and_change_password(
            &mut admin,
            &served,
            "operator-resolve@example.com",
        )
        .await;

    for method in [
        "/serialmint.admin.v1.AdminService/ListPendingMelts",
        "/serialmint.admin.v1.AdminService/ListDeadMessages",
        "/serialmint.admin.v1.AdminService/ListAdminLogs",
    ] {
        drop(
            admin
                .grant_permission(crate::serve::rest_keysets_tests::with_token(
                    crate::proto::admin::GrantPermissionRequest {
                        public_id: operator_id.clone(),
                        method: method.to_owned(),
                        expiry: Some(crate::proto::admin::grant_permission_request::Expiry::Never(
                            (),
                        )),
                        proof: Some(crate::serve::rest_keysets_tests::password_proof(
                            crate::serve::rest_keysets_tests::NEW,
                        )),
                    },
                    &grantor_token,
                ))
                .await
                .unwrap(),
        );
    }

    let preimage_settle = database::queries::melt_quotes::PaymentPreimage::new([0xc1; 32]);
    let hash_settle = preimage_settle.payment_hash();
    let invoice_settle = signed_invoice(10, preimage_settle);
    lightning.set_payment_behavior(
        hash_settle,
        serialmint::lightning::FakePaymentBehavior::Error("lnd timeout".to_owned()),
    );
    let (status, quoted_settle) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": invoice_settle, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let quote_id_settle = quoted_settle["quote"].as_str().unwrap().to_owned();

    let change_blinding = cashu::Scalar::from_bytes(&[0x33; cashu::SCALAR_BYTES]).unwrap();
    let change_blinded = cashu::blind(b"resolve-change-secret", &change_blinding).unwrap();
    let (status, melted_settle) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id_settle,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_settle,
                "C": sig_settle.to_hex(),
            }],
            "outputs": [{
                "amount": 0,
                "id": keyset_id,
                "B_": change_blinded.to_hex(),
            }],
            "prefer_async": true,
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted_settle}");

    let preimage_fail = database::queries::melt_quotes::PaymentPreimage::new([0xc2; 32]);
    let hash_fail = preimage_fail.payment_hash();
    let invoice_fail = signed_invoice(10, preimage_fail);
    lightning.set_payment_behavior(
        hash_fail,
        serialmint::lightning::FakePaymentBehavior::Error("lnd timeout".to_owned()),
    );
    let (status, quoted_fail) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": invoice_fail, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let quote_id_fail = quoted_fail["quote"].as_str().unwrap().to_owned();

    let (status, melted_fail) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": quote_id_fail,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret_fail,
                "C": sig_fail.to_hex(),
            }],
            "prefer_async": true,
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted_fail}");

    let pending_list = admin
        .list_pending_melts(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListPendingMeltsRequest { after: None },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(pending_list.melts.len(), 2);
    let settle_row = pending_list
        .melts
        .iter()
        .find(|row| row.payment_hash == hash_settle.to_hex())
        .unwrap()
        .clone();
    let fail_row = pending_list
        .melts
        .iter()
        .find(|row| row.payment_hash == hash_fail.to_hex())
        .unwrap()
        .clone();
    assert!(settle_row.pay_message_id > 0);
    assert_eq!(settle_row.quote_digest.len(), 64);
    assert!(settle_row.state_version >= 1);
    assert!(fail_row.pay_message_id > 0);
    assert_eq!(fail_row.quote_digest.len(), 64);
    assert!(fail_row.state_version >= 1);

    let fail = crate::proto::admin::ResolvePendingMeltRequest {
        reason: "verified on LND".to_owned(),
        quote_digest: fail_row.quote_digest.clone(),
        expected_state_version: fail_row.state_version,
        resolution: Some(
            crate::proto::admin::resolve_pending_melt_request::Resolution::FailDeadRevivals(0),
        ),
        proof: Some(crate::serve::rest_keysets_tests::password_proof(
            crate::serve::rest_keysets_tests::NEW,
        )),
    };
    let forbidden = admin
        .resolve_pending_melt(crate::serve::rest_keysets_tests::with_token(
            fail.clone(),
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(forbidden.code(), tonic::Code::PermissionDenied);

    drop(
        admin
            .grant_permission(crate::serve::rest_keysets_tests::with_token(
                crate::proto::admin::GrantPermissionRequest {
                    public_id: operator_id,
                    method: "/serialmint.admin.v1.AdminService/ResolvePendingMelt".to_owned(),
                    expiry: Some(crate::proto::admin::grant_permission_request::Expiry::Never(())),
                    proof: Some(crate::serve::rest_keysets_tests::password_proof(
                        crate::serve::rest_keysets_tests::NEW,
                    )),
                },
                &grantor_token,
            ))
            .await
            .unwrap(),
    );

    let live = admin
        .resolve_pending_melt(crate::serve::rest_keysets_tests::with_token(
            fail.clone(),
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(live.code(), tonic::Code::FailedPrecondition);
    assert_eq!(live.message(), handlers::grpc::admin::MELT_DISPATCH_IN_PROGRESS);

    let look = served.look().await.unwrap();
    let updated = look
        .execute(
            "UPDATE outbox
                SET attempts = tries_max,
                    dead_at = now(),
                    last_error = 'lnd timeout',
                    claim = NULL
              WHERE address = 'melt-pay-requested' AND dead_at IS NULL",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(updated, 2);

    let dead_list = admin
        .list_dead_messages(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListDeadMessagesRequest {
                address: Some("melt-pay-requested".to_owned()),
                after: None,
            },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(dead_list.messages.len(), 2);
    let dead_for_settle =
        dead_list.messages.iter().find(|msg| msg.id == settle_row.pay_message_id).unwrap();
    let payload_json: serde_json::Value = serde_json::from_str(&dead_for_settle.payload).unwrap();
    assert_eq!(payload_json["quote_digest_hex"], settle_row.quote_digest);
    assert_eq!(payload_json["state_version"], settle_row.state_version);

    for resolution in [
        crate::proto::admin::resolve_pending_melt_request::Resolution::FailDeadRevivals(1),
        crate::proto::admin::resolve_pending_melt_request::Resolution::FailFinished(()),
        crate::proto::admin::resolve_pending_melt_request::Resolution::FailExpired(()),
    ] {
        let stale = crate::proto::admin::ResolvePendingMeltRequest {
            resolution: Some(resolution),
            ..fail.clone()
        };
        let status = admin
            .resolve_pending_melt(crate::serve::rest_keysets_tests::with_token(
                stale,
                &operator_token,
            ))
            .await
            .err()
            .unwrap();
        assert_eq!(status.code(), tonic::Code::FailedPrecondition);
        assert_eq!(status.message(), handlers::grpc::admin::MELT_ATTEMPT_CHANGED);
    }
    let bad_step_up = admin
        .resolve_pending_melt(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ResolvePendingMeltRequest {
                proof: Some(crate::serve::rest_keysets_tests::password_proof(
                    "wrong password for step up test",
                )),
                ..fail.clone()
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(bad_step_up.code(), tonic::Code::PermissionDenied);
    assert_ne!(bad_step_up.message(), forbidden.message());

    let settle = |preimage: database::queries::melt_quotes::PaymentPreimage, fee_paid_satoshis| {
        crate::proto::admin::ResolvePendingMeltRequest {
            quote_digest: settle_row.quote_digest.clone(),
            expected_state_version: settle_row.state_version,
            resolution: Some(
                crate::proto::admin::resolve_pending_melt_request::Resolution::Settle(
                    crate::proto::admin::SettleStuckMelt {
                        preimage: preimage.to_hex(),
                        fee_paid_satoshis,
                    },
                ),
            ),
            ..fail.clone()
        }
    };
    let wrong_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xff; 32]);
    for (request, field) in [
        (settle(wrong_preimage, Some(1)), "preimage"),
        (settle(preimage_settle, None), "fee_paid_satoshis"),
        (settle(preimage_settle, Some(u64::MAX)), "fee_paid_satoshis"),
        (
            crate::proto::admin::ResolvePendingMeltRequest {
                expected_state_version: 0,
                ..fail.clone()
            },
            "expected_state_version",
        ),
        (
            crate::proto::admin::ResolvePendingMeltRequest {
                expected_state_version: u32::MAX,
                ..fail.clone()
            },
            "expected_state_version",
        ),
        (
            crate::proto::admin::ResolvePendingMeltRequest {
                reason: " ".to_owned(),
                ..fail.clone()
            },
            "reason",
        ),
    ] {
        let status = admin
            .resolve_pending_melt(crate::serve::rest_keysets_tests::with_token(
                request,
                &operator_token,
            ))
            .await
            .err()
            .unwrap();
        assert_eq!(status.code(), tonic::Code::InvalidArgument);
        assert!(status.message().contains(field), "{status}");
    }
    let stale = admin
        .resolve_pending_melt(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ResolvePendingMeltRequest {
                expected_state_version: settle_row.state_version + 99,
                ..settle(preimage_settle, Some(1))
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(stale.code(), tonic::Code::FailedPrecondition);
    assert_eq!(stale.message(), handlers::grpc::admin::MELT_ATTEMPT_CHANGED);

    let settled = admin
        .resolve_pending_melt(crate::serve::rest_keysets_tests::with_token(
            settle(preimage_settle, Some(2)),
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert!(matches!(
        settled.outcome,
        Some(crate::proto::admin::resolve_pending_melt_response::Outcome::Settled(
            crate::proto::admin::ResolvePendingMeltSettled { change_count: 1 },
        ))
    ));

    let (status, settled_quote) = crate::serve::rest_keysets_tests::get_json(
        &served,
        &format!("/v1/melt/quote/bolt11/{quote_id_settle}"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(settled_quote["state"], "PAID");
    assert_eq!(settled_quote["payment_preimage"], preimage_settle.to_hex());
    assert_eq!(settled_quote["change"].as_array().unwrap().len(), 1);

    let failed = admin
        .resolve_pending_melt(crate::serve::rest_keysets_tests::with_token(fail, &operator_token))
        .await
        .unwrap()
        .into_inner();
    assert!(matches!(
        failed.outcome,
        Some(crate::proto::admin::resolve_pending_melt_response::Outcome::Failed(()))
    ));

    let (status, failed_quote) = crate::serve::rest_keysets_tests::get_json(
        &served,
        &format!("/v1/melt/quote/bolt11/{quote_id_fail}"),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(failed_quote["state"], "UNPAID");

    let proof_y_fail = cashu::hash_to_curve(secret_fail.as_bytes()).unwrap().to_hex();
    let (status, states_body) =
        post_json(&served, "/v1/checkstate", &serde_json::json!({ "Ys": [proof_y_fail] })).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(states_body["states"][0]["state"], "UNSPENT");

    let admin_logs = admin
        .list_admin_logs(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::ListAdminLogsRequest {
                page_size: Some(100),
                mutations_only: Some(true),
                ..Default::default()
            },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    let resolve_logs: Vec<_> = admin_logs
        .logs
        .into_iter()
        .filter(|entry| entry.method == "/serialmint.admin.v1.AdminService/ResolvePendingMelt")
        .collect();
    assert!(!resolve_logs.is_empty());
    for entry in resolve_logs {
        assert!(
            !entry
                .request_body
                .windows(crate::serve::rest_keysets_tests::NEW.len())
                .any(|window| window == crate::serve::rest_keysets_tests::NEW.as_bytes())
        );
        let decoded = <crate::proto::admin::ResolvePendingMeltRequest as prost::Message>::decode(
            entry.request_body.as_slice(),
        )
        .unwrap();
        if let Some(crate::proto::admin::StepUpProof {
            by: Some(crate::proto::admin::step_up_proof::By::Password(password_proof)),
        }) = decoded.proof
        {
            assert_eq!(password_proof.password, "");
        }
        assert_ne!(decoded.quote_digest, "");
        if entry.response_code == Some(0) {
            assert_eq!(decoded.reason, "verified on LND");
        }
        if let Some(crate::proto::admin::resolve_pending_melt_request::Resolution::Settle(
            settlement,
        )) = decoded.resolution
        {
            assert_eq!(settlement.preimage, "");
            if entry.response_code == Some(0) {
                assert_eq!(settlement.fee_paid_satoshis, Some(2));
            }
        }
    }
}

#[tokio::test]
async fn admin_gets_solvency_with_channel_balance_and_when_lnd_is_unavailable() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    lightning.set_channel_balance_satoshis(50_000);
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_16 =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["16"].as_str().unwrap()).unwrap();
    drop(mint_proof(&served, &lightning, &keyset_id, &public_key_16, 16, "solv-rpc-16").await);

    let mut admin =
        crate::serve::rest_keysets_tests::AdminClient::connect(served.admin_url.clone())
            .await
            .unwrap();
    let (grantor_token, _) = crate::serve::rest_keysets_tests::sign_in_and_change_password(
        &mut admin,
        &served,
        "grantor-solv@example.com",
    )
    .await;
    let (operator_token, operator_id) =
        crate::serve::rest_keysets_tests::sign_in_and_change_password(
            &mut admin,
            &served,
            "operator-solv@example.com",
        )
        .await;

    let forbidden = admin
        .get_solvency(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::GetSolvencyRequest {},
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(forbidden.code(), tonic::Code::PermissionDenied);

    drop(
        admin
            .grant_permission(crate::serve::rest_keysets_tests::with_token(
                crate::proto::admin::GrantPermissionRequest {
                    public_id: operator_id,
                    method: "/serialmint.admin.v1.AdminService/GetSolvency".to_owned(),
                    expiry: Some(crate::proto::admin::grant_permission_request::Expiry::Never(())),
                    proof: Some(crate::serve::rest_keysets_tests::password_proof(
                        crate::serve::rest_keysets_tests::NEW,
                    )),
                },
                &grantor_token,
            ))
            .await
            .unwrap(),
    );

    let ok = admin
        .get_solvency(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::GetSolvencyRequest {},
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ok.total_outstanding_satoshis, 16);
    assert_eq!(ok.keysets.len(), 1);
    assert_eq!(ok.keysets[0].keyset_id, keyset_id);
    assert_eq!(ok.keysets[0].issued_satoshis, 16);
    assert_eq!(ok.keysets[0].spent_satoshis, 0);
    assert_eq!(ok.keysets[0].outstanding_satoshis, 16);
    assert_eq!(ok.ledger_anomalies.len(), 0);
    assert!(matches!(
        ok.channel_balance,
        Some(crate::proto::admin::get_solvency_response::ChannelBalance::Satoshis(50_000))
    ));

    lightning.set_failure("lnd channel balance rpc unavailable");
    let degraded = admin
        .get_solvency(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::GetSolvencyRequest {},
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(degraded.total_outstanding_satoshis, 16);
    assert_eq!(degraded.keysets.len(), 1);
    assert_eq!(degraded.ledger_anomalies.len(), 0);
    assert!(matches!(
        degraded.channel_balance,
        Some(crate::proto::admin::get_solvency_response::ChannelBalance::Unavailable(()))
    ));
}

#[tokio::test]
async fn a_pod_with_a_stale_controls_cache_still_refuses_quotes_and_melts_after_a_pause() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();
    let (_, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["16"].as_str().unwrap()).unwrap();
    let (secret, signature) =
        mint_proof(&served, &lightning, &keyset_id, &public_key, 16, "stale-controls").await;
    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0xb1; 32]);
    let (status, quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": signed_invoice(10, preimage), "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    let quote_id = quoted["quote"].as_str().unwrap().to_owned();

    let mut client =
        crate::serve::rest_keysets_tests::AdminClient::connect(served.admin_url.clone())
            .await
            .unwrap();
    let email = "stale-controls@example.com";
    let (token, _) =
        crate::serve::rest_keysets_tests::sign_in_and_change_password(&mut client, &served, email)
            .await;
    let email = features::admins::Email::try_from(email.to_owned()).unwrap();
    let (pool, indexes) = (served.database_pool(), blind_index::testing::indexes());
    let synced = database::within(
        database::Budget::of(1),
        features::admins::sync_permissions(&pool, &indexes, &email),
    )
    .await
    .unwrap();
    assert!(matches!(synced, features::admins::SyncPermissionsOutcome::Synced { .. }));

    let stale = features::operational_controls::ControlsCache::default();
    let peer = served.peer_router(stale.clone());
    client
        .set_controls(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::SetControlsRequest {
                mint_disabled: Some(true),
                melt_disabled: Some(true),
                motd_update: Some(crate::proto::admin::set_controls_request::MotdUpdate::Keep(())),
                proof: Some(crate::serve::rest_keysets_tests::password_proof(
                    "correct horse battery staple",
                )),
            },
            &token,
        ))
        .await
        .unwrap();

    let refused_invoice =
        signed_invoice(10, database::queries::melt_quotes::PaymentPreimage::new([0xb2; 32]));
    let requests = [
        ("/v1/mint/quote/bolt11", serde_json::json!({ "amount": 8, "unit": "sat" }), 20003),
        (
            "/v1/melt/quote/bolt11",
            serde_json::json!({ "request": refused_invoice, "unit": "sat" }),
            20010,
        ),
        (
            "/v1/melt/bolt11",
            serde_json::json!({
                "quote": quote_id,
                "inputs": [{
                    "amount": 16,
                    "id": keyset_id,
                    "secret": secret,
                    "C": signature.to_hex(),
                }],
            }),
            20010,
        ),
    ];
    for (path, body, code) in requests {
        let request = axum::http::Request::post(path)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let response = tower::ServiceExt::oneshot(peer.clone(), request).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST, "{path}");
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let refused: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(refused["code"], code, "{path}: {refused}");
    }
    assert_eq!(stale.snapshot(), features::operational_controls::Snapshot::default());

    let look = served.look().await.unwrap();
    let count = async |query: &str| -> i64 { look.query_one(query, &[]).await.unwrap().get(0) };
    assert_eq!(count("SELECT count(*) FROM mint_quotes").await, 1);
    assert_eq!(count("SELECT count(*) FROM melt_quotes").await, 1);
    assert_eq!(count("SELECT count(*) FROM melt_quotes WHERE pending_at IS NOT NULL").await, 0);
    assert_eq!(count("SELECT count(*) FROM proofs").await, 0);
    assert_eq!(lightning.payment_attempts(preimage.payment_hash()), 0);
}
