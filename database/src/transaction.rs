use crate::connection::sealed::Session as _;
use diesel_async::SimpleAsyncConnection as _;
use diesel_async::TransactionManager as _;
use tracing::Instrument as _;

pub(crate) const READ: &str =
    "BEGIN TRANSACTION ISOLATION LEVEL SERIALIZABLE READ ONLY NOT DEFERRABLE";
pub(crate) const WRITE: &str =
    "BEGIN TRANSACTION ISOLATION LEVEL SERIALIZABLE READ WRITE NOT DEFERRABLE";

pub const ATTEMPTS_MAX: u8 = 3;

const _: () = assert!(ATTEMPTS_MAX >= 1);

pub type Clock = dyn Fn() -> time::OffsetDateTime + Send + Sync;

pub(crate) trait Mode {
    const BEGIN: &'static str;

    const NAME: &'static str;

    const SPAN: &'static str;

    const COMMITS_AN_ERROR: bool;

    type Session<'connection>: crate::connection::sealed::Session;

    fn open<'connection>(
        connection: &'connection mut crate::Connection,
        now: crate::TransactionAt,
        metrics: &'connection crate::metrics::Metrics,
    ) -> Self::Session<'connection>;
}

pub(crate) enum Read {}

impl Mode for Read {
    const BEGIN: &'static str = READ;
    const NAME: &'static str = "read";
    const SPAN: &'static str = "read transaction";
    const COMMITS_AN_ERROR: bool = true;

    type Session<'connection> = crate::ReadConnection<'connection>;

    fn open<'connection>(
        connection: &'connection mut crate::Connection,
        now: crate::TransactionAt,
        metrics: &'connection crate::metrics::Metrics,
    ) -> Self::Session<'connection> {
        crate::ReadConnection::new(connection, now, metrics)
    }
}

pub(crate) enum Write {}

impl Mode for Write {
    const BEGIN: &'static str = WRITE;
    const NAME: &'static str = "write";
    const SPAN: &'static str = "write transaction";
    const COMMITS_AN_ERROR: bool = false;

    type Session<'connection> = crate::WriteConnection<'connection>;

    fn open<'connection>(
        connection: &'connection mut crate::Connection,
        now: crate::TransactionAt,
        metrics: &'connection crate::metrics::Metrics,
    ) -> Self::Session<'connection> {
        crate::WriteConnection::new(connection, now, metrics)
    }
}

enum Attempt<T> {
    Done(Result<T, crate::Error>),

    Retry(crate::error::SerializationFailure),
}

impl<T> Attempt<T> {
    fn ended(result: Result<T, crate::Error>) -> Self {
        match result {
            Ok(value) => Self::Done(Ok(value)),
            Err(error) => match error.serialization_failure() {
                Ok(failure) => Self::Retry(failure),
                Err(error) => Self::Done(Err(error)),
            },
        }
    }

    fn rolled_back(
        error: crate::Error,
        aborted: Option<diesel::result::DatabaseErrorKind>,
    ) -> Self {
        let swallowed = aborted == Some(diesel::result::DatabaseErrorKind::SerializationFailure);
        if swallowed && !error.is_serialization_failure() {
            return Self::ended(Err(crate::Error::Aborted(
                diesel::result::DatabaseErrorKind::SerializationFailure,
            )));
        }
        Self::ended(Err(error))
    }
}

pub(crate) async fn run<M: Mode, T>(
    connection: &mut crate::Connection,
    clock: &Clock,
    metrics: &crate::metrics::Metrics,
    body: impl AsyncFn(&mut M::Session<'_>) -> Result<T, crate::Error>,
) -> Result<T, crate::Error> {
    let mut attempt: u8 = 1;
    loop {
        assert!((1..=ATTEMPTS_MAX).contains(&attempt), "attempt {attempt}");

        let span = tracing::info_span!(
            "transaction",
            otel.name = M::SPAN,
            otel.status_code = tracing::field::Empty,
            db.system.name = "postgresql",
            db.transaction.mode = M::NAME,
            db.transaction.attempt = i64::from(attempt),
            error.type = tracing::field::Empty,
            db.response.status_code = tracing::field::Empty,
        );
        let now = crate::TransactionAt::new(clock());
        match run_once::<M, T>(connection, now, metrics, &body).instrument(span.clone()).await {
            Attempt::Done(result) => return result,
            Attempt::Retry(failure) => {
                span.record("error.type", crate::call::ErrorType::SerializationFailure.name());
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
    connection: &mut crate::Connection,
    now: crate::TransactionAt,
    metrics: &crate::metrics::Metrics,
    body: &impl AsyncFn(&mut M::Session<'_>) -> Result<T, crate::Error>,
) -> Attempt<T> {
    let depth = transaction_depth(connection);
    assert!(matches!(depth, Ok(None)), "an attempt starts outside a transaction: {depth:?}");

    if let Err(error) =
        diesel_async::AnsiTransactionManager::begin_transaction_sql(connection, M::BEGIN).await
    {
        return Attempt::Done(Err(crate::Error::Query(error)));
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
        (Ok(value), crate::connection::sealed::Standing::Alive) => {
            return commit(connection, Ok(value)).await;
        },
        (Err(error), crate::connection::sealed::Standing::Alive) if M::COMMITS_AN_ERROR => {
            return commit(connection, Err(error)).await;
        },
        (Ok(_), crate::connection::sealed::Standing::Miscounted { least, most, found }) => {
            crate::Error::RowCount { expected: least..=most, found }
        },
        (Ok(_), crate::connection::sealed::Standing::InDoubt) => {
            crate::Error::Aborted(diesel::result::DatabaseErrorKind::Unknown)
        },
        (Ok(_), crate::connection::sealed::Standing::Aborted(kind)) => crate::Error::Aborted(kind),
        (Err(error), _) => error,
    };
    let aborted = standing.aborted();

    if diesel_async::AnsiTransactionManager::rollback_transaction(connection).await.is_err() {
        return Attempt::Done(Err(error));
    }

    let depth = transaction_depth(connection);
    assert!(matches!(depth, Ok(None)), "a rollback ends the transaction: {depth:?}");
    Attempt::rolled_back(error, aborted)
}

async fn settle(session: &mut impl crate::connection::sealed::Session) {
    if session.standing() != crate::connection::sealed::Standing::InDoubt {
        return;
    }
    let checked = session.raw().batch_execute("SELECT 1").await;
    drop(crate::connection::settled(session, checked));
}

async fn commit<T>(
    connection: &mut crate::Connection,
    result: Result<T, crate::Error>,
) -> Attempt<T> {
    if let Err(error) = diesel_async::AnsiTransactionManager::commit_transaction(connection).await {
        return Attempt::ended(Err(commit_failure(error)));
    }

    let depth = transaction_depth(connection);
    assert!(matches!(depth, Ok(None)), "a commit ends the transaction: {depth:?}");
    Attempt::ended(result)
}

fn commit_failure(error: diesel::result::Error) -> crate::Error {
    match error {
        diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::SerializationFailure
            | diesel::result::DatabaseErrorKind::UniqueViolation
            | diesel::result::DatabaseErrorKind::ForeignKeyViolation
            | diesel::result::DatabaseErrorKind::ExclusionViolation
            | diesel::result::DatabaseErrorKind::CheckViolation
            | diesel::result::DatabaseErrorKind::NotNullViolation
            | diesel::result::DatabaseErrorKind::RestrictViolation,
            _,
        ) => crate::Error::Query(error),
        unknown => crate::Error::CommitUnknown(unknown),
    }
}

fn transaction_depth(
    connection: &mut crate::Connection,
) -> diesel::QueryResult<Option<std::num::NonZeroU32>> {
    diesel_async::AnsiTransactionManager::transaction_manager_status_mut(connection)
        .transaction_depth()
}
