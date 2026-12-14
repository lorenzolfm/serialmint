pub(crate) const GENERIC_ERROR_CODE: u16 = 0;

const RETRY_AFTER_SECONDS: std::num::NonZeroU64 = std::num::NonZeroU64::new(5).unwrap();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CashuProtocolError {
    InvalidPoint,
    ProofVerificationFailed,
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
    LightningPaymentFailed,
    QuotePending,
    InvoiceAlreadyPaid,
    QuoteExpired,
    InvalidMintSignature,
    InvalidMintPubkey,
    UnknownQuote,
}

impl CashuProtocolError {
    const fn code(self) -> u16 {
        match self {
            Self::InvalidPoint => 10000,
            Self::ProofVerificationFailed => 10001,
            Self::ProofsAlreadySpent => 11001,
            Self::ProofsPending => 11002,
            Self::OutputsAlreadySigned => 11003,
            Self::OutputsPending => 11004,
            Self::TransactionUnbalanced => 11005,
            Self::AmountOutOfRange => 11006,
            Self::DuplicateInputs => 11007,
            Self::DuplicateOutputs => 11008,
            Self::MultipleUnits => 11009,
            Self::UnitMismatch => 11010,
            Self::AmountlessNotSupported => 11011,
            Self::InvoiceAmountMismatch => 11012,
            Self::UnitUnsupported => 11013,
            Self::MaxInputsExceeded => 11014,
            Self::MaxOutputsExceeded => 11015,
            Self::UnknownKeyset => 12001,
            Self::InactiveKeyset => 12002,
            Self::QuoteNotPaid => 20001,
            Self::QuoteAlreadyIssued => 20002,
            Self::LightningPaymentFailed => 20004,
            Self::QuotePending => 20005,
            Self::InvoiceAlreadyPaid => 20006,
            Self::QuoteExpired => 20007,
            Self::InvalidMintSignature => 20008,
            Self::InvalidMintPubkey => 20009,
            Self::UnknownQuote => 50000,
        }
    }

    const fn detail(self) -> &'static str {
        match self {
            Self::InvalidPoint => "invalid cryptographic point",
            Self::ProofVerificationFailed => "proof verification failed",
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
            Self::LightningPaymentFailed => "lightning payment failed",
            Self::QuotePending => "quote is pending",
            Self::InvoiceAlreadyPaid => "invoice already paid",
            Self::QuoteExpired => "quote is expired",
            Self::InvalidMintSignature => "signature for mint request invalid",
            Self::InvalidMintPubkey => "invalid public key for mint quote",
            Self::UnknownQuote => "unknown quote",
        }
    }
}

pub(crate) enum CashuRefusal {
    Protocol(CashuProtocolError),
    Operational {
        status: axum::http::StatusCode,
        code: u16,
        detail: &'static str,
        retry_after_seconds: Option<std::num::NonZeroU64>,
    },
}

impl CashuRefusal {
    pub(crate) const fn protocol(error: CashuProtocolError) -> Self {
        Self::Protocol(error)
    }

    const fn operational(status: axum::http::StatusCode, detail: &'static str) -> Self {
        Self::Operational { status, code: GENERIC_ERROR_CODE, detail, retry_after_seconds: None }
    }

    pub(crate) fn database(error: &database::Error) -> Self {
        tracing::error!(%error, "database error");
        match crate::failure::DatabaseFailure::classify(error) {
            crate::failure::DatabaseFailure::Unavailable => {
                Self::service_unavailable("service is temporarily unavailable, try again")
            },
            crate::failure::DatabaseFailure::Conflicted => {
                Self::service_unavailable("the request conflicted with others, try again")
            },
            crate::failure::DatabaseFailure::CommitUnknown => Self::operational(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "the change may or may not have been made",
            ),
            crate::failure::DatabaseFailure::Internal => Self::internal(),
        }
    }

    pub(crate) const fn internal() -> Self {
        Self::operational(axum::http::StatusCode::INTERNAL_SERVER_ERROR, crate::failure::INTERNAL)
    }

    pub(crate) const fn service_unavailable(detail: &'static str) -> Self {
        Self::Operational {
            status: axum::http::StatusCode::SERVICE_UNAVAILABLE,
            code: GENERIC_ERROR_CODE,
            detail,
            retry_after_seconds: Some(RETRY_AFTER_SECONDS),
        }
    }

    pub(crate) const fn unprocessable(detail: &'static str) -> Self {
        Self::operational(axum::http::StatusCode::UNPROCESSABLE_ENTITY, detail)
    }

    pub(crate) const fn not_found() -> Self {
        Self::operational(axum::http::StatusCode::NOT_FOUND, "no route has that path")
    }

    pub(crate) const fn method_not_allowed() -> Self {
        Self::operational(
            axum::http::StatusCode::METHOD_NOT_ALLOWED,
            "the route doesn't take that method",
        )
    }
}

impl From<axum::extract::rejection::BytesRejection> for CashuRefusal {
    fn from(rejection: axum::extract::rejection::BytesRejection) -> Self {
        let status = rejection.status();
        tracing::warn!(%status, error = %rejection.body_text(), "rejected Cashu request body");
        let detail = if status == axum::http::StatusCode::PAYLOAD_TOO_LARGE {
            "request body is too large"
        } else {
            "failed to read request body"
        };
        Self::operational(status, detail)
    }
}

impl From<axum::extract::rejection::JsonRejection> for CashuRefusal {
    fn from(rejection: axum::extract::rejection::JsonRejection) -> Self {
        match rejection {
            axum::extract::rejection::JsonRejection::BytesRejection(bytes) => Self::from(bytes),
            other => {
                let status = other.status();
                tracing::warn!(
                    %status,
                    error = %other.body_text(),
                    "rejected Cashu JSON request"
                );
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
                Self::operational(status, detail)
            },
        }
    }
}

#[derive(serde::Serialize)]
struct CashuErrorBody {
    detail: &'static str,
    code: u16,
}

impl axum::response::IntoResponse for CashuRefusal {
    fn into_response(self) -> axum::response::Response {
        match self {
            Self::Protocol(error) => (
                axum::http::StatusCode::BAD_REQUEST,
                axum::Json(CashuErrorBody { detail: error.detail(), code: error.code() }),
            )
                .into_response(),
            Self::Operational { status, code, detail, retry_after_seconds } => {
                let mut response =
                    (status, axum::Json(CashuErrorBody { detail, code })).into_response();
                if let Some(retry_after_seconds) = retry_after_seconds {
                    let value = axum::http::HeaderValue::from(retry_after_seconds.get());
                    drop(response.headers_mut().insert(axum::http::header::RETRY_AFTER, value));
                }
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
        return Err(CashuRefusal::protocol(CashuProtocolError::ProofVerificationFailed));
    };
    let Ok(keyset_id) = cashu::KeysetId::from_hex(&body.keyset_id) else {
        return Err(CashuRefusal::protocol(CashuProtocolError::UnknownKeyset));
    };
    let Ok(secret) = database::queries::proofs::ProofSecret::try_from(body.secret) else {
        return Err(CashuRefusal::protocol(CashuProtocolError::ProofVerificationFailed));
    };
    let Ok(signature) = cashu::Point::from_hex(&body.signature) else {
        return Err(CashuRefusal::protocol(CashuProtocolError::ProofVerificationFailed));
    };
    let witness = match body.witness {
        Some(text) => match database::queries::proofs::ProofWitness::try_from(text) {
            Ok(witness) => Some(witness),
            Err(_) => {
                return Err(CashuRefusal::protocol(CashuProtocolError::ProofVerificationFailed));
            },
        },
        None => None,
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

    #[test]
    fn invalid_point_and_nut20_protocol_errors_report_expected_codes_and_details() {
        assert_eq!(super::CashuProtocolError::InvalidPoint.code(), 10000);
        assert_eq!(super::CashuProtocolError::InvalidPoint.detail(), "invalid cryptographic point");
        assert_eq!(super::CashuProtocolError::InvalidMintSignature.code(), 20008);
        assert_eq!(
            super::CashuProtocolError::InvalidMintSignature.detail(),
            "signature for mint request invalid"
        );
        assert_eq!(super::CashuProtocolError::InvalidMintPubkey.code(), 20009);
        assert_eq!(
            super::CashuProtocolError::InvalidMintPubkey.detail(),
            "invalid public key for mint quote"
        );
        assert_eq!(super::CashuProtocolError::InvoiceAmountMismatch.code(), 11012);
        assert_eq!(
            super::CashuProtocolError::InvoiceAmountMismatch.detail(),
            "amount in request does not equal invoice"
        );
    }

    #[tokio::test]
    async fn json_rejections_map_to_sanitized_nut00_responses() {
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
            assert_eq!(
                body,
                serde_json::json!({
                    "detail": expected_detail,
                    "code": super::GENERIC_ERROR_CODE,
                })
            );
            assert_ne!(body["detail"].as_str().unwrap(), raw);
        }
    }
}
