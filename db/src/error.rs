use std::{fmt, ops::RangeInclusive};

use diesel::result::{DatabaseErrorKind, Error as DieselError};

/// What taking a connection from the pool can fail with, among them its `wait_timeout`.
pub type PoolError = diesel_async::pooled_connection::deadpool::PoolError;

/// What building a [`crate::Db`] fails with: a URL that Postgres's client can't read, one that
/// names no host, or one that requires TLS, which this client has none of. It says what was wrong
/// as the client gives it, which names an option, or at most one character of a `key=value` string,
/// and not the URL, which can hold a password. One kind of error, as a caller can only stop and
/// print it.
#[derive(Debug)]
pub struct BuildError(pub(crate) BuildFailure);

#[derive(Debug)]
pub(crate) enum BuildFailure {
    Unreadable(tokio_postgres::Error),

    /// Neither a host nor a `hostaddr`, which the client refuses to connect to.
    NoHost,

    /// The setting, such as `sslmode`, that the URL sets to `require`.
    RequiresTls(&'static str),
}

impl fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            BuildFailure::Unreadable(error) => {
                // The client's own message is only its kind, "invalid connection string", and
                // what was wrong is its source.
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
    /// No connection to run the transaction on.
    Pool(PoolError),

    /// What a statement, or the transaction around it, failed with.
    Query(DieselError),

    /// A statement read, returned or touched a number of rows outside `expected`, the counts that
    /// the method of [`crate::Run`] it ran through takes.
    ///
    /// A write's, from an `execute_*` or a `get_*`, leaves the transaction unable to commit, as
    /// what the statement did is other than its query said: it rolls back whatever the closure
    /// returns, and with this error, the first such, where the closure went on and returned `Ok`.
    /// A read's leaves the transaction as it is, as a read has nothing to roll back, and the
    /// closure decides.
    RowCount { expected: RangeInclusive<usize>, found: Found },

    /// A statement failed with this kind, and the closure went on as if it hadn't. The server had
    /// aborted the transaction at that statement, so nothing was left to commit. The closure ran
    /// another statement, which the server refused because of it, or it returned `Ok`, or it was
    /// a failure to serialize that kept coming, whatever the closure returned after it.
    ///
    /// `Unknown` too where the closure never saw the failure: it dropped a statement's future, or
    /// stopped at a row that didn't decode, and the server then refused the rest of it. A check
    /// before the end found the transaction aborted, and it can't say why.
    Aborted(DatabaseErrorKind),

    /// The `COMMIT` failed, and not with a refusal that diesel names, such as a unique key that a
    /// deferred check found taken: no answer came, or the session ended. So the transaction may
    /// have committed, and it isn't run again. A read can run again. A write that a client can
    /// send again carries a key that its table holds unique, so that the second is a no-op.
    CommitUnknown(DieselError),
}

impl Error {
    /// The server couldn't put this transaction in a serial order with the others, SQLSTATE
    /// 40001, which a retry from the start can get past. Out of [`crate::Db::read`] or
    /// [`crate::Db::write`], every attempt failed so.
    #[must_use]
    pub const fn is_serialization_failure(&self) -> bool {
        matches!(
            self,
            Self::Query(DieselError::DatabaseError(DatabaseErrorKind::SerializationFailure, _))
                | Self::Aborted(DatabaseErrorKind::SerializationFailure)
        )
    }

    /// This, as the failure to serialize that it is, or back as it was.
    pub(crate) fn serialization_failure(self) -> Result<SerializationFailure, Self> {
        if self.is_serialization_failure() { Ok(SerializationFailure(self)) } else { Err(self) }
    }
}

/// A failure to serialize, SQLSTATE 40001, and no other error. The field is this module's, so
/// [`Error::serialization_failure`] is the only way to one.
#[derive(Debug)]
pub(crate) struct SerializationFailure(Error);

impl SerializationFailure {
    pub(crate) fn into_error(self) -> Error {
        self.0
    }
}

/// How many rows a statement came to, as far as [`crate::Run`] read them. A read stops one row past
/// the most that its method takes, so it can tell only that there were more than that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// This many, all of them.
    Exactly(usize),
    /// More than the most that the method takes, the end of its `expected`, and no telling how
    /// many more.
    PastMax,
}

// The cause's text is part of each message, and so `source` stays at its default of none, as a
// reader that walks the chain would print the cause twice.
impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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

// `pub` in a module that is the crate's own, as the sealed `Session` gives it, and so names it.
/// What a statement through [`crate::Run`] failed with, as its telemetry reads it, before the
/// closure gets it as an [`Error`]: those three of its kinds that a statement can come to, and,
/// where the server refused it only as the transaction was aborted before it, its own kind beside
/// the first refusal's.
#[derive(Debug)]
pub enum Refusal {
    /// The statement's own error, the server's or diesel's, the first refusal included.
    Query(DieselError),

    /// The server had aborted the transaction at a statement of `first`, before this one, which
    /// failed with `own`: "current transaction is aborted", which diesel names no kind of, or what
    /// failed on the socket.
    Aborted { first: DatabaseErrorKind, own: DatabaseErrorKind },

    /// As [`Error::RowCount`].
    RowCount { expected: RangeInclusive<usize>, found: Found },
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
