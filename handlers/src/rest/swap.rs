const CHECK_STATE_JSON_ITEM_BYTES: usize = cashu::POINT_COMPRESSED_BYTES * 2 + 3;
const CHECK_STATE_JSON_OVERHEAD_BYTES: usize = 8;

const _: () = assert!(
    (features::swap::CHECK_STATE_BATCH_MAX + 1) * CHECK_STATE_JSON_ITEM_BYTES
        + CHECK_STATE_JSON_OVERHEAD_BYTES
        < crate::rest::CHECK_STATE_BODY_MAX.get()
);

pub(crate) fn routes() -> crate::rest::budgeted::BudgetedRouter<crate::state::AppState> {
    let swap_route = crate::rest::budgeted::BudgetedRouter::with_body_limit(
        database::Budget::of(3),
        crate::rest::PROOF_BATCH_BODY_MAX,
        axum::Router::new().route("/v1/swap", axum::routing::post(post_swap)),
    );
    let check_state_route = crate::rest::budgeted::BudgetedRouter::with_body_limit(
        database::Budget::of(1),
        crate::rest::CHECK_STATE_BODY_MAX,
        axum::Router::new().route("/v1/checkstate", axum::routing::post(post_check_state)),
    );
    let restore_route = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(1),
        axum::Router::new().route("/v1/restore", axum::routing::post(post_restore)),
    );
    swap_route.merge(check_state_route).merge(restore_route)
}

#[derive(serde::Deserialize)]
struct RestoreOutputBody {
    #[serde(rename = "B_")]
    blinded_message: String,
}

#[derive(serde::Deserialize)]
struct PostSwapBody {
    inputs: Vec<crate::rest::cashu::ProofBody>,
    outputs: Vec<crate::rest::cashu::BlindedMessageBody>,
}

#[derive(serde::Serialize)]
struct PostSwapResponse {
    signatures: Vec<crate::rest::cashu::BlindSignatureBody>,
}

#[derive(serde::Deserialize)]
struct PostCheckStateBody {
    #[serde(rename = "Ys")]
    hashed_secrets: Vec<String>,
}

#[derive(serde::Serialize)]
struct ProofStateBody {
    #[serde(rename = "Y")]
    hashed_secret: String,
    state: &'static str,
    witness: Option<String>,
}

impl From<features::swap::CheckedProofState> for ProofStateBody {
    fn from(entry: features::swap::CheckedProofState) -> Self {
        let (state, witness) = match entry.state {
            features::swap::TokenState::Unspent => ("UNSPENT", None),
            features::swap::TokenState::Pending => ("PENDING", None),
            features::swap::TokenState::Spent { witness } => {
                ("SPENT", witness.map(database::queries::proofs::ProofWitness::into_string))
            },
        };
        Self { hashed_secret: entry.hashed_secret.to_hex(), state, witness }
    }
}

#[derive(serde::Serialize)]
struct PostCheckStateResponse {
    states: Vec<ProofStateBody>,
}

#[derive(serde::Deserialize)]
struct PostRestoreBody {
    outputs: Vec<RestoreOutputBody>,
}

#[derive(serde::Serialize)]
struct PostRestoreResponse {
    outputs: Vec<crate::rest::cashu::BlindedMessageBody>,
    signatures: Vec<crate::rest::cashu::BlindSignatureBody>,
}

fn swap_error_refusal(error: &features::swap::SwapError) -> crate::rest::cashu::CashuRefusal {
    match error {
        features::swap::SwapError::Database(database_error) => {
            crate::rest::cashu::CashuRefusal::database(database_error)
        },
        features::swap::SwapError::Derivation(derivation_error) => {
            tracing::error!(error = %derivation_error, "swap keyset derivation failed");
            crate::rest::cashu::CashuRefusal::internal()
        },
        features::swap::SwapError::HashToCurve(hash_error) => {
            tracing::error!(error = %hash_error, "swap hash_to_curve failed");
            crate::rest::cashu::CashuRefusal::internal()
        },
        features::swap::SwapError::Dleq(dleq_error) => {
            tracing::error!(error = %dleq_error, "swap DLEQ proof generation failed");
            crate::rest::cashu::CashuRefusal::internal()
        },
        features::swap::SwapError::CryptoCancelled(cancel_error) => {
            tracing::error!(error = %cancel_error, "swap cryptography task was cancelled");
            crate::rest::cashu::CashuRefusal::internal()
        },
    }
}

async fn post_swap(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<PostSwapBody>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostSwapResponse>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(PostSwapBody { inputs, outputs }) =
        body.map_err(crate::rest::cashu::CashuRefusal::from)?;
    let inputs = crate::rest::cashu::swap_batch(
        inputs,
        crate::rest::cashu::CashuProtocolError::MaxInputsExceeded,
    )?;
    let outputs = crate::rest::cashu::swap_batch(
        outputs,
        crate::rest::cashu::CashuProtocolError::MaxOutputsExceeded,
    )?;
    let outputs_count = outputs.len();
    let staged = crate::rest::cashu::off_the_workers(move || {
        let inputs = features::swap::try_map_swap_batch(inputs, crate::rest::cashu::parse_proof)?;
        let outputs = features::swap::try_map_swap_batch(outputs, |body| {
            crate::rest::cashu::parse_blinded_message(&body)
        })?;
        Ok::<_, crate::rest::cashu::CashuRefusal>(features::swap::stage(inputs, outputs))
    })
    .await??
    .map_err(|error| swap_error_refusal(&features::swap::SwapError::HashToCurve(error)))?;

    let outcome = match staged {
        features::swap::StageOutcome::Staged(staged) => {
            features::swap::swap_staged(&state.database, &state.mint_keys, staged)
                .await
                .map_err(|error| swap_error_refusal(&error))?
        },
        features::swap::StageOutcome::Refused(outcome) => outcome,
    };
    match outcome {
        features::swap::SwapOutcome::Swapped(signatures) => {
            assert_eq!(signatures.len(), outputs_count);
            Ok(axum::Json(PostSwapResponse {
                signatures: signatures
                    .into_iter()
                    .map(crate::rest::cashu::format_signature)
                    .collect(),
            }))
        },
        features::swap::SwapOutcome::Unbalanced => Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::TransactionUnbalanced,
        )),
        features::swap::SwapOutcome::DuplicateInputs => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::DuplicateInputs,
            ))
        },
        features::swap::SwapOutcome::DuplicateOutputs => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::DuplicateOutputs,
            ))
        },
        features::swap::SwapOutcome::UnknownKeyset => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::UnknownKeyset,
            ))
        },
        features::swap::SwapOutcome::InactiveKeyset => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::InactiveKeyset,
            ))
        },
        features::swap::SwapOutcome::MultipleUnits => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MultipleUnits,
            ))
        },
        features::swap::SwapOutcome::UnitMismatch => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::UnitMismatch,
            ))
        },
        features::swap::SwapOutcome::ProofVerificationFailed => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::ProofVerificationFailed,
            ))
        },
        features::swap::SwapOutcome::SpendingConditionFailed(error) => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::SpendingConditionFailed(error),
            ))
        },
        features::swap::SwapOutcome::AlreadySpent => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::ProofsAlreadySpent,
            ))
        },
        features::swap::SwapOutcome::Pending => Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::ProofsPending,
        )),
        features::swap::SwapOutcome::AlreadySigned => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::OutputsAlreadySigned,
            ))
        },
        features::swap::SwapOutcome::OutputsPending => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::OutputsPending,
            ))
        },
    }
}

async fn post_check_state(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<PostCheckStateBody>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostCheckStateResponse>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(PostCheckStateBody { hashed_secrets }) =
        body.map_err(crate::rest::cashu::CashuRefusal::from)?;
    let requested_count = hashed_secrets.len();
    let points = crate::rest::cashu::parse_point_check_state_batch(hashed_secrets).await?;

    let states = features::swap::check_state(&state.database, points)
        .await
        .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?;
    assert_eq!(states.len(), requested_count);
    Ok(axum::Json(PostCheckStateResponse {
        states: states.into_iter().map(ProofStateBody::from).collect(),
    }))
}

async fn post_restore(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<PostRestoreBody>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostRestoreResponse>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(PostRestoreBody { outputs }) =
        body.map_err(crate::rest::cashu::CashuRefusal::from)?;
    let requested_count = outputs.len();
    let blinded_messages = crate::rest::cashu::parse_point_query_batch(
        outputs,
        crate::rest::cashu::CashuProtocolError::MaxOutputsExceeded,
        |output| output.blinded_message.as_str(),
    )
    .await?;

    let entries = features::swap::restore(&state.database, blinded_messages)
        .await
        .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?;
    let mut restored_outputs = Vec::with_capacity(entries.len());
    let mut signatures = Vec::with_capacity(entries.len());
    for entry in entries {
        restored_outputs.push(crate::rest::cashu::BlindedMessageBody {
            amount: entry.signature.amount.get(),
            keyset_id: entry.signature.keyset_id.to_hex(),
            blinded_message: entry.blinded_message.to_hex(),
        });
        signatures.push(crate::rest::cashu::format_signature(entry.signature));
    }
    assert_eq!(restored_outputs.len(), signatures.len());
    assert!(restored_outputs.len() <= requested_count);
    Ok(axum::Json(PostRestoreResponse { outputs: restored_outputs, signatures }))
}

#[cfg(test)]
mod tests {
    use tower::ServiceExt as _;

    async fn checkstate_router() -> (database::testing::TestDatabase, axum::Router) {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(4).unwrap(),
            wait,
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let state = crate::state::AppState {
            database,
            mint_keys,
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info: std::sync::Arc::default(),
            operational_controls: features::operational_controls::ControlsCache::default(),
            mint_limits: features::mint::MintLimits::default(),
            melt_limits: features::melt::MeltLimits::default(),
            unix_seconds_now: || 0,
            mint_quote_watch: features::watch::Hub::stopped(),
            melt_quote_watch: features::watch::Hub::stopped(),
            proof_state_watch: features::watch::Hub::stopped(),
            lightning_node_info: crate::state::test_node_info(),
            trusted_proxies: std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        };
        (test_database, crate::rest::router(state, draining))
    }

    async fn post_checkstate(
        router: &axum::Router,
        payload: &serde_json::Value,
    ) -> (axum::http::StatusCode, serde_json::Value) {
        let body = serde_json::to_vec(payload).unwrap();
        let request = axum::http::Request::post("/v1/checkstate")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body))
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn checkstate_accepts_200_and_1000_batches_and_rejects_1001_and_oversized_body() {
        let (_test_database, router) = checkstate_router().await;

        let nutshell_ys: Vec<String> = (0..200_usize)
            .map(|index| {
                cashu::hash_to_curve(format!("nutshell-batch-{index}").as_bytes()).unwrap().to_hex()
            })
            .collect();
        let (status, body) =
            post_checkstate(&router, &serde_json::json!({ "Ys": nutshell_ys })).await;
        assert_eq!(status, axum::http::StatusCode::OK, "{body}");
        let entries = body["states"].as_array().unwrap();
        assert_eq!(entries.len(), 200);
        for (expected, entry) in nutshell_ys.iter().zip(entries) {
            assert_eq!(entry["Y"], expected.as_str());
            assert_eq!(entry["state"], "UNSPENT");
        }

        let mut cdk_ys: Vec<String> = (0..998_usize)
            .map(|index| {
                cashu::hash_to_curve(format!("cdk-batch-{index}").as_bytes()).unwrap().to_hex()
            })
            .collect();
        cdk_ys.push(cdk_ys[0].clone());
        cdk_ys.push(cdk_ys[199].clone());
        assert_eq!(cdk_ys.len(), features::swap::CHECK_STATE_BATCH_MAX);
        let cdk_payload = serde_json::json!({ "Ys": cdk_ys });
        let cdk_encoded = serde_json::to_vec(&cdk_payload).unwrap();
        assert!(cdk_encoded.len() > crate::rest::BODY_MAX.get());
        assert!(cdk_encoded.len() <= crate::rest::CHECK_STATE_BODY_MAX.get());

        let (status, body) = post_checkstate(&router, &cdk_payload).await;
        assert_eq!(status, axum::http::StatusCode::OK, "{body}");
        let entries = body["states"].as_array().unwrap();
        assert_eq!(entries.len(), 1000);
        for (expected, entry) in cdk_ys.iter().zip(entries) {
            assert_eq!(entry["Y"], expected.as_str());
            assert_eq!(entry["state"], "UNSPENT");
        }

        let mut over_limit = cdk_ys;
        over_limit.push(cashu::hash_to_curve(b"cdk-batch-over-limit").unwrap().to_hex());
        assert_eq!(over_limit.len(), 1001);
        let (status, body) =
            post_checkstate(&router, &serde_json::json!({ "Ys": over_limit })).await;
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], 11014);

        let oversized_request = axum::http::Request::post("/v1/checkstate")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(vec![b' '; crate::rest::CHECK_STATE_BODY_MAX.get() + 1]))
            .unwrap();
        let response = router.oneshot(oversized_request).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::PAYLOAD_TOO_LARGE);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body, serde_json::json!({ "detail": "request body is too large" }));
    }
}
