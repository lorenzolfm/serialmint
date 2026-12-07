#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CashuProtocolError {
    UnknownKeyset,
}

impl CashuProtocolError {
    const fn code(self) -> u16 {
        match self {
            Self::UnknownKeyset => 12001,
        }
    }

    const fn detail(self) -> &'static str {
        match self {
            Self::UnknownKeyset => "keyset is not known",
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
