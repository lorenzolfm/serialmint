//! What either transport tells a client when a request fails other than by a field: a failure of
//! the database, as what the client can do about it, a failure of a sample's feature, and a
//! feature's refusal. Each is written once, and each transport gives it only its own code, so that
//! the two can't drift apart.

use scaffold::features::samples;

/// What a failure of the server's own is, which the client can do nothing about.
pub(crate) const INTERNAL: &str = "internal error";

/// A failure of the database, as what the client can do about it.
#[derive(Clone, Copy)]
pub(crate) enum DatabaseFailure {
    /// No connection, so nothing ran, and the same request can come again.
    Unavailable,
    /// Every attempt failed to serialize, so nothing committed, and the same request can get
    /// through once the others have.
    Conflicted,
    /// The change may have committed, so a request that makes one again may make it twice.
    CommitUnknown,
    /// A statement that failed, or that touched other rows than it should: the server's own.
    Internal,
}

impl DatabaseFailure {
    /// Each variant by name, and no wildcard, so that one added to `database::Error` fails to
    /// compile here until it has a failure.
    pub(crate) fn of(error: &database::Error) -> Self {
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

    /// What the client reads, which says no more of the error than what it can do about it. The
    /// error can name the schema and the values in a statement, so each transport logs it and
    /// doesn't send it to the client.
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "the database is unavailable, try again",
            Self::Conflicted => "the request conflicted with others, try again",
            Self::CommitUnknown => "the change may or may not have been made",
            Self::Internal => INTERNAL,
        }
    }
}

/// A failure of a sample's feature, as what the client can do about it: the database's, or the
/// server's own, as a secret or a note that didn't seal or open is.
pub(crate) enum SampleFailure<'error> {
    Database(&'error database::Error),
    Internal,
}

impl SampleFailure<'_> {
    /// Each variant by name, and no wildcard, so that one added to the feature's error fails to
    /// compile here until it has a failure.
    pub(crate) const fn of(error: &samples::Error) -> SampleFailure<'_> {
        match error {
            samples::Error::Database(error) => SampleFailure::Database(error),
            samples::Error::Seal(_)
            | samples::Error::Open(_)
            | samples::Error::NotText(_)
            | samples::Error::TagNotSecret => SampleFailure::Internal,
        }
    }
}

/// A refusal of a sample's feature, which each transport gives its own code, through an exhaustive
/// match, so that a refusal and its message can't be paired with another's code.
#[derive(Clone, Copy)]
pub(crate) enum SampleRefusal {
    /// No sample has the public id, to a read and to an archive alike.
    NotFound,
    /// An archive of an archived sample, which leaves it as it was.
    ArchivedAlready,
    /// A create with a secret that another sample has, in some case, which writes nothing.
    SecretTaken,
}

impl SampleRefusal {
    /// What the client reads, the same over either transport.
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::NotFound => "no sample has that public_id",
            Self::ArchivedAlready => "the sample is archived already",
            Self::SecretTaken => "another sample has that secret",
        }
    }
}
