pub type PoolError = diesel_async::pooled_connection::deadpool::PoolError;

#[derive(Debug)]
pub struct BuildError(pub(crate) BuildFailure);

#[derive(Debug)]
pub(crate) enum BuildFailure {
    Unreadable(tokio_postgres::Error),

    NoHost,

    RequiresTls(&'static str),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            BuildFailure::Unreadable(error) => {
                write!(formatter, "the database URL can't be read: {error}")?;
                match std::error::Error::source(error) {
                    Some(cause) => write!(formatter, ": {cause}"),
                    None => Ok(()),
                }
            },
            BuildFailure::NoHost => formatter
                .write_str("the database URL names no host, so every connection would fail"),
            BuildFailure::RequiresTls(setting) => write!(
                formatter,
                "the database URL sets {setting}=require, and this client has no TLS, so every \
                 connection would fail"
            ),
        }
    }
}

impl std::error::Error for BuildError {}

#[derive(Debug)]
pub enum Error {
    Pool(PoolError),

    Query(diesel::result::Error),

    RowCount { expected: std::ops::RangeInclusive<usize>, found: Found },

    Aborted(diesel::result::DatabaseErrorKind),

    CommitUnknown(diesel::result::Error),
}

impl Error {
    #[must_use]
    pub const fn is_serialization_failure(&self) -> bool {
        matches!(
            self,
            Self::Query(diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::SerializationFailure,
                _
            )) | Self::Aborted(diesel::result::DatabaseErrorKind::SerializationFailure)
        )
    }

    pub(crate) fn serialization_failure(self) -> Result<SerializationFailure, Self> {
        if self.is_serialization_failure() { Ok(SerializationFailure(self)) } else { Err(self) }
    }
}

pub(crate) struct SerializationFailure(Error);

impl SerializationFailure {
    pub(crate) fn into_error(self) -> Error {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Found {
    Exactly(usize),
    PastMax,
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pool(error) => {
                write!(formatter, "could not take a connection from the pool: {error}")
            },
            Self::Query(error) => write!(formatter, "{error}"),
            Self::RowCount { expected, found } => {
                let (least, most) = (expected.start(), expected.end());
                write!(formatter, "expected ")?;
                if least == most {
                    write!(formatter, "{most}")?;
                } else if *least == 0 {
                    write!(formatter, "at most {most}")?;
                } else {
                    write!(formatter, "{least} to {most}")?;
                }
                let noun = if *most == 1 { "row" } else { "rows" };
                match found {
                    Found::Exactly(rows) => {
                        write!(formatter, " {noun}, and the statement had {rows}")
                    },
                    Found::PastMax => {
                        write!(formatter, " {noun}, and the statement had more than {most}")
                    },
                }
            },
            Self::Aborted(kind) => write!(
                formatter,
                "a statement failed ({kind:?}) and the closure went on as if it hadn't, but the \
                 server had aborted the transaction there, so nothing was committed"
            ),
            Self::CommitUnknown(error) => write!(
                formatter,
                "the COMMIT failed without the server refusing it ({error}), so the transaction \
                 may have committed"
            ),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug)]
pub enum Refusal {
    Query(diesel::result::Error),

    Aborted { first: diesel::result::DatabaseErrorKind, own: diesel::result::DatabaseErrorKind },

    RowCount { expected: std::ops::RangeInclusive<usize>, found: Found },
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Query(error) => Self::Query(error),
            Refusal::Aborted { first, own: _ } => Self::Aborted(first),
            Refusal::RowCount { expected, found } => Self::RowCount { expected, found },
        }
    }
}
