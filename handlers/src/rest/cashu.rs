#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CashuProtocolError {
    ProofVerificationFailed,
    ProofsAlreadySpent,
    ProofsPending,
    OutputsAlreadySigned,
    TransactionUnbalanced,
    AmountOutOfRange,
    DuplicateInputs,
    DuplicateOutputs,
    MultipleUnits,
    UnitMismatch,
    UnitUnsupported,
    MaxInputsExceeded,
    MaxOutputsExceeded,
    UnknownKeyset,
    InactiveKeyset,
    QuoteNotPaid,
    QuoteAlreadyIssued,
    QuoteExpired,
    UnknownQuote,
}

impl CashuProtocolError {
    const fn code(self) -> u16 {
        match self {
            Self::ProofVerificationFailed => 10001,
            Self::ProofsAlreadySpent => 11001,
            Self::ProofsPending => 11002,
            Self::OutputsAlreadySigned => 11003,
            Self::TransactionUnbalanced => 11005,
            Self::AmountOutOfRange => 11006,
            Self::DuplicateInputs => 11007,
            Self::DuplicateOutputs => 11008,
            Self::MultipleUnits => 11009,
            Self::UnitMismatch => 11010,
            Self::UnitUnsupported => 11013,
            Self::MaxInputsExceeded => 11014,
            Self::MaxOutputsExceeded => 11015,
            Self::UnknownKeyset => 12001,
            Self::InactiveKeyset => 12002,
            Self::QuoteNotPaid => 20001,
            Self::QuoteAlreadyIssued => 20002,
            Self::QuoteExpired => 20007,
            Self::UnknownQuote => 50000,
        }
    }

    const fn detail(self) -> &'static str {
        match self {
            Self::ProofVerificationFailed => "proof verification failed",
            Self::ProofsAlreadySpent => "proofs already spent",
            Self::ProofsPending => "proofs are pending",
            Self::OutputsAlreadySigned => "outputs already signed",
            Self::TransactionUnbalanced => "transaction is not balanced",
            Self::AmountOutOfRange => "amount outside of limit range",
            Self::DuplicateInputs => "duplicate inputs provided",
            Self::DuplicateOutputs => "duplicate outputs provided",
            Self::MultipleUnits => "inputs or outputs of multiple units",
            Self::UnitMismatch => "inputs and outputs not of same unit",
            Self::UnitUnsupported => "unit in request is not supported",
            Self::MaxInputsExceeded => "max inputs exceeded",
            Self::MaxOutputsExceeded => "max outputs exceeded",
            Self::UnknownKeyset => "keyset is not known",
            Self::InactiveKeyset => "keyset is inactive, cannot sign messages",
            Self::QuoteNotPaid => "quote request is not paid",
            Self::QuoteAlreadyIssued => "quote has already been issued",
            Self::QuoteExpired => "quote is expired",
            Self::UnknownQuote => "unknown quote",
        }
    }
}

pub(crate) enum CashuRefusal {
    Protocol(CashuProtocolError),
    Transport(crate::rest::Refusal),
}

impl CashuRefusal {
    pub(crate) const fn protocol(error: CashuProtocolError) -> Self {
        Self::Protocol(error)
    }

    pub(crate) fn database(error: &database::Error) -> Self {
        Self::Transport(crate::rest::database_refusal(error))
    }

    pub(crate) fn internal() -> Self {
        Self::Transport(crate::rest::Refusal::internal())
    }

    pub(crate) fn service_unavailable(message: &'static str) -> Self {
        Self::Transport(crate::rest::Refusal::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            message,
        ))
    }

    pub(crate) fn unprocessable(message: impl Into<String>) -> Self {
        Self::Transport(crate::rest::Refusal::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            message,
        ))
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
            Self::Transport(refusal) => refusal.into_response(),
        }
    }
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
        return Err(CashuRefusal::protocol(CashuProtocolError::ProofVerificationFailed));
    };
    Ok(features::swap::BlindedMessageInput { amount, keyset_id, blinded_message })
}

#[cfg(test)]
mod tests {
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn off_the_workers_runs_on_blocking_pool() {
        let worker_thread = std::thread::current().id();
        let blocking_thread = super::off_the_workers(|| std::thread::current().id())
            .await
            .unwrap_or_else(|_| panic!("off_the_workers should not be cancelled"));
        assert_ne!(blocking_thread, worker_thread);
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
            Err(super::CashuRefusal::Protocol(super::CashuProtocolError::ProofVerificationFailed))
        ));
    }
}
