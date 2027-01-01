use seal::Open as _;

const EMAIL: &str = "admin@example.com";
const OPERATOR: &str = "operator@example.com";
pub(crate) const NEW: &str = "correct horse battery staple";

const NO_FACTOR_TO_SIGN_IN: Option<crate::proto::admin::sign_in_request::SecondFactor> =
    Some(crate::proto::admin::sign_in_request::SecondFactor::None(()));
const NO_FACTOR_TO_CHANGE: Option<crate::proto::admin::change_password_request::SecondFactor> =
    Some(crate::proto::admin::change_password_request::SecondFactor::None(()));
const NO_FACTOR_TO_STEP_UP: Option<crate::proto::admin::password_proof::SecondFactor> =
    Some(crate::proto::admin::password_proof::SecondFactor::None(()));

pub(crate) type AdminClient =
    crate::proto::admin::admin_service_client::AdminServiceClient<tonic::transport::Channel>;

async fn create_admin(served: &crate::testing::Served, email: &str) -> String {
    let (database, _close) = database_runtime::Database::build_with_budgeting(
        served.test_database.database_url(),
        crate::databases::COMMAND,
        database::Budgeting::WhenScoped,
    );
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
    let email = features::admins::Email::try_from(email.to_owned()).unwrap();
    let pool = database.pool();
    let features::admins::PrepareOutcome::Prepared(prepared) =
        features::admins::prepare(&pool, &hasher, &cipher, &indexes, &email).await.unwrap()
    else {
        panic!("email already taken");
    };
    let password = prepared.password().expose().to_owned();
    let host =
        database::queries::admin_users::Host::try_from("serialmint-7d9f8b6c4-x2k8q".to_owned())
            .unwrap();
    let created = features::admins::create(&pool, prepared, &host).await.unwrap();
    assert!(matches!(created, features::admins::CreateOutcome::Created(_)));
    password
}

pub(crate) fn with_token<T>(message: T, token: &str) -> tonic::Request<T> {
    let mut request = tonic::Request::new(message);
    let value = format!("{}{token}", handlers::grpc::admin::BEARER).parse().unwrap();
    request.metadata_mut().insert("authorization", value);
    request
}

pub(crate) fn password_proof(password: &str) -> crate::proto::admin::StepUpProof {
    crate::proto::admin::StepUpProof {
        by: Some(crate::proto::admin::step_up_proof::By::Password(
            crate::proto::admin::PasswordProof {
                password: password.to_owned(),
                second_factor: NO_FACTOR_TO_STEP_UP,
            },
        )),
    }
}

pub(crate) async fn sign_in_and_change_password(
    client: &mut AdminClient,
    served: &crate::testing::Served,
    email: &str,
) -> (String, String) {
    let issued = create_admin(served, email).await;
    let signed_in = client
        .sign_in(crate::proto::admin::SignInRequest {
            email: email.to_owned(),
            password: issued.clone(),
            second_factor: NO_FACTOR_TO_SIGN_IN,
        })
        .await
        .unwrap()
        .into_inner();
    client
        .change_password(with_token(
            crate::proto::admin::ChangePasswordRequest {
                current_password: issued,
                new_password: NEW.to_owned(),
                second_factor: NO_FACTOR_TO_CHANGE,
            },
            &signed_in.session_token,
        ))
        .await
        .unwrap();
    let public_id = client
        .who_am_i(with_token(crate::proto::admin::WhoAmIRequest {}, &signed_in.session_token))
        .await
        .unwrap()
        .into_inner()
        .public_id;
    (signed_in.session_token, public_id)
}

pub(crate) async fn get_json(
    served: &crate::testing::Served,
    path: &str,
) -> (axum::http::StatusCode, serde_json::Value) {
    let request = axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap();
    let response = served.rest(request).await;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    (status, json)
}

#[tokio::test]
async fn info_keys_keysets_and_rotate_keyset_follow_nut01_02_06() {
    let served = crate::testing::Served::start().await.unwrap();

    let (status, info) = get_json(&served, "/v1/info").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(info["name"], "serialmint");
    assert_eq!(info["version"], format!("serialmint/{}", env!("CARGO_PKG_VERSION")));
    assert_eq!(info["max_array_length"], 100);
    assert_eq!(
        info["nuts"],
        serde_json::json!({
            "4": {
                "methods": [{
                    "method": "bolt11",
                    "unit": "sat",
                    "min_amount": features::mint::AMOUNT_MIN,
                    "max_amount": features::mint::AMOUNT_MAX,
                    "options": { "description": true },
                }],
                "disabled": false,
            },
            "5": {
                "methods": [{
                    "method": "bolt11",
                    "unit": "sat",
                    "min_amount": features::melt::AMOUNT_MIN,
                    "max_amount": features::melt::AMOUNT_MAX,
                    "options": { "amountless": true },
                }],
                "disabled": false,
            },
            "7": { "supported": true },
            "8": { "supported": true },
            "9": { "supported": true },
            "10": { "supported": true },
            "11": { "supported": true },
            "12": { "supported": true },
            "14": { "supported": true },
            "15": { "methods": [{ "method": "bolt11", "unit": "sat" }] },
            "17": {
                "supported": [{
                    "method": "bolt11",
                    "unit": "sat",
                    "commands": [
                        "bolt11_mint_quote",
                        "bolt11_melt_quote",
                        "proof_state",
                    ],
                }],
            },
            "19": {
                "ttl": null,
                "cached_endpoints": [
                    { "method": "POST", "path": "/v1/mint/bolt11" },
                    { "method": "POST", "path": "/v1/melt/bolt11" },
                    { "method": "POST", "path": "/v1/swap" },
                ],
            },
            "20": { "supported": true },
        })
    );
    let expected_public_key = features::keysets::MintKeys::new(cashu::testing::seed())
        .unwrap()
        .mint_public_key()
        .to_hex();
    let public_key_hex = info["pubkey"].as_str().unwrap();
    assert_eq!(public_key_hex, expected_public_key);
    let parsed_public_key = cashu::Point::from_hex(public_key_hex).unwrap();
    assert_eq!(parsed_public_key.to_hex(), public_key_hex);

    let (status, keys_response) = get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let keysets = keys_response["keysets"].as_array().unwrap();
    assert_eq!(keysets.len(), 1);
    let initial_id = keysets[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(keysets[0]["unit"], "sat");
    assert_eq!(keysets[0]["active"], true);
    assert_eq!(keysets[0]["input_fee_ppk"], 0);
    let keys_map = keysets[0]["keys"].as_object().unwrap();
    assert_eq!(keys_map.len(), features::keysets::DENOMINATION_COUNT);

    let mut parsed_keys = std::collections::BTreeMap::new();
    for (amount_text, point_value) in keys_map {
        let amount: std::num::NonZeroU64 = amount_text.parse().unwrap();
        let point = cashu::Point::from_hex(point_value.as_str().unwrap()).unwrap();
        parsed_keys.insert(amount, point);
    }
    let parsed_keys = cashu::KeysetKeys::new(parsed_keys).unwrap();
    let derived_id =
        cashu::KeysetId::derive_v2(&parsed_keys, cashu::Unit::parse("sat").unwrap(), 0, None);
    assert_eq!(derived_id.to_hex(), initial_id);

    let (status, by_id) = get_json(&served, &format!("/v1/keys/{initial_id}")).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(by_id, keys_response);

    let short_v2_path = format!("/v1/keys/{}", &initial_id[..16]);
    for missing_path in [
        "/v1/keys/not-a-keyset-id",
        "/v1/keys/%ff",
        short_v2_path.as_str(),
        "/v1/keys/0000000000000000",
        "/v1/keys/010000000000000000000000000000000000000000000000000000000000000000",
    ] {
        let (status, error) = get_json(&served, missing_path).await;
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{missing_path}");
        assert_eq!(error["code"], 12001, "{missing_path}: {error}");
        assert_eq!(error["detail"], "keyset is not known", "{missing_path}: {error}");
    }

    let mut admin = AdminClient::connect(served.admin_url.clone()).await.unwrap();
    let sat_unit = Some(crate::proto::admin::rotate_keyset_request::Unit::Sat(()));
    let fee_100 = Some(crate::proto::admin::rotate_keyset_request::InputFee::PartsPerThousand(100));
    let unauthenticated = admin
        .rotate_keyset(crate::proto::admin::RotateKeysetRequest {
            unit: sat_unit,
            input_fee: fee_100,
            expected_active_keyset_id: initial_id.clone(),
            proof: Some(password_proof(NEW)),
        })
        .await
        .err()
        .unwrap();
    assert_eq!(unauthenticated.code(), tonic::Code::Unauthenticated);

    let (first_token, _) = sign_in_and_change_password(&mut admin, &served, EMAIL).await;
    let (operator_token, operator_id) =
        sign_in_and_change_password(&mut admin, &served, OPERATOR).await;

    let forbidden = admin
        .rotate_keyset(with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: sat_unit,
                input_fee: fee_100,
                expected_active_keyset_id: initial_id.clone(),
                proof: Some(password_proof(NEW)),
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(forbidden.code(), tonic::Code::PermissionDenied);

    admin
        .grant_permission(with_token(
            crate::proto::admin::GrantPermissionRequest {
                public_id: operator_id,
                method: "/serialmint.admin.v1.AdminService/RotateKeyset".to_owned(),
                expiry: Some(crate::proto::admin::grant_permission_request::Expiry::Never(())),
                proof: Some(password_proof(NEW)),
            },
            &first_token,
        ))
        .await
        .unwrap();

    let missing_unit = admin
        .rotate_keyset(with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: None,
                input_fee: fee_100,
                expected_active_keyset_id: initial_id.clone(),
                proof: Some(password_proof(NEW)),
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(missing_unit.code(), tonic::Code::InvalidArgument);

    let missing_fee = admin
        .rotate_keyset(with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: sat_unit,
                input_fee: None,
                expected_active_keyset_id: initial_id.clone(),
                proof: Some(password_proof(NEW)),
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(missing_fee.code(), tonic::Code::InvalidArgument);

    let zero_in_positive_arm = admin
        .rotate_keyset(with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: sat_unit,
                input_fee: Some(
                    crate::proto::admin::rotate_keyset_request::InputFee::PartsPerThousand(0),
                ),
                expected_active_keyset_id: initial_id.clone(),
                proof: Some(password_proof(NEW)),
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(zero_in_positive_arm.code(), tonic::Code::InvalidArgument);

    let bad_fee = admin
        .rotate_keyset(with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: sat_unit,
                input_fee: Some(
                    crate::proto::admin::rotate_keyset_request::InputFee::PartsPerThousand(
                        database::queries::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX + 1,
                    ),
                ),
                expected_active_keyset_id: initial_id.clone(),
                proof: Some(password_proof(NEW)),
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(bad_fee.code(), tonic::Code::InvalidArgument);

    let missing_expected_id = admin
        .rotate_keyset(with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: sat_unit,
                input_fee: fee_100,
                expected_active_keyset_id: String::new(),
                proof: Some(password_proof(NEW)),
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(missing_expected_id.code(), tonic::Code::InvalidArgument);

    let v1_expected_id = admin
        .rotate_keyset(with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: sat_unit,
                input_fee: fee_100,
                expected_active_keyset_id: "0000000000000000".to_owned(),
                proof: Some(password_proof(NEW)),
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(v1_expected_id.code(), tonic::Code::InvalidArgument);

    let missing_proof = admin
        .rotate_keyset(with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: sat_unit,
                input_fee: fee_100,
                expected_active_keyset_id: initial_id.clone(),
                proof: None,
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(missing_proof.code(), tonic::Code::InvalidArgument);

    let rotated = admin
        .rotate_keyset(with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: sat_unit,
                input_fee: fee_100,
                expected_active_keyset_id: initial_id.clone(),
                proof: Some(password_proof(NEW)),
            },
            &operator_token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert!(rotated.unit == Some(crate::proto::admin::rotate_keyset_response::Unit::Sat(())));
    assert_eq!(rotated.derivation_index, 1);
    assert_eq!(rotated.input_fee_parts_per_thousand, 100);
    assert_ne!(rotated.keyset_id, initial_id);

    let stale_retry = admin
        .rotate_keyset(with_token(
            crate::proto::admin::RotateKeysetRequest {
                unit: sat_unit,
                input_fee: Some(crate::proto::admin::rotate_keyset_request::InputFee::Zero(())),
                expected_active_keyset_id: initial_id.clone(),
                proof: Some(password_proof(NEW)),
            },
            &operator_token,
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(stale_retry.code(), tonic::Code::FailedPrecondition);

    let (client, connection) =
        tokio_postgres::connect(served.test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let log_row = client
        .query_one(
            "SELECT body FROM admin_logs
             WHERE method = '/serialmint.admin.v1.AdminService/RotateKeyset'
               AND body IS NOT NULL
             ORDER BY id DESC LIMIT 1",
            &[],
        )
        .await
        .unwrap();
    let sealed_request: Vec<u8> = log_row.get(0);
    let cipher = seal::testing::cipher();
    let opened: Vec<u8> = cipher
        .open(&database::types::SealedBytea::<seal::AdminLog>::try_from(sealed_request).unwrap())
        .unwrap();
    let logged_text = String::from_utf8_lossy(&opened);
    assert!(!logged_text.contains(NEW), "rotate_keyset audit log leaked password");

    let (status, active_after) = get_json(&served, "/v1/keys").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let active_list = active_after["keysets"].as_array().unwrap();
    assert_eq!(active_list.len(), 1);
    assert_eq!(active_list[0]["id"], rotated.keyset_id);
    assert_eq!(active_list[0]["active"], true);
    assert_eq!(active_list[0]["input_fee_ppk"], 100);

    let (status, all_keysets) = get_json(&served, "/v1/keysets").await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(
        all_keysets,
        serde_json::json!({
            "keysets": [
                { "id": initial_id, "unit": "sat", "active": false, "input_fee_ppk": 0 },
                { "id": rotated.keyset_id, "unit": "sat", "active": true, "input_fee_ppk": 100 }
            ]
        })
    );

    let (status, old_keys) = get_json(&served, &format!("/v1/keys/{initial_id}")).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(old_keys["keysets"][0]["id"], initial_id);
    assert_eq!(old_keys["keysets"][0]["active"], false);
    assert_eq!(
        old_keys["keysets"][0]["keys"].as_object().unwrap().len(),
        features::keysets::DENOMINATION_COUNT
    );
}
