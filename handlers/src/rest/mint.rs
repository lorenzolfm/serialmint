const INVOICE_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(5);

const WATCH_UPDATES_MAX: usize = 8;

const PAYMENT_METHOD_BOLT11: &str = "bolt11";

pub(crate) fn routes() -> crate::rest::budgeted::BudgetedRouter<crate::state::AppState> {
    let quote_and_mint = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(2),
        axum::Router::new()
            .route("/v1/mint/quote/bolt11", axum::routing::post(post_mint_quote))
            .route("/v1/mint/bolt11", axum::routing::post(post_mint)),
    );
    let quote_lookup = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(1),
        axum::Router::new()
            .route("/v1/mint/quote/bolt11/{quote}", axum::routing::get(get_mint_quote)),
    );
    quote_and_mint.merge(quote_lookup)
}

#[derive(serde::Deserialize)]
struct PostMintQuoteBolt11Request {
    amount: u64,
    unit: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    pubkey: Option<String>,
}

#[derive(serde::Serialize)]
pub(crate) struct PostMintQuoteBolt11Response {
    quote: String,
    request: String,
    amount: u64,
    unit: String,
    method: &'static str,
    amount_paid: u64,
    amount_issued: u64,
    updated_at: i64,
    state: &'static str,
    expiry: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pubkey: Option<String>,
}

#[derive(serde::Deserialize)]
struct PostMintBolt11Request {
    quote: String,
    outputs: Vec<crate::rest::cashu::BlindedMessageBody>,
    #[serde(default)]
    signature: Option<String>,
}

#[derive(serde::Serialize)]
struct PostMintBolt11Response {
    signatures: Vec<crate::rest::cashu::BlindSignatureBody>,
}

pub(crate) fn format_quote_response(
    quote_id: features::mint::QuoteId,
    quote: &database::queries::mint_quotes::MintQuote,
) -> Option<PostMintQuoteBolt11Response> {
    let request = quote.request()?.as_str().to_owned();
    Some(PostMintQuoteBolt11Response {
        quote: quote_id.to_hyphenated_string(),
        request,
        amount: quote.amount(),
        unit: quote.unit().to_string(),
        method: PAYMENT_METHOD_BOLT11,
        amount_paid: quote.amount_paid(),
        amount_issued: quote.amount_issued(),
        updated_at: quote.updated_at().unix_timestamp(),
        state: features::mint::MintQuoteState::from_quote(quote).as_str(),
        expiry: quote.expires_at().unix_timestamp(),
        pubkey: quote.pubkey().map(|point| point.to_hex()),
    })
}

async fn post_mint_quote(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<PostMintQuoteBolt11Request>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostMintQuoteBolt11Response>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(body) =
        body.map_err(|rejection| crate::rest::cashu::CashuRefusal::Transport(rejection.into()))?;
    let Ok(unit) = body.unit.parse::<database::queries::keysets::MintUnit>() else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnitUnsupported,
        ));
    };
    let description = match body.description {
        None => None,
        Some(raw) if raw.is_empty() => None,
        Some(raw) => {
            let parsed =
                database::queries::mint_quotes::QuoteDescription::new(raw).map_err(|error| {
                    crate::rest::cashu::CashuRefusal::unprocessable(error.to_string())
                })?;
            Some(parsed)
        },
    };

    let pubkey = match body.pubkey {
        None => None,
        Some(raw) => {
            let Ok(point) = cashu::Point::from_hex(&raw) else {
                return Err(crate::rest::cashu::CashuRefusal::protocol(
                    crate::rest::cashu::CashuProtocolError::InvalidMintPubkey,
                ));
            };
            Some(point)
        },
    };

    let (quote_id, created) =
        match features::mint::quote(&state.database, unit, body.amount, description, pubkey)
            .await
            .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?
        {
            features::mint::QuoteOutcome::Quoted { quote_id, quote } => (quote_id, quote),
            features::mint::QuoteOutcome::AmountOutOfRange => {
                return Err(crate::rest::cashu::CashuRefusal::protocol(
                    crate::rest::cashu::CashuProtocolError::AmountOutOfRange,
                ));
            },
        };

    let opened =
        features::mint::watch(&state.database, &state.mint_quote_watch, created.quote_digest())
            .await
            .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?;

    let (first, mut watcher) = match opened {
        features::watch::Opened::Watching { first, watcher } => (first, watcher),
        features::watch::Opened::NotFound | features::watch::Opened::Refused(_) => {
            return Err(crate::rest::cashu::CashuRefusal::service_unavailable(
                "invoice is not available, try again",
            ));
        },
    };

    if let Some(response) = format_quote_response(quote_id, &first) {
        return Ok(axum::Json(response));
    }

    let deadline = tokio::time::Instant::now() + INVOICE_WAIT_MAX;
    for _ in 0..WATCH_UPDATES_MAX {
        match tokio::time::timeout_at(deadline, watcher.next()).await {
            Ok(Ok(updated)) => {
                if let Some(response) = format_quote_response(quote_id, &updated) {
                    return Ok(axum::Json(response));
                }
            },
            Ok(Err(_)) | Err(_) => {
                return Err(crate::rest::cashu::CashuRefusal::service_unavailable(
                    "invoice was not created in time, try again",
                ));
            },
        }
    }
    Err(crate::rest::cashu::CashuRefusal::service_unavailable(
        "invoice was not created in time, try again",
    ))
}

async fn get_mint_quote(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    path: Result<axum::extract::Path<String>, axum::extract::rejection::PathRejection>,
) -> Result<axum::Json<PostMintQuoteBolt11Response>, crate::rest::cashu::CashuRefusal> {
    let Ok(axum::extract::Path(raw_quote_id)) = path else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownQuote,
        ));
    };
    let Ok(quote_id) = features::mint::QuoteId::parse(&raw_quote_id) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownQuote,
        ));
    };
    match features::mint::find_quote(&state.database, quote_id)
        .await
        .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?
    {
        features::mint::FindQuoteOutcome::NotFound => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::UnknownQuote,
            ))
        },
        features::mint::FindQuoteOutcome::Found(quote) => {
            let Some(response) = format_quote_response(quote_id, &quote) else {
                return Err(crate::rest::cashu::CashuRefusal::service_unavailable(
                    "invoice is not ready yet, try again",
                ));
            };
            Ok(axum::Json(response))
        },
    }
}

async fn post_mint(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<PostMintBolt11Request>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostMintBolt11Response>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(body) =
        body.map_err(|rejection| crate::rest::cashu::CashuRefusal::Transport(rejection.into()))?;
    let Ok(quote_id) = features::mint::QuoteId::parse(&body.quote) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownQuote,
        ));
    };
    let max_items = usize::try_from(features::keysets::MAX_ARRAY_LENGTH)
        .unwrap_or_else(|_| unreachable!("MAX_ARRAY_LENGTH fits in usize"));
    if body.outputs.len() > max_items {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::MaxOutputsExceeded,
        ));
    }
    let outputs: Vec<_> = body
        .outputs
        .iter()
        .map(crate::rest::cashu::parse_blinded_message)
        .collect::<Result<_, _>>()?;

    let signature = match body.signature {
        None => None,
        Some(raw) if raw.is_empty() => None,
        Some(raw) => {
            let Ok(parsed) = cashu::SchnorrSignature::from_hex(&raw) else {
                return Err(crate::rest::cashu::CashuRefusal::protocol(
                    crate::rest::cashu::CashuProtocolError::InvalidMintSignature,
                ));
            };
            Some(parsed)
        },
    };

    let outcome =
        features::mint::mint(&state.database, &state.mint_keys, quote_id, outputs, signature)
            .await
            .map_err(|error| match error {
                features::mint::MintError::Database(database_error) => {
                    crate::rest::cashu::CashuRefusal::database(&database_error)
                },
                features::mint::MintError::Derivation(derivation_error) => {
                    tracing::error!(error = %derivation_error, "mint keyset derivation failed");
                    crate::rest::cashu::CashuRefusal::internal()
                },
                features::mint::MintError::Dleq(dleq_error) => {
                    tracing::error!(error = %dleq_error, "mint DLEQ proving failed");
                    crate::rest::cashu::CashuRefusal::internal()
                },
            })?;

    match outcome {
        features::mint::MintOutcome::Minted(signatures) => Ok(axum::Json(PostMintBolt11Response {
            signatures: signatures.into_iter().map(crate::rest::cashu::format_signature).collect(),
        })),
        features::mint::MintOutcome::EmptyOutputs | features::mint::MintOutcome::Unbalanced => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::TransactionUnbalanced,
            ))
        },
        features::mint::MintOutcome::MaxOutputsExceeded => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MaxOutputsExceeded,
            ))
        },
        features::mint::MintOutcome::DuplicateOutputs => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::DuplicateOutputs,
            ))
        },
        features::mint::MintOutcome::NotFound => Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownQuote,
        )),
        features::mint::MintOutcome::NotPaid => Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::QuoteNotPaid,
        )),
        features::mint::MintOutcome::Expired => Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::QuoteExpired,
        )),
        features::mint::MintOutcome::AlreadyIssued => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::QuoteAlreadyIssued,
            ))
        },
        features::mint::MintOutcome::InvalidSignature => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::InvalidMintSignature,
            ))
        },
        features::mint::MintOutcome::UnknownKeyset => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::UnknownKeyset,
            ))
        },
        features::mint::MintOutcome::InactiveKeyset => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::InactiveKeyset,
            ))
        },
        features::mint::MintOutcome::MultipleUnits => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MultipleUnits,
            ))
        },
        features::mint::MintOutcome::UnitMismatch => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::UnitMismatch,
            ))
        },
        features::mint::MintOutcome::AmountOutOfRange => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::AmountOutOfRange,
            ))
        },
        features::mint::MintOutcome::AlreadySigned => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::OutputsAlreadySigned,
            ))
        },
        features::mint::MintOutcome::OutputsPending => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::OutputsPending,
            ))
        },
    }
}
