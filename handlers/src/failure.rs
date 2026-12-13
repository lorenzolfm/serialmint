pub(crate) const INTERNAL: &str = "internal error";

#[derive(Clone, Copy)]
pub(crate) enum DatabaseFailure {
    Unavailable,
    Conflicted,
    CommitUnknown,
    Internal,
}

impl DatabaseFailure {
    pub(crate) fn classify(error: &database::Error) -> Self {
        match error {
            database::Error::Pool(_) => Self::Unavailable,
            database::Error::Query(_) | database::Error::Aborted(_)
                if error.is_serialization_failure() =>
            {
                Self::Conflicted
            },
            database::Error::CommitUnknown(_) => Self::CommitUnknown,
            database::Error::Query(_)
            | database::Error::Aborted(_)
            | database::Error::RowCount { .. } => Self::Internal,
        }
    }

    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "the database is unavailable, try again",
            Self::Conflicted => "the request conflicted with others, try again",
            Self::CommitUnknown => "the change may or may not have been made",
            Self::Internal => INTERNAL,
        }
    }
}
