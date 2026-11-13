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

pub(crate) const READ: &str =
    "BEGIN TRANSACTION ISOLATION LEVEL SERIALIZABLE READ ONLY NOT DEFERRABLE";
pub(crate) const WRITE: &str =
    "BEGIN TRANSACTION ISOLATION LEVEL SERIALIZABLE READ WRITE NOT DEFERRABLE";

pub const ATTEMPTS_MAX: u8 = 3;

const _: () = assert!(ATTEMPTS_MAX >= 1);

pub type Clock = dyn Fn() -> OffsetDateTime + Send + Sync;

pub(crate) trait Mode {
    const BEGIN: &'static str;

    const NAME: &'static str;

    const SPAN: &'static str;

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

enum Attempt<T> {
    Done(Result<T, Error>),

    Retry(SerializationFailure),
}

impl<T> Attempt<T> {
    fn ended(result: Result<T, Error>) -> Self {
        match result {
            Ok(value) => Self::Done(Ok(value)),
            Err(error) => match error.serialization_failure() {
                Ok(failure) => Self::Retry(failure),
                Err(error) => Self::Done(Err(error)),
            },
        }
    }

    fn rolled_back(error: Error, aborted: Option<DatabaseErrorKind>) -> Self {
        let swallowed = aborted == Some(DatabaseErrorKind::SerializationFailure);
        if swallowed && !error.is_serialization_failure() {
            return Self::ended(Err(Error::Aborted(DatabaseErrorKind::SerializationFailure)));
        }
        Self::ended(Err(error))
    }
}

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

    let (result, standing) = {
        let mut session = M::open(connection, now, metrics);
        let result = body(&mut session).await;
        settle(&mut session).await;
        (result, session.standing())
    };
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

    if AnsiTransactionManager::rollback_transaction(connection).await.is_err() {
        return Attempt::Done(Err(error));
    }

    let depth = transaction_depth(connection);
    assert!(matches!(depth, Ok(None)), "a rollback ends the transaction: {depth:?}");
    Attempt::rolled_back(error, aborted)
}

async fn settle(session: &mut impl Session) {
    if session.standing() != Standing::InDoubt {
        return;
    }
    let checked = session.raw().batch_execute("SELECT 1").await;
    drop(connection::settled(session, checked));
}

async fn commit<T>(connection: &mut Connection, result: Result<T, Error>) -> Attempt<T> {
    if let Err(error) = AnsiTransactionManager::commit_transaction(connection).await {
        return Attempt::ended(Err(commit_failure(error)));
    }

    let depth = transaction_depth(connection);
    assert!(matches!(depth, Ok(None)), "a commit ends the transaction: {depth:?}");
    Attempt::ended(result)
}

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

fn transaction_depth(connection: &mut Connection) -> QueryResult<Option<NonZeroU32>> {
    AnsiTransactionManager::transaction_manager_status_mut(connection).transaction_depth()
}
