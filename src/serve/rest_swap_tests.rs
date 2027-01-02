const ADMIN_EMAIL: &str = "admin@example.com";
const OPERATOR_EMAIL: &str = "operator@example.com";

async fn post_json(
    served: &crate::testing::Served,
    path: &str,
    payload: &serde_json::Value,
) -> (axum::http::StatusCode, serde_json::Value) {
    let body = serde_json::to_vec(payload).unwrap();
    let request = axum::http::Request::post(path)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body))
        .unwrap();
    let response = served.rest(request).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    (status, json)
}

fn scalar_from(byte: u8) -> cashu::Scalar {
    cashu::Scalar::from_bytes(&[byte; cashu::SCALAR_BYTES]).unwrap()
}

fn mint_seed_proof(
    keyset_id: cashu::KeysetId,
    amount: u64,
    secret: &str,
    blinding_byte: u8,
) -> serde_json::Value {
    let seed = cashu::testing::seed();
    let unit = cashu::Unit::parse("sat").unwrap();
    let amount_non_zero = std::num::NonZeroU64::new(amount).unwrap();
    let secret_key = seed.derive_secret_key(unit, 0, amount_non_zero).unwrap();
    let blinding = scalar_from(blinding_byte);
    let blinded_message = cashu::blind(secret.as_bytes(), &blinding).unwrap();
    let blinded_signature = cashu::sign(&secret_key, &blinded_message);
    let signature =
        cashu::unblind(&blinded_signature, &blinding, &secret_key.public_key()).unwrap();
    serde_json::json!({
        "amount": amount,
        "id": keyset_id.to_hex(),
        "secret": secret,
        "C": signature.to_hex(),
        "witness": "{\"signatures\":[\"aa\"]}",
        "dleq": { "e": "00", "s": "00", "r": "00" },
    })
}

fn blinded_output(
    keyset_id: cashu::KeysetId,
    amount: u64,
    secret: &str,
    blinding_byte: u8,
) -> (serde_json::Value, cashu::Point, cashu::Scalar) {
    let blinding = scalar_from(blinding_byte);
    let blinded_message = cashu::blind(secret.as_bytes(), &blinding).unwrap();
    let json = serde_json::json!({
        "amount": amount,
        "id": keyset_id.to_hex(),
        "B_": blinded_message.to_hex(),
    });
    (json, blinded_message, blinding)
}

#[tokio::test]
async fn swap_checkstate_and_restore_follow_nut03_07_09_12() {
    let served = crate::testing::Served::start().await.unwrap();

    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id_hex = keys_body["keysets"][0]["id"].as_str().unwrap();
    let keyset_id = cashu::KeysetId::from_hex(keyset_id_hex).unwrap();
    let mint_public_key_four =
        cashu::Point::from_hex(keys_body["keysets"][0]["keys"]["4"].as_str().unwrap()).unwrap();

    let (status, empty_check) =
        post_json(&served, "/v1/checkstate", &serde_json::json!({ "Ys": [] })).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(empty_check, serde_json::json!({ "states": [] }));

    let (status, empty_restore) =
        post_json(&served, "/v1/restore", &serde_json::json!({ "outputs": [] })).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(empty_restore, serde_json::json!({ "outputs": [], "signatures": [] }));

    let (status, bad_check_point) =
        post_json(&served, "/v1/checkstate", &serde_json::json!({ "Ys": ["not-a-point"] })).await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_check_point,
        serde_json::json!({ "detail": "invalid cryptographic point", "code": 10001 }),
        "{bad_check_point}"
    );

    let (status, bad_restore_point) = post_json(
        &served,
        "/v1/restore",
        &serde_json::json!({ "outputs": [{ "B_": "not-a-point" }] }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_restore_point,
        serde_json::json!({ "detail": "invalid cryptographic point", "code": 10001 }),
        "{bad_restore_point}"
    );

    let input_secret = "rest-swap-secret-8";
    let input_hashed_secret = cashu::hash_to_curve(input_secret.as_bytes()).unwrap();
    let input_proof = mint_seed_proof(keyset_id, 8, input_secret, 10);

    let (status, before_state) = post_json(
        &served,
        "/v1/checkstate",
        &serde_json::json!({ "Ys": [input_hashed_secret.to_hex()] }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(
        before_state,
        serde_json::json!({
            "states": [{
                "Y": input_hashed_secret.to_hex(),
                "state": "UNSPENT",
                "witness": null,
            }]
        })
    );

    let (first_output_json, first_blinded, first_blinding) =
        blinded_output(keyset_id, 4, "rest-out-first", 11);
    let (second_output_json, second_blinded, second_blinding) =
        blinded_output(keyset_id, 4, "rest-out-second", 12);

    let (status, empty_inputs) =
        post_json(&served, "/v1/swap", &serde_json::json!({ "inputs": [], "outputs": [] })).await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(empty_inputs["code"], 11005, "{empty_inputs}");

    let mut empty_witness_proof = input_proof.clone();
    empty_witness_proof["witness"] = serde_json::json!("");
    let (status, empty_witness) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [empty_witness_proof],
            "outputs": [first_output_json],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        empty_witness,
        serde_json::json!({ "detail": "malformed spending condition witness", "code": 10001 })
    );

    let mut nul_secret_proof = input_proof.clone();
    nul_secret_proof["secret"] = serde_json::json!("short\0secret");
    let (status, nul_secret) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [nul_secret_proof],
            "outputs": [first_output_json, second_output_json],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        nul_secret,
        serde_json::json!({ "detail": "proof secret contains a NUL character", "code": 10001 })
    );

    let invalid_amount_output = serde_json::json!({
        "amount": 3,
        "id": keyset_id_hex,
        "B_": first_blinded.to_hex(),
    });
    let mut bad_input_point_proof = input_proof.clone();
    bad_input_point_proof["C"] = serde_json::json!("not-a-point");
    let (status, bad_input_point) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [bad_input_point_proof],
            "outputs": [invalid_amount_output],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_input_point,
        serde_json::json!({ "detail": "invalid cryptographic point", "code": 10001 }),
        "{bad_input_point}"
    );

    let bad_output_point_json = serde_json::json!({
        "amount": 4,
        "id": keyset_id_hex,
        "B_": "not-a-point",
    });
    let (status, bad_output_point) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [input_proof],
            "outputs": [bad_output_point_json],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_output_point,
        serde_json::json!({ "detail": "invalid cryptographic point", "code": 10001 }),
        "{bad_output_point}"
    );

    let (status, invalid_output_amount) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [input_proof],
            "outputs": [invalid_amount_output],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(invalid_output_amount["code"], 11006, "{invalid_output_amount}");

    let (status, duplicate_outputs) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [input_proof],
            "outputs": [first_output_json, first_output_json],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(duplicate_outputs["code"], 11008, "{duplicate_outputs}");

    let (status, swapped) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [input_proof],
            "outputs": [first_output_json, second_output_json],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{swapped}");
    let signatures = swapped["signatures"].as_array().unwrap();
    assert_eq!(signatures.len(), 2);

    let mut unblinded_first = None;
    let mut unblinded_second = None;
    for (index, (blinded_point, blinding)) in
        [(first_blinded, first_blinding), (second_blinded, second_blinding)].into_iter().enumerate()
    {
        let entry = &signatures[index];
        assert_eq!(entry["amount"], 4);
        assert_eq!(entry["id"], keyset_id_hex);
        let blinded_signature = cashu::Point::from_hex(entry["C_"].as_str().unwrap()).unwrap();
        let dleq = cashu::DleqProof {
            e: cashu::Scalar::from_hex(entry["dleq"]["e"].as_str().unwrap()).unwrap(),
            s: cashu::Scalar::from_hex(entry["dleq"]["s"].as_str().unwrap()).unwrap(),
        };
        cashu::verify_dleq_blind_signature(
            cashu::BlindSignature {
                mint_public_key: &mint_public_key_four,
                blinded_message: &blinded_point,
                blinded_signature: &blinded_signature,
            },
            &dleq,
        )
        .unwrap();
        let unblinded =
            cashu::unblind(&blinded_signature, &blinding, &mint_public_key_four).unwrap();
        if index == 0 {
            unblinded_first = Some(unblinded);
        } else {
            unblinded_second = Some(unblinded);
        }
    }

    let unspent_hashed_secret = cashu::hash_to_curve(b"rest-unspent").unwrap();
    let (status, after_state) = post_json(
        &served,
        "/v1/checkstate",
        &serde_json::json!({
            "Ys": [
                input_hashed_secret.to_hex(),
                unspent_hashed_secret.to_hex(),
                input_hashed_secret.to_hex(),
            ]
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(after_state["states"].as_array().unwrap().len(), 3);
    assert_eq!(after_state["states"][0]["state"], "SPENT");
    assert_eq!(after_state["states"][0]["witness"], "{\"signatures\":[\"aa\"]}");
    assert_eq!(after_state["states"][1]["state"], "UNSPENT");
    assert_eq!(after_state["states"][1]["witness"], serde_json::Value::Null);
    assert_eq!(after_state["states"][2]["state"], "SPENT");

    let (unknown_output_json, _, _) = blinded_output(keyset_id, 4, "rest-never-signed", 13);
    let placeholder_first = serde_json::json!({
        "amount": 0,
        "id": "placeholder",
        "B_": first_blinded.to_hex(),
    });
    let (status, restored) = post_json(
        &served,
        "/v1/restore",
        &serde_json::json!({
            "outputs": [
                placeholder_first,
                unknown_output_json,
                second_output_json,
                first_output_json,
            ],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{restored}");
    assert_eq!(
        restored["outputs"],
        serde_json::json!([first_output_json, second_output_json, first_output_json])
    );
    assert_eq!(
        restored["signatures"],
        serde_json::json!([signatures[0], signatures[1], signatures[0]])
    );

    let (retry_output_json, _, _) = blinded_output(keyset_id, 8, "rest-double-spend-out", 14);
    let (status, double_spent) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [input_proof],
            "outputs": [retry_output_json],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(double_spent["code"], 11001, "{double_spent}");

    let swapped_proof = serde_json::json!({
        "amount": 4,
        "id": keyset_id_hex,
        "secret": "rest-out-first",
        "C": unblinded_first.unwrap().to_hex(),
    });
    let (status, already_signed) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [swapped_proof],
            "outputs": [first_output_json],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(already_signed["code"], 11003, "{already_signed}");

    let (status, unbalanced) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [swapped_proof],
            "outputs": [retry_output_json],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(unbalanced["code"], 11005, "{unbalanced}");

    let mut admin =
        crate::serve::rest_keysets_tests::AdminClient::connect(served.admin_url.clone())
            .await
            .unwrap();
    let (first_token, _) = crate::serve::rest_keysets_tests::sign_in_and_change_password(
        &mut admin,
        &served,
        ADMIN_EMAIL,
    )
    .await;
    let (operator_token, operator_id) =
        crate::serve::rest_keysets_tests::sign_in_and_change_password(
            &mut admin,
            &served,
            OPERATOR_EMAIL,
        )
        .await;
    admin
        .grant_permission(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::GrantPermissionRequest {
                public_id: operator_id,
                method: "/serialmint.admin.v1.AdminService/RotateKeyset".to_owned(),
                expiry: Some(crate::proto::admin::grant_permission_request::Expiry::Never(())),
                proof: Some(crate::serve::rest_keysets_tests::password_proof(
                    crate::serve::rest_keysets_tests::NEW,
                )),
            },
            &first_token,
        ))
        .await
        .unwrap();
    let rotated = admin
        .rotate_keyset(crate::serve::rest_keysets_tests::with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: Some(crate::proto::admin::rotate_keyset_request::Unit::Sat(())),
                input_fee: Some(
                    crate::proto::admin::rotate_keyset_request::InputFee::PartsPerThousand(1000),
                ),
                expected_active_keyset_id: keyset_id_hex.to_owned(),
                proof: Some(crate::serve::rest_keysets_tests::password_proof(
                    crate::serve::rest_keysets_tests::NEW,
                )),
            },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    let fee_keyset_id = cashu::KeysetId::from_hex(&rotated.keyset_id).unwrap();

    let (inactive_target, _, _) = blinded_output(keyset_id, 4, "rest-inactive-target", 15);
    let (status, inactive_refused) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [swapped_proof],
            "outputs": [inactive_target],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(inactive_refused["code"], 12002, "{inactive_refused}");

    let (migrated_output, _, migrated_blinding) =
        blinded_output(fee_keyset_id, 4, "rest-migrated-four", 16);
    let second_swapped_proof = serde_json::json!({
        "amount": 4,
        "id": keyset_id_hex,
        "secret": "rest-out-second",
        "C": unblinded_second.unwrap().to_hex(),
    });
    let (status, migrated) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [second_swapped_proof],
            "outputs": [migrated_output],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{migrated}");

    let (status, fee_keys_body) =
        crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let fee_public_key_four =
        cashu::Point::from_hex(fee_keys_body["keysets"][0]["keys"]["4"].as_str().unwrap()).unwrap();
    let migrated_blinded_signature =
        cashu::Point::from_hex(migrated["signatures"][0]["C_"].as_str().unwrap()).unwrap();
    let migrated_signature =
        cashu::unblind(&migrated_blinded_signature, &migrated_blinding, &fee_public_key_four)
            .unwrap();
    let fee_proof = serde_json::json!({
        "amount": 4,
        "id": rotated.keyset_id,
        "secret": "rest-migrated-four",
        "C": migrated_signature.to_hex(),
    });

    let (missing_fee_output, _, _) = blinded_output(fee_keyset_id, 4, "rest-missing-fee", 17);
    let (status, missing_fee) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [fee_proof],
            "outputs": [missing_fee_output],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(missing_fee["code"], 11005, "{missing_fee}");

    let (fee_paid_two, _, _) = blinded_output(fee_keyset_id, 2, "rest-fee-paid-2", 18);
    let (fee_paid_one, _, _) = blinded_output(fee_keyset_id, 1, "rest-fee-paid-1", 19);
    let (status, fee_paid) = post_json(
        &served,
        "/v1/swap",
        &serde_json::json!({
            "inputs": [fee_proof],
            "outputs": [fee_paid_two, fee_paid_one],
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{fee_paid}");
    assert_eq!(fee_paid["signatures"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn swap_accepts_large_witness_payloads_past_default_body_limit_and_refuses_oversized() {
    const DEFAULT_BODY_MAX: usize = 64 * 1024;
    const CHECK_STATE_BODY_MAX: usize = 128 * 1024;
    const SWAP_BODY_MAX: usize = 512 * 1024;

    let served = crate::testing::Served::start().await.unwrap();
    let (status, keys_body) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keyset_id =
        cashu::KeysetId::from_hex(keys_body["keysets"][0]["id"].as_str().unwrap()).unwrap();

    let large_witness = "w".repeat(15_000);
    let mut inputs = Vec::with_capacity(6);
    for index in 0_u8..6 {
        let mut proof =
            mint_seed_proof(keyset_id, 1, &format!("large-body-secret-{index}"), 100 + index);
        proof["witness"] = serde_json::json!(large_witness);
        inputs.push(proof);
    }
    let (out_four, _, _) = blinded_output(keyset_id, 4, "large-body-out-4", 120);
    let (out_two, _, _) = blinded_output(keyset_id, 2, "large-body-out-2", 121);
    let payload = serde_json::json!({
        "inputs": inputs,
        "outputs": [out_four, out_two],
    });
    let encoded = serde_json::to_vec(&payload).unwrap();
    assert!(encoded.len() > DEFAULT_BODY_MAX, "expected >64KiB payload, got {}", encoded.len());
    assert!(encoded.len() < SWAP_BODY_MAX, "expected <512KiB payload, got {}", encoded.len());

    let (status, body) = post_json(&served, "/v1/swap", &payload).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert_eq!(body["signatures"].as_array().unwrap().len(), 2);

    let oversized = vec![b' '; SWAP_BODY_MAX + 1];
    let request = axum::http::Request::post("/v1/swap")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(oversized))
        .unwrap();
    let response = served.rest(request).await;
    assert_eq!(response.status(), axum::http::StatusCode::PAYLOAD_TOO_LARGE);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body, serde_json::json!({ "detail": "request body is too large" }));

    let past_default = vec![b' '; DEFAULT_BODY_MAX + 1];
    let restore_oversized = axum::http::Request::post("/v1/restore")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(past_default.clone()))
        .unwrap();
    let response = served.rest(restore_oversized).await;
    assert_eq!(response.status(), axum::http::StatusCode::PAYLOAD_TOO_LARGE, "/v1/restore");
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body, serde_json::json!({ "detail": "request body is too large" }), "/v1/restore");

    let check_state_ys: Vec<String> = (0..features::swap::CHECK_STATE_BATCH_MAX)
        .map(|index| {
            cashu::hash_to_curve(format!("body-limit-y-{index}").as_bytes()).unwrap().to_hex()
        })
        .collect();
    let check_state_payload = serde_json::json!({ "Ys": check_state_ys });
    let check_state_encoded = serde_json::to_vec(&check_state_payload).unwrap();
    assert!(
        check_state_encoded.len() > DEFAULT_BODY_MAX,
        "expected >64KiB checkstate payload, got {}",
        check_state_encoded.len()
    );
    assert!(
        check_state_encoded.len() <= CHECK_STATE_BODY_MAX,
        "expected <=128KiB checkstate payload, got {}",
        check_state_encoded.len()
    );
    let (status, body) = post_json(&served, "/v1/checkstate", &check_state_payload).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert_eq!(body["states"].as_array().unwrap().len(), features::swap::CHECK_STATE_BATCH_MAX);

    let past_check_state_limit = vec![b' '; CHECK_STATE_BODY_MAX + 1];
    let check_state_oversized = axum::http::Request::post("/v1/checkstate")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(past_check_state_limit))
        .unwrap();
    let response = served.rest(check_state_oversized).await;
    assert_eq!(response.status(), axum::http::StatusCode::PAYLOAD_TOO_LARGE, "/v1/checkstate");
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({ "detail": "request body is too large" }),
        "/v1/checkstate"
    );

    let wrong_method =
        axum::http::Request::get("/v1/swap").body(axum::body::Body::empty()).unwrap();
    let response = served.rest(wrong_method).await;
    assert_eq!(response.status(), axum::http::StatusCode::METHOD_NOT_ALLOWED);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body, serde_json::json!({ "detail": "the route doesn't take that method" }));

    let wrong_method_oversized =
        axum::http::Request::get("/v1/swap").body(axum::body::Body::from(past_default)).unwrap();
    let response = served.rest(wrong_method_oversized).await;
    assert_eq!(response.status(), axum::http::StatusCode::PAYLOAD_TOO_LARGE);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body, serde_json::json!({ "detail": "request body is too large" }));
}

#[tokio::test]
async fn oversized_batches_are_refused_with_their_direction_code_before_decoding() {
    const OVER_LIMIT: usize = features::keysets::ARRAY_LENGTH_MAX_USIZE + 1;
    const CHECK_STATE_OVER_LIMIT: usize = features::swap::CHECK_STATE_BATCH_MAX + 1;

    let served = crate::testing::Served::start().await.unwrap();
    let proof = serde_json::json!({ "amount": 0, "id": "", "secret": "", "C": "" });
    let output = serde_json::json!({ "amount": 0, "id": "", "B_": "" });
    let proofs = vec![proof.clone(); OVER_LIMIT];
    let outputs = vec![output.clone(); OVER_LIMIT];

    for (path, payload, code) in [
        ("/v1/swap", serde_json::json!({ "inputs": proofs, "outputs": [output] }), 11014),
        ("/v1/swap", serde_json::json!({ "inputs": [proof], "outputs": outputs }), 11015),
        ("/v1/checkstate", serde_json::json!({ "Ys": vec![""; CHECK_STATE_OVER_LIMIT] }), 11014),
        ("/v1/restore", serde_json::json!({ "outputs": outputs }), 11015),
        (
            "/v1/mint/bolt11",
            serde_json::json!({
                "quote": "01950000-0000-7000-8000-000000000001",
                "outputs": outputs,
            }),
            11015,
        ),
    ] {
        let (status, body) = post_json(&served, path, &payload).await;
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{path}: {body}");
        assert_eq!(body["code"], code, "{path}: {body}");
    }
}
