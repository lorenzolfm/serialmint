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

const MIGRATION_SETTINGS: &str = "SET SESSION default_transaction_isolation = 'serializable'; \
                                  SET SESSION lock_timeout = '2s'; \
                                  SET SESSION transaction_timeout = '10s'";

const PROBE_SESSION: &str = "SET SESSION default_transaction_isolation = 'read committed'; \
                             SET SESSION default_transaction_read_only = on; \
                             SET SESSION statement_timeout = '5s'; \
                             SET SESSION lock_timeout = '2s'; \
                             SET SESSION transaction_timeout = '10s'";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    Migrations,
    Leader,
}

pub(crate) mod sql {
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
    }
}

pub(crate) async fn acquire(
    config: &tokio_postgres::Config,
    tls: &crate::tls::TlsConfig,
    lock: Lock,
) -> Result<Held, Error> {
    let mut config = config.clone();
    if config.get_application_name().is_none() {
        config.application_name(match lock {
            Lock::Migrations => "migrations lock",
            Lock::Leader => "leader lock",
        });
    }
    let mut connection = connect(config, tls).await?;
    let key = match lock {
        Lock::Migrations => 0x5343_4146_0000_0001,
        Lock::Leader => 0x5343_4146_0000_0002,
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "a lock's one row is `void`, which isn't read, and no transaction counts it"
    )]
    let selected = diesel::select(sql::pg_advisory_lock(key)).execute(&mut connection).await;
    let rows = selected.map_err(Error::Query)?;
    assert_eq!(rows, 1, "{lock:?}: a function of no table selects one row");
    Ok(Held { connection, lock })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WritePrivileges {
    Insert,
    InsertUpdate,
    InsertDelete,
    InsertUpdateDelete,
}

impl WritePrivileges {
    pub(crate) const fn as_sql(self) -> &'static [&'static str] {
        match self {
            Self::Insert => &["INSERT"],
            Self::InsertUpdate => &["INSERT", "UPDATE"],
            Self::InsertDelete => &["INSERT", "DELETE"],
            Self::InsertUpdateDelete => &["INSERT", "UPDATE", "DELETE"],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TableWrites {
    pub(crate) table: &'static str,
    pub(crate) privileges: WritePrivileges,
}

pub(crate) const CORE_WRITES: [TableWrites; 33] = [
    TableWrites { table: "admin_log_answers", privileges: WritePrivileges::Insert },
    TableWrites { table: "admin_logs", privileges: WritePrivileges::Insert },
    TableWrites { table: "admin_passkey_challenges", privileges: WritePrivileges::InsertDelete },
    TableWrites { table: "admin_sessions", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "admin_user_auth_attempts", privileges: WritePrivileges::Insert },
    TableWrites { table: "admin_user_passkeys", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "admin_user_passwords", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "admin_user_permissions", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "admin_user_recovery_codes", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "admin_user_totp_enrolments", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "admin_user_totps", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "admin_users", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "blind_signatures", privileges: WritePrivileges::Insert },
    TableWrites { table: "blinded_messages", privileges: WritePrivileges::InsertDelete },
    TableWrites { table: "cron_runs", privileges: WritePrivileges::InsertUpdateDelete },
    TableWrites { table: "crons", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "key_checks", privileges: WritePrivileges::Insert },
    TableWrites { table: "keyset_balance_deltas", privileges: WritePrivileges::InsertDelete },
    TableWrites { table: "keysets", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "lightning_cursor", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "lightning_node", privileges: WritePrivileges::Insert },
    TableWrites { table: "lightning_settlement_sync", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "mcp_call_answers", privileges: WritePrivileges::Insert },
    TableWrites { table: "mcp_calls", privileges: WritePrivileges::Insert },
    TableWrites { table: "mcp_tokens", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "melt_change_outputs", privileges: WritePrivileges::InsertDelete },
    TableWrites { table: "melt_quotes", privileges: WritePrivileges::InsertUpdateDelete },
    TableWrites { table: "mint_quotes", privileges: WritePrivileges::InsertUpdateDelete },
    TableWrites { table: "operational_controls", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "outbox", privileges: WritePrivileges::InsertUpdateDelete },
    TableWrites { table: "proof_state_versions", privileges: WritePrivileges::InsertUpdate },
    TableWrites { table: "proofs", privileges: WritePrivileges::InsertUpdateDelete },
    TableWrites { table: "unmatched_settled_invoices", privileges: WritePrivileges::Insert },
];

pub(crate) fn core_write_pairs() -> impl Iterator<Item = (&'static str, &'static str)> {
    CORE_WRITES.iter().flat_map(|entry| {
        entry.privileges.as_sql().iter().map(move |&privilege| (entry.table, privilege))
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostgresProbe {
    pub usable_connections: u32,
    pub max_pred_locks_per_transaction: u32,
    pub in_recovery: bool,
    pub missing_write_privileges: Vec<String>,
    pub missing_write_tables: Vec<String>,
    pub can_create_in_schema: bool,
    pub transport: crate::tls::Transport,
}

#[derive(diesel::deserialize::QueryableByName)]
struct PostgresProbeRow {
    #[diesel(sql_type = diesel::sql_types::Integer)]
    usable: i32,
    #[diesel(sql_type = diesel::sql_types::Integer)]
    max_pred_locks: i32,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    in_recovery: bool,
    #[diesel(sql_type = diesel::sql_types::Array<diesel::sql_types::Text>)]
    missing_write_privileges: Vec<String>,
    #[diesel(sql_type = diesel::sql_types::Array<diesel::sql_types::Text>)]
    missing_write_tables: Vec<String>,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    can_create_in_schema: bool,
}

const POSTGRES_PROBE: &str = "
    SELECT GREATEST(
      0,
      LEAST(
        current_setting('max_connections')::int
          - current_setting('superuser_reserved_connections')::int
          - CASE
              WHEN pg_has_role(session_user, 'pg_use_reserved_connections', 'USAGE') THEN 0
              ELSE current_setting('reserved_connections')::int
            END,
        COALESCE(
          NULLIF((SELECT rolconnlimit FROM pg_roles WHERE rolname = session_user), -1),
          2147483647
        ),
        COALESCE(
          NULLIF((SELECT datconnlimit FROM pg_database WHERE datname = current_database()), -1),
          2147483647
        )
      )
    )::int AS usable,
    GREATEST(0, current_setting('max_pred_locks_per_transaction')::int)::int AS max_pred_locks,
    pg_is_in_recovery() AS in_recovery,
    ARRAY(
      SELECT format('%s (%s)', tbl, priv)
      FROM unnest($1::text[], $2::text[]) AS required(tbl, priv)
      WHERE to_regclass(tbl) IS NOT NULL
        AND NOT has_table_privilege(to_regclass(tbl), priv)
      ORDER BY tbl, priv
    ) AS missing_write_privileges,
    ARRAY(
      SELECT DISTINCT tbl
      FROM unnest($1::text[]) AS required(tbl)
      WHERE to_regclass(tbl) IS NULL
      ORDER BY tbl
    ) AS missing_write_tables,
    COALESCE(has_schema_privilege(current_schema(), 'CREATE'), false) AS can_create_in_schema";

pub(crate) async fn probe_postgres(
    config: &tokio_postgres::Config,
    tls: &crate::tls::TlsConfig,
) -> Result<PostgresProbe, Error> {
    let mut config = config.clone();
    if config.get_application_name().is_none() {
        config.application_name("readiness probe");
    }
    if config.get_connect_timeout().is_none() {
        config.connect_timeout(crate::TRANSACTION_TIMEOUT);
    }
    let (mut connection, transport) = connect_raw(config, tls).await?;
    connection.batch_execute(PROBE_SESSION).await.map_err(Error::Query)?;
    let (tables, privileges): (Vec<&str>, Vec<&str>) = core_write_pairs().unzip();
    assert_eq!(tables.len(), privileges.len());
    #[expect(
        clippy::disallowed_methods,
        reason = "a single-row server readiness query outside any pool"
    )]
    let row: PostgresProbeRow = diesel::sql_query(POSTGRES_PROBE)
        .bind::<diesel::sql_types::Array<diesel::sql_types::Text>, _>(&tables)
        .bind::<diesel::sql_types::Array<diesel::sql_types::Text>, _>(&privileges)
        .get_result(&mut connection)
        .await
        .map_err(Error::Query)?;
    let usable_connections =
        u32::try_from(row.usable).unwrap_or_else(|_| unreachable!("GREATEST(0, ..) is >= 0"));
    let max_pred_locks_per_transaction = u32::try_from(row.max_pred_locks)
        .unwrap_or_else(|_| unreachable!("GREATEST(0, ..) is >= 0"));
    Ok(PostgresProbe {
        usable_connections,
        max_pred_locks_per_transaction,
        in_recovery: row.in_recovery,
        missing_write_privileges: row.missing_write_privileges,
        missing_write_tables: row.missing_write_tables,
        can_create_in_schema: row.can_create_in_schema,
        transport,
    })
}

pub(crate) async fn connect(
    config: tokio_postgres::Config,
    tls: &crate::tls::TlsConfig,
) -> Result<crate::Connection, Error> {
    let (mut connection, _) = connect_raw(config, tls).await?;
    connection.batch_execute(SESSION).await.map_err(Error::Query)?;
    Ok(connection)
}

async fn connect_raw(
    mut config: tokio_postgres::Config,
    tls: &crate::tls::TlsConfig,
) -> Result<(crate::Connection, crate::tls::Transport), Error> {
    config
        .keepalives(true)
        .keepalives_idle(std::time::Duration::from_secs(5))
        .keepalives_interval(std::time::Duration::from_secs(1))
        .keepalives_retries(3)
        .tcp_user_timeout(std::time::Duration::from_secs(8));
    crate::tls::connect_postgres(&config, tls).await.map_err(Error::Connect)
}

#[derive(Debug)]
pub enum Error {
    Connect(diesel::ConnectionError),
    Query(diesel::result::Error),
    Closed,
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect(error) => write!(formatter, "connecting: {error}"),
            Self::Query(error) => write!(formatter, "{error}"),
            Self::Closed => formatter.write_str("the database sessions are closed"),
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

pub(crate) const MIGRATIONS_TABLE: &str = "__diesel_schema_migrations";

#[derive(diesel::deserialize::QueryableByName)]
struct PendingMigrations {
    #[diesel(sql_type = diesel::sql_types::Array<diesel::sql_types::Text>)]
    versions: Vec<String>,
}

const PENDING_MIGRATIONS: &str = "
    SELECT ARRAY(
        SELECT expected.version
        FROM unnest($1::text[]) AS expected(version)
        WHERE NOT EXISTS (
            SELECT FROM __diesel_schema_migrations AS applied
            WHERE applied.version = expected.version
        )
        ORDER BY expected.version
    ) AS versions";

pub(crate) async fn pending(
    config: &tokio_postgres::Config,
    tls: &crate::tls::TlsConfig,
) -> Result<Vec<String>, MigrateError> {
    let (mut connection, _) =
        connect_raw(config.clone(), tls).await.map_err(|error| MigrateError(error.into()))?;
    connection.batch_execute(PROBE_SESSION).await.map_err(|error| MigrateError(error.into()))?;
    let recorded = diesel::select(sql::to_regclass(MIGRATIONS_TABLE).is_not_null());
    #[expect(
        clippy::disallowed_methods,
        reason = "a select of one value is one row, and get_result fails on none"
    )]
    let recorded = recorded.get_result::<bool>(&mut connection).await;
    let recorded = recorded.map_err(|error| MigrateError(error.into()))?;
    let migrations = diesel::migration::MigrationSource::<diesel::pg::Pg>::migrations(&MIGRATIONS)
        .map_err(MigrateError)?;
    let mut versions: Vec<String> =
        migrations.iter().map(|migration| migration.name().version().to_string()).collect();
    if !recorded {
        versions.sort_unstable();
        return Ok(versions);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "one array bounded by the embedded migrations, without Diesel's table setup"
    )]
    let pending = diesel::sql_query(PENDING_MIGRATIONS)
        .bind::<diesel::sql_types::Array<diesel::sql_types::Text>, _>(&versions)
        .get_result::<PendingMigrations>(&mut connection)
        .await
        .map_err(|error| MigrateError(error.into()))?;
    assert!(pending.versions.len() <= versions.len());
    Ok(pending.versions)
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

impl MigrateError {
    pub(crate) fn closed() -> Self {
        Self(Box::new(Error::Closed))
    }
}

impl std::fmt::Display for MigrateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "migrating: {}", self.0)
    }
}

impl std::error::Error for MigrateError {}
