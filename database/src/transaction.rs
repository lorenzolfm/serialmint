//! One transaction, from its `BEGIN` to its `COMMIT`, and again from the start when the server
//! couldn't serialize it, up to [`ATTEMPTS_MAX`] in all.

use std::num::NonZeroU32;

use diesel::{
    QueryResult,
    result::{DatabaseErrorKind, Error as DieselError},
};
use diesel_async::{AnsiTransactionManager, SimpleAsyncConnection as _, TransactionManager as _};
use time::OffsetDateTime;
use tracing::{Instrument as _, field::Empty};

use crate::{
    Connection, Error, ReadConnection, TransactionAt, WriteConnection,
    call::ErrorType,
    connection::{
        self,
        sealed::{Session, Standing},
    },
    error::SerializationFailure,
    metrics::Metrics,
};

/// The level is written out, as the server's default is only the second line of defense.
/// `NOT DEFERRABLE`, as a deferrable read can wait for as long as other transactions run, and
/// what it buys, a read that can't fail, a retry also gives.
pub(crate) const READ: &str =
    "BEGIN TRANSACTION ISOLATION LEVEL SERIALIZABLE READ ONLY NOT DEFERRABLE";
pub(crate) const WRITE: &str =
    "BEGIN TRANSACTION ISOLATION LEVEL SERIALIZABLE READ WRITE NOT DEFERRABLE";

/// Every attempt, the first included. Each retry is the closure run again from the start, so this
/// is what a transaction that keeps failing costs.
pub const ATTEMPTS_MAX: u8 = 3;

// With none, no attempt would run, and a transaction would have nothing to return.
const _: () = assert!(ATTEMPTS_MAX >= 1);

/// Where an attempt's time comes from. Only [`crate::Database::build`] reads the system's clock.
pub type Clock = dyn Fn() -> OffsetDateTime + Send + Sync;

/// A kind of transaction: how it begins, the connection its closure gets, and how it ends.
pub(crate) trait Mode {
    const BEGIN: &'static str;

    /// `read` or `write`, which each attempt's span and the metrics carry.
    const NAME: &'static str;

    /// What each attempt's span is called.
    const SPAN: &'static str;

    /// Whether a closure's `Err` commits, where the server hadn't aborted the transaction, nor a
    /// write miscounted it, which a read can't. A read writes nothing, and Postgres holds that what
    /// a transaction read is valid only once it has committed, a read that isn't deferrable
    /// included. So a read commits whatever its closure returned, and a write only what its closure
    /// returned `Ok` for.
    const COMMITS_AN_ERROR: bool;

    type Session<'connection>: Session;

    fn open<'connection>(
        connection: &'connection mut Connection,
        now: TransactionAt,
        metrics: &'connection Metrics,
    ) -> Self::Session<'connection>;
}

pub(crate) enum Read {}

impl Mode for Read {
    const BEGIN: &'static str = READ;
    const NAME: &'static str = "read";
    const SPAN: &'static str = "read transaction";
    const COMMITS_AN_ERROR: bool = true;

    type Session<'connection> = ReadConnection<'connection>;

    fn open<'connection>(
        connection: &'connection mut Connection,
        now: TransactionAt,
        metrics: &'connection Metrics,
    ) -> Self::Session<'connection> {
        ReadConnection::new(connection, now, metrics)
    }
}

pub(crate) enum Write {}

impl Mode for Write {
    const BEGIN: &'static str = WRITE;
    const NAME: &'static str = "write";
    const SPAN: &'static str = "write transaction";
    const COMMITS_AN_ERROR: bool = false;

    type Session<'connection> = WriteConnection<'connection>;

    fn open<'connection>(
        connection: &'connection mut Connection,
        now: TransactionAt,
        metrics: &'connection Metrics,
    ) -> Self::Session<'connection> {
        WriteConnection::new(connection, now, metrics)
    }
}

/// How an attempt went.
enum Attempt<T> {
    /// What the transaction returns.
    Done(Result<T, Error>),

    /// The server couldn't serialize it, and the connection is ready for another try. A
    /// transaction that runs out of attempts fails with this failure.
    Retry(SerializationFailure),
}

impl<T> Attempt<T> {
    /// What an attempt that ended cleanly returns: `result`, or a retry if that is a failure to
    /// serialize.
    fn ended(result: Result<T, Error>) -> Self {
        match result {
            Ok(value) => Self::Done(Ok(value)),
            Err(error) => match error.serialization_failure() {
                Ok(failure) => Self::Retry(failure),
                Err(error) => Self::Done(Err(error)),
            },
        }
    }

    /// What an attempt that rolled back returns. A failure to serialize is retried whatever the
    /// closure made of it, as all it read is in doubt, and so are its own refusals. The retry
    /// carries that failure, and not what the closure returned after it, such as its own error,
    /// which would hide it once the attempts run out.
    fn rolled_back(error: Error, aborted: Option<DatabaseErrorKind>) -> Self {
        let swallowed = aborted == Some(DatabaseErrorKind::SerializationFailure);
        if swallowed && !error.is_serialization_failure() {
            return Self::ended(Err(Error::Aborted(DatabaseErrorKind::SerializationFailure)));
        }
        Self::ended(Err(error))
    }
}

/// Runs `body` in a transaction of `M`, at most [`ATTEMPTS_MAX`] times. The clock is read once at
/// the start of each. Each attempt is a span of its own, with its number, and one that fails to
/// serialize marks its span and counts in `metrics`, as does a transaction that gives up. Each
/// statement is an event on its attempt's span, and records its duration in `metrics`.
pub(crate) async fn run<M: Mode, T>(
    connection: &mut Connection,
    clock: &Clock,
    metrics: &Metrics,
    body: impl AsyncFn(&mut M::Session<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut attempt: u8 = 1;
    loop {
        assert!((1..=ATTEMPTS_MAX).contains(&attempt), "attempt {attempt}");

        let span = tracing::info_span!(
            "transaction",
            otel.name = M::SPAN,
            otel.status_code = Empty,
            db.system.name = "postgresql",
            db.transaction.mode = M::NAME,
            db.transaction.attempt = i64::from(attempt),
            error.type = Empty,
            db.response.status_code = Empty,
        );
        let now = TransactionAt::new(clock());
        match run_once::<M, T>(connection, now, metrics, &body).instrument(span.clone()).await {
            Attempt::Done(result) => return result,
            Attempt::Retry(failure) => {
                // By the name its statement's event gives it, and by its SQLSTATE, which is where
                // the conventions put a database's own code.
                span.record("error.type", ErrorType::SerializationFailure.name());
                span.record("db.response.status_code", "40001");
                span.record("otel.status_code", "error");
                metrics.serialization_failure::<M>();
                if attempt == ATTEMPTS_MAX {
                    metrics.exhausted::<M>();
                    return Err(failure.into_error());
                }
            },
        }
        attempt += 1;
    }
}

/// One attempt, from its `BEGIN` to its end.
async fn run_once<M: Mode, T>(
    connection: &mut Connection,
    now: TransactionAt,
    metrics: &Metrics,
    body: &impl AsyncFn(&mut M::Session<'_>) -> Result<T, Error>,
) -> Attempt<T> {
    let depth = transaction_depth(connection);
    assert!(matches!(depth, Ok(None)), "an attempt starts outside a transaction: {depth:?}");

    if let Err(error) = AnsiTransactionManager::begin_transaction_sql(connection, M::BEGIN).await {
        return Attempt::Done(Err(Error::Query(error)));
    }
    let depth = transaction_depth(connection);
    let one_deep = matches!(depth, Ok(Some(level)) if level.get() == 1);
    assert!(one_deep, "the closure runs in one transaction, not nested: {depth:?}");

    // In a block of its own, so that the session gives `connection` back before the end.
    let (result, standing) = {
        let mut session = M::open(connection, now, metrics);
        let result = body(&mut session).await;
        settle(&mut session).await;
        (result, session.standing())
    };
    // What the server aborted has nothing left to commit, and what a write miscounted is held back
    // from it.
    let error = match (result, standing) {
        (Ok(value), Standing::Alive) => return commit(connection, Ok(value)).await,
        (Err(error), Standing::Alive) if M::COMMITS_AN_ERROR => {
            return commit(connection, Err(error)).await;
        },
        (Ok(_), Standing::Miscounted { least, most, found }) => {
            Error::RowCount { expected: least..=most, found }
        },
        (Ok(_), Standing::InDoubt) => Error::Aborted(DatabaseErrorKind::Unknown),
        (Ok(_), Standing::Aborted(kind)) => Error::Aborted(kind),
        (Err(error), _) => error,
    };
    let aborted = standing.aborted();

    // No retry when the rollback fails, which leaves the connection broken, so the next `BEGIN`
    // on it would fail with an error that says less than this one. The pool drops a broken
    // connection.
    if AnsiTransactionManager::rollback_transaction(connection).await.is_err() {
        return Attempt::Done(Err(error));
    }

    let depth = transaction_depth(connection);
    assert!(matches!(depth, Ok(None)), "a rollback ends the transaction: {depth:?}");
    Attempt::rolled_back(error, aborted)
}

/// Asks the server, when a statement's answer went unread, whether it aborted the transaction
/// after all. A `COMMIT` can't tell, as the server rolls an aborted transaction back and calls that
/// a success. So a `SELECT 1`, which the server answers after the statement in doubt, and refuses
/// with "current transaction is aborted" if it refused that one. Not when nothing is in doubt, so
/// it costs a round trip only after a dropped statement or a row that didn't decode.
async fn settle(session: &mut impl Session) {
    if session.standing() != Standing::InDoubt {
        return;
    }
    let checked = session.raw().batch_execute("SELECT 1").await;
    // Its error, if any, is recorded as the transaction's, and the closure has returned already.
    // ast-grep-ignore: no-discarded-results
    let _ = connection::settled(session, checked);
}

/// Commits, and then gives the closure's `result`, which holds once the commit has. A commit that
/// fails takes its place, and one that fails to serialize is retried, as the server has rolled it
/// back.
async fn commit<T>(connection: &mut Connection, result: Result<T, Error>) -> Attempt<T> {
    if let Err(error) = AnsiTransactionManager::commit_transaction(connection).await {
        return Attempt::ended(Err(commit_failure(error)));
    }

    let depth = transaction_depth(connection);
    assert!(matches!(depth, Ok(None)), "a commit ends the transaction: {depth:?}");
    Attempt::ended(result)
}

/// What a `COMMIT` that failed becomes. Where the server refused it with a kind that diesel names,
/// it rolled the transaction back. Anything else, no answer to the `COMMIT` among them, may have
/// come after the commit. diesel's error holds the kind and no SQLSTATE, so a refusal that diesel
/// calls `Unknown`, such as a deferred trigger's `RAISE`, reads as unknown too, which is the side
/// that a write with a unique key can retry safely.
fn commit_failure(error: DieselError) -> Error {
    use DatabaseErrorKind as Kind;
    match error {
        DieselError::DatabaseError(
            Kind::SerializationFailure
            | Kind::UniqueViolation
            | Kind::ForeignKeyViolation
            | Kind::ExclusionViolation
            | Kind::CheckViolation
            | Kind::NotNullViolation
            | Kind::RestrictViolation,
            _,
        ) => Error::Query(error),
        unknown => Error::CommitUnknown(unknown),
    }
}

/// How many transactions deep `connection` is, as diesel-async counts them: `None` outside one.
fn transaction_depth(connection: &mut Connection) -> QueryResult<Option<NonZeroU32>> {
    AnsiTransactionManager::transaction_manager_status_mut(connection).transaction_depth()
}
