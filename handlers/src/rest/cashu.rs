const RETRY_AFTER_SECONDS: std::num::NonZeroU64 = std::num::NonZeroU64::new(5).unwrap();

const PROTOCOL_CODE_MIN: u16 = 10_000;

const fn protocol_code(code: u16) -> std::num::NonZeroU16 {
    assert!(code >= PROTOCOL_CODE_MIN);
    match std::num::NonZeroU16::new(code) {
        Some(non_zero) => non_zero,
        None => unreachable!(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CashuProtocolError {
    InvalidPoint,
    ProofVerificationFailed,
    SpendingConditionFailed(cashu::SpendingConditionError),
    InvalidProofSecretLength,
    ProofSecretContainsNul,
    ProofsAlreadySpent,
    ProofsPending,
    OutputsAlreadySigned,
    OutputsPending,
    TransactionUnbalanced,
    AmountOutOfRange,
    DuplicateInputs,
    DuplicateOutputs,
    MultipleUnits,
    UnitMismatch,
    AmountlessNotSupported,
    InvoiceAmountMismatch,
    UnitUnsupported,
    MaxInputsExceeded,
    MaxOutputsExceeded,
    UnknownKeyset,
    InactiveKeyset,
    QuoteNotPaid,
    QuoteAlreadyIssued,
    MintingDisabled,
    LiabilitiesFull,
    LightningPaymentFailed,
    QuotePending,
    InvoiceAlreadyPaid,
    QuoteExpired,
    InvalidMintSignature,
    InvalidMintPubkey,
    MeltingDisabled,
    UnknownQuote,
}

impl CashuProtocolError {
    const fn code(self) -> std::num::NonZeroU16 {
        match self {
            Self::InvalidPoint
            | Self::ProofVerificationFailed
            | Self::SpendingConditionFailed(_)
            | Self::InvalidProofSecretLength
            | Self::ProofSecretContainsNul => const { protocol_code(10001) },
            Self::ProofsAlreadySpent => const { protocol_code(11001) },
            Self::ProofsPending => const { protocol_code(11002) },
            Self::OutputsAlreadySigned => const { protocol_code(11003) },
            Self::OutputsPending => const { protocol_code(11004) },
            Self::TransactionUnbalanced => const { protocol_code(11005) },
            Self::AmountOutOfRange => const { protocol_code(11006) },
            Self::DuplicateInputs => const { protocol_code(11007) },
            Self::DuplicateOutputs => const { protocol_code(11008) },
            Self::MultipleUnits => const { protocol_code(11009) },
            Self::UnitMismatch => const { protocol_code(11010) },
            Self::AmountlessNotSupported => const { protocol_code(11011) },
            Self::InvoiceAmountMismatch => const { protocol_code(11012) },
            Self::UnitUnsupported => const { protocol_code(11013) },
            Self::MaxInputsExceeded => const { protocol_code(11014) },
            Self::MaxOutputsExceeded => const { protocol_code(11015) },
            Self::UnknownKeyset => const { protocol_code(12001) },
            Self::InactiveKeyset => const { protocol_code(12002) },
            Self::QuoteNotPaid => const { protocol_code(20001) },
            Self::QuoteAlreadyIssued => const { protocol_code(20002) },
            Self::MintingDisabled | Self::LiabilitiesFull | Self::MeltingDisabled => {
                const { protocol_code(20003) }
            },
            Self::LightningPaymentFailed => const { protocol_code(20004) },
            Self::QuotePending => const { protocol_code(20005) },
            Self::InvoiceAlreadyPaid => const { protocol_code(20006) },
            Self::QuoteExpired => const { protocol_code(20007) },
            Self::InvalidMintSignature => const { protocol_code(20008) },
            Self::InvalidMintPubkey => const { protocol_code(20009) },
            Self::UnknownQuote => const { protocol_code(50000) },
        }
    }

    const fn detail(self) -> &'static str {
        match self {
            Self::InvalidPoint => "invalid cryptographic point",
            Self::ProofVerificationFailed => "proof verification failed",
            Self::SpendingConditionFailed(error) => error.message(),
            Self::InvalidProofSecretLength => "proof secret is empty or too long",
            Self::ProofSecretContainsNul => "proof secret contains a NUL character",
            Self::ProofsAlreadySpent => "proofs already spent",
            Self::ProofsPending => "proofs are pending",
            Self::OutputsAlreadySigned => "outputs already signed",
            Self::OutputsPending => "outputs are pending",
            Self::TransactionUnbalanced => "transaction is not balanced",
            Self::AmountOutOfRange => "amount outside of limit range",
            Self::DuplicateInputs => "duplicate inputs provided",
            Self::DuplicateOutputs => "duplicate outputs provided",
            Self::MultipleUnits => "inputs or outputs of multiple units",
            Self::UnitMismatch => "inputs and outputs not of same unit",
            Self::AmountlessNotSupported => "amountless invoice is not supported",
            Self::InvoiceAmountMismatch => "amount in request does not equal invoice",
            Self::UnitUnsupported => "unit in request is not supported",
            Self::MaxInputsExceeded => "max inputs exceeded",
            Self::MaxOutputsExceeded => "max outputs exceeded",
            Self::UnknownKeyset => "keyset is not known",
            Self::InactiveKeyset => "keyset is inactive, cannot sign messages",
            Self::QuoteNotPaid => "quote request is not paid",
            Self::QuoteAlreadyIssued => "quote has already been issued",
            Self::MintingDisabled => "minting is disabled",
            Self::LiabilitiesFull => {
                "minting this amount would pass the mint's limit on outstanding ecash"
            },
            Self::LightningPaymentFailed => "lightning payment failed",
            Self::QuotePending => "quote is pending",
            Self::InvoiceAlreadyPaid => "invoice already paid",
            Self::QuoteExpired => "quote is expired",
            Self::InvalidMintSignature => "signature for mint request invalid",
            Self::InvalidMintPubkey => "invalid public key for mint quote",
            Self::MeltingDisabled => "melting is disabled",
            Self::UnknownQuote => "unknown quote",
        }
    }
}

pub(crate) enum CashuRefusal {
    Protocol(CashuProtocolError),
    Operational(OperationalRefusal),
}

pub(crate) struct OperationalRefusal(OperationalKind);

enum OperationalKind {
    Failed { status: axum::http::StatusCode, detail: &'static str },
    ServiceUnavailable { detail: &'static str },
    TooManyRequests { detail: &'static str, retry_after: std::num::NonZeroU64 },
}

impl CashuRefusal {
    pub(crate) const fn protocol(error: CashuProtocolError) -> Self {
        Self::Protocol(error)
    }

    fn operational(status: axum::http::StatusCode, detail: &'static str) -> Self {
        assert!(status.is_client_error() || status.is_server_error());
        assert_ne!(status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert_ne!(status, axum::http::StatusCode::TOO_MANY_REQUESTS);
        assert_ne!(detail, "");
        Self::Operational(OperationalRefusal(OperationalKind::Failed { status, detail }))
    }

    pub(crate) fn database(error: &database::Error) -> Self {
        tracing::error!(%error, "database error");
        let failure = crate::failure::DatabaseFailure::classify(error);
        match failure {
            crate::failure::DatabaseFailure::Unavailable => {
                Self::service_unavailable("service is temporarily unavailable, try again")
            },
            crate::failure::DatabaseFailure::Conflicted => {
                Self::service_unavailable(failure.message())
            },
            crate::failure::DatabaseFailure::CommitUnknown => {
                Self::operational(axum::http::StatusCode::INTERNAL_SERVER_ERROR, failure.message())
            },
            crate::failure::DatabaseFailure::Internal => Self::internal(),
        }
    }

    pub(crate) fn internal() -> Self {
        Self::operational(axum::http::StatusCode::INTERNAL_SERVER_ERROR, crate::failure::INTERNAL)
    }

    pub(crate) fn service_unavailable(detail: &'static str) -> Self {
        assert_ne!(detail, "");
        Self::Operational(OperationalRefusal(OperationalKind::ServiceUnavailable { detail }))
    }

    pub(crate) fn too_many_requests(detail: &'static str) -> Self {
        Self::too_many_requests_after(detail, RETRY_AFTER_SECONDS)
    }

    pub(crate) fn too_many_requests_after(
        detail: &'static str,
        retry_after: std::num::NonZeroU64,
    ) -> Self {
        assert_ne!(detail, "");
        Self::Operational(OperationalRefusal(OperationalKind::TooManyRequests {
            detail,
            retry_after,
        }))
    }

    pub(crate) fn unprocessable(detail: &'static str) -> Self {
        Self::operational(axum::http::StatusCode::UNPROCESSABLE_ENTITY, detail)
    }

    pub(crate) fn not_found() -> Self {
        Self::operational(axum::http::StatusCode::NOT_FOUND, crate::rest::NO_ROUTE_MESSAGE)
    }

    pub(crate) fn method_not_allowed() -> Self {
        Self::operational(
            axum::http::StatusCode::METHOD_NOT_ALLOWED,
            crate::rest::NO_METHOD_MESSAGE,
        )
    }
}

impl From<axum::extract::rejection::BytesRejection> for CashuRefusal {
    fn from(rejection: axum::extract::rejection::BytesRejection) -> Self {
        let status = rejection.status();
        let detail = if status == axum::http::StatusCode::PAYLOAD_TOO_LARGE {
            "request body is too large"
        } else {
            "failed to read request body"
        };
        tracing::warn!(%status, reason = detail, "rejected Cashu request body");
        Self::operational(status, detail)
    }
}

impl From<axum::extract::rejection::JsonRejection> for CashuRefusal {
    fn from(rejection: axum::extract::rejection::JsonRejection) -> Self {
        match rejection {
            axum::extract::rejection::JsonRejection::BytesRejection(bytes) => Self::from(bytes),
            other => {
                let status = other.status();
                let detail = match other {
                    axum::extract::rejection::JsonRejection::JsonDataError(_) => {
                        "request body has invalid JSON fields"
                    },
                    axum::extract::rejection::JsonRejection::JsonSyntaxError(_) => {
                        "request body is not valid JSON"
                    },
                    axum::extract::rejection::JsonRejection::MissingJsonContentType(_) => {
                        "content type must be application/json"
                    },
                    _ => "invalid request body",
                };
                tracing::warn!(%status, reason = detail, "rejected Cashu JSON request");
                Self::operational(status, detail)
            },
        }
    }
}

impl From<axum::extract::ws::rejection::WebSocketUpgradeRejection> for CashuRefusal {
    fn from(rejection: axum::extract::ws::rejection::WebSocketUpgradeRejection) -> Self {
        let status = rejection.status();
        let detail = match rejection {
            axum::extract::ws::rejection::WebSocketUpgradeRejection::MethodNotGet(_)
            | axum::extract::ws::rejection::WebSocketUpgradeRejection::MethodNotConnect(_) => {
                crate::rest::NO_METHOD_MESSAGE
            },
            axum::extract::ws::rejection::WebSocketUpgradeRejection::ConnectionNotUpgradable(_) => {
                "websocket upgrade required"
            },
            _ => "invalid websocket upgrade request",
        };
        tracing::warn!(%status, reason = detail, "rejected Cashu WebSocket upgrade");
        Self::operational(status, detail)
    }
}

#[derive(serde::Serialize)]
struct CashuErrorBody {
    detail: &'static str,
    code: std::num::NonZeroU16,
}

#[derive(serde::Serialize)]
struct OperationalErrorBody {
    detail: &'static str,
}

impl axum::response::IntoResponse for CashuRefusal {
    fn into_response(self) -> axum::response::Response {
        match self {
            Self::Protocol(error) => {
                let code = error.code();
                let detail = error.detail();
                assert!(code.get() >= PROTOCOL_CODE_MIN);
                assert_ne!(detail, "");
                (axum::http::StatusCode::BAD_REQUEST, axum::Json(CashuErrorBody { detail, code }))
                    .into_response()
            },
            Self::Operational(OperationalRefusal(OperationalKind::Failed { status, detail })) => {
                assert!(status.is_client_error() || status.is_server_error());
                assert_ne!(status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
                assert_ne!(status, axum::http::StatusCode::TOO_MANY_REQUESTS);
                assert_ne!(detail, "");
                (status, axum::Json(OperationalErrorBody { detail })).into_response()
            },
            Self::Operational(OperationalRefusal(OperationalKind::ServiceUnavailable {
                detail,
            })) => {
                assert_ne!(detail, "");
                let mut response = (
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    axum::Json(OperationalErrorBody { detail }),
                )
                    .into_response();
                let value = axum::http::HeaderValue::from(RETRY_AFTER_SECONDS.get());
                assert!(
                    response.headers_mut().insert(axum::http::header::RETRY_AFTER, value).is_none()
                );
                response
            },
            Self::Operational(OperationalRefusal(OperationalKind::TooManyRequests {
                detail,
                retry_after,
            })) => {
                assert_ne!(detail, "");
                let mut response = (
                    axum::http::StatusCode::TOO_MANY_REQUESTS,
                    axum::Json(OperationalErrorBody { detail }),
                )
                    .into_response();
                let value = axum::http::HeaderValue::from(retry_after.get());
                assert!(
                    response.headers_mut().insert(axum::http::header::RETRY_AFTER, value).is_none()
                );
                response
            },
        }
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct ProofBody {
    pub(crate) amount: u64,
    #[serde(rename = "id")]
    pub(crate) keyset_id: String,
    pub(crate) secret: String,
    #[serde(rename = "C")]
    pub(crate) signature: String,
    #[serde(default)]
    pub(crate) witness: Option<String>,
}

pub(crate) fn parse_proof(body: ProofBody) -> Result<features::swap::ProofInput, CashuRefusal> {
    let Ok(amount) = database::queries::Denomination::new(body.amount) else {
        return Err(CashuRefusal::protocol(CashuProtocolError::AmountOutOfRange));
    };
    let Ok(keyset_id) = cashu::KeysetId::from_hex(&body.keyset_id) else {
        return Err(CashuRefusal::protocol(CashuProtocolError::UnknownKeyset));
    };
    let secret =
        database::queries::proofs::ProofSecret::try_from(body.secret).map_err(|error| {
            CashuRefusal::protocol(match error {
                database::queries::proofs::TextBoundsError::Text(
                    database::types::NonEmptyTextError::HasNul,
                ) => CashuProtocolError::ProofSecretContainsNul,
                database::queries::proofs::TextBoundsError::Text(
                    database::types::NonEmptyTextError::Empty,
                )
                | database::queries::proofs::TextBoundsError::TooLong { .. } => {
                    CashuProtocolError::InvalidProofSecretLength
                },
            })
        })?;
    let Ok(signature) = cashu::Point::from_hex(&body.signature) else {
        return Err(CashuRefusal::protocol(CashuProtocolError::InvalidPoint));
    };
    let Ok(witness) =
        body.witness.map(database::queries::proofs::ProofWitness::try_from).transpose()
    else {
        return Err(CashuRefusal::protocol(CashuProtocolError::SpendingConditionFailed(
            cashu::SpendingConditionError::MalformedWitness,
        )));
    };
    Ok(features::swap::ProofInput { amount, keyset_id, secret, signature, witness })
}

#[derive(serde::Deserialize, serde::Serialize)]
pub(crate) struct BlindedMessageBody {
    pub(crate) amount: u64,
    #[serde(rename = "id")]
    pub(crate) keyset_id: String,
    #[serde(rename = "B_")]
    pub(crate) blinded_message: String,
}

#[derive(serde::Serialize)]
pub(crate) struct DleqBody {
    #[serde(rename = "e")]
    pub(crate) challenge: String,
    #[serde(rename = "s")]
    pub(crate) response: String,
}

#[derive(serde::Serialize)]
pub(crate) struct BlindSignatureBody {
    pub(crate) amount: u64,
    #[serde(rename = "id")]
    pub(crate) keyset_id: String,
    #[serde(rename = "C_")]
    pub(crate) blinded_signature: String,
    pub(crate) dleq: DleqBody,
}

pub(crate) fn format_signature(signature: features::swap::IssuedSignature) -> BlindSignatureBody {
    BlindSignatureBody {
        amount: signature.amount.get(),
        keyset_id: signature.keyset_id.to_hex(),
        blinded_signature: signature.blinded_signature.to_hex(),
        dleq: DleqBody {
            challenge: signature.dleq.e.to_hex(),
            response: signature.dleq.s.to_hex(),
        },
    }
}

pub(crate) async fn off_the_workers<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, CashuRefusal> {
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => Ok(done),
        Err(error) => match error.try_into_panic() {
            Ok(panicked) => std::panic::resume_unwind(panicked),
            Err(cancelled) => {
                tracing::error!(error = %cancelled, "cashu decoding task was cancelled");
                Err(CashuRefusal::internal())
            },
        },
    }
}

pub(crate) fn swap_batch<T>(
    items: Vec<T>,
    too_large: CashuProtocolError,
) -> Result<features::swap::SwapBatch<T>, CashuRefusal> {
    features::swap::SwapBatch::try_from_vec(items).map_err(|error| {
        CashuRefusal::protocol(match error {
            database::queries::NonEmptyBatchError::Empty => {
                CashuProtocolError::TransactionUnbalanced
            },
            database::queries::NonEmptyBatchError::TooLarge { .. } => too_large,
        })
    })
}

pub(crate) fn query_batch<T>(
    items: Vec<T>,
    too_large: CashuProtocolError,
) -> Result<features::swap::QueryBatch<T>, CashuRefusal> {
    features::swap::QueryBatch::try_from_vec(items).map_err(|_| CashuRefusal::protocol(too_large))
}

pub(crate) fn check_state_batch<T>(
    items: Vec<T>,
    too_large: CashuProtocolError,
) -> Result<features::swap::CheckStateBatch<T>, CashuRefusal> {
    features::swap::CheckStateBatch::try_from_vec(items)
        .map_err(|_| CashuRefusal::protocol(too_large))
}

pub(crate) async fn parse_point_query_batch<T: Send + 'static>(
    items: Vec<T>,
    too_large: CashuProtocolError,
    hex: impl Fn(&T) -> &str + Send + Sync + 'static,
) -> Result<features::swap::QueryBatch<cashu::Point>, CashuRefusal> {
    let batch = query_batch(items, too_large)?;
    let batch_len = batch.len();
    if batch_len == 0 {
        return Ok(features::swap::QueryBatch::try_from_vec(Vec::new())
            .unwrap_or_else(|_| unreachable!("empty batch stays within ARRAY_LENGTH_MAX")));
    }
    let parsed = off_the_workers(move || {
        features::swap::try_map_query_batch(batch, |item| {
            cashu::Point::from_hex(hex(&item))
                .map_err(|_| CashuRefusal::protocol(CashuProtocolError::InvalidPoint))
        })
    })
    .await??;
    assert_eq!(parsed.len(), batch_len);
    Ok(parsed)
}

pub(crate) async fn parse_point_check_state_batch<T: Send + 'static>(
    items: Vec<T>,
    too_large: CashuProtocolError,
    hex: impl Fn(&T) -> &str + Send + Sync + 'static,
) -> Result<features::swap::CheckStateBatch<cashu::Point>, CashuRefusal> {
    let batch = check_state_batch(items, too_large)?;
    let batch_len = batch.len();
    if batch_len == 0 {
        return Ok(features::swap::CheckStateBatch::try_from_vec(Vec::new())
            .unwrap_or_else(|_| unreachable!("empty batch stays within CHECK_STATE_BATCH_MAX")));
    }
    let parsed = off_the_workers(move || {
        features::swap::try_map_check_state_batch(batch, |item| {
            cashu::Point::from_hex(hex(&item))
                .map_err(|_| CashuRefusal::protocol(CashuProtocolError::InvalidPoint))
        })
    })
    .await??;
    assert_eq!(parsed.len(), batch_len);
    Ok(parsed)
}

pub(crate) fn parse_blinded_message(
    body: &BlindedMessageBody,
) -> Result<features::swap::BlindedMessageInput, CashuRefusal> {
    let Ok(amount) = database::queries::Denomination::new(body.amount) else {
        return Err(CashuRefusal::protocol(CashuProtocolError::AmountOutOfRange));
    };
    let Ok(keyset_id) = cashu::KeysetId::from_hex(&body.keyset_id) else {
        return Err(CashuRefusal::protocol(CashuProtocolError::UnknownKeyset));
    };
    let Ok(blinded_message) = cashu::Point::from_hex(&body.blinded_message) else {
        return Err(CashuRefusal::protocol(CashuProtocolError::InvalidPoint));
    };
    Ok(features::swap::BlindedMessageInput { amount, keyset_id, blinded_message })
}

#[cfg(test)]
mod tests {
    use axum::extract::FromRequest as _;
    use axum::response::IntoResponse as _;

    #[test]
    fn parse_proof_maps_protocol_errors() {
        let proof = || super::ProofBody {
            amount: 4,
            keyset_id: "00456a94ab4e1c46".to_owned(),
            secret: "valid-proof-secret".to_owned(),
            signature: "02648eccfa4c026960966276fa5a4cae46ce0fd432211a4f449bf84f13aa5f8303"
                .to_owned(),
            witness: None,
        };
        let Ok(parsed) = super::parse_proof(proof()) else {
            panic!("expected valid proof without witness");
        };
        assert_eq!(parsed.amount.get(), 4);
        assert!(parsed.witness.is_none());

        let with_witness = super::ProofBody {
            secret: "s".repeat(database::queries::proofs::SECRET_BYTES_MAX),
            witness: Some("w".repeat(database::queries::proofs::WITNESS_BYTES_MAX)),
            ..proof()
        };
        let Ok(parsed) = super::parse_proof(with_witness) else {
            panic!("expected valid proof at both byte limits");
        };
        assert_eq!(parsed.secret.as_str().len(), database::queries::proofs::SECRET_BYTES_MAX);
        assert_eq!(
            parsed.witness.unwrap().as_str().len(),
            database::queries::proofs::WITNESS_BYTES_MAX
        );

        let cases = [
            (
                super::ProofBody { amount: 3, ..proof() },
                super::CashuProtocolError::AmountOutOfRange,
            ),
            (
                super::ProofBody { keyset_id: "not-a-keyset".to_owned(), ..proof() },
                super::CashuProtocolError::UnknownKeyset,
            ),
            (
                super::ProofBody { secret: String::new(), ..proof() },
                super::CashuProtocolError::InvalidProofSecretLength,
            ),
            (
                super::ProofBody {
                    secret: "s".repeat(database::queries::proofs::SECRET_BYTES_MAX + 1),
                    ..proof()
                },
                super::CashuProtocolError::InvalidProofSecretLength,
            ),
            (
                super::ProofBody { secret: "a\0b".to_owned(), ..proof() },
                super::CashuProtocolError::ProofSecretContainsNul,
            ),
            (
                super::ProofBody { signature: "not-a-point".to_owned(), ..proof() },
                super::CashuProtocolError::InvalidPoint,
            ),
        ];
        for (body, expected) in cases {
            let Err(super::CashuRefusal::Protocol(error)) = super::parse_proof(body) else {
                panic!("expected {expected:?}");
            };
            assert_eq!(error, expected);
        }

        for witness in [
            String::new(),
            "a\0b".to_owned(),
            "w".repeat(database::queries::proofs::WITNESS_BYTES_MAX + 1),
        ] {
            let body = super::ProofBody { witness: Some(witness), ..proof() };
            assert!(matches!(
                super::parse_proof(body),
                Err(super::CashuRefusal::Protocol(
                    super::CashuProtocolError::SpendingConditionFailed(
                        cashu::SpendingConditionError::MalformedWitness,
                    )
                ))
            ));
        }
    }

    #[test]
    fn proof_failures_share_code_10001_with_distinct_details() {
        let failures = [
            (super::CashuProtocolError::InvalidPoint, "invalid cryptographic point"),
            (super::CashuProtocolError::ProofVerificationFailed, "proof verification failed"),
            (
                super::CashuProtocolError::InvalidProofSecretLength,
                "proof secret is empty or too long",
            ),
            (
                super::CashuProtocolError::ProofSecretContainsNul,
                "proof secret contains a NUL character",
            ),
        ];
        let conditions = [
            (
                cashu::SpendingConditionError::UnsupportedKind,
                "unsupported NUT-10 spending condition kind",
            ),
            (cashu::SpendingConditionError::MalformedSecret, "malformed spending condition"),
            (
                cashu::SpendingConditionError::MalformedWitness,
                "malformed spending condition witness",
            ),
            (
                cashu::SpendingConditionError::TooManySignatures,
                "witness exceeds maximum signature count for spending condition",
            ),
            (
                cashu::SpendingConditionError::VerificationLimitExceeded,
                "spending condition signature verification limit exceeded",
            ),
            (
                cashu::SpendingConditionError::SignatureFlagMismatch,
                "SIG_ALL requires all inputs to share the same spending condition",
            ),
            (
                cashu::SpendingConditionError::InvalidPreimage,
                "HTLC witness preimage does not match hash",
            ),
            (
                cashu::SpendingConditionError::InsufficientSignatures,
                "witness does not satisfy spending condition",
            ),
        ];
        let conditions = conditions.map(|(error, detail)| {
            assert_eq!(error.to_string(), detail);
            (super::CashuProtocolError::SpendingConditionFailed(error), detail)
        });
        let mut details = std::collections::BTreeSet::new();
        for (error, detail) in failures.into_iter().chain(conditions) {
            assert_eq!(error.code().get(), 10001, "{error:?}");
            assert_eq!(error.detail(), detail, "{error:?}");
            assert_ne!(detail, "", "{error:?}");
            assert!(details.insert(detail), "duplicate detail for {error:?}");
        }
    }

    #[test]
    fn disabled_errors_share_code_20003_with_distinct_details() {
        let cases = [
            (super::CashuProtocolError::MintingDisabled, "minting is disabled"),
            (
                super::CashuProtocolError::LiabilitiesFull,
                "minting this amount would pass the mint's limit on outstanding ecash",
            ),
            (super::CashuProtocolError::MeltingDisabled, "melting is disabled"),
        ];
        let mut details = std::collections::BTreeSet::new();
        for (error, detail) in cases {
            assert_eq!(error.code().get(), 20003, "{error:?}");
            assert_eq!(error.detail(), detail, "{error:?}");
            assert_ne!(detail, "", "{error:?}");
            assert!(details.insert(detail), "duplicate detail for {error:?}");
        }
    }

    #[test]
    fn parse_blinded_message_maps_protocol_errors() {
        let valid_point =
            "02648eccfa4c026960966276fa5a4cae46ce0fd432211a4f449bf84f13aa5f8303".to_owned();
        let valid_keyset = "00456a94ab4e1c46".to_owned();

        let bad_amount = super::BlindedMessageBody {
            amount: 3,
            keyset_id: valid_keyset.clone(),
            blinded_message: valid_point.clone(),
        };
        assert!(matches!(
            super::parse_blinded_message(&bad_amount),
            Err(super::CashuRefusal::Protocol(super::CashuProtocolError::AmountOutOfRange))
        ));

        let bad_keyset = super::BlindedMessageBody {
            amount: 4,
            keyset_id: "not-a-keyset".to_owned(),
            blinded_message: valid_point,
        };
        assert!(matches!(
            super::parse_blinded_message(&bad_keyset),
            Err(super::CashuRefusal::Protocol(super::CashuProtocolError::UnknownKeyset))
        ));

        let bad_point = super::BlindedMessageBody {
            amount: 4,
            keyset_id: valid_keyset,
            blinded_message: "not-a-point".to_owned(),
        };
        assert!(matches!(
            super::parse_blinded_message(&bad_point),
            Err(super::CashuRefusal::Protocol(super::CashuProtocolError::InvalidPoint))
        ));
    }

    #[tokio::test]
    async fn invalid_point_and_nut20_protocol_errors_report_expected_codes_and_details() {
        let invalid_point =
            super::CashuRefusal::protocol(super::CashuProtocolError::InvalidPoint).into_response();
        assert_eq!(invalid_point.status(), axum::http::StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(invalid_point.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "detail": "invalid cryptographic point",
                "code": 10001,
            })
        );

        let melting_disabled =
            super::CashuRefusal::protocol(super::CashuProtocolError::MeltingDisabled)
                .into_response();
        assert_eq!(melting_disabled.status(), axum::http::StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(melting_disabled.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "detail": "melting is disabled",
                "code": 20003,
            })
        );

        assert_eq!(super::CashuProtocolError::MintingDisabled.code().get(), 20003);
        assert_eq!(super::CashuProtocolError::LiabilitiesFull.code().get(), 20003);
        assert_eq!(super::CashuProtocolError::InvalidMintSignature.code().get(), 20008);
        assert_eq!(
            super::CashuProtocolError::InvalidMintSignature.detail(),
            "signature for mint request invalid"
        );
        assert_eq!(super::CashuProtocolError::InvalidMintPubkey.code().get(), 20009);
        assert_eq!(
            super::CashuProtocolError::InvalidMintPubkey.detail(),
            "invalid public key for mint quote"
        );
        assert_eq!(super::CashuProtocolError::InvoiceAmountMismatch.code().get(), 11012);
        assert_eq!(
            super::CashuProtocolError::InvoiceAmountMismatch.detail(),
            "amount in request does not equal invoice"
        );
    }

    #[test]
    fn protocol_error_categories_have_unique_nonzero_codes_and_nonempty_details() {
        let all = [
            super::CashuProtocolError::ProofVerificationFailed,
            super::CashuProtocolError::ProofsAlreadySpent,
            super::CashuProtocolError::ProofsPending,
            super::CashuProtocolError::OutputsAlreadySigned,
            super::CashuProtocolError::OutputsPending,
            super::CashuProtocolError::TransactionUnbalanced,
            super::CashuProtocolError::AmountOutOfRange,
            super::CashuProtocolError::DuplicateInputs,
            super::CashuProtocolError::DuplicateOutputs,
            super::CashuProtocolError::MultipleUnits,
            super::CashuProtocolError::UnitMismatch,
            super::CashuProtocolError::AmountlessNotSupported,
            super::CashuProtocolError::InvoiceAmountMismatch,
            super::CashuProtocolError::UnitUnsupported,
            super::CashuProtocolError::MaxInputsExceeded,
            super::CashuProtocolError::MaxOutputsExceeded,
            super::CashuProtocolError::UnknownKeyset,
            super::CashuProtocolError::InactiveKeyset,
            super::CashuProtocolError::QuoteNotPaid,
            super::CashuProtocolError::QuoteAlreadyIssued,
            super::CashuProtocolError::MintingDisabled,
            super::CashuProtocolError::LightningPaymentFailed,
            super::CashuProtocolError::QuotePending,
            super::CashuProtocolError::InvoiceAlreadyPaid,
            super::CashuProtocolError::QuoteExpired,
            super::CashuProtocolError::InvalidMintSignature,
            super::CashuProtocolError::InvalidMintPubkey,
            super::CashuProtocolError::UnknownQuote,
        ];
        let mut codes = std::collections::BTreeSet::new();
        for error in all {
            assert!(error.code().get() >= super::PROTOCOL_CODE_MIN, "{error:?}");
            assert_ne!(error.detail(), "", "{error:?}");
            assert!(codes.insert(error.code()), "duplicate code for {error:?}");
        }
    }

    #[tokio::test]
    async fn json_rejections_map_to_sanitized_operational_responses() {
        use tower::ServiceExt as _;

        #[derive(serde::Deserialize)]
        struct SampleBody {
            _amount: u64,
        }

        let cases = [
            (
                axum::http::Request::post("/v1/mint/quote/bolt11")
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .body(axum::body::Body::from("{not-json"))
                    .unwrap(),
                axum::http::StatusCode::BAD_REQUEST,
                "request body is not valid JSON",
            ),
            (
                axum::http::Request::post("/v1/mint/quote/bolt11")
                    .body(axum::body::Body::from("{}"))
                    .unwrap(),
                axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "content type must be application/json",
            ),
            (
                axum::http::Request::post("/v1/mint/quote/bolt11")
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .body(axum::body::Body::from(r#"{"_amount":"oops"}"#))
                    .unwrap(),
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                "request body has invalid JSON fields",
            ),
        ];

        for (request, expected_status, expected_detail) in cases {
            let rejection =
                axum::Json::<SampleBody>::from_request(request, &()).await.err().unwrap();
            let raw = rejection.body_text();
            let response = super::CashuRefusal::from(rejection).into_response();
            assert_eq!(response.status(), expected_status);
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body, serde_json::json!({ "detail": expected_detail }));
            assert!(body.get("code").is_none(), "{body}");
            assert_ne!(body["detail"].as_str().unwrap(), raw);
        }

        let oversized_router = axum::Router::new()
            .route(
                "/v1/sample",
                axum::routing::post(
                    |body: Result<
                        axum::Json<SampleBody>,
                        axum::extract::rejection::JsonRejection,
                    >| async move {
                        let _ = body.map_err(super::CashuRefusal::from)?;
                        Ok::<_, super::CashuRefusal>(axum::http::StatusCode::OK)
                    },
                ),
            )
            .layer(axum::extract::DefaultBodyLimit::max(4));
        let oversized_request = axum::http::Request::post("/v1/sample")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(r#"{"_amount":12345}"#))
            .unwrap();
        let response = oversized_router.oneshot(oversized_request).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::PAYLOAD_TOO_LARGE);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body, serde_json::json!({ "detail": "request body is too large" }));
        assert!(body.get("code").is_none(), "{body}");
    }

    #[tokio::test]
    async fn websocket_upgrade_rejections_map_to_sanitized_operational_responses() {
        use axum::extract::FromRequestParts as _;

        let cases = [
            (
                axum::http::Request::get("/v1/ws").body(()).unwrap(),
                axum::http::StatusCode::BAD_REQUEST,
                "invalid websocket upgrade request",
            ),
            (
                axum::http::Request::head("/v1/ws").body(()).unwrap(),
                axum::http::StatusCode::METHOD_NOT_ALLOWED,
                crate::rest::NO_METHOD_MESSAGE,
            ),
            (
                axum::http::Request::get("/v1/ws")
                    .version(axum::http::Version::HTTP_10)
                    .header(axum::http::header::CONNECTION, "upgrade")
                    .header(axum::http::header::UPGRADE, "websocket")
                    .header(axum::http::header::SEC_WEBSOCKET_VERSION, "13")
                    .header(axum::http::header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
                    .body(())
                    .unwrap(),
                axum::http::StatusCode::UPGRADE_REQUIRED,
                "websocket upgrade required",
            ),
        ];

        for (request, expected_status, expected_detail) in cases {
            let (mut parts, ()) = request.into_parts();
            let rejection =
                axum::extract::ws::WebSocketUpgrade::from_request_parts(&mut parts, &())
                    .await
                    .err()
                    .unwrap();
            let response = super::CashuRefusal::from(rejection).into_response();
            assert_eq!(response.status(), expected_status);
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body, serde_json::json!({ "detail": expected_detail }));
            assert!(body.get("code").is_none(), "{body}");
        }
    }

    #[tokio::test]
    async fn operational_refusals_omit_code_and_preserve_retry_after_headers() {
        let cases = [
            (
                super::CashuRefusal::unprocessable("invalid bolt11 invoice"),
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                "invalid bolt11 invoice",
                None,
            ),
            (
                super::CashuRefusal::not_found(),
                axum::http::StatusCode::NOT_FOUND,
                crate::rest::NO_ROUTE_MESSAGE,
                None,
            ),
            (
                super::CashuRefusal::method_not_allowed(),
                axum::http::StatusCode::METHOD_NOT_ALLOWED,
                crate::rest::NO_METHOD_MESSAGE,
                None,
            ),
            (
                super::CashuRefusal::operational(
                    axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                    "request body is too large",
                ),
                axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                "request body is too large",
                None,
            ),
            (
                super::CashuRefusal::operational(
                    axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "content type must be application/json",
                ),
                axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "content type must be application/json",
                None,
            ),
            (
                super::CashuRefusal::too_many_requests("rate limited"),
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                "rate limited",
                Some("5"),
            ),
            (
                super::CashuRefusal::too_many_requests_after(
                    "custom retry window",
                    std::num::NonZeroU64::new(42).unwrap(),
                ),
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                "custom retry window",
                Some("42"),
            ),
            (
                super::CashuRefusal::internal(),
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                crate::failure::INTERNAL,
                None,
            ),
            (
                super::CashuRefusal::service_unavailable("temporarily unavailable"),
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "temporarily unavailable",
                Some("5"),
            ),
        ];

        for (refusal, expected_status, expected_detail, expected_retry_after) in cases {
            let response = refusal.into_response();
            assert_eq!(response.status(), expected_status, "{expected_detail}");
            let retry_after = response
                .headers()
                .get(axum::http::header::RETRY_AFTER)
                .map(|value| value.to_str().unwrap());
            assert_eq!(retry_after, expected_retry_after, "{expected_status}");
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body, serde_json::json!({ "detail": expected_detail }), "{expected_status}");
            assert!(body.get("code").is_none(), "{expected_status}: {body}");
        }
    }

    #[test]
    fn swap_batch_validates_bounds_and_maps_protocol_errors() {
        let max_items = features::keysets::ARRAY_LENGTH_MAX_USIZE;

        let Ok(single) =
            super::swap_batch(vec![1_u8], super::CashuProtocolError::MaxInputsExceeded)
        else {
            panic!("expected single-item swap batch to succeed");
        };
        assert_eq!(single.len(), 1);

        let Ok(at_limit) =
            super::swap_batch(vec![0_u8; max_items], super::CashuProtocolError::MaxOutputsExceeded)
        else {
            panic!("expected swap batch at max limit to succeed");
        };
        assert_eq!(at_limit.len(), max_items);

        let Err(super::CashuRefusal::Protocol(error)) =
            super::swap_batch(Vec::<u8>::new(), super::CashuProtocolError::MaxInputsExceeded)
        else {
            panic!("expected empty batch to fail with protocol error");
        };
        assert_eq!(error, super::CashuProtocolError::TransactionUnbalanced);

        let Err(super::CashuRefusal::Protocol(error)) = super::swap_batch(
            vec![0_u8; max_items + 1],
            super::CashuProtocolError::MaxInputsExceeded,
        ) else {
            panic!("expected oversized input batch to fail with protocol error");
        };
        assert_eq!(error, super::CashuProtocolError::MaxInputsExceeded);

        let Err(super::CashuRefusal::Protocol(error)) = super::swap_batch(
            vec![0_u8; max_items + 1],
            super::CashuProtocolError::MaxOutputsExceeded,
        ) else {
            panic!("expected oversized output batch to fail with protocol error");
        };
        assert_eq!(error, super::CashuProtocolError::MaxOutputsExceeded);
    }

    #[test]
    fn query_batch_validates_bounds_and_maps_protocol_errors() {
        let max_items = features::keysets::ARRAY_LENGTH_MAX_USIZE;

        let Ok(empty) =
            super::query_batch(Vec::<u8>::new(), super::CashuProtocolError::MaxOutputsExceeded)
        else {
            panic!("expected empty query batch to succeed");
        };
        assert!(empty.is_empty());

        let Ok(single) =
            super::query_batch(vec![1_u8], super::CashuProtocolError::MaxOutputsExceeded)
        else {
            panic!("expected single-item query batch to succeed");
        };
        assert_eq!(single.len(), 1);

        let Ok(at_limit) = super::query_batch(
            vec![0_u8; max_items],
            super::CashuProtocolError::MaxOutputsExceeded,
        ) else {
            panic!("expected query batch at max limit to succeed");
        };
        assert_eq!(at_limit.len(), max_items);

        let Err(super::CashuRefusal::Protocol(error)) = super::query_batch(
            vec![0_u8; max_items + 1],
            super::CashuProtocolError::MaxInputsExceeded,
        ) else {
            panic!("expected oversized input query batch to fail with protocol error");
        };
        assert_eq!(error, super::CashuProtocolError::MaxInputsExceeded);

        let Err(super::CashuRefusal::Protocol(error)) = super::query_batch(
            vec![0_u8; max_items + 1],
            super::CashuProtocolError::MaxOutputsExceeded,
        ) else {
            panic!("expected oversized output query batch to fail with protocol error");
        };
        assert_eq!(error, super::CashuProtocolError::MaxOutputsExceeded);
    }

    #[tokio::test]
    async fn parse_point_query_batch_decodes_points_and_maps_protocol_errors() {
        struct WrappedPoint {
            hex: String,
        }

        let valid_hex =
            "02648eccfa4c026960966276fa5a4cae46ce0fd432211a4f449bf84f13aa5f8303".to_owned();
        let expected_point = cashu::Point::from_hex(&valid_hex).unwrap();
        let max_items = features::keysets::ARRAY_LENGTH_MAX_USIZE;

        let Ok(empty) = super::parse_point_query_batch(
            Vec::<String>::new(),
            super::CashuProtocolError::MaxInputsExceeded,
            |_| unreachable!("empty query batch must short-circuit before decoding"),
        )
        .await
        else {
            panic!("expected empty query batch to succeed");
        };
        assert!(empty.is_empty());

        let Ok(decoded) = super::parse_point_query_batch(
            vec![valid_hex.clone()],
            super::CashuProtocolError::MaxInputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected valid point query batch to succeed");
        };
        assert_eq!(decoded.as_ref(), &[expected_point]);

        let Ok(wrapped) = super::parse_point_query_batch(
            vec![WrappedPoint { hex: valid_hex.clone() }],
            super::CashuProtocolError::MaxOutputsExceeded,
            |item| item.hex.as_str(),
        )
        .await
        else {
            panic!("expected wrapped point query batch to succeed");
        };
        assert_eq!(wrapped.as_ref(), &[expected_point]);

        let Err(super::CashuRefusal::Protocol(error)) = super::parse_point_query_batch(
            vec![valid_hex.clone(); max_items + 1],
            super::CashuProtocolError::MaxInputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected oversized input query batch to fail");
        };
        assert_eq!(error, super::CashuProtocolError::MaxInputsExceeded);

        let Err(super::CashuRefusal::Protocol(error)) = super::parse_point_query_batch(
            vec![valid_hex.clone(); max_items + 1],
            super::CashuProtocolError::MaxOutputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected oversized output query batch to fail");
        };
        assert_eq!(error, super::CashuProtocolError::MaxOutputsExceeded);

        let Err(super::CashuRefusal::Protocol(error)) = super::parse_point_query_batch(
            vec![valid_hex, "not-a-point".to_owned()],
            super::CashuProtocolError::MaxInputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected invalid point hex to fail");
        };
        assert_eq!(error, super::CashuProtocolError::InvalidPoint);
    }

    #[tokio::test]
    async fn parse_point_query_batch_hundred_items_preserves_order_and_rejects_invalid() {
        let max_items = features::keysets::ARRAY_LENGTH_MAX_USIZE;
        let expected_points: Vec<cashu::Point> = (0..max_items)
            .map(|index| {
                cashu::hash_to_curve(format!("cashu-point-batch-{index}").as_bytes()).unwrap()
            })
            .collect();
        let hexes: Vec<String> = expected_points.iter().map(cashu::Point::to_hex).collect();

        let Ok(small_decoded) = super::parse_point_query_batch(
            hexes[..31].to_vec(),
            super::CashuProtocolError::MaxInputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected 31-item point batch to succeed");
        };
        assert_eq!(small_decoded.as_ref(), &expected_points[..31]);

        let Ok(decoded) = super::parse_point_query_batch(
            hexes.clone(),
            super::CashuProtocolError::MaxInputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected 100-item point batch to succeed");
        };
        assert_eq!(decoded.as_ref(), expected_points.as_slice());

        let mut with_invalid = hexes;
        with_invalid[17] = "not-a-point".to_owned();
        with_invalid[83] = "also-not-a-point".to_owned();
        let Err(super::CashuRefusal::Protocol(error)) = super::parse_point_query_batch(
            with_invalid,
            super::CashuProtocolError::MaxOutputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected 100-item batch with invalid points to fail");
        };
        assert_eq!(error, super::CashuProtocolError::InvalidPoint);
    }

    #[tokio::test]
    async fn parse_point_check_state_batch_accepts_up_to_1000_and_rejects_1001() {
        let max_items = features::swap::CHECK_STATE_BATCH_MAX;
        assert_eq!(max_items, 1000);
        let expected_points: Vec<cashu::Point> = (0..max_items)
            .map(|index| {
                cashu::hash_to_curve(format!("cashu-checkstate-batch-{index}").as_bytes()).unwrap()
            })
            .collect();
        let hexes: Vec<String> = expected_points.iter().map(cashu::Point::to_hex).collect();

        let Ok(nutshell_batch) = super::parse_point_check_state_batch(
            hexes[..200].to_vec(),
            super::CashuProtocolError::MaxInputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected 200-item checkstate batch to succeed");
        };
        assert_eq!(nutshell_batch.as_ref(), &expected_points[..200]);

        let Ok(cdk_batch) = super::parse_point_check_state_batch(
            hexes.clone(),
            super::CashuProtocolError::MaxInputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected 1000-item checkstate batch to succeed");
        };
        assert_eq!(cdk_batch.as_ref(), expected_points.as_slice());

        let mut over_limit = hexes.clone();
        over_limit.push(hexes[0].clone());
        let Err(super::CashuRefusal::Protocol(error)) = super::parse_point_check_state_batch(
            over_limit,
            super::CashuProtocolError::MaxInputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected 1001-item checkstate batch to fail");
        };
        assert_eq!(error, super::CashuProtocolError::MaxInputsExceeded);

        let mut with_invalid = hexes;
        with_invalid[512] = "not-a-point".to_owned();
        let Err(super::CashuRefusal::Protocol(error)) = super::parse_point_check_state_batch(
            with_invalid,
            super::CashuProtocolError::MaxInputsExceeded,
            String::as_str,
        )
        .await
        else {
            panic!("expected invalid point in 1000-item checkstate batch to fail");
        };
        assert_eq!(error, super::CashuProtocolError::InvalidPoint);
    }
}
