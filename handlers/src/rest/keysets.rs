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
struct ContactResponse {
    method: String,
    info: String,
}

#[derive(serde::Serialize)]
struct GetInfoResponse {
    name: String,
    #[serde(rename = "pubkey")]
    public_key: String,
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description_long: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    contact: Option<Vec<ContactResponse>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    motd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    urls: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tos_url: Option<String>,
    #[serde(rename = "time")]
    unix_seconds: u64,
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
    let features::keysets::ListOutcome::Listed(rows) =
        features::keysets::list(&state.database, &state.mint_keys)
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
    let controls = state.operational_controls.snapshot();
    let supported = serde_json::json!({ "supported": true });
    let nut04 = serde_json::json!({
        "methods": [{
            "method": "bolt11",
            "unit": "sat",
            "min_amount": state.mint_limits.min_amount(),
            "max_amount": state.mint_limits.max_amount(),
            "options": {
                "description": true,
            },
        }],
        "disabled": controls.mint_disabled,
    });
    let nut05 = serde_json::json!({
        "methods": [{
            "method": "bolt11",
            "unit": "sat",
            "min_amount": state.melt_limits.min_amount(),
            "max_amount": state.melt_limits.max_amount(),
            "options": {
                "amountless": true,
            },
        }],
        "disabled": controls.melt_disabled,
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
    let operator = &*state.operator_info;
    axum::Json(GetInfoResponse {
        name: operator.mint_name().to_owned(),
        public_key: state.mint_keys.mint_public_key().to_hex(),
        version: format!("{}/{}", features::SERVICE_NAME, state.mint_version),
        description: operator
            .description
            .as_ref()
            .map(|description| description.as_str().to_owned()),
        description_long: operator
            .description_long
            .as_ref()
            .map(|description_long| description_long.as_str().to_owned()),
        contact: operator.contact.as_ref().map(|contacts| {
            contacts
                .iter()
                .map(|contact| ContactResponse {
                    method: contact.method().to_owned(),
                    info: contact.info().to_owned(),
                })
                .collect()
        }),
        motd: controls
            .motd
            .as_ref()
            .or(operator.motd.as_ref())
            .map(|motd| motd.as_str().to_owned()),
        icon_url: operator.icon_url.as_ref().map(|icon_url| icon_url.as_str().to_owned()),
        urls: operator
            .urls
            .as_ref()
            .map(|urls| urls.iter().map(|url| url.as_str().to_owned()).collect()),
        tos_url: operator.tos_url.as_ref().map(|tos_url| tos_url.as_str().to_owned()),
        unix_seconds: (state.unix_seconds_now)(),
        max_array_length: features::keysets::ARRAY_LENGTH_MAX,
        nuts,
    })
}

#[cfg(test)]
mod tests {
    use tower::ServiceExt as _;

    const UNIX_SECONDS: u64 = 1_765_584_000;

    async fn info(operator_info: features::info::OperatorInfo) -> serde_json::Value {
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::testing::pool(
            "postgres://serialmint@127.0.0.1:1/serialmint",
            std::num::NonZeroU16::MIN,
            wait,
        )
        .unwrap();
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let state = crate::state::AppState {
            database,
            cipher: std::sync::Arc::new(seal::testing::cipher()),
            indexes: std::sync::Arc::new(blind_index::testing::indexes()),
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info: std::sync::Arc::new(operator_info),
            operational_controls: features::operational_controls::ControlsCache::default(),
            mint_limits: features::mint::MintLimits::default(),
            melt_limits: features::melt::MeltLimits::default(),
            unix_seconds_now: || UNIX_SECONDS,
            mint_quote_watch: features::watch::Hub::stopped(),
            melt_quote_watch: features::watch::Hub::stopped(),
            proof_state_watch: features::watch::Hub::stopped(),
            lightning_node_info: crate::state::test_node_info(),
            trusted_proxies: std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        };
        let request = axum::http::Request::get("/v1/info").body(axum::body::Body::empty()).unwrap();
        let response = crate::rest::router(state, draining).oneshot(request).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn keys(info: &serde_json::Value) -> std::collections::BTreeSet<&str> {
        info.as_object().unwrap().keys().map(String::as_str).collect()
    }

    #[tokio::test]
    async fn info_without_operator_settings_adds_only_the_time() {
        let info = info(features::info::OperatorInfo::default()).await;

        assert_eq!(
            keys(&info),
            std::collections::BTreeSet::from([
                "name",
                "pubkey",
                "version",
                "time",
                "max_array_length",
                "nuts",
            ])
        );
        assert_eq!(info["name"], features::SERVICE_NAME);
        assert_eq!(
            info["version"],
            format!("{}/{}", features::SERVICE_NAME, env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(info["time"], UNIX_SECONDS);
    }

    #[tokio::test]
    async fn info_with_every_operator_setting_shows_them_in_nut06_shape() {
        let operator_info = features::info::OperatorInfo {
            name: Some("Example Mint".parse().unwrap()),
            description: Some("A Cashu mint".parse().unwrap()),
            description_long: Some(
                "A Cashu mint, on Lightning, for sats\nSecond line".parse().unwrap(),
            ),
            contact: Some("email:operator@example.com,nostr:npub1operator".parse().unwrap()),
            motd: Some("Maintenance at noon\nBack at 13:00 UTC".parse().unwrap()),
            icon_url: Some("https://mint.example.com/icon.svg".parse().unwrap()),
            urls: Some("https://mint.example.com,http://mintxyz.onion".parse().unwrap()),
            tos_url: Some("https://mint.example.com/tos".parse().unwrap()),
        };
        let info = info(operator_info).await;

        assert_eq!(
            keys(&info),
            std::collections::BTreeSet::from([
                "name",
                "pubkey",
                "version",
                "description",
                "description_long",
                "contact",
                "motd",
                "icon_url",
                "urls",
                "tos_url",
                "time",
                "max_array_length",
                "nuts",
            ])
        );
        assert_eq!(info["name"], "Example Mint");
        assert_eq!(
            info["version"],
            format!("{}/{}", features::SERVICE_NAME, env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(info["description"], "A Cashu mint");
        assert_eq!(info["description_long"], "A Cashu mint, on Lightning, for sats\nSecond line");
        assert_eq!(
            info["contact"],
            serde_json::json!([
                { "method": "email", "info": "operator@example.com" },
                { "method": "nostr", "info": "npub1operator" },
            ])
        );
        assert_eq!(info["motd"], "Maintenance at noon\nBack at 13:00 UTC");
        assert_eq!(info["icon_url"], "https://mint.example.com/icon.svg");
        assert_eq!(
            info["urls"],
            serde_json::json!(["https://mint.example.com", "http://mintxyz.onion"])
        );
        assert_eq!(info["tos_url"], "https://mint.example.com/tos");
        assert_eq!(info["time"], UNIX_SECONDS);
    }

    #[tokio::test]
    async fn info_reflects_runtime_controls_motd_override_and_configured_limits() {
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::testing::pool(
            "postgres://serialmint@127.0.0.1:1/serialmint",
            std::num::NonZeroU16::MIN,
            wait,
        )
        .unwrap();
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let controls = features::operational_controls::ControlsCache::default();
        let operator_info = features::info::OperatorInfo {
            motd: Some("Startup MOTD".parse().unwrap()),
            ..Default::default()
        };
        let mint_limits =
            features::mint::MintLimits::new(10, 50_000, std::time::Duration::from_secs(300))
                .unwrap();
        let melt_limits =
            features::melt::MeltLimits::new(20, 25_000, std::time::Duration::from_secs(180), 5, 50)
                .unwrap();
        let state = crate::state::AppState {
            database,
            cipher: std::sync::Arc::new(seal::testing::cipher()),
            indexes: std::sync::Arc::new(blind_index::testing::indexes()),
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info: std::sync::Arc::new(operator_info),
            operational_controls: controls.clone(),
            mint_limits,
            melt_limits,
            unix_seconds_now: || UNIX_SECONDS,
            mint_quote_watch: features::watch::Hub::stopped(),
            melt_quote_watch: features::watch::Hub::stopped(),
            proof_state_watch: features::watch::Hub::stopped(),
            lightning_node_info: crate::state::test_node_info(),
            trusted_proxies: std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        };
        let router = crate::rest::router(state, draining);
        let fetch = || {
            let router = router.clone();
            async move {
                let request =
                    axum::http::Request::get("/v1/info").body(axum::body::Body::empty()).unwrap();
                let response = router.oneshot(request).await.unwrap();
                assert_eq!(response.status(), axum::http::StatusCode::OK);
                let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
                serde_json::from_slice::<serde_json::Value>(&body).unwrap()
            }
        };

        let initial = fetch().await;
        assert_eq!(initial["motd"], "Startup MOTD");
        assert_eq!(initial["nuts"]["4"]["disabled"], false);
        assert_eq!(initial["nuts"]["5"]["disabled"], false);
        assert_eq!(initial["nuts"]["4"]["methods"][0]["min_amount"], 10);
        assert_eq!(initial["nuts"]["4"]["methods"][0]["max_amount"], 50_000);
        assert_eq!(initial["nuts"]["5"]["methods"][0]["min_amount"], 20);
        assert_eq!(initial["nuts"]["5"]["methods"][0]["max_amount"], 25_000);

        controls.update(features::operational_controls::VersionedSnapshot {
            state_version: 1,
            snapshot: features::operational_controls::Snapshot {
                mint_disabled: true,
                melt_disabled: true,
                motd: Some("Runtime override".parse().unwrap()),
            },
        });
        let paused = fetch().await;
        assert_eq!(paused["motd"], "Runtime override");
        assert_eq!(paused["nuts"]["4"]["disabled"], true);
        assert_eq!(paused["nuts"]["5"]["disabled"], true);

        controls.update(features::operational_controls::VersionedSnapshot {
            state_version: 2,
            snapshot: features::operational_controls::Snapshot {
                mint_disabled: false,
                melt_disabled: false,
                motd: None,
            },
        });
        let resumed = fetch().await;
        assert_eq!(resumed["motd"], "Startup MOTD");
        assert_eq!(resumed["nuts"]["4"]["disabled"], false);
        assert_eq!(resumed["nuts"]["5"]["disabled"], false);
    }
}
