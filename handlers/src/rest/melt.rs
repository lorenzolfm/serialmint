use axum::handler::Handler as _;

const MELT_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(15);

const WATCH_UPDATES_MAX: usize = 32;

pub(crate) fn routes(
    quote_limiter: crate::rest::quote_limit::QuoteLimiter,
    melt_limiter: crate::rest::quote_limit::QuoteLimiter,
) -> crate::rest::budgeted::BudgetedRouter<crate::state::AppState> {
    let single_transaction = crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(1),
        axum::Router::new()
            .route(
                "/v1/melt/quote/bolt11",
                axum::routing::post(post_melt_quote.layer(axum::middleware::from_fn_with_state(
                    quote_limiter,
                    crate::rest::quote_limit::enforce,
                ))),
            )
            .route("/v1/melt/quote/bolt11/{quote}", axum::routing::get(get_melt_quote)),
    );
    let melt_route = crate::rest::budgeted::BudgetedRouter::with_body_limit(
        database::Budget::of(4),
        crate::rest::PROOF_BATCH_BODY_MAX,
        axum::Router::new().route(
            "/v1/melt/bolt11",
            axum::routing::post(post_melt.layer(axum::middleware::from_fn_with_state(
                melt_limiter,
                crate::rest::quote_limit::enforce,
            ))),
        ),
    );
    single_transaction.merge(melt_route)
}

#[derive(serde::Deserialize)]
struct AmountlessOptionBody {
    amount_msat: u64,
}

#[derive(serde::Deserialize)]
struct MppOptionBody {
    amount: u64,
}

#[derive(serde::Deserialize, Default)]
struct PostMeltQuoteOptionsBody {
    mpp: Option<MppOptionBody>,
    #[serde(default)]
    amountless: Option<AmountlessOptionBody>,
}

#[derive(serde::Deserialize)]
struct PostMeltQuoteBolt11Body {
    request: String,
    unit: String,
    #[serde(default)]
    options: Option<PostMeltQuoteOptionsBody>,
}

#[derive(serde::Serialize)]
pub(crate) struct PostMeltQuoteBolt11Response {
    quote: String,
    request: String,
    amount: u64,
    unit: String,
    method: &'static str,
    fee_reserve: u64,
    state: &'static str,
    expiry: i64,
    payment_preimage: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    change: Vec<crate::rest::cashu::BlindSignatureBody>,
}

#[derive(serde::Deserialize)]
struct BlankOutputBody {
    #[serde(default)]
    amount: u64,
    #[serde(rename = "id")]
    keyset_id: String,
    #[serde(rename = "B_")]
    blinded_message: String,
}

#[derive(serde::Deserialize)]
struct PostMeltBolt11Body {
    quote: String,
    inputs: Vec<crate::rest::cashu::ProofBody>,
    #[serde(default)]
    outputs: Option<Vec<BlankOutputBody>>,
    #[serde(default)]
    prefer_async: Option<bool>,
}

fn format_melt_state(state: database::queries::melt_quotes::MeltQuoteState) -> &'static str {
    match state {
        database::queries::melt_quotes::MeltQuoteState::Unpaid => "UNPAID",
        database::queries::melt_quotes::MeltQuoteState::Pending { .. } => "PENDING",
        database::queries::melt_quotes::MeltQuoteState::Paid { .. } => "PAID",
    }
}

fn prefers_respond_async(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get_all("prefer")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|token| {
            token
                .split(';')
                .next()
                .is_some_and(|head| head.trim().eq_ignore_ascii_case("respond-async"))
        })
}

pub(crate) fn format_quote_response(
    quote_id: features::melt::MeltQuoteId,
    quote: &database::queries::melt_quotes::MeltQuote,
    change: Vec<features::swap::IssuedSignature>,
) -> PostMeltQuoteBolt11Response {
    PostMeltQuoteBolt11Response {
        quote: quote_id.to_string(),
        request: quote.request().to_owned(),
        amount: quote.amount(),
        unit: quote.unit().to_string(),
        method: "bolt11",
        fee_reserve: quote.fee_reserve(),
        state: format_melt_state(quote.state()),
        expiry: quote.expires_at().unix_timestamp(),
        payment_preimage: quote
            .preimage()
            .map(database::queries::melt_quotes::PaymentPreimage::to_hex),
        change: change.into_iter().map(crate::rest::cashu::format_signature).collect(),
    }
}

async fn post_melt_quote(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<PostMeltQuoteBolt11Body>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostMeltQuoteBolt11Response>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(PostMeltQuoteBolt11Body { request, unit, options }) =
        body.map_err(crate::rest::cashu::CashuRefusal::from)?;
    let Ok(unit) = unit.parse::<database::queries::keysets::MintUnit>() else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnitUnsupported,
        ));
    };
    if state.operational_controls.snapshot().melt_disabled {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::MeltingDisabled,
        ));
    }
    let options = options.unwrap_or_default();
    let option = match (options.amountless, options.mpp) {
        (None, None) => None,
        (Some(amountless), None) => Some(features::melt::QuoteOption::Amountless {
            amount_milli_satoshis: amountless.amount_msat,
        }),
        (None, Some(mpp)) => {
            Some(features::melt::QuoteOption::Mpp { amount_milli_satoshis: mpp.amount })
        },
        (Some(_), Some(_)) => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::InvoiceAmountMismatch,
            ));
        },
    };
    match features::melt::quote_with_limits(
        &state.database,
        unit,
        request,
        option,
        &state.lightning_node_info,
        &state.melt_limits,
    )
    .await
    .map_err(|error| match error {
        features::melt::QuoteError::Database(database_error) => {
            crate::rest::cashu::CashuRefusal::database(&database_error)
        },
        features::melt::QuoteError::ParseCancelled(cancel_error) => {
            tracing::error!(error = %cancel_error, "bolt11 invoice parsing task was cancelled");
            crate::rest::cashu::CashuRefusal::internal()
        },
    })? {
        features::melt::QuoteOutcome::Quoted { quote_id, quote } => {
            Ok(axum::Json(format_quote_response(quote_id, &quote, Vec::new())))
        },
        features::melt::QuoteOutcome::InvoiceUnreadable => {
            Err(crate::rest::cashu::CashuRefusal::unprocessable("invalid bolt11 invoice"))
        },
        features::melt::QuoteOutcome::WrongNetwork => {
            Err(crate::rest::cashu::CashuRefusal::unprocessable(
                "request: bolt11 invoice network does not match mint",
            ))
        },
        features::melt::QuoteOutcome::SelfPayment => {
            Err(crate::rest::cashu::CashuRefusal::unprocessable(
                "request: cannot pay invoice issued by this mint",
            ))
        },
        features::melt::QuoteOutcome::AmountlessNotSupported => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::AmountlessNotSupported,
            ))
        },
        features::melt::QuoteOutcome::MppNotSupported => {
            Err(crate::rest::cashu::CashuRefusal::unprocessable(
                "request: bolt11 invoice does not support basic_mpp",
            ))
        },
        features::melt::QuoteOutcome::InvoiceAmountMismatch => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::InvoiceAmountMismatch,
            ))
        },
        features::melt::QuoteOutcome::AmountNotRepresentable => {
            Err(crate::rest::cashu::CashuRefusal::unprocessable(
                "amount must be a whole multiple of 1000 msat for unit sat",
            ))
        },
        features::melt::QuoteOutcome::AmountOutOfRange => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::AmountOutOfRange,
            ))
        },
        features::melt::QuoteOutcome::Expired => Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::QuoteExpired,
        )),
        features::melt::QuoteOutcome::AlreadyPending => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::QuotePending,
            ))
        },
        features::melt::QuoteOutcome::AlreadyPaid => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::InvoiceAlreadyPaid,
            ))
        },
        features::melt::QuoteOutcome::MeltDisabled => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MeltingDisabled,
            ))
        },
    }
}

async fn get_melt_quote(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    path: Result<axum::extract::Path<String>, axum::extract::rejection::PathRejection>,
) -> Result<axum::Json<PostMeltQuoteBolt11Response>, crate::rest::cashu::CashuRefusal> {
    let Ok(axum::extract::Path(raw_quote_id)) = path else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownQuote,
        ));
    };
    let Ok(quote_id) = raw_quote_id.parse::<features::melt::MeltQuoteId>() else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownQuote,
        ));
    };
    match features::melt::find_quote(&state.database, quote_id)
        .await
        .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?
    {
        features::melt::FindQuoteOutcome::Found(snapshot) => {
            Ok(axum::Json(format_quote_response(quote_id, &snapshot.quote, snapshot.change)))
        },
        features::melt::FindQuoteOutcome::NotFound => {
            Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::UnknownQuote,
            ))
        },
    }
}

fn parse_blank_output(
    body: BlankOutputBody,
) -> Result<features::melt::BlankOutputInput, crate::rest::cashu::CashuRefusal> {
    let BlankOutputBody { amount, keyset_id, blinded_message } = body;
    if amount != features::melt::BLANK_OUTPUT_AMOUNT {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::AmountOutOfRange,
        ));
    }
    let Ok(keyset_id) = cashu::KeysetId::from_hex(&keyset_id) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownKeyset,
        ));
    };
    let Ok(blinded_message) = cashu::Point::from_hex(&blinded_message) else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::InvalidPoint,
        ));
    };
    Ok(features::melt::BlankOutputInput { keyset_id, blinded_message })
}

fn unpaid_refusal(
    quote: &database::queries::melt_quotes::MeltQuote,
) -> crate::rest::cashu::CashuRefusal {
    if quote.payment_unavailable() {
        return crate::rest::cashu::CashuRefusal::service_unavailable(
            "lightning payments are temporarily unavailable, try again later",
        );
    }
    crate::rest::cashu::CashuRefusal::protocol(
        crate::rest::cashu::CashuProtocolError::LightningPaymentFailed,
    )
}

fn melt_error_refusal(error: &features::melt::MeltError) -> crate::rest::cashu::CashuRefusal {
    match error {
        features::melt::MeltError::Database(database_error) => {
            crate::rest::cashu::CashuRefusal::database(database_error)
        },
        features::melt::MeltError::Derivation(derivation_error) => {
            tracing::error!(error = %derivation_error, "melt keyset derivation failed");
            crate::rest::cashu::CashuRefusal::internal()
        },
        features::melt::MeltError::HashToCurve(hash_error) => {
            tracing::error!(error = %hash_error, "melt hash_to_curve failed");
            crate::rest::cashu::CashuRefusal::internal()
        },
        features::melt::MeltError::CryptoCancelled(cancel_error) => {
            tracing::error!(error = %cancel_error, "melt cryptography task was cancelled");
            crate::rest::cashu::CashuRefusal::internal()
        },
    }
}

async fn post_melt(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    headers: axum::http::HeaderMap,
    body: Result<axum::Json<PostMeltBolt11Body>, axum::extract::rejection::JsonRejection>,
) -> Result<axum::Json<PostMeltQuoteBolt11Response>, crate::rest::cashu::CashuRefusal> {
    let axum::Json(PostMeltBolt11Body { quote: raw_quote_id, inputs, outputs, prefer_async }) =
        body.map_err(crate::rest::cashu::CashuRefusal::from)?;
    let outputs = outputs.unwrap_or_default();
    let prefer_async = prefer_async.unwrap_or(false) || prefers_respond_async(&headers);
    let Ok(quote_id) = raw_quote_id.parse::<features::melt::MeltQuoteId>() else {
        return Err(crate::rest::cashu::CashuRefusal::protocol(
            crate::rest::cashu::CashuProtocolError::UnknownQuote,
        ));
    };
    let inputs = crate::rest::cashu::swap_batch(
        inputs,
        crate::rest::cashu::CashuProtocolError::MaxInputsExceeded,
    )?;
    let outputs = crate::rest::cashu::query_batch(
        outputs,
        crate::rest::cashu::CashuProtocolError::MaxOutputsExceeded,
    )?;
    let staged = crate::rest::cashu::off_the_workers(move || {
        let inputs = features::swap::try_map_swap_batch(inputs, crate::rest::cashu::parse_proof)?;
        let outputs = features::swap::try_map_query_batch(outputs, parse_blank_output)?;
        Ok::<_, crate::rest::cashu::CashuRefusal>(features::melt::stage_melt(
            quote_id, inputs, outputs,
        ))
    })
    .await??
    .map_err(|error| melt_error_refusal(&features::melt::MeltError::HashToCurve(error)))?;

    let outcome = match staged {
        features::melt::StageOutcome::Staged(staged) => features::melt::melt_staged(
            &state.database,
            &state.mint_keys,
            &state.operational_controls,
            staged,
        )
        .await
        .map_err(|error| melt_error_refusal(&error))?,
        features::melt::StageOutcome::Refused(outcome) => outcome,
    };

    let pending_quote = match outcome {
        features::melt::MeltOutcome::Sent { quote } => quote,
        features::melt::MeltOutcome::Replayed { quote, change } => {
            return Ok(axum::Json(format_quote_response(quote_id, &quote, change)));
        },
        features::melt::MeltOutcome::NotFound => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::UnknownQuote,
            ));
        },
        features::melt::MeltOutcome::MeltDisabled => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MeltingDisabled,
            ));
        },
        features::melt::MeltOutcome::QuotePending => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::QuotePending,
            ));
        },
        features::melt::MeltOutcome::AlreadyPaid => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::InvoiceAlreadyPaid,
            ));
        },
        features::melt::MeltOutcome::Expired => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::QuoteExpired,
            ));
        },
        features::melt::MeltOutcome::Unbalanced => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::TransactionUnbalanced,
            ));
        },
        features::melt::MeltOutcome::DuplicateInputs => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::DuplicateInputs,
            ));
        },
        features::melt::MeltOutcome::DuplicateOutputs => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::DuplicateOutputs,
            ));
        },
        features::melt::MeltOutcome::UnknownKeyset => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::UnknownKeyset,
            ));
        },
        features::melt::MeltOutcome::InactiveKeyset => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::InactiveKeyset,
            ));
        },
        features::melt::MeltOutcome::MultipleUnits => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::MultipleUnits,
            ));
        },
        features::melt::MeltOutcome::UnitMismatch => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::UnitMismatch,
            ));
        },
        features::melt::MeltOutcome::ProofVerificationFailed => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::ProofVerificationFailed,
            ));
        },
        features::melt::MeltOutcome::SpendingConditionFailed(error) => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::SpendingConditionFailed(error),
            ));
        },
        features::melt::MeltOutcome::AlreadySpent => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::ProofsAlreadySpent,
            ));
        },
        features::melt::MeltOutcome::ProofsPending => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::ProofsPending,
            ));
        },
        features::melt::MeltOutcome::OutputsAlreadySigned => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::OutputsAlreadySigned,
            ));
        },
        features::melt::MeltOutcome::OutputsPending => {
            return Err(crate::rest::cashu::CashuRefusal::protocol(
                crate::rest::cashu::CashuProtocolError::OutputsPending,
            ));
        },
    };

    if prefer_async {
        return Ok(axum::Json(format_quote_response(quote_id, &pending_quote, Vec::new())));
    }

    let pending_version = pending_quote.state_version();
    let opened = features::melt::watch(
        &state.database,
        &state.melt_quote_watch,
        pending_quote.quote_digest(),
    )
    .await
    .map_err(|error| crate::rest::cashu::CashuRefusal::database(&error))?;
    let (first, mut watcher) = match opened {
        features::watch::Opened::Watching { first, watcher } => (first, watcher),
        features::watch::Opened::NotFound => {
            tracing::warn!("melt quote watch returned NotFound for pending quote");
            return Ok(axum::Json(format_quote_response(quote_id, &pending_quote, Vec::new())));
        },
        features::watch::Opened::Refused(refusal) => {
            tracing::warn!(?refusal, "melt quote watch refused; returning PENDING");
            return Ok(axum::Json(format_quote_response(quote_id, &pending_quote, Vec::new())));
        },
    };
    if first.quote.paid_at().is_some() {
        return Ok(axum::Json(format_quote_response(quote_id, &first.quote, first.change)));
    }
    assert!(first.quote.state_version() >= pending_version);
    if first.quote.state_version() != pending_version {
        return Err(unpaid_refusal(&first.quote));
    }

    let deadline = tokio::time::Instant::now() + MELT_WAIT_MAX;
    for _ in 0..WATCH_UPDATES_MAX {
        match tokio::time::timeout_at(deadline, watcher.next_without_idle()).await {
            Ok(Ok(updated)) => {
                if updated.quote.paid_at().is_some() {
                    return Ok(axum::Json(format_quote_response(
                        quote_id,
                        &updated.quote,
                        updated.change,
                    )));
                }
                assert!(updated.quote.state_version() >= pending_version);
                if updated.quote.state_version() != pending_version {
                    return Err(unpaid_refusal(&updated.quote));
                }
            },
            Ok(Err(error)) => {
                tracing::warn!(?error, "melt quote watch stream ended early; returning PENDING");
                return Ok(axum::Json(format_quote_response(quote_id, &pending_quote, Vec::new())));
            },
            Err(_) => {
                return Ok(axum::Json(format_quote_response(quote_id, &pending_quote, Vec::new())));
            },
        }
    }
    Ok(axum::Json(format_quote_response(quote_id, &pending_quote, Vec::new())))
}
