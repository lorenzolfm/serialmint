use axum::handler::Handler as _;

const INVOICE_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(9);

const _: () = assert!(
    INVOICE_WAIT_MAX.as_secs() > features::mint::INVOICE_REQUEST_TIME_TO_LIVE.get().as_secs()
);

const WATCH_UPDATES_MAX: usize = 8;

const PAYMENT_METHOD_BOLT11: &str = "bolt11";

pub(crate) fn routes(
    quote_limiter: crate::rest::quote_limit::QuoteLimiter,
) -> crate::rest::budgeted::BudgetedRouter<crate::state::AppState> {
    let mint_route = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(3),
        axum::Router::new().route("/v1/mint/bolt11", axum::routing::post(post_mint)),
    );
    let quote_creation = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(3),
        axum::Router::new().route(
            "/v1/mint/quote/bolt11",
            axum::routing::post(post_mint_quote.layer(axum::middleware::from_fn_with_state(
                quote_limiter,
                crate::rest::quote_limit::enforce,
            ))),
        ),
    );
    let quote_lookup = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(1),
        axum::Router::new()
            .route("/v1/mint/quote/bolt11/{quote}", axum::routing::get(get_mint_quote)),
    );
    mint_route.merge(quote_creation).merge(quote_lookup)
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
    let core = quote.core();
    assert_eq!(core.quote_digest(), quote_id.digest());
    let invoice = quote.invoice()?;
    let amount_paid = quote.amount_paid();
    let amount_issued = quote.amount_issued();
    assert!(amount_issued <= amount_paid);
    assert!(amount_paid <= core.amount().get());
    Some(PostMintQuoteBolt11Response {
        quote: quote_id.to_hyphenated_string(),
        request: invoice.request().as_str().to_owned(),
        amount: core.amount().get(),
        unit: core.unit().to_string(),
        method: PAYMENT_METHOD_BOLT11,
        amount_paid,
        amount_issued,
        updated_at: core.updated_at().unix_timestamp(),
        state: features::mint::MintQuoteState::from_quote(quote).as_str(),
        expiry: core.expires_at().unix_timestamp(),
        pubkey: core.pubkey().map(|point| point.to_hex()),
    })
}

async fn post_mint_quote(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<PostMintQuoteBolt11Request>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostMintQuoteBolt11Response>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(body) = body.map_err(crate::rest::cashu::CashuRefusal::from)?;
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
                    match error {
                        database::queries::mint_quotes::QuoteDescriptionError::TooLong => {
                            crate::rest::cashu::CashuRefusal::unprocessable(
                                "description is too long",
                            )
                        },
                        database::queries::mint_quotes::QuoteDescriptionError::Text(_) => {
                            crate::rest::cashu::CashuRefusal::unprocessable(
                                "description is invalid",
                            )
                        },
                    }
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

    if state.operational_controls.snapshot().mint_disabled {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::MintingDisabled,
        ));
    }

    let Ok(permit) = features::mint::reserve_watch(&state.mint_quote_watch) else {
        return Err(crate::rest::cashu::CashuRefusal::service_unavailable(
            "invoice is not available, try again",
        ));
    };

    let (quote_id, created) = match features::mint::quote_with_limits(
        &state.database,
        unit,
        body.amount,
        description,
        pubkey,
        &state.mint_limits,
    )
    .await
    .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?
    {
        features::mint::QuoteOutcome::Quoted { quote_id, quote } => (quote_id, quote),
        features::mint::QuoteOutcome::AmountOutOfRange => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::AmountOutOfRange,
            ));
        },
        features::mint::QuoteOutcome::LiabilitiesFull => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::LiabilitiesFull,
            ));
        },
        features::mint::QuoteOutcome::MintDisabled => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MintingDisabled,
            ));
        },
    };

    let opened = permit
        .open(&state.database, created.core().quote_digest())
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
        match tokio::time::timeout_at(deadline, watcher.next_without_idle()).await {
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
    let axum::Json(body) = body.map_err(crate::rest::cashu::CashuRefusal::from)?;
    let Ok(quote_id) = features::mint::QuoteId::parse(&body.quote) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownQuote,
        ));
    };
    let outputs = crate::rest::cashu::swap_batch(
        body.outputs,
        crate::rest::cashu::CashuProtocolError::MaxOutputsExceeded,
    )?;
    let outputs_count = outputs.len();
    let outputs = crate::rest::cashu::off_the_workers(move || {
        features::swap::try_map_swap_batch(outputs, |body| {
            crate::rest::cashu::parse_blinded_message(&body)
        })
    })
    .await??;

    let signature = parse_optional_signature(body.signature)?;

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
                features::mint::MintError::CryptoCancelled(cancel_error) => {
                    tracing::error!(error = %cancel_error, "mint cryptography task was cancelled");
                    crate::rest::cashu::CashuRefusal::internal()
                },
            })?;

    match outcome {
        features::mint::MintOutcome::Minted(signatures) => {
            assert_eq!(signatures.len(), outputs_count);
            Ok(axum::Json(PostMintBolt11Response {
                signatures: signatures
                    .into_iter()
                    .map(crate::rest::cashu::format_signature)
                    .collect(),
            }))
        },
        features::mint::MintOutcome::Unbalanced => Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::TransactionUnbalanced,
        )),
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

fn parse_optional_signature(
    signature: Option<String>,
) -> Result<Option<cashu::SchnorrSignature>, crate::rest::cashu::CashuRefusal> {
    match signature {
        None => Ok(None),
        Some(raw) if raw.is_empty() => Ok(None),
        Some(raw) => cashu::SchnorrSignature::from_hex(&raw).map(Some).map_err(|_| {
            crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::InvalidMintSignature,
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn optional_mint_signature_treats_none_and_empty_as_absent_and_parses_hex() {
        assert!(matches!(super::parse_optional_signature(None), Ok(None)));
        assert!(matches!(super::parse_optional_signature(Some(String::new())), Ok(None)));

        let secret = cashu::SecretKey::from_bytes(&[0x42; 32]).unwrap();
        let signature = cashu::sign_schnorr_message(&secret, b"mint-signature");
        assert!(matches!(
            super::parse_optional_signature(Some(signature.to_hex())),
            Ok(Some(parsed)) if parsed == signature
        ));

        assert!(matches!(
            super::parse_optional_signature(Some("not-hex".to_owned())),
            Err(crate::rest::cashu::CashuRefusal::Protocol(
                crate::rest::cashu::CashuProtocolError::InvalidMintSignature
            ))
        ));
        assert!(matches!(
            super::parse_optional_signature(Some("00".repeat(cashu::SCHNORR_SIGNATURE_BYTES))),
            Err(crate::rest::cashu::CashuRefusal::Protocol(
                crate::rest::cashu::CashuProtocolError::InvalidMintSignature
            ))
        ));
    }
}
