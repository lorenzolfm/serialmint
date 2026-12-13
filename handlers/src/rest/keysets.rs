pub(crate) fn routes() -> crate::rest::budgeted::BudgetedRouter<crate::state::AppState> {
    let info = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(0),
        axum::Router::new().route("/v1/info", axum::routing::get(get_info)),
    );
    let queries = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(1),
        axum::Router::new()
            .route("/v1/keys", axum::routing::get(get_active_keys))
            .route("/v1/keys/{keyset_id}", axum::routing::get(get_keys_by_id))
            .route("/v1/keysets", axum::routing::get(get_keysets)),
    );
    info.merge(queries)
}

#[derive(serde::Serialize)]
struct KeysetKeysResponse {
    id: String,
    unit: String,
    active: bool,
    #[serde(rename = "input_fee_ppk")]
    input_fee_parts_per_thousand: u32,
    keys: std::collections::BTreeMap<u64, String>,
}

#[derive(serde::Serialize)]
struct GetKeysResponse {
    keysets: Vec<KeysetKeysResponse>,
}

#[derive(serde::Serialize)]
struct KeysetMetadataResponse {
    id: String,
    unit: String,
    active: bool,
    #[serde(rename = "input_fee_ppk")]
    input_fee_parts_per_thousand: u32,
}

#[derive(serde::Serialize)]
struct GetKeysetsResponse {
    keysets: Vec<KeysetMetadataResponse>,
}

#[derive(serde::Serialize)]
struct GetInfoResponse {
    name: &'static str,
    #[serde(rename = "pubkey")]
    public_key: String,
    version: String,
    max_array_length: u32,
    nuts: std::collections::BTreeMap<&'static str, serde_json::Value>,
}

fn format_active_keyset_with_keys(
    entry: &features::keysets::ActiveKeysetWithKeys,
) -> KeysetKeysResponse {
    let keys = entry.keys.public_keys().map(|(amount, point)| (amount, point.to_hex())).collect();
    KeysetKeysResponse {
        id: entry.keyset.keyset_id().to_hex(),
        unit: entry.keyset.unit().to_string(),
        active: true,
        input_fee_parts_per_thousand: entry.keyset.input_fee_parts_per_thousand().get(),
        keys,
    }
}

fn format_keyset_with_keys(entry: &features::keysets::KeysetWithKeys) -> KeysetKeysResponse {
    let keys = entry.keys.public_keys().map(|(amount, point)| (amount, point.to_hex())).collect();
    KeysetKeysResponse {
        id: entry.keyset.keyset_id().to_hex(),
        unit: entry.keyset.unit().to_string(),
        active: entry.keyset.is_active(),
        input_fee_parts_per_thousand: entry.keyset.input_fee_parts_per_thousand().get(),
        keys,
    }
}

fn keys_error_refusal(error: &features::keysets::KeysError) -> crate::rest::cashu::CashuRefusal {
    match error {
        features::keysets::KeysError::Database(database_error) => {
            crate::rest::cashu::CashuRefusal::database(database_error)
        },
        features::keysets::KeysError::Derivation(derivation_error) => {
            tracing::error!(error = %derivation_error, "keyset derivation failed");
            crate::rest::cashu::CashuRefusal::internal()
        },
    }
}

async fn get_active_keys(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
) -> Result<axum::Json<GetKeysResponse>, crate::rest::cashu::CashuRefusal> {
    let features::keysets::ActiveKeysOutcome::Found(keysets) =
        features::keysets::active_keys(&state.database, &state.mint_keys)
            .await
            .map_err(|error| keys_error_refusal(&error))?;
    let response = keysets.iter().map(format_active_keyset_with_keys).collect();
    Ok(axum::Json(GetKeysResponse { keysets: response }))
}

async fn get_keys_by_id(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    path: Result<axum::extract::Path<String>, axum::extract::rejection::PathRejection>,
) -> Result<axum::Json<GetKeysResponse>, crate::rest::cashu::CashuRefusal> {
    let Ok(axum::extract::Path(raw_keyset_id)) = path else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownKeyset,
        ));
    };
    let Ok(keyset_id) = cashu::KeysetId::from_hex(&raw_keyset_id) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownKeyset,
        ));
    };
    match features::keysets::keys_by_id(&state.database, &state.mint_keys, keyset_id)
        .await
        .map_err(|error| keys_error_refusal(&error))?
    {
        features::keysets::KeysByIdOutcome::Found(entry) => {
            Ok(axum::Json(GetKeysResponse { keysets: vec![format_keyset_with_keys(&entry)] }))
        },
        features::keysets::KeysByIdOutcome::NotFound => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::UnknownKeyset,
            ))
        },
    }
}

async fn get_keysets(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
) -> Result<axum::Json<GetKeysetsResponse>, crate::rest::cashu::CashuRefusal> {
    let features::keysets::ListOutcome::Listed(rows) = features::keysets::list(&state.database)
        .await
        .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?;
    let keysets = rows
        .into_iter()
        .map(|row| KeysetMetadataResponse {
            id: row.keyset_id().to_hex(),
            unit: row.unit().to_string(),
            active: row.is_active(),
            input_fee_parts_per_thousand: row.input_fee_parts_per_thousand().get(),
        })
        .collect();
    Ok(axum::Json(GetKeysetsResponse { keysets }))
}

async fn get_info(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
) -> axum::Json<GetInfoResponse> {
    let supported = serde_json::json!({ "supported": true });
    let nut04 = serde_json::json!({
        "methods": [{
            "method": "bolt11",
            "unit": "sat",
            "min_amount": features::mint::AMOUNT_MIN,
            "max_amount": features::mint::AMOUNT_MAX,
            "options": {
                "description": true,
            },
        }],
        "disabled": false,
    });
    let nut05 = serde_json::json!({
        "methods": [{
            "method": "bolt11",
            "unit": "sat",
            "min_amount": features::melt::AMOUNT_MIN,
            "max_amount": features::melt::AMOUNT_MAX,
            "options": {
                "amountless": false,
            },
        }],
        "disabled": false,
    });
    let nut17 = serde_json::json!({
        "supported": [{
            "method": "bolt11",
            "unit": "sat",
            "commands": [
                "bolt11_mint_quote",
                "bolt11_melt_quote",
                "proof_state",
            ],
        }],
    });
    let nut19 = serde_json::json!({
        "ttl": null,
        "cached_endpoints": [
            { "method": "POST", "path": "/v1/mint/bolt11" },
            { "method": "POST", "path": "/v1/melt/bolt11" },
            { "method": "POST", "path": "/v1/swap" },
        ],
    });
    let nuts = std::collections::BTreeMap::from([
        ("4", nut04),
        ("5", nut05),
        ("7", supported.clone()),
        ("8", supported.clone()),
        ("9", supported.clone()),
        ("10", supported.clone()),
        ("11", supported.clone()),
        ("12", supported.clone()),
        ("14", supported.clone()),
        ("17", nut17),
        ("19", nut19),
        ("20", supported),
    ]);
    axum::Json(GetInfoResponse {
        name: features::SERVICE_NAME,
        public_key: state.mint_keys.mint_public_key().to_hex(),
        version: format!("{}/{}", features::SERVICE_NAME, state.mint_version),
        max_array_length: features::keysets::ARRAY_LENGTH_MAX,
        nuts,
    })
}
