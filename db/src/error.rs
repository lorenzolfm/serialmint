use std::fmt;

use diesel::result::{DatabaseErrorKind, Error as DieselError};

/// What taking a connection from the pool can fail with, among them its `wait_timeout`.
pub type PoolError = diesel_async::pooled_connection::deadpool::PoolError;

/// What building a [`crate::Db`] fails with: a URL that Postgres's client can't read, or one that
/// requires TLS, which this client has none of. It says what was wrong as the client gives it,
/// which names an option, or at most one character of a `key=value` string, and not the URL,
/// which can hold a password. One kind of error, as a caller can only stop and print it.
#[derive(Debug)]
pub struct BuildError(pub(crate) BuildFailure);

#[derive(Debug)]
pub(crate) enum BuildFailure {
    Unreadable(tokio_postgres::Error),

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

    /// What a statement, or the transaction around it, failed with. `NotFound` when
    /// [`crate::Run::get_one`] found no row, or [`crate::Run::get_returned`] was given none back.
    Query(DieselError),

    /// [`crate::Run::get_one`] found more than one row, or [`crate::Run::get_returned`] was given
    /// more than one back, where each takes one. `get_one` reads no more than two, so this can't
    /// say how many there were.
    TooManyRows,

    /// [`crate::Run::execute_exact`] touched `affected` rows, where it expected `expected`.
    WrongRowCount { expected: usize, affected: usize },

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

/// `None` in place of a missing row, so that a lookup can tell "not there" from a failure.
pub trait Optional<T> {
    fn optional(self) -> Result<Option<T>, Error>;
}

impl<T> Optional<T> for Result<T, Error> {
    fn optional(self) -> Result<Option<T>, Error> {
        match self {
            Ok(value) => Ok(Some(value)),
            Err(Error::Query(DieselError::NotFound)) => Ok(None),
            Err(error) => Err(error),
        }
    }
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
            Self::TooManyRows => write!(formatter, "expected one row, and the query returned more"),
            Self::WrongRowCount { expected, affected } => write!(
                formatter,
                "expected the statement to touch {expected} rows, and it touched {affected}"
            ),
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
