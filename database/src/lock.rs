use diesel::expression_methods::ExpressionMethods as _;
use diesel_async::RunQueryDsl as _;
use diesel_async::SimpleAsyncConnection as _;
use diesel_migrations::MigrationHarness as _;
use futures_core::Stream as _;

const MIGRATIONS: diesel_migrations::EmbeddedMigrations =
    diesel_migrations::embed_migrations!("../migrations");

const SESSION: &str = "SET SESSION default_transaction_isolation = 'read committed'; \
                       SET SESSION statement_timeout = 0; \
                       SET SESSION lock_timeout = 0; \
                       SET SESSION transaction_timeout = 0; \
                       SET SESSION idle_session_timeout = 0; \
                       SET SESSION client_connection_check_interval = '1s'; \
                       SET SESSION tcp_keepalives_idle = 10; \
                       SET SESSION tcp_keepalives_interval = 1; \
                       SET SESSION tcp_keepalives_count = 10; \
                       SET SESSION tcp_user_timeout = '20s'";

const KEEPALIVE_IDLE: std::time::Duration = std::time::Duration::from_secs(5);

pub(crate) fn keepalives(mut config: tokio_postgres::Config) -> tokio_postgres::Config {
    config
        .keepalives(true)
        .keepalives_idle(KEEPALIVE_IDLE)
        .keepalives_interval(std::time::Duration::from_secs(1))
        .keepalives_retries(3)
        .tcp_user_timeout(std::time::Duration::from_secs(8));
    config
}

const MIGRATION_SETTINGS: &str = "SET SESSION default_transaction_isolation = 'serializable'; \
                                  SET SESSION lock_timeout = '2s'; \
                                  SET SESSION transaction_timeout = '10s'";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    Migrations,
    Leader,
    OutboxClaim,
    AdminAuth,
}

impl Lock {
    const fn key(self) -> i64 {
        match self {
            Self::Migrations => 0x5343_4146_0000_0001,
            Self::Leader => 0x5343_4146_0000_0002,
            Self::OutboxClaim => 0x5343_4146_0000_0003,
            Self::AdminAuth => 0x5343_4146_0000_0004,
        }
    }
}

mod sql {
    #[derive(diesel::sql_types::SqlType, diesel::query_builder::QueryId)]
    #[diesel(postgres_type(oid = 2278, array_oid = 0))]
    pub struct Void;

    #[derive(diesel::sql_types::SqlType, diesel::query_builder::QueryId)]
    #[diesel(postgres_type(oid = 2205, array_oid = 2210))]
    pub struct Regclass;

    #[diesel::expression::functions::declare_sql_function]
    extern "SQL" {
        fn to_regclass(name: diesel::sql_types::Text) -> diesel::sql_types::Nullable<Regclass>;

        fn pg_advisory_lock(key: diesel::sql_types::BigInt) -> Void;

        fn pg_advisory_unlock(key: diesel::sql_types::BigInt) -> diesel::sql_types::Bool;
    }
}

pub(crate) async fn acquire(config: &tokio_postgres::Config, lock: Lock) -> Result<Held, Error> {
    let mut connection = connect(config).await?;
    wait_for(&mut connection, lock).await?;
    Ok(Held { connection, lock })
}

pub(crate) async fn connect(config: &tokio_postgres::Config) -> Result<crate::Connection, Error> {
    let connected = config.connect(tokio_postgres::NoTls).await;
    let (client, connection) = connected.map_err(|error| {
        Error::Connect(diesel::ConnectionError::BadConnection(error.to_string()))
    })?;
    let connection = crate::Connection::try_from_client_and_connection(client, connection).await;
    let mut connection = connection.map_err(Error::Connect)?;
    connection.batch_execute(SESSION).await.map_err(Error::Query)?;
    Ok(connection)
}

async fn wait_for(connection: &mut crate::Connection, lock: Lock) -> Result<(), Error> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a lock's one row is `void`, which isn't read, and no transaction counts it"
    )]
    let selected = diesel::select(sql::pg_advisory_lock(lock.key())).execute(connection).await;
    let rows = selected.map_err(Error::Query)?;
    assert_eq!(rows, 1, "{lock:?}: a function of no table selects one row");
    Ok(())
}

pub struct Turns {
    config: std::sync::Arc<tokio_postgres::Config>,
    lock: Lock,
    idle: Option<crate::Connection>,
}

impl Turns {
    pub(crate) const fn new(config: std::sync::Arc<tokio_postgres::Config>, lock: Lock) -> Self {
        Self { config, lock, idle: None }
    }

    pub async fn take(&mut self) -> Result<Turn<'_>, Error> {
        let mut connection = match self.idle.take() {
            Some(connection) => connection,
            None => connect(&self.config).await?,
        };
        wait_for(&mut connection, self.lock).await?;
        Ok(Turn { turns: self, connection: Some(connection) })
    }
}

pub struct Turn<'turns> {
    turns: &'turns mut Turns,
    connection: Option<crate::Connection>,
}

impl Turn<'_> {
    pub async fn release(mut self) -> Result<(), Error> {
        let Some(mut connection) = self.connection.take() else {
            unreachable!("a turn holds its session until it is released");
        };
        let lock = self.turns.lock;
        #[expect(
            clippy::disallowed_methods,
            reason = "a lock's statement, in no transaction, which reads whether it held the lock"
        )]
        let unlocked = diesel::select(sql::pg_advisory_unlock(lock.key()))
            .get_result::<bool>(&mut connection)
            .await;
        let unlocked = unlocked.map_err(Error::Query)?;
        assert!(unlocked, "{lock:?}: a turn's session holds its lock");
        self.turns.idle = Some(connection);
        Ok(())
    }
}

#[derive(Debug)]
pub enum Error {
    Connect(diesel::ConnectionError),
    Query(diesel::result::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect(error) => write!(formatter, "connecting: {error}"),
            Self::Query(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for Error {}

pub struct Held {
    connection: crate::Connection,
    lock: Lock,
}

impl Held {
    pub async fn lost(&mut self) -> Lost {
        let mut notifications = std::pin::pin!(self.connection.notifications_stream());
        let next = std::future::poll_fn(|context| notifications.as_mut().poll_next(context)).await;
        match next {
            None => Lost(None),
            Some(Err(error)) => Lost(Some(error)),
            Some(Ok(notification)) => unreachable!(
                "{:?}: a notification on {:?}, on a session that runs no LISTEN",
                self.lock, notification.channel
            ),
        }
    }

    pub async fn migrate(self) -> Result<Vec<String>, MigrateError> {
        let Self { mut connection, lock } = self;
        assert_eq!(lock, Lock::Migrations, "the migrations run under their own lock");
        connection
            .batch_execute(MIGRATION_SETTINGS)
            .await
            .map_err(|error| MigrateError(error.into()))?;
        off_the_workers(connection, |connection| {
            let versions = connection.run_pending_migrations(MIGRATIONS)?;
            Ok(versions.iter().map(ToString::to_string).collect())
        })
        .await
    }
}

const MIGRATIONS_TABLE: &str = "__diesel_schema_migrations";

pub(crate) async fn pending(config: &tokio_postgres::Config) -> Result<Vec<String>, MigrateError> {
    let mut connection = connect(config).await.map_err(|error| MigrateError(error.into()))?;
    let recorded = diesel::select(sql::to_regclass(MIGRATIONS_TABLE).is_not_null());
    #[expect(
        clippy::disallowed_methods,
        reason = "a select of one value is one row, and get_result fails on none"
    )]
    let recorded = recorded.get_result::<bool>(&mut connection).await;
    if !recorded.map_err(|error| MigrateError(error.into()))? {
        let every = diesel::migration::MigrationSource::<diesel::pg::Pg>::migrations(&MIGRATIONS)
            .map_err(MigrateError)?;
        let mut every: Vec<String> =
            every.iter().map(|migration| migration.name().version().to_string()).collect();
        every.sort_unstable();
        return Ok(every);
    }
    off_the_workers(connection, |connection| {
        let pending = connection.pending_migrations(MIGRATIONS)?;
        Ok(pending.iter().map(|migration| migration.name().version().to_string()).collect())
    })
    .await
}

type SyncConnection =
    diesel_async::async_connection_wrapper::AsyncConnectionWrapper<crate::Connection>;

async fn off_the_workers<T: Send + 'static>(
    connection: crate::Connection,
    work: impl FnOnce(&mut SyncConnection) -> Result<T, Box<dyn std::error::Error + Send + Sync>>
    + Send
    + 'static,
) -> Result<T, MigrateError> {
    let ran = tokio::task::spawn_blocking(move || work(&mut SyncConnection::from(connection)));
    match ran.await {
        Ok(ran) => ran.map_err(MigrateError),
        Err(error) => match error.try_into_panic() {
            Ok(panicked) => std::panic::resume_unwind(panicked),
            Err(cancelled) => Err(MigrateError(cancelled.into())),
        },
    }
}

#[derive(Debug)]
pub struct Lost(Option<diesel::result::Error>);

impl std::fmt::Display for Lost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the session that held the lock ended")?;
        match &self.0 {
            Some(error) => write!(formatter, ": {error}"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for Lost {}

#[derive(Debug)]
pub struct MigrateError(Box<dyn std::error::Error + Send + Sync>);

impl std::fmt::Display for MigrateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "migrating: {}", self.0)
    }
}

impl std::error::Error for MigrateError {}
