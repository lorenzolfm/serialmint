//! The only way to Postgres: [`Database::read`] and [`Database::write`]. Each runs its closure in a
//! transaction of its own, `SERIALIZABLE` whatever the server's default, and runs it again from the
//! start when the server couldn't serialize it, up to [`ATTEMPTS_MAX`] in all. So the closure holds
//! no side effects, as it can run more than once: no HTTP, no files, no messages. What it returns
//! is what its last attempt returned.
//!
//! The closure gets a [`ReadConnection`] or a [`WriteConnection`], each inside the transaction, and
//! runs its statements through [`Run`]. A `ReadConnection` takes select statements only, and a
//! `WriteConnection` diesel's statements and no SQL written out. Both give the time of the attempt
//! as `connection.now()`, and `clippy.toml` bans the other ways to the clock that Rust has here.
//! SQL's own `now()`, written into a statement, it can't see.

// diesel runs rustfmt only when it finds one, and neither `dev schema` nor the migrations check
// has one on its PATH, so both write the same bytes. Those aren't what rustfmt would leave, as it
// takes the last blank line off, so it stays out of this file.
#[rustfmt::skip]
#[allow(
    clippy::allow_attributes,
    clippy::wildcard_imports,
    reason = "diesel::table! writes a wildcard import for each table, and with no table an \
              `expect` would go unfulfilled"
)]
pub mod schema;

pub mod listen;
pub mod lock;
pub mod prelude;
pub mod queries;
pub mod types;

#[cfg(feature = "testing")]
pub mod testing;

mod allows;
mod call;
mod connection;
mod error;
mod metrics;
mod shape;
mod transaction;

#[cfg(test)]
mod tests;

use std::{
    num::NonZeroUsize,
    sync::Arc,
    time::{Duration, Instant},
};

use diesel::ConnectionError;
use diesel_async::{
    AsyncConnection as _, AsyncPgConnection, SimpleAsyncConnection as _,
    pooled_connection::{
        AsyncDieselConnectionManager, ManagerConfig, RecyclingMethod,
        deadpool::{Object, Pool},
    },
};
use time::OffsetDateTime;
use tokio_postgres::config::{ChannelBinding, Host, SslMode};

use crate::error::BuildFailure;
pub use crate::{
    connection::{Page, ReadConnection, Run, TransactionAt, WriteConnection},
    error::{BuildError, Error, Found, PoolError},
    transaction::{ATTEMPTS_MAX, Clock},
};

type Connection = AsyncPgConnection;

/// Set on each session once, as the pool makes its connection, as each defaults to no limit.
/// `statement_timeout` cancels a statement that runs for more than 5 s, which aborts its
/// transaction and keeps the connection. `lock_timeout` fails one that waits more than 2 s for a
/// lock, where it would otherwise wait for as long as another holds the lock.
/// `idle_in_transaction_session_timeout` ends a session that sits in a transaction for more than
/// 1 s between statements, so a closure that awaits something else can't hold its locks for long.
/// `transaction_timeout` ends a session whose transaction has run for more than 10 s, however its
/// statements and the waits between them add up. So an attempt holds its connection for at most
/// that, and a transaction for [`ATTEMPTS_MAX`] times it. These are the server's limits: a
/// connection whose socket goes quiet waits for as long as TCP takes to give up on it.
const SESSION: &str = "SET SESSION statement_timeout = '5s'; \
                       SET SESSION lock_timeout = '2s'; \
                       SET SESSION idle_in_transaction_session_timeout = '1s'; \
                       SET SESSION transaction_timeout = '10s'";

/// The `transaction_timeout` in [`SESSION`], as a `Duration`, for what an attempt takes at most: a
/// test holds the two together, as a `const` can't build the text.
pub const TRANSACTION_TIMEOUT: Duration = Duration::from_secs(10);

/// How long each step of taking a connection may wait, as [`Database::build`] says. Not zero, as no
/// connection can be made in no time.
#[derive(Debug, PartialEq)]
pub struct WaitTimeout(Duration);

impl WaitTimeout {
    /// `None` for zero.
    #[must_use]
    pub const fn new(timeout: Duration) -> Option<Self> {
        if timeout.is_zero() { None } else { Some(Self(timeout)) }
    }

    #[must_use]
    pub const fn get(self) -> Duration {
        self.0
    }
}

/// What the pool's metrics name it by: the database, or where the URL names none, the user, whose
/// name the server takes for it. Where the URL names neither, the user is the system's, which only
/// connecting learns, so the first host that it names. `None` where every one of them is empty.
fn pool_name(config: &tokio_postgres::Config) -> Option<String> {
    let named = [config.get_dbname(), config.get_user()].into_iter().flatten().map(str::to_owned);
    let hosts = config.get_hosts().iter().map(|host| match host {
        Host::Tcp(name) => name.clone(),
        Host::Unix(path) => path.display().to_string(),
    });
    let addresses = config.get_hostaddrs().iter().map(ToString::to_string);
    named.chain(hosts).chain(addresses).find(|name| !name.is_empty())
}

/// A connection to `url`, with the [`SESSION`] settings on it.
async fn connect(url: &str) -> Result<Connection, ConnectionError> {
    let mut connection = Connection::establish(url).await?;
    let set = connection.batch_execute(SESSION).await;
    set.map_err(ConnectionError::CouldntSetupConfiguration)?;
    Ok(connection)
}

/// A pool of connections to one database, and the way to its locks. Cheap to clone, as clones
/// share the pool.
#[derive(Clone)]
pub struct Database {
    pool: Pool<Connection>,
    /// The URL that the pool connects to, as the client read it, with [`lock::keepalives`], for
    /// the connection that each lock, and each listener, takes of its own. It can hold a password,
    /// so it stays here, where nothing prints it: `Database` has no `Debug`.
    locks: Arc<tokio_postgres::Config>,
    clock: Arc<Clock>,
    metrics: metrics::Recorder,
}

impl Database {
    /// At most `connections_max` connections, which it makes as they are needed, so this doesn't
    /// reach the server. Not zero, as then none would ever be free. Fails with [`BuildError`] when
    /// Postgres's client can't read `url`, when `url` names no host, or when it requires TLS,
    /// which this client has none of.
    ///
    /// Taking a connection fails with [`Error::Pool`] when any one step of it takes longer than
    /// `wait_timeout`: waiting for one to be free, making a new one, which includes the session's
    /// settings, or checking an idle one with a `SELECT 1`.
    pub fn build(
        url: &str,
        connections_max: NonZeroUsize,
        wait_timeout: WaitTimeout,
    ) -> Result<Self, BuildError> {
        // The one place that reads the system's clock. The lint keeps it the only one.
        #[expect(
            clippy::disallowed_methods,
            reason = "the production clock, which each transaction reads once"
        )]
        let clock = Arc::new(OffsetDateTime::now_utc);
        Self::with_clock(url, connections_max, wait_timeout, clock)
    }

    /// As [`Database::build`], with the time of each attempt read from `clock`, for a test.
    #[cfg(feature = "testing")]
    pub fn build_with_clock(
        url: &str,
        connections_max: NonZeroUsize,
        wait_timeout: WaitTimeout,
        clock: Arc<Clock>,
    ) -> Result<Self, BuildError> {
        Self::with_clock(url, connections_max, wait_timeout, clock)
    }

    fn with_clock(
        url: &str,
        connections_max: NonZeroUsize,
        wait_timeout: WaitTimeout,
        clock: Arc<Clock>,
    ) -> Result<Self, BuildError> {
        // Read as each connection will read it, so that a URL the client can't read fails here,
        // at startup, and not every transaction after it. The pool makes each one from `url`.
        let config = url.parse::<tokio_postgres::Config>();
        let config = config.map_err(|error| BuildError(BuildFailure::Unreadable(error)))?;

        // The client reads an empty string, or `dbname=x`, as a URL with no host, and only
        // connecting fails, every time.
        if config.get_hosts().is_empty() && config.get_hostaddrs().is_empty() {
            return Err(BuildError(BuildFailure::NoHost));
        }
        // A URL whose every host is empty, such as `postgres://,`, names none either.
        let Some(pool_name) = pool_name(&config) else {
            return Err(BuildError(BuildFailure::NoHost));
        };

        // diesel-async connects with no TLS, and tokio-postgres asks a socket for it too, so a
        // URL that requires it would fail every connection. The modes that work are named, and
        // not the ones that don't, as tokio-postgres can add more of either.
        if !matches!(config.get_ssl_mode(), SslMode::Disable | SslMode::Prefer) {
            return Err(BuildError(BuildFailure::RequiresTls("sslmode")));
        }
        if !matches!(config.get_channel_binding(), ChannelBinding::Disable | ChannelBinding::Prefer)
        {
            return Err(BuildError(BuildFailure::RequiresTls("channel_binding")));
        }

        let wait_timeout = wait_timeout.get();

        // diesel-async's default too, written out as `build` promises it. The pool drops a
        // connection whose socket it has seen close either way, and the `SELECT 1` also finds one
        // that has gone quiet, such as across a partition, within `wait_timeout`.
        let mut manager_config = ManagerConfig::default();
        manager_config.recycling_method = RecyclingMethod::Verified;
        // The settings as part of making the connection, and not in a `post_create` hook, which
        // deadpool runs outside `create_timeout`.
        manager_config.custom_setup = Box::new(|url| Box::pin(connect(url)));
        let manager =
            AsyncDieselConnectionManager::<Connection>::new_with_config(url, manager_config);
        let pool = Pool::builder(manager)
            .runtime(deadpool::Runtime::Tokio1)
            .max_size(connections_max.get())
            .wait_timeout(Some(wait_timeout))
            .create_timeout(Some(wait_timeout))
            .recycle_timeout(Some(wait_timeout))
            .build();
        #[expect(clippy::expect_used, reason = "deadpool's build fails in no other way")]
        let pool = pool.expect("deadpool refuses timeouts with no runtime, and this names one");

        let metrics = metrics::Recorder::new(pool.clone(), &pool_name);
        let locks = Arc::new(lock::keepalives(config));
        Ok(Self { pool, locks, clock, metrics })
    }

    /// `lock`, on a connection of its own to this database, outside the pool, once no other
    /// session holds it, as [`lock::acquire`] says. Pending until then, however long.
    pub async fn acquire(&self, lock: lock::Lock) -> Result<lock::Held, lock::Error> {
        lock::acquire(&self.locks, lock).await
    }

    /// Turns of `lock`, each taken and let go of on one session of its own, outside the pool, as
    /// [`lock::Turns`] says. Reaches no server until the first turn.
    #[must_use]
    pub fn turns(&self, lock: lock::Lock) -> lock::Turns {
        lock::Turns::new(Arc::clone(&self.locks), lock)
    }

    /// A session that listens on `channel`, on a connection of its own to this database, outside
    /// the pool, as [`listen`] says. Each notification that commits after this returns reaches it.
    pub async fn listen(
        &self,
        channel: listen::Channel,
    ) -> Result<listen::Listener, listen::Error> {
        listen::listen(&self.locks, channel).await
    }

    /// A connection from the pool, and how long taking it took, for the metrics.
    async fn connection(&self) -> Result<Object<Connection>, Error> {
        let waited = Instant::now();
        let connection = self.pool.get().await;
        self.metrics.get().waited(waited.elapsed().as_secs_f64());
        connection.map_err(Error::Pool)
    }

    /// Closes the pool, for every clone: each idle connection now, each in use once it is given
    /// back, and each transaction that waits for one, or asks for one after, fails with
    /// [`PoolError::Closed`]. For the end of the process, so that the server sees each session
    /// end and doesn't wait on a socket that the exit leaves.
    pub fn close(&self) {
        self.pool.close();
    }

    /// Runs `body` in a transaction that reads and doesn't write, and commits it whatever `body`
    /// returns, as what it read holds only once it has. A closure that a handler or a spawned task
    /// awaits is `move` and holds no borrows, as [`Database::write`] says.
    pub async fn read<T>(
        &self,
        body: impl AsyncFn(&mut ReadConnection<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut connection = self.connection().await?;
        transaction::run::<transaction::Read, T>(
            &mut connection,
            &*self.clock,
            self.metrics.get(),
            body,
        )
        .await
    }

    /// Runs `body` in a transaction that may write, and commits it if `body` returns `Ok`.
    ///
    /// A closure that holds a borrow, even of a `&'static str`, makes a future that the compiler
    /// can't prove `Send`, so neither a spawned task nor a server's handler can await it. That is a
    /// limit of async closures. So a closure that one of those awaits is `move`, and holds values
    /// and no borrows, as here:
    ///
    /// ```no_run
    /// use database::{Database, Error, prelude::*};
    ///
    /// diesel::table! {
    ///     notes (id) {
    ///         id -> Int4,
    ///         body -> Text,
    ///     }
    /// }
    ///
    /// async fn rename(database: &Database, id: i32, body: &str) -> Result<(), Error> {
    ///     let body = body.to_owned();
    ///     database.write(async move |connection| {
    ///         let rename = diesel::update(notes::table.find(id)).set(notes::body.eq(&body));
    ///         rename.execute_one(connection).await
    ///     })
    ///     .await
    /// }
    ///
    /// fn serve(database: Database) {
    ///     tokio::spawn(async move { rename(&database, 1, "renamed").await });
    /// }
    /// ```
    pub async fn write<T>(
        &self,
        body: impl AsyncFn(&mut WriteConnection<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut connection = self.connection().await?;
        transaction::run::<transaction::Write, T>(
            &mut connection,
            &*self.clock,
            self.metrics.get(),
            body,
        )
        .await
    }
}
