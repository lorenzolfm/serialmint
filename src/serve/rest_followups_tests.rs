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
    let raw = lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Regtest)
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
    assert_eq!(no_witness_swap["detail"], "witness does not satisfy spending condition");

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
    assert_eq!(no_witness_melt["detail"], "witness does not satisfy spending condition");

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

pub(super) async fn wait_for_pay_outbox_idle(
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
    let completed_unsubscribe = next_ws_json(&mut socket).await;
    assert_eq!(completed_unsubscribe["result"]["status"], "OK");
    assert_eq!(completed_unsubscribe["result"]["subId"], "sub-mint-1");
    assert_eq!(completed_unsubscribe["id"], 5);

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "sub-mint-1" },
                "id": 50,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let evicted_unsubscribe = next_ws_json(&mut socket).await;
    assert_eq!(evicted_unsubscribe["error"]["code"], -32602);
    assert_eq!(evicted_unsubscribe["error"]["message"], "unknown subId");
    assert_eq!(evicted_unsubscribe["id"], 50);

    let (status, active_quoted) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 8, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let active_quote_id = active_quoted["quote"].as_str().unwrap().to_owned();

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "sub-active-1",
                    "filters": [active_quote_id],
                },
                "id": "req-sub-active-1",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let active_sub_ok = next_ws_json(&mut socket).await;
    assert_eq!(active_sub_ok["result"]["status"], "OK");
    assert_eq!(active_sub_ok["result"]["subId"], "sub-active-1");
    assert_eq!(active_sub_ok["id"], "req-sub-active-1");
    let active_initial = next_ws_json(&mut socket).await;
    assert_eq!(active_initial["params"]["payload"]["state"], "UNPAID");

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "sub-active-1" },
                "id": "req-unsub-active-1",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let unsubscribe_ok = next_ws_json(&mut socket).await;
    assert_eq!(unsubscribe_ok["result"]["status"], "OK");
    assert_eq!(unsubscribe_ok["result"]["subId"], "sub-active-1");
    assert_eq!(unsubscribe_ok["id"], "req-unsub-active-1");

    let missing_quote_id = "019e6d5a-2347-7000-8afa-051ae571f334";
    for (request_id, kind, sub_id, expected_message) in [
        (6, "bolt11_mint_quote", "sub-missing-mint", "mint quote not found"),
        (7, "bolt11_melt_quote", "sub-missing-melt", "melt quote not found"),
    ] {
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": {
                        "kind": kind,
                        "subId": sub_id,
                        "filters": [missing_quote_id],
                    },
                    "id": request_id,
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let error_reply = next_ws_json(&mut socket).await;
        assert_eq!(error_reply["id"], request_id);
        assert_eq!(error_reply["error"]["code"], -32602);
        assert_eq!(error_reply["error"]["message"], expected_message);
    }

    for (request_id, kind, sub_id, filter, expected_state) in [
        (8, "bolt11_mint_quote", "sub-term-mint", mint_quote_id.as_str(), "ISSUED"),
        (9, "bolt11_melt_quote", "sub-term-melt", melt_quote_id.as_str(), "PAID"),
        (10, "proof_state", "sub-term-proof", hashed_secret.to_hex().as_str(), "SPENT"),
    ] {
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": {
                        "kind": kind,
                        "subId": sub_id,
                        "filters": [filter],
                    },
                    "id": request_id,
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let ok_reply = next_ws_json(&mut socket).await;
        assert_eq!(ok_reply["id"], request_id);
        assert_eq!(ok_reply["result"]["status"], "OK");
        let terminal_notification = next_ws_json(&mut socket).await;
        assert_eq!(terminal_notification["params"]["subId"], sub_id);
        assert_eq!(terminal_notification["params"]["payload"]["state"], expected_state);
    }
}

#[tokio::test]
async fn nut17_websocket_handles_string_ids_terminal_slots_quiet_watchers_and_close_frames() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (mut socket, _) = tokio_tungstenite::connect_async(&served.ws_url).await.unwrap();

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "bogus",
                "id": "uuid-req-1",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let string_id_error = next_ws_json(&mut socket).await;
    assert_eq!(string_id_error["error"]["code"], -32601);
    assert_eq!(string_id_error["id"], "uuid-req-1");

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "bogus",
                "id": "",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let empty_id_error = next_ws_json(&mut socket).await;
    assert_eq!(empty_id_error["error"]["code"], -32600);
    assert!(empty_id_error["id"].is_null());

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();

    let (status, quoted) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 16, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let quiet_quote_id = quoted["quote"].as_str().unwrap().to_owned();

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "sub-quiet",
                    "filters": [quiet_quote_id],
                },
                "id": "req-quiet",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let quiet_ok = next_ws_json(&mut socket).await;
    assert_eq!(quiet_ok["result"]["status"], "OK");
    assert_eq!(quiet_ok["id"], "req-quiet");
    assert_eq!(next_ws_json(&mut socket).await["params"]["payload"]["state"], "UNPAID");

    tokio::time::sleep(crate::testing::IDLE_MAX + std::time::Duration::from_millis(300)).await;

    let (mint_hash, _, _) = lightning.last_invoice().unwrap();
    assert!(lightning.settle(mint_hash) > 0);
    assert_eq!(served.settle_mint_invoices().await.unwrap().credited, 1);

    let paid_after_idle = next_ws_json(&mut socket).await;
    assert_eq!(paid_after_idle["params"]["subId"], "sub-quiet");
    assert_eq!(paid_after_idle["params"]["payload"]["state"], "PAID");

    let (_, blinded) = blind_with_secret("ws-terminal-secret");
    let (status, _) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": quiet_quote_id,
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": blinded.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let issued_after_idle = next_ws_json(&mut socket).await;
    assert_eq!(issued_after_idle["params"]["subId"], "sub-quiet");
    assert_eq!(issued_after_idle["params"]["payload"]["state"], "ISSUED");

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "sub-quiet",
                    "filters": [quiet_quote_id],
                },
                "id": "req-quiet-reuse",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let reused_ok = next_ws_json(&mut socket).await;
    assert_eq!(reused_ok["result"]["status"], "OK");
    assert_eq!(reused_ok["result"]["subId"], "sub-quiet");
    assert_eq!(reused_ok["id"], "req-quiet-reuse");
    let reused_terminal = next_ws_json(&mut socket).await;
    assert_eq!(reused_terminal["params"]["subId"], "sub-quiet");
    assert_eq!(reused_terminal["params"]["payload"]["state"], "ISSUED");

    for index in 0..34 {
        let req_id = format!("req-terminal-{index}");
        let sub_id = format!("sub-terminal-{index}");
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": {
                        "kind": "bolt11_mint_quote",
                        "subId": sub_id,
                        "filters": [quiet_quote_id],
                    },
                    "id": req_id,
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let ok_reply = next_ws_json(&mut socket).await;
        assert_eq!(ok_reply["result"]["status"], "OK");
        assert_eq!(ok_reply["result"]["subId"], sub_id);
        assert_eq!(ok_reply["id"], req_id);
        let terminal_notification = next_ws_json(&mut socket).await;
        assert_eq!(terminal_notification["params"]["subId"], sub_id);
        assert_eq!(terminal_notification["params"]["payload"]["state"], "ISSUED");
    }

    let (status, first_quote_body) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 16, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let first_quote_id = first_quote_body["quote"].as_str().unwrap().to_owned();
    let (first_payment_hash, _, _) = lightning.last_invoice().unwrap();

    let (status, second_quote_body) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 16, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let second_quote_id = second_quote_body["quote"].as_str().unwrap().to_owned();
    let (second_payment_hash, _, _) = lightning.last_invoice().unwrap();

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "sub-multi",
                    "filters": [first_quote_id, second_quote_id],
                },
                "id": "req-multi",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let multi_ok = next_ws_json(&mut socket).await;
    assert_eq!(multi_ok["result"]["status"], "OK");
    assert_eq!(multi_ok["result"]["subId"], "sub-multi");
    assert_eq!(next_ws_json(&mut socket).await["params"]["payload"]["state"], "UNPAID");
    assert_eq!(next_ws_json(&mut socket).await["params"]["payload"]["state"], "UNPAID");

    assert!(lightning.settle(first_payment_hash) > 0);
    assert_eq!(served.settle_mint_invoices().await.unwrap().credited, 1);
    let first_paid = next_ws_json(&mut socket).await;
    assert_eq!(first_paid["params"]["subId"], "sub-multi");
    assert_eq!(first_paid["params"]["payload"]["quote"], first_quote_id);
    assert_eq!(first_paid["params"]["payload"]["state"], "PAID");

    let (_, first_blinded) = blind_with_secret("ws-multi-terminal-a");
    let (status, _) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": first_quote_id,
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": first_blinded.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let first_issued = next_ws_json(&mut socket).await;
    assert_eq!(first_issued["params"]["subId"], "sub-multi");
    assert_eq!(first_issued["params"]["payload"]["quote"], first_quote_id);
    assert_eq!(first_issued["params"]["payload"]["state"], "ISSUED");

    assert!(lightning.settle(second_payment_hash) > 0);
    assert_eq!(served.settle_mint_invoices().await.unwrap().credited, 1);
    let second_paid = next_ws_json(&mut socket).await;
    assert_eq!(second_paid["params"]["subId"], "sub-multi");
    assert_eq!(second_paid["params"]["payload"]["quote"], second_quote_id);
    assert_eq!(second_paid["params"]["payload"]["state"], "PAID");

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "sub-multi" },
                "id": "req-unsub-multi",
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let multi_unsub_ok = next_ws_json(&mut socket).await;
    assert_eq!(multi_unsub_ok["result"]["status"], "OK");
    assert_eq!(multi_unsub_ok["result"]["subId"], "sub-multi");

    drop(served);
    let close_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let close_frame = loop {
        let frame = tokio::time::timeout_at(close_deadline, socket.next())
            .await
            .expect("close frame arrived in time")
            .expect("websocket stream yielded close frame")
            .expect("websocket close frame decoded");
        if let tokio_tungstenite::tungstenite::Message::Close(close) = frame {
            break close.expect("server close frame must carry code and reason");
        }
    };
    assert_eq!(
        close_frame.code,
        tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Away
    );
    assert!(!close_frame.reason.is_empty());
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

    lightning.set_channel_balance_satoshis(16);
    let paid = served.check_solvency().await.unwrap();
    assert_eq!(paid.total_outstanding_satoshis, 0);
    assert_eq!(paid.total_liabilities_satoshis, 16);
    assert!(paid.solvent);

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

    let exact = served.check_solvency().await.unwrap();
    assert_eq!(exact.total_liabilities_satoshis, paid.total_liabilities_satoshis);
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
    assert_eq!(after_melt.total_liabilities_satoshis, 6);
    assert_eq!(after_melt.channel_balance_satoshis, 10);
    assert!(after_melt.solvent);
}

async fn mint_proof_for_secret(
    served: &crate::testing::Served,
    lightning: &serialmint::lightning::FakeLightning,
    keyset_id: &str,
    public_key_16: &cashu::Point,
    secret: &str,
) -> cashu::Point {
    let (status, quoted) = post_json(
        served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 16, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    let quote_id = quoted["quote"].as_str().unwrap().to_owned();
    let (mint_hash, _, _) = lightning.last_invoice().unwrap();
    assert!(lightning.settle(mint_hash) > 0);
    assert_eq!(served.settle_mint_invoices().await.unwrap().credited, 1);

    let (blinding, blinded) = blind_with_secret(secret);
    let (status, minted) = post_json(
        served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": blinded.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{minted}");
    let blinded_signature =
        cashu::Point::from_hex(minted["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    cashu::unblind(&blinded_signature, &blinding, public_key_16).unwrap()
}

#[tokio::test]
async fn nut10_unknown_kind_rejected_and_nut14_htlc_swap_melt_refund_and_concurrent_double_spend() {
    use sha2::Digest as _;

    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_16 =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["16"].as_str().unwrap()).unwrap();

    let unknown_kind_secret = serde_json::json!([
        "FUTURE_LOCK",
        {
            "nonce": "unknown-kind-nonce-1",
            "data": "deadbeef",
            "tags": [["sigflag", "SIG_INPUTS"]],
        }
    ])
    .to_string();
    let unknown_c = mint_proof_for_secret(
        &served,
        &lightning,
        &keyset_id,
        &public_key_16,
        &unknown_kind_secret,
    )
    .await;

    let (_, swap_out_unknown) = blind_with_secret("unknown-kind-swap-out");
    let (status, rejected_swap) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": unknown_kind_secret,
                "C": unknown_c.to_hex(),
            }],
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": swap_out_unknown.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{rejected_swap}");
    assert_eq!(rejected_swap["code"], 10001);
    assert_eq!(rejected_swap["detail"], "unsupported NUT-10 spending condition kind");

    let melt_preimage_unknown = database::queries::melt_quotes::PaymentPreimage::new([0xa1; 32]);
    let melt_invoice_unknown = signed_invoice(10, melt_preimage_unknown);
    let (status, melt_quote_unknown) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": melt_invoice_unknown, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melt_quote_unknown}");
    let melt_quote_unknown_id = melt_quote_unknown["quote"].as_str().unwrap().to_owned();
    let (status, rejected_melt) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": melt_quote_unknown_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": unknown_kind_secret,
                "C": unknown_c.to_hex(),
            }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{rejected_melt}");
    assert_eq!(rejected_melt["code"], 10001);
    assert_eq!(rejected_melt["detail"], "unsupported NUT-10 spending condition kind");

    let preimage_hex = "0000000000000000000000000000000000000000000000000000000000000001";
    let wrong_preimage_hex = "0000000000000000000000000000000000000000000000000000000000000002";
    let hash_hex = "ec4916dd28fc4c10d78e287ca5d9cc51ee1ae73cbfde08c6b37324cbfaac8bc5";
    let mut expected_preimage = [0_u8; 32];
    expected_preimage[31] = 1;
    let computed_hash: [u8; 32] = sha2::Sha256::digest(expected_preimage).into();
    assert_eq!(computed_hash[0], 0xec);

    let receiver_secret = cashu::SecretKey::from_bytes(&[0x31; 32]).unwrap();
    let receiver_pubkey = receiver_secret.public_key();
    let refund_secret = cashu::SecretKey::from_bytes(&[0x32; 32]).unwrap();
    let refund_pubkey = refund_secret.public_key();

    let htlc_swap_secret = serde_json::json!([
        "HTLC",
        {
            "nonce": "htlc-e2e-swap-1",
            "data": hash_hex,
            "tags": [
                ["pubkeys", receiver_pubkey.to_hex()],
                ["sigflag", "SIG_INPUTS"],
            ],
        }
    ])
    .to_string();
    let htlc_swap_c =
        mint_proof_for_secret(&served, &lightning, &keyset_id, &public_key_16, &htlc_swap_secret)
            .await;

    let (_, htlc_swap_out) = blind_with_secret("htlc-swap-out-1");
    let preimage_only_witness = serde_json::json!({ "preimage": preimage_hex }).to_string();
    let (status, missing_sig) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": htlc_swap_secret,
                "C": htlc_swap_c.to_hex(),
                "witness": preimage_only_witness,
            }],
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": htlc_swap_out.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{missing_sig}");
    assert_eq!(missing_sig["code"], 10001);
    assert_eq!(missing_sig["detail"], "witness does not satisfy spending condition");

    let swap_sig = cashu::sign_schnorr_message(&receiver_secret, htlc_swap_secret.as_bytes());
    let wrong_preimage_witness = serde_json::json!({
        "preimage": wrong_preimage_hex,
        "signatures": [swap_sig.to_hex()],
    })
    .to_string();
    let (status, wrong_preimage) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": htlc_swap_secret,
                "C": htlc_swap_c.to_hex(),
                "witness": wrong_preimage_witness,
            }],
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": htlc_swap_out.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{wrong_preimage}");
    assert_eq!(wrong_preimage["code"], 10001);
    assert_eq!(wrong_preimage["detail"], "HTLC witness preimage does not match hash");

    let valid_htlc_witness = serde_json::json!({
        "preimage": preimage_hex,
        "signatures": [swap_sig.to_hex()],
    })
    .to_string();
    let (status, swapped_htlc) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": htlc_swap_secret,
                "C": htlc_swap_c.to_hex(),
                "witness": valid_htlc_witness,
            }],
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": htlc_swap_out.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{swapped_htlc}");

    let htlc_y = cashu::hash_to_curve(htlc_swap_secret.as_bytes()).unwrap();
    let (status, checked) =
        post_json(&served, "/v1/checkstate", &serde_json::json!({ "Ys": [htlc_y.to_hex()] })).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{checked}");
    assert_eq!(checked["states"][0]["state"], "SPENT");
    assert_eq!(checked["states"][0]["witness"], valid_htlc_witness);

    let htlc_refund_secret = serde_json::json!([
        "HTLC",
        {
            "nonce": "htlc-e2e-refund-1",
            "data": hash_hex,
            "tags": [
                ["pubkeys", receiver_pubkey.to_hex()],
                ["locktime", "1"],
                ["refund", refund_pubkey.to_hex()],
            ],
        }
    ])
    .to_string();
    let htlc_refund_c =
        mint_proof_for_secret(&served, &lightning, &keyset_id, &public_key_16, &htlc_refund_secret)
            .await;
    let refund_sig = cashu::sign_schnorr_message(&refund_secret, htlc_refund_secret.as_bytes());
    let refund_witness = serde_json::json!({ "signatures": [refund_sig.to_hex()] }).to_string();
    let (_, refund_out) = blind_with_secret("htlc-refund-out-1");
    let (status, refunded) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": htlc_refund_secret,
                "C": htlc_refund_c.to_hex(),
                "witness": refund_witness,
            }],
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": refund_out.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{refunded}");

    let htlc_melt_secret = serde_json::json!([
        "HTLC",
        {
            "nonce": "htlc-e2e-melt-sig-all",
            "data": hash_hex,
            "tags": [
                ["pubkeys", receiver_pubkey.to_hex()],
                ["sigflag", "SIG_ALL"],
            ],
        }
    ])
    .to_string();
    let htlc_melt_c =
        mint_proof_for_secret(&served, &lightning, &keyset_id, &public_key_16, &htlc_melt_secret)
            .await;
    let melt_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xa2; 32]);
    let melt_pay_hash = melt_preimage.payment_hash();
    let melt_invoice = signed_invoice(10, melt_preimage);
    lightning.set_payment_behavior(
        melt_pay_hash,
        serialmint::lightning::FakePaymentBehavior::Succeed {
            preimage: melt_preimage,
            fee_paid_satoshis: 0,
        },
    );
    let (status, melt_quoted) = post_json(
        &served,
        "/v1/melt/quote/bolt11",
        &serde_json::json!({ "request": melt_invoice, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melt_quoted}");
    let melt_quote_id = melt_quoted["quote"].as_str().unwrap().to_owned();
    let (_, change_b1) = blind_with_secret("htlc-melt-change-1");
    let (_, change_b2) = blind_with_secret("htlc-melt-change-2");
    let melt_sig_all_message = format!(
        "{htlc_melt_secret}{}0{}0{}{melt_quote_id}",
        htlc_melt_c.to_hex(),
        change_b1.to_hex(),
        change_b2.to_hex(),
    );
    let melt_sig = cashu::sign_schnorr_message(&receiver_secret, melt_sig_all_message.as_bytes());
    let melt_witness = serde_json::json!({
        "preimage": preimage_hex,
        "signatures": [melt_sig.to_hex()],
    })
    .to_string();
    let (status, melted_htlc) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": melt_quote_id,
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": htlc_melt_secret,
                "C": htlc_melt_c.to_hex(),
                "witness": melt_witness,
            }],
            "outputs": [
                { "amount": 0, "id": keyset_id, "B_": change_b1.to_hex() },
                { "amount": 0, "id": keyset_id, "B_": change_b2.to_hex() },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted_htlc}");
    assert_eq!(melted_htlc["state"], "PAID");

    let race_secret = serde_json::json!([
        "HTLC",
        {
            "nonce": "htlc-e2e-concurrent-race",
            "data": hash_hex,
            "tags": [["pubkeys", receiver_pubkey.to_hex()]],
        }
    ])
    .to_string();
    let race_c =
        mint_proof_for_secret(&served, &lightning, &keyset_id, &public_key_16, &race_secret).await;
    let race_sig = cashu::sign_schnorr_message(&receiver_secret, race_secret.as_bytes());
    let race_witness = serde_json::json!({
        "preimage": preimage_hex,
        "signatures": [race_sig.to_hex()],
    })
    .to_string();
    let (_, race_out_a) = blind_with_secret("htlc-race-out-a");
    let (_, race_out_b) = blind_with_secret("htlc-race-out-b");
    let req_a = serde_json::json!({
        "inputs": [{
            "amount": 16,
            "id": keyset_id,
            "secret": race_secret,
            "C": race_c.to_hex(),
            "witness": race_witness,
        }],
        "outputs": [{ "amount": 16, "id": keyset_id, "B_": race_out_a.to_hex() }],
    });
    let req_b = serde_json::json!({
        "inputs": [{
            "amount": 16,
            "id": keyset_id,
            "secret": race_secret,
            "C": race_c.to_hex(),
            "witness": race_witness,
        }],
        "outputs": [{ "amount": 16, "id": keyset_id, "B_": race_out_b.to_hex() }],
    });
    let ((status_a, body_a), (status_b, body_b)) = tokio::join!(
        post_json(&served, "/v1/swap", &req_a),
        post_json(&served, "/v1/swap", &req_b),
    );
    let statuses = [status_a, status_b];
    assert_eq!(
        statuses.iter().filter(|&&code| code == axum::http::StatusCode::OK).count(),
        1,
        "a={status_a}:{body_a} b={status_b}:{body_b}"
    );
    assert_eq!(
        statuses.iter().filter(|&&code| code == axum::http::StatusCode::BAD_REQUEST).count(),
        1,
        "a={status_a}:{body_a} b={status_b}:{body_b}"
    );
    let failed_body = if status_a == axum::http::StatusCode::BAD_REQUEST { body_a } else { body_b };
    assert_eq!(failed_body["code"], 11001, "{failed_body}");
}

async fn xact_commits(client: &tokio_postgres::Client) -> i64 {
    client.batch_execute("SELECT pg_stat_clear_snapshot()").await.unwrap();
    let row = client
        .query_one(
            "SELECT xact_commit FROM pg_stat_database WHERE datname = current_database()",
            &[],
        )
        .await
        .unwrap();
    row.get(0)
}

#[tokio::test]
async fn nut17_websocket_100_filter_subscribe_uses_single_read_transaction_across_all_kinds() {
    let served = crate::testing::Served::start_with_streams(features::watch::STREAMS_PER_HUB_MAX)
        .await
        .unwrap();

    let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
    let pool = database::testing::pool(
        served.test_database.url(),
        std::num::NonZeroU16::new(4).unwrap(),
        wait,
    )
    .unwrap();
    let (mint_quote_ids, melt_quote_ids) = pool
        .write(async |connection| {
            let mut mint_quote_ids = Vec::with_capacity(100);
            let mut melt_quote_ids = Vec::with_capacity(100);
            let amount = database::types::PositiveBigint::try_from(16_i64).unwrap();
            let fee_reserve = database::types::NonNegativeBigint::try_from(1_i64).unwrap();
            let expires_in = std::time::Duration::from_secs(3600);
            let expires_at = connection.now().get() + time::Duration::hours(1);
            let bech32 = b"qpzry9x8gf2tvdw0";
            for index in 0..100_u8 {
                let tag = format!(
                    "{}{}",
                    char::from(bech32[usize::from(index >> 4)]),
                    char::from(bech32[usize::from(index & 0x0f)])
                );
                let mint_uuid = database::types::Uuidv7::new(connection.now());
                let mint_id = features::mint::QuoteId::parse(&mint_uuid.to_string()).unwrap();
                let awaiting = database::queries::mint_quotes::create(
                    connection,
                    mint_id.digest(),
                    database::queries::keysets::MintUnit::Sat,
                    amount,
                    None,
                    None,
                    expires_in,
                )
                .await?;
                let invoice = database::queries::mint_quotes::Bolt11Invoice::new(format!(
                    "lnbc160n1p0qqqqqq{tag}"
                ))
                .unwrap();
                let payment_hash = database::queries::mint_quotes::PaymentHash::new([index; 32]);
                database::queries::mint_quotes::record_invoice(
                    connection,
                    &awaiting,
                    &invoice,
                    payment_hash,
                )
                .await?;
                mint_quote_ids.push(mint_id.to_hyphenated_string());

                let melt_uuid = database::types::Uuidv7::new(connection.now());
                let melt_id: features::melt::MeltQuoteId = melt_uuid.to_string().parse().unwrap();
                let melt_invoice = database::queries::mint_quotes::Bolt11Invoice::new(format!(
                    "lnbc160n1p0pppppp{tag}"
                ))
                .unwrap();
                let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(melt_invoice) =
                    melt_invoice.into_kind()
                else {
                    panic!("expected fixed bolt11 invoice");
                };
                let melt_hash =
                    database::queries::mint_quotes::PaymentHash::new([index.wrapping_add(128); 32]);
                database::queries::melt_quotes::create(
                    connection,
                    melt_id.digest(),
                    database::queries::keysets::MintUnit::Sat,
                    amount,
                    fee_reserve,
                    &database::queries::melt_quotes::MeltRequest::Fixed(melt_invoice),
                    melt_hash,
                    expires_at,
                )
                .await?;
                melt_quote_ids.push(melt_id.to_string());
            }
            Ok((mint_quote_ids, melt_quote_ids))
        })
        .await
        .unwrap();
    drop(pool);

    let proof_filters: Vec<String> = (0..100_u32)
        .map(|index| {
            cashu::hash_to_curve(format!("e2e-ws-batch-proof-{index}").as_bytes()).unwrap().to_hex()
        })
        .collect();

    let (client, connection) =
        tokio_postgres::connect(served.test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);

    let (mut socket, _) = tokio_tungstenite::connect_async(&served.ws_url).await.unwrap();

    let cases = [
        ("bolt11_mint_quote", "batch-mint", mint_quote_ids, "quote", "UNPAID"),
        ("bolt11_melt_quote", "batch-melt", melt_quote_ids, "quote", "UNPAID"),
        ("proof_state", "batch-proof", proof_filters, "Y", "UNSPENT"),
    ];

    let before = xact_commits(&client).await;

    for (request_index, (kind, sub_id, filters, key_field, expected_state)) in
        cases.into_iter().enumerate()
    {
        let id = i64::try_from(request_index + 1).unwrap();

        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": {
                        "kind": kind,
                        "subId": sub_id,
                        "filters": filters,
                    },
                    "id": id,
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

        let ok = next_ws_json(&mut socket).await;
        assert_eq!(ok["result"]["status"], "OK", "{kind}: {ok}");
        assert_eq!(ok["result"]["subId"], sub_id);
        assert_eq!(ok["id"], id);

        for expected_key in &filters {
            let notification = next_ws_json(&mut socket).await;
            assert_eq!(notification["params"]["subId"], sub_id);
            assert_eq!(notification["params"]["payload"][key_field], expected_key.as_str());
            assert_eq!(notification["params"]["payload"]["state"], expected_state);
        }

        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "unsubscribe",
                    "params": { "subId": sub_id },
                    "id": id + 100,
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let unsub = next_ws_json(&mut socket).await;
        assert_eq!(unsub["result"]["status"], "OK");
        assert_eq!(unsub["result"]["subId"], sub_id);
    }

    let mut committed = 0;
    for _ in 0..4 {
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        committed = xact_commits(&client).await - before;
        if committed >= 3 {
            break;
        }
    }
    assert!(
        committed >= 3,
        "expected Postgres stats to report at least 3 subscribe commits, observed {committed}"
    );
    assert!(
        committed < 20,
        "expected 3 batched read transactions across 300 filters, observed {committed} commits"
    );

    socket.send(tokio_tungstenite::tungstenite::Message::Ping(vec![1, 2, 3].into())).await.unwrap();
    let pong = tokio::time::timeout(std::time::Duration::from_secs(2), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(
        pong,
        tokio_tungstenite::tungstenite::Message::Pong(data) if *data == [1, 2, 3]
    ));
}

#[tokio::test]
async fn ws_watch_quota_isolation_deduplication_and_rest_headroom() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_16 =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["16"].as_str().unwrap()).unwrap();

    let mut mint_quote_ids = Vec::new();
    let mut mint_payment_hashes = Vec::new();
    for _ in 0..3 {
        let (status, quoted) = post_json(
            &served,
            "/v1/mint/quote/bolt11",
            &serde_json::json!({ "amount": 16, "unit": "sat" }),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
        mint_quote_ids.push(quoted["quote"].as_str().unwrap().to_owned());
        let (payment_hash, _, _) = lightning.last_invoice().unwrap();
        mint_payment_hashes.push(payment_hash);
    }

    let (mut socket, _) = tokio_tungstenite::connect_async(&served.ws_url).await.unwrap();

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "mint-fill",
                    "filters": [mint_quote_ids[0], mint_quote_ids[1]],
                },
                "id": 1,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let ok = next_ws_json(&mut socket).await;
    assert_eq!(ok["result"]["status"], "OK", "{ok}");
    for expected in [&mint_quote_ids[0], &mint_quote_ids[1]] {
        let notification = next_ws_json(&mut socket).await;
        assert_eq!(notification["params"]["subId"], "mint-fill");
        assert_eq!(notification["params"]["payload"]["quote"], expected.as_str());
        assert_eq!(notification["params"]["payload"]["state"], "UNPAID");
    }

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "mint-overflow",
                    "filters": [mint_quote_ids[2]],
                },
                "id": 2,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let overflow = next_ws_json(&mut socket).await;
    assert_eq!(overflow["error"]["code"], -32004, "{overflow}");

    let (status, rest_mint_quote) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 16, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{rest_mint_quote}");

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "mint-dup",
                    "filters": [mint_quote_ids[0]],
                },
                "id": 3,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let dup_ok = next_ws_json(&mut socket).await;
    assert_eq!(dup_ok["result"]["status"], "OK", "{dup_ok}");
    let dup_initial = next_ws_json(&mut socket).await;
    assert_eq!(dup_initial["params"]["subId"], "mint-dup");
    assert_eq!(dup_initial["params"]["payload"]["quote"], mint_quote_ids[0]);
    assert_eq!(dup_initial["params"]["payload"]["state"], "UNPAID");

    assert!(lightning.settle(mint_payment_hashes[0]) > 0);
    assert_eq!(served.settle_mint_invoices().await.unwrap().credited, 1);

    let mut paid_sub_ids = std::collections::BTreeSet::new();
    for _ in 0..2 {
        let notification = next_ws_json(&mut socket).await;
        assert_eq!(notification["params"]["payload"]["quote"], mint_quote_ids[0]);
        assert_eq!(notification["params"]["payload"]["state"], "PAID");
        paid_sub_ids.insert(notification["params"]["subId"].as_str().unwrap().to_owned());
    }
    assert_eq!(
        paid_sub_ids,
        std::collections::BTreeSet::from(["mint-dup".to_owned(), "mint-fill".to_owned()])
    );

    for (request_id, sub_id) in [(4, "mint-fill"), (5, "mint-dup")] {
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "unsubscribe",
                    "params": { "subId": sub_id },
                    "id": request_id,
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let unsub = next_ws_json(&mut socket).await;
        assert_eq!(unsub["result"]["status"], "OK", "{unsub}");
    }

    let (blinding, blinded) = blind_with_secret("ws-quota-isolation-mint-secret");
    let (status, minted) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": mint_quote_ids[0],
            "outputs": [{ "amount": 16, "id": keyset_id, "B_": blinded.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{minted}");
    let blinded_signature =
        cashu::Point::from_hex(minted["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    let unblinded = cashu::unblind(&blinded_signature, &blinding, &public_key_16).unwrap();

    let mut melt_quote_ids = Vec::new();
    for seed in [0xa1_u8, 0xa2, 0xa3] {
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([seed; 32]);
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
        melt_quote_ids.push(melt_quoted["quote"].as_str().unwrap().to_owned());
    }

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_melt_quote",
                    "subId": "melt-fill",
                    "filters": [melt_quote_ids[0], melt_quote_ids[1]],
                },
                "id": 6,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let melt_ok = next_ws_json(&mut socket).await;
    assert_eq!(melt_ok["result"]["status"], "OK", "{melt_ok}");
    for expected in [&melt_quote_ids[0], &melt_quote_ids[1]] {
        let notification = next_ws_json(&mut socket).await;
        assert_eq!(notification["params"]["subId"], "melt-fill");
        assert_eq!(notification["params"]["payload"]["quote"], expected.as_str());
        assert_eq!(notification["params"]["payload"]["state"], "UNPAID");
    }

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_melt_quote",
                    "subId": "melt-overflow",
                    "filters": [melt_quote_ids[2]],
                },
                "id": 7,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let melt_overflow = next_ws_json(&mut socket).await;
    assert_eq!(melt_overflow["error"]["code"], -32004, "{melt_overflow}");

    let (status, melted) = post_json(
        &served,
        "/v1/melt/bolt11",
        &serde_json::json!({
            "quote": melt_quote_ids[2],
            "inputs": [{
                "amount": 16,
                "id": keyset_id,
                "secret": "ws-quota-isolation-mint-secret",
                "C": unblinded.to_hex(),
            }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{melted}");
    assert_eq!(melted["state"], "PAID", "{melted}");
    assert!(melted["payment_preimage"].as_str().is_some(), "{melted}");
}

#[tokio::test]
async fn ws_connection_cap_rejects_excess_upgrades_without_blocking_rest() {
    let served = crate::testing::Served::start().await.unwrap();
    let cap = handlers::rest::WS_CONNECTIONS_MAX.get();
    let mut sockets = Vec::with_capacity(cap);
    for _ in 0..cap {
        let (socket, _) = tokio_tungstenite::connect_async(&served.ws_url).await.unwrap();
        sockets.push(socket);
    }

    let rejected = tokio_tungstenite::connect_async(&served.ws_url).await;
    match rejected {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            assert_eq!(response.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        },
        other => panic!("expected 503 Service Unavailable at WS cap, got {other:?}"),
    }

    let (status, info) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/info").await;
    assert_eq!(status, axum::http::StatusCode::OK, "{info}");

    let mut dropped_socket = sockets.pop().unwrap();
    dropped_socket.close(None).await.unwrap();
    drop(dropped_socket);

    let mut reconnected = false;
    for _ in 0..20 {
        if let Ok((socket, _)) = tokio_tungstenite::connect_async(&served.ws_url).await {
            sockets.push(socket);
            reconnected = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(reconnected, "expected WS slot to reopen after closing one connection");
}
