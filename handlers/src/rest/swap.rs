pub(crate) fn routes() -> crate::rest::budgeted::BudgetedRouter<crate::state::AppState> {
    let swap_route = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(2),
        axum::Router::new().route("/v1/swap", axum::routing::post(post_swap)),
    );
    let read_routes = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(1),
        axum::Router::new()
            .route("/v1/checkstate", axum::routing::post(post_check_state))
            .route("/v1/restore", axum::routing::post(post_restore)),
    );
    swap_route.merge(read_routes)
}

#[derive(serde::Deserialize)]
struct ProofBody {
    amount: u64,
    #[serde(rename = "id")]
    keyset_id: String,
    secret: String,
    #[serde(rename = "C")]
    signature: String,
    #[serde(default)]
    witness: Option<String>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct BlindedMessageBody {
    amount: u64,
    #[serde(rename = "id")]
    keyset_id: String,
    #[serde(rename = "B_")]
    blinded_message: String,
}

#[derive(serde::Deserialize)]
struct RestoreOutputBody {
    #[serde(rename = "B_")]
    blinded_message: String,
}

#[derive(serde::Serialize)]
struct DleqBody {
    #[serde(rename = "e")]
    challenge: String,
    #[serde(rename = "s")]
    response: String,
}

#[derive(serde::Serialize)]
struct BlindSignatureBody {
    amount: u64,
    #[serde(rename = "id")]
    keyset_id: String,
    #[serde(rename = "C_")]
    blinded_signature: String,
    dleq: DleqBody,
}

#[derive(serde::Deserialize)]
struct PostSwapBody {
    inputs: Vec<ProofBody>,
    outputs: Vec<BlindedMessageBody>,
}

#[derive(serde::Serialize)]
struct PostSwapResponse {
    signatures: Vec<BlindSignatureBody>,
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
    outputs: Vec<BlindedMessageBody>,
    signatures: Vec<BlindSignatureBody>,
}

fn format_signature(signature: features::swap::IssuedSignature) -> BlindSignatureBody {
    BlindSignatureBody {
        amount: signature.amount,
        keyset_id: signature.keyset_id.to_hex(),
        blinded_signature: signature.blinded_signature.to_hex(),
        dleq: DleqBody {
            challenge: signature.dleq.e.to_hex(),
            response: signature.dleq.s.to_hex(),
        },
    }
}

fn parse_blinded_message(
    body: &BlindedMessageBody,
) -> Result<features::swap::BlindedMessageInput, crate::rest::cashu::CashuRefusal> {
    let Ok(keyset_id) = cashu::KeysetId::from_hex(&body.keyset_id) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownKeyset,
        ));
    };
    let Ok(blinded_message) = cashu::Point::from_hex(&body.blinded_message) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::ProofVerificationFailed,
        ));
    };
    Ok(features::swap::BlindedMessageInput { amount: body.amount, keyset_id, blinded_message })
}

fn parse_proof(
    body: ProofBody,
) -> Result<features::swap::ProofInput, crate::rest::cashu::CashuRefusal> {
    let Ok(keyset_id) = cashu::KeysetId::from_hex(&body.keyset_id) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownKeyset,
        ));
    };
    let Ok(secret) = database::queries::proofs::ProofSecret::try_from(body.secret) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::ProofVerificationFailed,
        ));
    };
    let Ok(signature) = cashu::Point::from_hex(&body.signature) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::ProofVerificationFailed,
        ));
    };
    let witness = match body.witness.filter(|text| !text.is_empty()) {
        Some(text) => match database::queries::proofs::ProofWitness::try_from(text) {
            Ok(witness) => Some(witness),
            Err(_) => {
                return Err(crate::rest::cashu::CashuRefusal::protocol(
                    crate::rest::cashu::CashuProtocolError::ProofVerificationFailed,
                ));
            },
        },
        None => None,
    };
    Ok(features::swap::ProofInput { amount: body.amount, keyset_id, secret, signature, witness })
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
    }
}

async fn post_swap(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<PostSwapBody>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostSwapResponse>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(PostSwapBody { inputs, outputs }) =
        body.map_err(|rejection| crate::rest::cashu::CashuRefusal::Transport(rejection.into()))?;
    if inputs.len() > features::keysets::ARRAY_LENGTH_MAX_USIZE {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::MaxInputsExceeded,
        ));
    }
    if outputs.len() > features::keysets::ARRAY_LENGTH_MAX_USIZE {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::MaxOutputsExceeded,
        ));
    }
    let outputs_count = outputs.len();
    let inputs: Vec<features::swap::ProofInput> =
        inputs.into_iter().map(parse_proof).collect::<Result<_, _>>()?;
    let outputs: Vec<features::swap::BlindedMessageInput> =
        outputs.iter().map(parse_blinded_message).collect::<Result<_, _>>()?;

    let outcome = features::swap::swap(&state.database, &state.mint_keys, inputs, outputs)
        .await
        .map_err(|error| swap_error_refusal(&error))?;
    match outcome {
        features::swap::SwapOutcome::Swapped(signatures) => {
            assert_eq!(signatures.len(), outputs_count);
            Ok(axum::Json(PostSwapResponse {
                signatures: signatures.into_iter().map(format_signature).collect(),
            }))
        },
        features::swap::SwapOutcome::EmptyInputs
        | features::swap::SwapOutcome::EmptyOutputs
        | features::swap::SwapOutcome::Unbalanced => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::TransactionUnbalanced,
            ))
        },
        features::swap::SwapOutcome::MaxInputsExceeded => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MaxInputsExceeded,
            ))
        },
        features::swap::SwapOutcome::MaxOutputsExceeded => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MaxOutputsExceeded,
            ))
        },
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
        features::swap::SwapOutcome::AmountOutOfRange => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::AmountOutOfRange,
            ))
        },
        features::swap::SwapOutcome::ProofVerificationFailed => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::ProofVerificationFailed,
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
    }
}

async fn post_check_state(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<PostCheckStateBody>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostCheckStateResponse>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(PostCheckStateBody { hashed_secrets }) =
        body.map_err(|rejection| crate::rest::cashu::CashuRefusal::Transport(rejection.into()))?;
    if hashed_secrets.len() > features::keysets::ARRAY_LENGTH_MAX_USIZE {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::MaxInputsExceeded,
        ));
    }
    let requested_count = hashed_secrets.len();
    let mut points = Vec::with_capacity(requested_count);
    for raw in hashed_secrets {
        let Ok(point) = cashu::Point::from_hex(&raw) else {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::ProofVerificationFailed,
            ));
        };
        points.push(point);
    }

    match features::swap::check_state(&state.database, points)
        .await
        .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?
    {
        features::swap::CheckStateOutcome::Checked(states) => {
            assert_eq!(states.len(), requested_count);
            Ok(axum::Json(PostCheckStateResponse {
                states: states
                    .into_iter()
                    .map(|entry| ProofStateBody {
                        hashed_secret: entry.hashed_secret.to_hex(),
                        state: entry.state.as_str(),
                        witness: entry.witness,
                    })
                    .collect(),
            }))
        },
        features::swap::CheckStateOutcome::MaxInputsExceeded => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MaxInputsExceeded,
            ))
        },
    }
}

async fn post_restore(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<PostRestoreBody>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostRestoreResponse>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(PostRestoreBody { outputs }) =
        body.map_err(|rejection| crate::rest::cashu::CashuRefusal::Transport(rejection.into()))?;
    if outputs.len() > features::keysets::ARRAY_LENGTH_MAX_USIZE {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::MaxOutputsExceeded,
        ));
    }
    let requested_count = outputs.len();
    let mut blinded_messages = Vec::with_capacity(requested_count);
    for output in outputs {
        let Ok(point) = cashu::Point::from_hex(&output.blinded_message) else {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::ProofVerificationFailed,
            ));
        };
        blinded_messages.push(point);
    }

    match features::swap::restore(&state.database, blinded_messages)
        .await
        .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?
    {
        features::swap::RestoreOutcome::Restored(entries) => {
            let mut restored_outputs = Vec::with_capacity(entries.len());
            let mut signatures = Vec::with_capacity(entries.len());
            for entry in entries {
                restored_outputs.push(BlindedMessageBody {
                    amount: entry.signature.amount,
                    keyset_id: entry.signature.keyset_id.to_hex(),
                    blinded_message: entry.blinded_message.to_hex(),
                });
                signatures.push(format_signature(entry.signature));
            }
            assert_eq!(restored_outputs.len(), signatures.len());
            assert!(restored_outputs.len() <= requested_count);
            Ok(axum::Json(PostRestoreResponse { outputs: restored_outputs, signatures }))
        },
        features::swap::RestoreOutcome::MaxOutputsExceeded => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MaxOutputsExceeded,
            ))
        },
    }
}
