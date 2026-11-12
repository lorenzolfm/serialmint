//! A Postgres session advisory lock, on a connection of its own and outside the pool.
//! [`Database::acquire`](crate::Database::acquire) waits for the lock and gives a [`Held`], which
//! owns that connection, so the lock lasts exactly as long as the `Held` does. Dropping it closes
//! the connection, and the server lets the lock go as it sees the session end, which is also what
//! happens when the process dies.
//!
//! The connection is its own, as a session lock taken on one of the pool's would go back to the
//! pool still held, and the next transaction there would hold it. It takes none of the pool's
//! session settings: a standby waits for as long as the leader holds the lock, so no
//! `lock_timeout`, `statement_timeout` or `transaction_timeout` ends the wait, and an idle `Held`
//! is the point, so no `idle_session_timeout` ends it. The wait is a future that the caller races
//! with what else ends it, such as a stop or a deadline.
//!
//! What it takes in their place is TCP keepalives, on both ends, so that a session whose other end
//! is gone, as when a node vanishes, ends in seconds and not in the two hours of the system's
//! defaults, in which nobody would lead. The client gives up first, so that a leader cut off from
//! the server sees the lock lost before the server lets another session take it.
//!
//! Each connection counts against the server's `max_connections`, beside the pool's.

use std::{fmt, future, panic, pin::pin, time::Duration};

use diesel::{ConnectionError, result::Error as DieselError};
use diesel_async::{RunQueryDsl as _, SimpleAsyncConnection as _};
use diesel_migrations::{EmbeddedMigrations, MigrationHarness as _, embed_migrations};
use futures_core::Stream as _;

use crate::Connection;

/// The migrations of `migrations/`, built into the binary, so that the image needs no CLI and no
/// copy of the files.
const MIGRATIONS: EmbeddedMigrations = embed_migrations!("../migrations");

/// The session settings of a lock's connection. The limits each to its server default of none,
/// whatever the server, the role or the database sets them to.
///
/// `client_connection_check_interval` is what ends a wait whose future was dropped: a backend that
/// waits for a lock reads nothing from its socket, so without it it would see the client gone only
/// once it got the lock, and would then hold it until it tried to answer.
///
/// The server's keepalives end a session whose client is gone without a word, which that check
/// can't see, as no packet says so. Probes after 10 s of quiet, one a second, and the session ends
/// 20 s after the client was last heard from. `tcp_user_timeout` ends it then too where the server
/// has sent what the client never acknowledged, such as the row that grants a lock, as no probe
/// goes out while data waits for its acknowledgement. Over a socket the server ignores the four.
///
/// So across a partition, the client, which [`keepalives`] has give up within 8 s, sees the lock
/// lost first: the server lets it go 15 s after at the soonest, as the client's own probes reach it
/// at least every [`KEEPALIVE_IDLE`] until then.
///
/// `default_transaction_isolation` is READ COMMITTED, whatever the server's is. A lock's sessions
/// and a listener's run only `pg_advisory_lock`, `pg_advisory_unlock` and `LISTEN`, which read no
/// table, so no level keeps anything correct there. At SERIALIZABLE, which the server's is, a wait
/// for a lock would be a serializable transaction for as long as it waits, and SSI keeps each
/// serializable transaction that commits anywhere on the server for as long as one that overlaps it
/// is open. A standby waits for as long as the leader lives, for hours, so that bookkeeping would
/// outgrow its memory, and once it spills, serializable transactions elsewhere can fail that
/// conflict with none. The migrations, which run on a lock's session, set it back, as
/// [`MIGRATION_SETTINGS`] says.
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

/// How long the client's end of a lock's connection waits in quiet before it probes. Half the
/// server's, so that while the network holds, the client's probes are what the server hears, and
/// the server never has to probe.
const KEEPALIVE_IDLE: Duration = Duration::from_secs(5);

/// The client's end of a lock's connection, from `config`, the URL's: a probe after
/// [`KEEPALIVE_IDLE`] of quiet, then one a second, and three that go unanswered close the
/// connection, 8 s after the server was last heard from. `tcp_user_timeout` closes it then too
/// where what the client sent goes unacknowledged. A closed connection is what [`Held::lost`]
/// resolves on, and what fails a wait for the lock. Over a socket the client ignores these.
///
/// These replace what the URL sets, as the margin over [`SESSION`]'s is what keeps two leaders
/// apart.
pub(crate) fn keepalives(mut config: tokio_postgres::Config) -> tokio_postgres::Config {
    config
        .keepalives(true)
        .keepalives_idle(KEEPALIVE_IDLE)
        .keepalives_interval(Duration::from_secs(1))
        .keepalives_retries(3)
        .tcp_user_timeout(Duration::from_secs(8));
    config
}

/// The limits of the migrations, which run on the lock's session once it holds
/// [`Lock::Migrations`], in place of [`SESSION`]'s none.
///
/// `default_transaction_isolation`, back to SERIALIZABLE from [`SESSION`]'s READ COMMITTED, as each
/// migration is a transaction that names no level. A migration, a backfill above all, reads and
/// writes beside the pods of the last release, and SSI keeps serializable transactions apart only
/// from each other.
///
/// `lock_timeout`, as a migration that alters a table queues for its lock behind every
/// transaction that uses the table, and every statement on the table then queues behind the
/// migration, so a long wait stops the service that the pods of the last release still run.
///
/// `transaction_timeout`, as a signal that comes while the migrations run isn't taken until they
/// end, so without it a slow one, such as a backfill of a large table, would keep the boot past
/// the kubelet's SIGKILL. Each migration is a transaction, or a statement of its own where it runs
/// outside one, and either counts. The server ends the session of one that runs longer, which
/// fails the boot, and lets the lock go. So the migrations take at most this for each that is
/// pending, and a longer one is a job of its own, and not one for the boot.
const MIGRATION_SETTINGS: &str = "SET SESSION default_transaction_isolation = 'serializable'; \
                                  SET SESSION lock_timeout = '2s'; \
                                  SET SESSION transaction_timeout = '10s'";

/// Each lock there is, each at a key of its own, so that two locks can't share one, and nothing
/// outside `database` writes a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    /// Held while the migrations run at boot, so that the pods of a rollout run them in turn, and
    /// each that comes after finds nothing left to run.
    Migrations,
    /// Held by the one process that runs the work that only one may run at a time.
    Leader,
    /// Held for each claim of the outbox's, through [`Turns`], so that no two workers' claims
    /// overlap: under SERIALIZABLE, two that do fail each other, as the rows of a small table share
    /// the pages that its predicate locks take.
    OutboxClaim,
}

impl Lock {
    /// The key of the lock in `pg_advisory_lock`'s one `bigint`. Any value, so long as each lock's
    /// is its own. A database's locks are its own, so another database's can't take these.
    const fn key(self) -> i64 {
        match self {
            Self::Migrations => 0x5343_4146_0000_0001,
            Self::Leader => 0x5343_4146_0000_0002,
            Self::OutboxClaim => 0x5343_4146_0000_0003,
        }
    }
}

/// The function that waits for a lock, which the macro declares as public, in a module that is
/// this one's own.
mod sql {
    use diesel::sql_types::BigInt;

    use crate::prelude::declare_sql_function;

    /// What `pg_advisory_lock` returns, Postgres's `void`, which diesel has no type for. Never
    /// read, as the statement is executed and its row dropped.
    #[derive(diesel::sql_types::SqlType, diesel::query_builder::QueryId)]
    #[diesel(postgres_type(oid = 2278, array_oid = 0))]
    pub struct Void;

    #[declare_sql_function]
    extern "SQL" {
        /// Waits for the session lock at `key`, for as long as another session holds it.
        fn pg_advisory_lock(key: BigInt) -> Void;

        /// Lets go of the session lock at `key`, and says whether this session held it.
        fn pg_advisory_unlock(key: BigInt) -> diesel::sql_types::Bool;
    }
}

/// `lock`, on a connection of its own to `config`, which [`keepalives`] gave, once no other session
/// holds it. Pending until then, however long. Dropping the future drops the connection, and the
/// server ends the wait within `client_connection_check_interval`, as [`SESSION`] says. Through
/// [`Database::acquire`](crate::Database::acquire), so that the URL, which can hold a password,
/// never leaves `database`.
pub(crate) async fn acquire(config: &tokio_postgres::Config, lock: Lock) -> Result<Held, Error> {
    let mut connection = connect(config).await?;
    wait_for(&mut connection, lock).await?;
    Ok(Held { connection, lock })
}

/// A connection of its own to `config`, with the [`SESSION`] settings on it: a lock's, and a
/// listener's, which [`crate::listen`] takes for its keepalives, and whose limits of none are of
/// no matter to a session that only listens.
pub(crate) async fn connect(config: &tokio_postgres::Config) -> Result<Connection, Error> {
    // As `Connection::establish` connects, with no TLS, but from the config, which holds the
    // keepalives, where `establish` takes only a URL.
    let connected = config.connect(tokio_postgres::NoTls).await;
    let (client, connection) = connected
        .map_err(|error| Error::Connect(ConnectionError::BadConnection(error.to_string())))?;
    let connection = Connection::try_from_client_and_connection(client, connection).await;
    let mut connection = connection.map_err(Error::Connect)?;
    connection.batch_execute(SESSION).await.map_err(Error::Query)?;
    Ok(connection)
}

/// `lock`, on `connection`'s session, once no other session holds it. Pending until then, however
/// long.
async fn wait_for(connection: &mut Connection, lock: Lock) -> Result<(), Error> {
    #[expect(
        clippy::disallowed_methods,
        reason = "a lock's one row is `void`, which isn't read, and no transaction counts it"
    )]
    let selected = diesel::select(sql::pg_advisory_lock(lock.key())).execute(connection).await;
    let rows = selected.map_err(Error::Query)?;
    assert_eq!(rows, 1, "{lock:?}: a function of no table selects one row");
    Ok(())
}

/// A lock that a session takes, lets go of, and takes again, each a [`Turn`], on a connection of
/// its own that it keeps between turns, and makes again where one ended badly. So a turn costs a
/// round trip to take and one to let go, and not a new session, as a [`Held`] would.
///
/// A turn that is dropped without [`Turn::release`], as when what holds it is cancelled, closes
/// its connection, which lets the lock go as the server sees the session end, and the next turn
/// makes another. So is a wait for one that is dropped, as the server ends the wait within
/// `client_connection_check_interval`, as [`SESSION`] says.
pub struct Turns {
    config: std::sync::Arc<tokio_postgres::Config>,
    lock: Lock,
    /// The session, between turns, where the last ended well. `None` before the first, and while
    /// a turn holds it.
    idle: Option<Connection>,
}

impl Turns {
    pub(crate) const fn new(config: std::sync::Arc<tokio_postgres::Config>, lock: Lock) -> Self {
        Self { config, lock, idle: None }
    }

    /// The lock, once no other session holds it, on the session that the last turn left, or a new
    /// one. Pending until then, however long: the caller races it with what else ends the wait.
    pub async fn take(&mut self) -> Result<Turn<'_>, Error> {
        // Out of `idle` for the wait, so that a wait that is dropped drops its connection with it,
        // and the next turn doesn't take a session whose lock may come later.
        let mut connection = match self.idle.take() {
            Some(connection) => connection,
            None => connect(&self.config).await?,
        };
        wait_for(&mut connection, self.lock).await?;
        Ok(Turn { turns: self, connection: Some(connection) })
    }
}

/// The lock of a [`Turns`], held for as long as this lasts, and until [`Turn::release`]. Dropped
/// without it, its connection closes, and the server lets the lock go.
pub struct Turn<'turns> {
    turns: &'turns mut Turns,
    /// Always `Some` until `release` takes it.
    connection: Option<Connection>,
}

impl Turn<'_> {
    /// Lets the lock go, and keeps the session for the next turn. One that fails closes it, which
    /// lets the lock go as well.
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

/// What [`Database::acquire`](crate::Database::acquire) and
/// [`Database::listen`](crate::Database::listen) fail with: the connection, which wasn't made, or a
/// statement on it.
#[derive(Debug)]
pub enum Error {
    Connect(ConnectionError),
    Query(DieselError),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(error) => write!(formatter, "connecting: {error}"),
            Self::Query(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for Error {}

/// A lock that this process holds, for as long as this lasts. Its drop closes the connection, which
/// is what lets the lock go.
pub struct Held {
    connection: Connection,
    lock: Lock,
}

impl Held {
    /// Resolves once the session that holds the lock has ended, as when the server restarts or an
    /// administrator ends it, as the lock is gone with it, and another session may hold it now.
    /// Pending for as long as the session lasts. Only a closed connection shows here: one whose
    /// socket goes quiet, as across a partition, lasts until TCP gives up on it, which the client's
    /// keepalives have it do within 8 s. Cancel-safe, so a `select!` can race it with what else
    /// ends the leadership.
    pub async fn lost(&mut self) -> Lost {
        // diesel-async ends the stream, or gives it an error, when the connection ends. Nothing
        // else comes: the session runs no `LISTEN`, and the server sends a notification only to
        // a session that listens on its channel.
        let mut notifications = pin!(self.connection.notifications_stream());
        let next = future::poll_fn(|context| notifications.as_mut().poll_next(context)).await;
        match next {
            None => Lost(None),
            Some(Err(error)) => Lost(Some(error)),
            Some(Ok(notification)) => unreachable!(
                "{:?}: a notification on {:?}, on a session that runs no LISTEN",
                self.lock, notification.channel
            ),
        }
    }

    /// Runs each migration that the database hasn't run, in the order of their names, on this
    /// session, which holds [`Lock::Migrations`], and then lets the lock go. Each in a transaction
    /// of its own, as diesel runs them, so one that fails leaves the ones before it run, and none
    /// after. Gives the version of each that it ran.
    ///
    /// During a rollout, the pods of the last release serve on the schema that this leaves. So a
    /// migration is one that the last release still runs on: a column is added, then filled, and
    /// only a later release drops the one it replaces. No check here can tell.
    ///
    /// Off the async workers, as `diesel_migrations` is sync, and blocks its thread on each
    /// statement.
    pub async fn migrate(self) -> Result<Vec<String>, MigrateError> {
        let Self { mut connection, lock } = self;
        assert_eq!(lock, Lock::Migrations, "the migrations run under their own lock");
        connection
            .batch_execute(MIGRATION_SETTINGS)
            .await
            .map_err(|error| MigrateError(error.into()))?;
        let ran = tokio::task::spawn_blocking(move || {
            let mut connection = diesel_async::async_connection_wrapper::AsyncConnectionWrapper::<
                Connection,
            >::from(connection);
            let versions = connection.run_pending_migrations(MIGRATIONS)?;
            Ok(versions.iter().map(ToString::to_string).collect())
        });
        match ran.await {
            Ok(ran) => ran.map_err(MigrateError),
            // A panic is a bug, and not a migration that failed, so it goes on as the panic that
            // it was.
            Err(error) => match error.try_into_panic() {
                Ok(panicked) => panic::resume_unwind(panicked),
                Err(cancelled) => Err(MigrateError(cancelled.into())),
            },
        }
    }
}

/// How the session of a [`Held`] ended: the error that ended it, if the connection gave one.
#[derive(Debug)]
pub struct Lost(Option<DieselError>);

impl fmt::Display for Lost {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the session that held the lock ended")?;
        match &self.0 {
            Some(error) => write!(formatter, ": {error}"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for Lost {}

/// Why a migration, or what runs them, failed, as `diesel_migrations` says it.
#[derive(Debug)]
pub struct MigrateError(Box<dyn std::error::Error + Send + Sync>);

impl fmt::Display for MigrateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "migrating: {}", self.0)
    }
}

impl std::error::Error for MigrateError {}
