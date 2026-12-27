pub type PoolError = diesel_async::pooled_connection::deadpool::PoolError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolOptionsError {
    InvalidName,
    TooManyConnections(u16),
}

impl std::fmt::Display for PoolOptionsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidName => {
                formatter.write_str("a pool's name is lowercase words joined by '-'")
            },
            Self::TooManyConnections(connections) => write!(
                formatter,
                "a pool of {connections} connections, over the {} allowed",
                crate::CONNECTIONS_MAX,
            ),
        }
    }
}

impl std::error::Error for PoolOptionsError {}

#[derive(Debug)]
pub struct BuildError(pub(crate) BuildFailure);

#[derive(Debug)]
pub(crate) enum BuildFailure {
    UrlTooLong(usize),

    Unreadable(tokio_postgres::Error),

    TooManyHosts(usize),

    NoHost,

    EmptyHost,

    MismatchedHostaddrs { hosts: usize, hostaddrs: usize },

    ChannelBindingWithoutTls,

    TlsOverUnixSocket,

    DirectTlsWithoutRequire,
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            BuildFailure::UrlTooLong(bytes) => write!(
                formatter,
                "the database URL is {bytes} bytes, over the {} allowed",
                crate::URL_BYTES_MAX,
            ),
            BuildFailure::Unreadable(error) => {
                write!(formatter, "the database URL can't be read: {error}")?;
                match std::error::Error::source(error) {
                    Some(cause) => write!(formatter, ": {cause}"),
                    None => Ok(()),
                }
            },
            BuildFailure::TooManyHosts(hosts) => write!(
                formatter,
                "the database URL names {hosts} hosts, over the {} allowed",
                crate::HOSTS_MAX,
            ),
            BuildFailure::NoHost => formatter
                .write_str("the database URL names no host, so every connection would fail"),
            BuildFailure::EmptyHost => {
                formatter.write_str("the database URL has an empty host in its host list")
            },
            BuildFailure::MismatchedHostaddrs { hosts, hostaddrs } => write!(
                formatter,
                "the database URL names {hosts} hosts and {hostaddrs} hostaddrs, which must match"
            ),
            BuildFailure::ChannelBindingWithoutTls => formatter.write_str(
                "the database URL sets channel_binding=require with sslmode=disable, so every \
                 connection would fail",
            ),
            BuildFailure::TlsOverUnixSocket => formatter.write_str(
                "the database URL requires TLS and names only Unix sockets, which have none, so \
                 every connection would fail",
            ),
            BuildFailure::DirectTlsWithoutRequire => formatter.write_str(
                "the database URL sets sslnegotiation=direct with sslmode=prefer, so every \
                 connection would fail",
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

    #[must_use]
    pub fn unique_violation_constraint(&self) -> Option<&str> {
        match self {
            Self::Query(diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::UniqueViolation,
                info,
            )) => info.constraint_name(),
            _ => None,
        }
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

pub(crate) const IDLE_IN_TRANSACTION_TIMEOUT_MESSAGE: &str =
    "terminating connection due to idle-in-transaction timeout";

const CONNECTION_CLOSED_MESSAGE: &str = "connection closed";

pub(crate) fn is_idle_in_transaction_timeout(error: &diesel::result::Error) -> bool {
    let diesel::result::Error::DatabaseError(diesel::result::DatabaseErrorKind::Unknown, info) =
        error
    else {
        return false;
    };
    info.message() == IDLE_IN_TRANSACTION_TIMEOUT_MESSAGE
        && info.details().is_none()
        && info.hint().is_none()
        && info.table_name().is_none()
        && info.column_name().is_none()
        && info.constraint_name().is_none()
        && info.statement_position().is_none()
}

pub(crate) fn is_connection_closed(error: &diesel::result::Error) -> bool {
    matches!(
        error,
        diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::UnableToSendCommand,
            info,
        ) if info.message() == CONNECTION_CLOSED_MESSAGE
    )
}

#[derive(Debug)]
pub enum Failure {
    IdleInTransactionTimeout(diesel::result::Error),

    Other(diesel::result::Error),
}

#[derive(Debug, Clone, Copy)]
pub enum AbortedCause {
    Kind(diesel::result::DatabaseErrorKind),

    IdleInTransactionTimeout,
}

#[derive(Debug)]
pub enum Refusal {
    Query(diesel::result::Error),

    IdleInTransactionTimeout(diesel::result::Error),

    Aborted { first: diesel::result::DatabaseErrorKind, own: AbortedCause },

    RowCount { expected: std::ops::RangeInclusive<usize>, found: Found },
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Query(error) | Refusal::IdleInTransactionTimeout(error) => Self::Query(error),
            Refusal::Aborted { first, own: _ } => Self::Aborted(first),
            Refusal::RowCount { expected, found } => Self::RowCount { expected, found },
        }
    }
}
