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
    MaxInputsExceeded,
    MaxOutputsExceeded,
    UnknownKeyset,
    InactiveKeyset,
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
            Self::MaxInputsExceeded => 11014,
            Self::MaxOutputsExceeded => 11015,
            Self::UnknownKeyset => 12001,
            Self::InactiveKeyset => 12002,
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
            Self::MaxInputsExceeded => "max inputs exceeded",
            Self::MaxOutputsExceeded => "max outputs exceeded",
            Self::UnknownKeyset => "keyset is not known",
            Self::InactiveKeyset => "keyset is inactive, cannot sign messages",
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
