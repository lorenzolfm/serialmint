async fn post_json_response(
    served: &crate::testing::Served,
    path: &str,
    body: &serde_json::Value,
) -> (axum::http::StatusCode, axum::http::HeaderMap, serde_json::Value) {
    let request = axum::http::Request::post(path)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = served.rest(request).await;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    (status, headers, json)
}

async fn post_json(
    served: &crate::testing::Served,
    path: &str,
    body: &serde_json::Value,
) -> (axum::http::StatusCode, serde_json::Value) {
    let (status, _, json) = post_json_response(served, path, body).await;
    (status, json)
}

fn blind_output(label: &str) -> (String, cashu::Scalar, cashu::Point) {
    let secret = format!("rest-mint-secret-{label}");
    let mut bytes = [0_u8; 32];
    for (slot, byte) in bytes.iter_mut().zip(label.as_bytes().iter().cycle()) {
        *slot = byte.wrapping_add(31);
    }
    bytes[0] |= 1;
    let blinding = cashu::Scalar::from_bytes(&bytes).unwrap();
    let blinded = cashu::blind(secret.as_bytes(), &blinding).unwrap();
    (secret, blinding, blinded)
}

#[tokio::test]
async fn mint_quote_outbox_watch_settle_mint_dleq_and_swap_end_to_end() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();
    let public_key_eight =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["8"].as_str().unwrap()).unwrap();
    let public_key_two =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["2"].as_str().unwrap()).unwrap();

    let (status, quoted) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({
            "amount": 10,
            "unit": "sat",
            "description": "mint e2e",
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    let quote_id = quoted["quote"].as_str().unwrap().to_owned();
    assert!(features::mint::QuoteId::parse(&quote_id).is_ok(), "{quote_id}");
    assert_eq!(quoted["request"], "lnbcrt10n1p0fakep");
    assert_eq!(quoted["amount"], 10);
    assert_eq!(quoted["unit"], "sat");
    assert_eq!(quoted["method"], "bolt11");
    assert_eq!(quoted["amount_paid"], 0);
    assert_eq!(quoted["amount_issued"], 0);
    assert_eq!(quoted["state"], "UNPAID");
    let updated_initial = quoted["updated_at"].as_i64().unwrap();
    assert!(quoted["expiry"].as_i64().unwrap() > updated_initial);

    let (payment_hash, invoice_amount, invoice_memo) = lightning.last_invoice().unwrap();
    assert_eq!(invoice_amount, 10);
    assert_eq!(invoice_memo, "mint e2e");

    let (status, empty_description_quote) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({
            "amount": 4,
            "unit": "sat",
            "description": "",
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{empty_description_quote}");
    let (_, empty_amount, empty_memo) = lightning.last_invoice().unwrap();
    assert_eq!(empty_amount, 4);
    assert_eq!(empty_memo, "");

    let quote_path = format!("/v1/mint/quote/bolt11/{quote_id}");
    let (status, polled) = crate::serve::rest_keysets_tests::get_json(&served, &quote_path).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(polled, quoted);

    let (secret_eight, blinding_eight, blinded_eight) = blind_output("eight");
    let (secret_two, blinding_two, blinded_two) = blind_output("two");
    let outputs_payload = serde_json::json!([
        { "amount": 8, "id": keyset_id, "B_": blinded_eight.to_hex() },
        { "amount": 2, "id": keyset_id, "B_": blinded_two.to_hex() },
    ]);

    let (status, unpaid_error) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({ "quote": quote_id, "outputs": outputs_payload }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(unpaid_error["code"], 20001);

    let settle_index = lightning.settle(payment_hash);
    assert_eq!(settle_index, 1);
    let settled = served.settle_mint_invoices().await.unwrap();
    assert_eq!((settled.credited, settled.unmatched, settled.cursor), (1, 0, Some(1)));
    let repolled = served.settle_mint_invoices().await.unwrap();
    assert_eq!((repolled.credited, repolled.unmatched, repolled.cursor), (0, 0, None));

    let (status, paid_quote) =
        crate::serve::rest_keysets_tests::get_json(&served, &quote_path).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(paid_quote["state"], "PAID");
    assert_eq!(paid_quote["amount_paid"], 10);
    assert_eq!(paid_quote["amount_issued"], 0);
    let updated_paid = paid_quote["updated_at"].as_i64().unwrap();
    assert!(updated_paid > updated_initial);

    let (status, minted) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({ "quote": quote_id, "outputs": outputs_payload }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{minted}");
    let signatures = minted["signatures"].as_array().unwrap();
    assert_eq!(signatures.len(), 2);

    let unblind_and_verify = |signature_json: &serde_json::Value,
                              blinded: &cashu::Point,
                              blinding: &cashu::Scalar,
                              mint_public_key: &cashu::Point,
                              secret: &str| {
        let blinded_signature =
            cashu::Point::from_hex(signature_json["C_"].as_str().unwrap()).unwrap();
        let dleq = cashu::DleqProof {
            e: cashu::Scalar::from_hex(signature_json["dleq"]["e"].as_str().unwrap()).unwrap(),
            s: cashu::Scalar::from_hex(signature_json["dleq"]["s"].as_str().unwrap()).unwrap(),
        };
        cashu::verify_dleq_blind_signature(
            cashu::BlindSignature {
                mint_public_key,
                blinded_message: blinded,
                blinded_signature: &blinded_signature,
            },
            &dleq,
        )
        .unwrap();
        let unblinded = cashu::unblind(&blinded_signature, blinding, mint_public_key).unwrap();
        cashu::verify_dleq_proof(mint_public_key, secret.as_bytes(), &unblinded, blinding, &dleq)
            .unwrap();
        unblinded
    };

    let signature_eight = unblind_and_verify(
        &signatures[0],
        &blinded_eight,
        &blinding_eight,
        &public_key_eight,
        &secret_eight,
    );
    let signature_two = unblind_and_verify(
        &signatures[1],
        &blinded_two,
        &blinding_two,
        &public_key_two,
        &secret_two,
    );

    let (status, issued_quote) =
        crate::serve::rest_keysets_tests::get_json(&served, &quote_path).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(issued_quote["state"], "ISSUED");
    assert_eq!(issued_quote["amount_paid"], 10);
    assert_eq!(issued_quote["amount_issued"], 10);
    assert!(issued_quote["updated_at"].as_i64().unwrap() > updated_paid);

    let (_, _, extra_blinded) = blind_output("extra");
    let (status, already_issued) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": quote_id,
            "outputs": [{ "amount": 2, "id": keyset_id, "B_": extra_blinded.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(already_issued["code"], 20002);

    let (_, _, swapped_eight) = blind_output("swapped-eight");
    let (_, _, swapped_two) = blind_output("swapped-two");
    let (status, swapped) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [
                {
                    "amount": 8,
                    "id": keyset_id,
                    "secret": secret_eight,
                    "C": signature_eight.to_hex(),
                },
                {
                    "amount": 2,
                    "id": keyset_id,
                    "secret": secret_two,
                    "C": signature_two.to_hex(),
                },
            ],
            "outputs": [
                { "amount": 8, "id": keyset_id, "B_": swapped_eight.to_hex() },
                { "amount": 2, "id": keyset_id, "B_": swapped_two.to_hex() },
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{swapped}");
    assert_eq!(swapped["signatures"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn mint_routes_enforce_validation_errors_and_service_unavailable_on_lnd_failure() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::failing("lnd down"));
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, bad_unit) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 10, "unit": "usd" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(bad_unit["code"], 11013);

    let (status, bad_amount) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 0, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(bad_amount["code"], 11006);

    let oversized = "a".repeat(database::queries::mint_quotes::DESCRIPTION_LENGTH_MAX + 1);
    let (status, bad_description) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 10, "unit": "sat", "description": oversized }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        bad_description,
        serde_json::json!({ "detail": "description is too long", "code": 0 }),
        "{bad_description}"
    );

    let (status, nul_description) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 10, "unit": "sat", "description": "bad\0description" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        nul_description,
        serde_json::json!({ "detail": "description is invalid", "code": 0 }),
        "{nul_description}"
    );

    let malformed_json_request = axum::http::Request::post("/v1/mint/quote/bolt11")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from("{invalid"))
        .unwrap();
    let malformed_json_response = served.rest(malformed_json_request).await;
    assert_eq!(malformed_json_response.status(), axum::http::StatusCode::BAD_REQUEST);
    let malformed_json_bytes =
        axum::body::to_bytes(malformed_json_response.into_body(), usize::MAX).await.unwrap();
    let malformed_json: serde_json::Value = serde_json::from_slice(&malformed_json_bytes).unwrap();
    assert_eq!(
        malformed_json,
        serde_json::json!({ "detail": "request body is not valid JSON", "code": 0 })
    );

    let missing_content_type_request = axum::http::Request::post("/v1/mint/quote/bolt11")
        .body(axum::body::Body::from(r#"{"amount":10,"unit":"sat"}"#))
        .unwrap();
    let missing_content_type_response = served.rest(missing_content_type_request).await;
    assert_eq!(
        missing_content_type_response.status(),
        axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    let missing_content_type_bytes =
        axum::body::to_bytes(missing_content_type_response.into_body(), usize::MAX).await.unwrap();
    let missing_content_type: serde_json::Value =
        serde_json::from_slice(&missing_content_type_bytes).unwrap();
    assert_eq!(
        missing_content_type,
        serde_json::json!({ "detail": "content type must be application/json", "code": 0 })
    );

    let (status, unknown_poll) =
        crate::serve::rest_keysets_tests::get_json(&served, "/v1/mint/quote/bolt11/not-a-uuid")
            .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(unknown_poll["code"], 50000);

    let (status, headers, unavailable) = post_json_response(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 10, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::SERVICE_UNAVAILABLE, "{unavailable}");
    assert_eq!(headers.get(axum::http::header::RETRY_AFTER).unwrap(), "5");
    assert_eq!(
        unavailable,
        serde_json::json!({ "detail": "invoice was not created in time, try again", "code": 0 })
    );

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap();
    let (status, empty_outputs) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": "01950000-0000-7000-8000-000000000001",
            "outputs": [],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(empty_outputs["code"], 11005, "{empty_outputs}");

    let (status, bad_output_point) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": "01950000-0000-7000-8000-000000000001",
            "outputs": [{ "amount": 2, "id": keyset_id, "B_": "not-a-point" }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_output_point,
        serde_json::json!({ "detail": "invalid cryptographic point", "code": 10000 }),
        "{bad_output_point}"
    );
}

#[tokio::test]
async fn a_quote_is_refused_before_it_is_written_while_the_mint_quote_watch_is_full() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(lightning).await.unwrap();
    let look = served.look().await.unwrap();
    let count = async |table: &str| -> i64 {
        let query = format!("SELECT count(*) FROM {table}");
        look.query_one(&query, &[]).await.unwrap().get(0)
    };
    let mut held: Vec<_> = (0..crate::testing::STREAMS_PER_HUB_MAX.get())
        .map(|_| served.mint_quote_watch.reserve().unwrap())
        .collect();

    let body = serde_json::json!({ "amount": 10, "unit": "sat" });
    let (status, headers, refused) =
        post_json_response(&served, "/v1/mint/quote/bolt11", &body).await;
    assert_eq!(status, axum::http::StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(headers.get(axum::http::header::RETRY_AFTER).unwrap(), "5");
    assert_eq!(
        refused,
        serde_json::json!({ "detail": "invoice is not available, try again", "code": 0 }),
        "{refused}"
    );
    assert_eq!(count("mint_quotes").await, 0);
    assert_eq!(count("outbox").await, 0);

    drop(held.pop());
    let (status, quoted) = post_json(&served, "/v1/mint/quote/bolt11", &body).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    assert_eq!(count("mint_quotes").await, 1);
    drop(held);
}

#[tokio::test]
async fn a_quote_waits_for_an_invoice_that_takes_longer_than_a_watch_may_be_idle() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();
    let held = lightning.hold_invoices().await;

    let body = serde_json::json!({ "amount": 10, "unit": "sat" });
    let release = async {
        tokio::time::sleep(crate::testing::IDLE_MAX + std::time::Duration::from_secs(1)).await;
        drop(held);
    };
    let ((status, quoted), ()) =
        tokio::join!(post_json(&served, "/v1/mint/quote/bolt11", &body), release);
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    assert_eq!(quoted["state"], "UNPAID");
}

#[tokio::test]
async fn mint_quote_turns_paid_via_settlement_subscriber_and_watch_hub_without_cron() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
    let served = crate::testing::Served::start_with_settlement(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id = keys_body["keysets"][0]["id"].as_str().unwrap().to_owned();

    let (status, quoted) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 8, "unit": "sat", "description": "push e2e" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{quoted}");
    let quote_id_text = quoted["quote"].as_str().unwrap().to_owned();
    let quote_id = features::mint::QuoteId::parse(&quote_id_text).unwrap();
    let (payment_hash, _, _) = lightning.last_invoice().unwrap();

    let serialmint::watch::Opened::Watching { first, mut watcher } =
        served.watch_mint_quote(quote_id).await.unwrap()
    else {
        panic!("expected watching mint quote");
    };
    assert!(matches!(first, database::queries::mint_quotes::MintQuote::Unpaid(_)));

    let settled_at = tokio::time::Instant::now();
    assert_eq!(lightning.settle(payment_hash), 1);
    let next = tokio::time::timeout(std::time::Duration::from_secs(2), watcher.next())
        .await
        .unwrap()
        .unwrap();
    assert!(
        settled_at.elapsed() < serialmint::crons::SETTLE_MINT_INVOICES.interval().get(),
        "elapsed {:?}",
        settled_at.elapsed()
    );
    let database::queries::mint_quotes::MintQuote::Paid(paid) = next else {
        panic!("expected Paid quote from MintQuoteWatch, got {next:?}");
    };
    assert_eq!(paid.amount_paid().get(), 8);

    let quote_path = format!("/v1/mint/quote/bolt11/{quote_id_text}");
    let (status, paid_quote) =
        crate::serve::rest_keysets_tests::get_json(&served, &quote_path).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(paid_quote["state"], "PAID");
    assert_eq!(paid_quote["amount_paid"], 8);

    let (_, _, blinded_eight) = blind_output("push-eight");
    let (status, minted) = post_json(
        &served,
        "/v1/mint/bolt11",
        &serde_json::json!({
            "quote": quote_id_text,
            "outputs": [{ "amount": 8, "id": keyset_id, "B_": blinded_eight.to_hex() }],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{minted}");
    assert_eq!(minted["signatures"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_expired_invoice_request_does_not_create_a_late_invoice_after_lnd_recovers() {
    let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::failing("lnd down"));
    let served = crate::testing::Served::start_with_lightning(std::sync::Arc::clone(&lightning))
        .await
        .unwrap();
    let look = served.look().await.unwrap();
    let pool = served.database_pool();

    let features::mint::QuoteOutcome::Quoted { quote_id, .. } = database::within(
        database::Budget::of(1),
        features::mint::quote(&pool, database::queries::keysets::MintUnit::Sat, 10, None, None),
    )
    .await
    .unwrap() else {
        panic!("expected quote to be created");
    };

    let quote_path = format!("/v1/mint/quote/bolt11/{}", quote_id.to_hyphenated_string());
    let poll_request =
        axum::http::Request::get(&quote_path).body(axum::body::Body::empty()).unwrap();
    let poll_response = served.rest(poll_request).await;
    assert_eq!(poll_response.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(poll_response.headers().get(axum::http::header::RETRY_AFTER).unwrap(), "5");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(7);
    loop {
        let expired: i64 = look
            .query_one("SELECT count(*) FROM outbox WHERE expired_at IS NOT NULL", &[])
            .await
            .unwrap()
            .get(0);
        if expired == 1 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "invoice request outbox message did not expire within TTL"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    lightning.clear_failure();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    assert!(lightning.last_invoice().is_none());
    let poll_after = axum::http::Request::get(&quote_path).body(axum::body::Body::empty()).unwrap();
    let poll_after_response = served.rest(poll_after).await;
    assert_eq!(poll_after_response.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(poll_after_response.headers().get(axum::http::header::RETRY_AFTER).unwrap(), "5");

    let (status, fresh_quote) = post_json(
        &served,
        "/v1/mint/quote/bolt11",
        &serde_json::json!({ "amount": 10, "unit": "sat" }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{fresh_quote}");
    assert!(lightning.last_invoice().is_some());
}
