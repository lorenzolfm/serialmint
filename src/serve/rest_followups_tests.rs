use bitcoin::hashes::Hash as _;
use futures_util::SinkExt as _;
use futures_util::StreamExt as _;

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

fn blind_with_secret(secret: &str) -> (cashu::Scalar, cashu::Point) {
    let blinding = cashu::Scalar::from_bytes(&[0x31; 32]).unwrap();
    let blinded = cashu::blind(secret.as_bytes(), &blinding).unwrap();
    (blinding, blinded)
}

fn signed_invoice(
    amount_satoshis: u64,
    preimage: database::queries::melt_quotes::PaymentPreimage,
) -> String {
    let secp = bitcoin::secp256k1::Secp256k1::new();
    let secret_key = bitcoin::secp256k1::SecretKey::from_slice(&[0x42; 32]).unwrap();
    let payment_hash =
        bitcoin::hashes::sha256::Hash::from_byte_array(*preimage.payment_hash().as_bytes());
    let raw = lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Bitcoin)
        .description("followups e2e".to_owned())
        .payment_hash(payment_hash)
        .payment_secret(lightning_invoice::PaymentSecret([0x55; 32]))
        .amount_milli_satoshis(amount_satoshis * 1000)
        .timestamp(std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_000_000_000))
        .expiry_time(std::time::Duration::from_secs(3600))
        .min_final_cltv_expiry_delta(18)
        .build_raw()
        .unwrap();
    let signed =
        raw.sign::<_, ()>(|hash| Ok(secp.sign_ecdsa_recoverable(hash, &secret_key))).unwrap();
    lightning_invoice::Bolt11Invoice::from_signed(signed).unwrap().to_string()
}

#[tokio::test]
async fn nut20_mint_quote_signature_nut11_p2pk_swap_and_melt_and_nut19_replays() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_16 =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["16"].as_str().unwrap()).unwrap();

    let (status, bad_pubkey) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 16, "unit": "sat", "pubkey": "not-a-pubkey" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(bad_pubkey["code"], 20009);

    let quote_secret = cashu::SecretKey::from_bytes(&[0x19; 32]).unwrap();
    let quote_pubkey = quote_secret.public_key();
    let (status, quoted) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({
            "amount": 16,
            "unit": "sat",
            "pubkey": quote_pubkey.to_hex(),
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    assert_eq!(quoted["pubkey"], quote_pubkey.to_hex());
    let quote_id = quoted["quote"].as_str().unwrap().to_owned();

    let (mint_payment_hash, _, _) = lightning.last_invoice().unwrap();
    assert!(lightning.settle(mint_payment_hash) > 0);
    assert_eq!(served.settle_mint_invoices().await.unwrap().credited, 1);

    let alice_secret = cashu::SecretKey::from_bytes(&[0x21; 32]).unwrap();
    let alice_pubkey = alice_secret.public_key();
    let p2pk_inputs_secret = serde_json::json!([
        "P2PK",
        {
            "nonce": "alice-inputs-1",
            "data": alice_pubkey.to_hex(),
            "tags": [["sigflag", "SIG_INPUTS"]],
        }
    ])
    .to_string();
    let (blinding_1, blinded_1) = blind_with_secret(&p2pk_inputs_secret);

    let (status, missing_signature) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": blinded_1.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(missing_signature["code"], 20008);

    let mint_message = cashu::mint_quote_signature_message(
        &quote_id,
        &[cashu::MintQuoteOutput { amount: 16, blinded_message: blinded_1 }],
    );
    let mint_signature = cashu::sign_schnorr_message(&quote_secret, &mint_message);
    let mint_request_body = serde_json::json!({
        "quote": quote_id,
        "outputs": [{ "amount": 16, "id": keyset_id, "B_": blinded_1.to_hex() }],
        "signature": mint_signature.to_hex(),
    });
    let (status, minted) = post_json(&served, "/v1/mint/bolt11", &mint_request_body).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{minted}");

    let (status, replayed_mint) = post_json(&served, "/v1/mint/bolt11", &mint_request_body).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{replayed_mint}");
    assert_eq!(replayed_mint, minted);

    let blinded_signature_1 =
        cashu::Point::from_hex(minted["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    let unblinded_1 = cashu::unblind(&blinded_signature_1, &blinding_1, &public_key_16).unwrap();

    let p2pk_all_secret = serde_json::json!([
        "P2PK",
        {
            "nonce": "alice-all-2",
            "data": alice_pubkey.to_hex(),
            "tags": [["sigflag", "SIG_ALL"]],
        }
    ])
    .to_string();
    let (blinding_2, blinded_2) = blind_with_secret(&p2pk_all_secret);

    let (status, no_witness_swap) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": p2pk_inputs_secret,
                "C": unblinded_1.to_hex(),
            }],
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": blinded_2.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(no_witness_swap["code"], 10001);

    let swap_signature = cashu::sign_schnorr_message(&alice_secret, p2pk_inputs_secret.as_bytes());
    let swap_witness = serde_json::json!({ "signatures": [swap_signature.to_hex()] }).to_string();
    let swap_request_body = serde_json::json!({
        "inputs": [{
            "amount": 16,
            "id": keyset_id,
            "secret": p2pk_inputs_secret,
            "C": unblinded_1.to_hex(),
            "witness": swap_witness,
        }],
        "outputs": [{ "amount": 16, "id": keyset_id, "B_": blinded_2.to_hex() }],
    });
    let (status, swapped) = post_json(&served, "/v1/swap", &swap_request_body).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{swapped}");

    let (status, replayed_swap) = post_json(&served, "/v1/swap", &swap_request_body).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{replayed_swap}");
    assert_eq!(replayed_swap, swapped);

    let (_, fresh_blinded) = blind_with_secret("different-output");
    let (status, double_spend) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": p2pk_inputs_secret,
                "C": unblinded_1.to_hex(),
                "witness": swap_witness,
            }],
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": fresh_blinded.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(double_spend["code"], 11001);

    let blinded_signature_2 =
        cashu::Point::from_hex(swapped["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    let unblinded_2 = cashu::unblind(&blinded_signature_2, &blinding_2, &public_key_16).unwrap();

    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x8a; 32]);
    let payment_hash = preimage.payment_hash();
    let invoice = signed_invoice(10, preimage);
    lightning.set_payment_behavior(
        payment_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed { preimage, fee_paid_satoshis: 0 },
    );
    let (status, melt_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melt_quoted}");
    let melt_quote_id = melt_quoted["quote"].as_str().unwrap().to_owned();

    let (_, change_blinded_1) = blind_with_secret("p2pk-melt-change-1");
    let (_, change_blinded_2) = blind_with_secret("p2pk-melt-change-2");

    let (status, no_witness_melt) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": melt_quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": p2pk_all_secret,
                "C": unblinded_2.to_hex(),
            }],
            "outputs": [
                { "amount": 0, "id": keyset_id, "B_": change_blinded_1.to_hex() },
                { "amount": 0, "id": keyset_id, "B_": change_blinded_2.to_hex() },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(no_witness_melt["code"], 10001);

    let sig_all_message = format!(
        "{p2pk_all_secret}{}0{}0{}{melt_quote_id}",
        unblinded_2.to_hex(),
        change_blinded_1.to_hex(),
        change_blinded_2.to_hex(),
    );
    let melt_signature = cashu::sign_schnorr_message(&alice_secret, sig_all_message.as_bytes());
    let melt_witness = serde_json::json!({ "signatures": [melt_signature.to_hex()] }).to_string();
    let melt_request_body = serde_json::json!({
        "quote": melt_quote_id,
        "inputs": [{
            "amount": 16,
            "id": keyset_id,
            "secret": p2pk_all_secret,
            "C": unblinded_2.to_hex(),
            "witness": melt_witness,
        }],
        "outputs": [
            { "amount": 0, "id": keyset_id, "B_": change_blinded_1.to_hex() },
            { "amount": 0, "id": keyset_id, "B_": change_blinded_2.to_hex() },
        ],
    });
    let (status, melted) = post_json(&served, "/v1/melt/bolt11", &melt_request_body).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted}");
    assert_eq!(melted["state"], "PAID");
    assert_eq!(melted["payment_preimage"], preimage.to_hex());
    assert_eq!(melted["change"].as_array().unwrap().len(), 2);

    let (status, replayed_melt) = post_json(&served, "/v1/melt/bolt11", &melt_request_body).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{replayed_melt}");
    assert_eq!(replayed_melt, melted);

    let (status, concurrent_quoted) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 16, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let concurrent_mint_quote_id = concurrent_quoted["quote"].as_str().unwrap().to_owned();
    let (concurrent_mint_hash, _, _) = lightning.last_invoice().unwrap();
    assert!(lightning.settle(concurrent_mint_hash) > 0);
    assert_eq!(served.settle_mint_invoices().await.unwrap().credited, 1);

    let concurrent_secret = "concurrent-sync-melt-replay-16";
    let (concurrent_blinding, concurrent_blinded) = blind_with_secret(concurrent_secret);
    let (status, concurrent_minted) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": concurrent_mint_quote_id,
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": concurrent_blinded.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let concurrent_c_ =
        cashu::Point::from_hex(concurrent_minted["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    let concurrent_c =
        cashu::unblind(&concurrent_c_, &concurrent_blinding, &public_key_16).unwrap();

    let concurrent_preimage = database::queries::melt_quotes::PaymentPreimage::new([0x9b; 32]);
    let concurrent_pay_hash = concurrent_preimage.payment_hash();
    let concurrent_invoice = signed_invoice(10, concurrent_preimage);
    lightning.set_payment_behavior(
        concurrent_pay_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed {
            preimage: concurrent_preimage,
            fee_paid_satoshis: 0,
        },
    );
    let (status, concurrent_melt_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": concurrent_invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let concurrent_melt_id = concurrent_melt_quoted["quote"].as_str().unwrap().to_owned();
    let concurrent_melt_body = serde_json::json!({
        "quote": concurrent_melt_id,
        "inputs": [{
            "amount": 16,
            "id": keyset_id,
            "secret": concurrent_secret,
            "C": concurrent_c.to_hex(),
        }],
    });
    let ((status_a, body_a), (status_b, body_b)) = tokio::join!(
        post_json(&served, "/v1/melt/bolt11", &concurrent_melt_body),
        post_json(&served, "/v1/melt/bolt11", &concurrent_melt_body),
    );
    assert_eq!(status_a, axum::http::StatusCode::OK, "{body_a}");
    assert_eq!(status_b, axum::http::StatusCode::OK, "{body_b}");
    assert_eq!(body_a["state"], "PAID");
    assert_eq!(body_b["state"], "PAID");
    assert_eq!(body_a["payment_preimage"], concurrent_preimage.to_hex());
    assert_eq!(body_b["payment_preimage"], concurrent_preimage.to_hex());

    let (_, extra_blank) = blind_with_secret("p2pk-melt-extra-blank");
    let mismatched_message = format!(
        "{p2pk_all_secret}{}0{}0{}0{}{melt_quote_id}",
        unblinded_2.to_hex(),
        change_blinded_1.to_hex(),
        change_blinded_2.to_hex(),
        extra_blank.to_hex(),
    );
    let mismatched_signature =
        cashu::sign_schnorr_message(&alice_secret, mismatched_message.as_bytes());
    let mismatched_witness =
        serde_json::json!({ "signatures": [mismatched_signature.to_hex()] }).to_string();
    let (status, mismatched_melt) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": melt_quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": p2pk_all_secret,
                "C": unblinded_2.to_hex(),
                "witness": mismatched_witness,
            }],
            "outputs": [
                { "amount": 0, "id": keyset_id, "B_": change_blinded_1.to_hex() },
                { "amount": 0, "id": keyset_id, "B_": change_blinded_2.to_hex() },
                { "amount": 0, "id": keyset_id, "B_": extra_blank.to_hex() },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(mismatched_melt["code"], 20006);
}

async fn wait_for_pay_outbox_idle(
    served: &crate::testing::Served,
    lightning: &serialmint::lightning::FakeLightning,
    payment_hash: database::queries::mint_quotes::PaymentHash,
    min_attempts: u32,
) {
    let look_client = served.look().await.unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let live_count: i64 = look_client
            .query_one(
                "SELECT count(*) FROM outbox
                  WHERE address = 'melt-pay-requested' AND dead_at IS NULL AND expired_at IS NULL",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        if lightning.payment_attempts(payment_hash) >= min_attempts && live_count == 0 {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "outbox never finished PayRequested");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

async fn next_ws_json(
    socket: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> serde_json::Value {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let frame = tokio::time::timeout_at(deadline, socket.next())
            .await
            .expect("websocket frame arrived in time")
            .expect("websocket stream stayed open")
            .expect("websocket frame decoded");
        if let tokio_tungstenite::tungstenite::Message::Text(text) = frame {
            return serde_json::from_str(text.as_str()).unwrap();
        }
    }
}

#[tokio::test]
async fn nut17_websocket_streams_mint_quote_melt_quote_and_proof_state_updates() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (mut socket, _) = tokio_tungstenite::connect_async(&served.ws_url).await.unwrap();

    socket.send(tokio_tungstenite::tungstenite::Message::Text("not json".into())).await.unwrap();
    let parse_error = next_ws_json(&mut socket).await;
    assert_eq!(parse_error["error"]["code"], -32700);

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({ "jsonrpc": "2.0", "id": 99 }).to_string().into(),
        ))
        .await
        .unwrap();
    let invalid_request = next_ws_json(&mut socket).await;
    assert_eq!(invalid_request["error"]["code"], -32600);
    assert_eq!(invalid_request["id"], 99);

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "bogus",
                "params": {},
                "id": 1,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let method_error = next_ws_json(&mut socket).await;
    assert_eq!(method_error["error"]["code"], -32601);
    assert_eq!(method_error["id"], 1);

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_16 =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["16"].as_str().unwrap()).unwrap();

    let (status, quoted) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 16, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let mint_quote_id = quoted["quote"].as_str().unwrap().to_owned();

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "sub-mint-1",
                    "filters": [mint_quote_id, mint_quote_id],
                },
                "id": 2,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let subscribe_mint_ok = next_ws_json(&mut socket).await;
    assert_eq!(subscribe_mint_ok["result"]["status"], "OK");
    assert_eq!(subscribe_mint_ok["result"]["subId"], "sub-mint-1");
    assert_eq!(subscribe_mint_ok["id"], 2);

    let initial_mint = next_ws_json(&mut socket).await;
    assert_eq!(initial_mint["params"]["subId"], "sub-mint-1");
    assert_eq!(initial_mint["params"]["payload"]["state"], "UNPAID");

    let (mint_hash, _, _) = lightning.last_invoice().unwrap();
    assert!(lightning.settle(mint_hash) > 0);
    assert_eq!(served.settle_mint_invoices().await.unwrap().credited, 1);

    let paid_mint_notification = next_ws_json(&mut socket).await;
    assert_eq!(paid_mint_notification["params"]["subId"], "sub-mint-1");
    assert_eq!(paid_mint_notification["params"]["payload"]["state"], "PAID");

    let secret = "ws-proof-16";
    let (blinding, blinded) = blind_with_secret(secret);
    let hashed_secret = cashu::hash_to_curve(secret.as_bytes()).unwrap();
    let (status, minted) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": mint_quote_id,
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": blinded.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let issued_notification = next_ws_json(&mut socket).await;
    assert_eq!(issued_notification["params"]["subId"], "sub-mint-1");
    assert_eq!(issued_notification["params"]["payload"]["state"], "ISSUED");

    let blinded_signature =
        cashu::Point::from_hex(minted["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    let proof_signature = cashu::unblind(&blinded_signature, &blinding, &public_key_16).unwrap();

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "proof_state",
                    "subId": "sub-proof-1",
                    "filters": [hashed_secret.to_hex()],
                },
                "id": 3,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    assert_eq!(next_ws_json(&mut socket).await["result"]["status"], "OK");
    let unspent_notification = next_ws_json(&mut socket).await;
    assert_eq!(unspent_notification["params"]["subId"], "sub-proof-1");
    assert_eq!(unspent_notification["params"]["payload"]["Y"], hashed_secret.to_hex());
    assert_eq!(unspent_notification["params"]["payload"]["state"], "UNSPENT");

    let melt_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xbc; 32]);
    let melt_hash = melt_preimage.payment_hash();
    let melt_invoice = signed_invoice(10, melt_preimage);
    lightning
        .set_payment_behavior(melt_hash, serialmint::lightning::FakePaymentBehavior::HangInFlight);
    let (status, melt_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": melt_invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let melt_quote_id = melt_quoted["quote"].as_str().unwrap().to_owned();

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_melt_quote",
                    "subId": "sub-melt-1",
                    "filters": [melt_quote_id],
                },
                "id": 4,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    assert_eq!(next_ws_json(&mut socket).await["result"]["status"], "OK");
    let unpaid_melt_notification = next_ws_json(&mut socket).await;
    assert_eq!(unpaid_melt_notification["params"]["payload"]["state"], "UNPAID");

    let melt_payload = serde_json::json!({
        "quote": melt_quote_id,
        "inputs": [{
            "amount": 16,
            "id": keyset_id,
            "secret": secret,
            "C": proof_signature.to_hex(),
        }],
        "prefer_async": true,
    });
    let (status, melted_pending) = post_json(&served, "/v1/melt/bolt11", &melt_payload).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted_pending}");

    let first_pending = next_ws_json(&mut socket).await;
    let second_pending = next_ws_json(&mut socket).await;
    let mut saw_melt_pending = false;
    let mut saw_proof_pending = false;
    for notification in [first_pending, second_pending] {
        match notification["params"]["subId"].as_str().unwrap() {
            "sub-melt-1" => {
                assert_eq!(notification["params"]["payload"]["state"], "PENDING");
                saw_melt_pending = true;
            },
            "sub-proof-1" => {
                assert_eq!(notification["params"]["payload"]["state"], "PENDING");
                saw_proof_pending = true;
            },
            other => panic!("unexpected subId: {other}"),
        }
    }
    assert!(saw_melt_pending && saw_proof_pending);

    let (status, replayed_pending) = post_json(&served, "/v1/melt/bolt11", &melt_payload).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{replayed_pending}");
    assert_eq!(replayed_pending["state"], "PENDING");

    wait_for_pay_outbox_idle(&served, &lightning, melt_hash, 1).await;
    lightning.set_tracked_payment(
        melt_hash,
        serialmint::lightning::PaymentState::Failed { created_at: None },
    );
    assert_eq!(served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap().failed, 1);

    let first_reverted = next_ws_json(&mut socket).await;
    let second_reverted = next_ws_json(&mut socket).await;
    let mut saw_melt_unpaid = false;
    let mut saw_proof_unspent = false;
    for notification in [first_reverted, second_reverted] {
        match notification["params"]["subId"].as_str().unwrap() {
            "sub-melt-1" => {
                assert_eq!(notification["params"]["payload"]["state"], "UNPAID");
                saw_melt_unpaid = true;
            },
            "sub-proof-1" => {
                assert_eq!(notification["params"]["payload"]["state"], "UNSPENT");
                saw_proof_unspent = true;
            },
            other => panic!("unexpected subId: {other}"),
        }
    }
    assert!(saw_melt_unpaid && saw_proof_unspent);

    let (status, retried_pending) = post_json(&served, "/v1/melt/bolt11", &melt_payload).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{retried_pending}");
    assert_eq!(retried_pending["state"], "PENDING");

    let first_retried = next_ws_json(&mut socket).await;
    let second_retried = next_ws_json(&mut socket).await;
    let mut saw_retry_melt_pending = false;
    let mut saw_retry_proof_pending = false;
    for notification in [first_retried, second_retried] {
        match notification["params"]["subId"].as_str().unwrap() {
            "sub-melt-1" => {
                assert_eq!(notification["params"]["payload"]["state"], "PENDING");
                saw_retry_melt_pending = true;
            },
            "sub-proof-1" => {
                assert_eq!(notification["params"]["payload"]["state"], "PENDING");
                saw_retry_proof_pending = true;
            },
            other => panic!("unexpected subId: {other}"),
        }
    }
    assert!(saw_retry_melt_pending && saw_retry_proof_pending);

    wait_for_pay_outbox_idle(&served, &lightning, melt_hash, 2).await;
    lightning.set_tracked_payment(
        melt_hash,
        serialmint::lightning::PaymentState::Succeeded {
            preimage: melt_preimage,
            fee_paid_satoshis: 1,
        },
    );
    assert_eq!(served.settle_pending_melts(std::time::Duration::ZERO).await.unwrap().settled, 1);

    let first_settled = next_ws_json(&mut socket).await;
    let second_settled = next_ws_json(&mut socket).await;
    let mut saw_melt_paid = false;
    let mut saw_proof_spent = false;
    for notification in [first_settled, second_settled] {
        match notification["params"]["subId"].as_str().unwrap() {
            "sub-melt-1" => {
                assert_eq!(notification["params"]["payload"]["state"], "PAID");
                assert_eq!(
                    notification["params"]["payload"]["payment_preimage"],
                    melt_preimage.to_hex()
                );
                saw_melt_paid = true;
            },
            "sub-proof-1" => {
                assert_eq!(notification["params"]["payload"]["state"], "SPENT");
                saw_proof_spent = true;
            },
            other => panic!("unexpected subId: {other}"),
        }
    }
    assert!(saw_melt_paid && saw_proof_spent);

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "sub-mint-1" },
                "id": 5,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let unsubscribe_ok = next_ws_json(&mut socket).await;
    assert_eq!(unsubscribe_ok["result"]["status"], "OK");
    assert_eq!(unsubscribe_ok["result"]["subId"], "sub-mint-1");
    assert_eq!(unsubscribe_ok["id"], 5);
}

#[tokio::test]
async fn check_solvency_cron_detects_solvent_and_insolvent_balances() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_16 =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["16"].as_str().unwrap()).unwrap();

    let (status, quoted) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 16, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let mint_quote_id = quoted["quote"].as_str().unwrap().to_owned();
    let (mint_hash, _, _) = lightning.last_invoice().unwrap();
    assert!(lightning.settle(mint_hash) > 0);
    assert_eq!(served.settle_mint_invoices().await.unwrap().credited, 1);

    let secret = "solvency-16";
    let (blinding, blinded) = blind_with_secret(secret);
    let (status, minted) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": mint_quote_id,
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": blinded.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let blinded_signature =
        cashu::Point::from_hex(minted["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    let proof_signature = cashu::unblind(&blinded_signature, &blinding, &public_key_16).unwrap();

    lightning.set_channel_balance_satoshis(16);
    let exact = served.check_solvency().await.unwrap();
    assert_eq!(exact.total_outstanding_satoshis, 16);
    assert_eq!(exact.channel_balance_satoshis, 16);
    assert!(exact.solvent);

    lightning.set_channel_balance_satoshis(10);
    let insolvent = served.check_solvency().await.unwrap();
    assert_eq!(insolvent.total_outstanding_satoshis, 16);
    assert_eq!(insolvent.channel_balance_satoshis, 10);
    assert!(!insolvent.solvent);

    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0xde; 32]);
    let payment_hash = preimage.payment_hash();
    let invoice = signed_invoice(10, preimage);
    lightning.set_payment_behavior(
        payment_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed { preimage, fee_paid_satoshis: 0 },
    );
    let (status, melt_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let melt_quote_id = melt_quoted["quote"].as_str().unwrap().to_owned();
    let (_, change_1) = blind_with_secret("solvency-change-1");
    let (_, change_2) = blind_with_secret("solvency-change-2");
    let (status, melted) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": melt_quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": secret,
                "C": proof_signature.to_hex(),
            }],
            "outputs": [
                { "amount": 0, "id": keyset_id, "B_": change_1.to_hex() },
                { "amount": 0, "id": keyset_id, "B_": change_2.to_hex() },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted}");
    assert_eq!(melted["state"], "PAID");

    let after_melt = served.check_solvency().await.unwrap();
    assert_eq!(after_melt.total_outstanding_satoshis, 6);
    assert_eq!(after_melt.channel_balance_satoshis, 10);
    assert!(after_melt.solvent);
}
