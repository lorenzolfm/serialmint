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
pub mod queries;
pub mod types;

#[cfg(feature = "testing")]
pub mod testing;

mod call;
mod connection;
#[cfg(doctest)]
mod doctests;
mod error;
mod metrics;
mod shape;
mod transaction;

#[cfg(test)]
mod tests;

use diesel_async::AsyncConnection as _;
use diesel_async::SimpleAsyncConnection as _;

pub use crate::{
    connection::{Page, ReadConnection, Run, TransactionAt, WriteConnection},
    error::{BuildError, Error, Found, PoolError},
    transaction::{ATTEMPTS_MAX, Clock},
};

type Connection = diesel_async::AsyncPgConnection;

const SESSION: &str = "SET SESSION statement_timeout = '5s'; \
                       SET SESSION lock_timeout = '2s'; \
                       SET SESSION idle_in_transaction_session_timeout = '1s'; \
                       SET SESSION transaction_timeout = '10s'";

pub const TRANSACTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Debug, PartialEq)]
pub struct WaitTimeout(std::time::Duration);

impl WaitTimeout {
    #[must_use]
    pub const fn new(timeout: std::time::Duration) -> Option<Self> {
        if timeout.is_zero() { None } else { Some(Self(timeout)) }
    }

    #[must_use]
    pub const fn get(self) -> std::time::Duration {
        self.0
    }
}

fn pool_name(config: &tokio_postgres::Config) -> Option<String> {
    let named = [config.get_dbname(), config.get_user()].into_iter().flatten().map(str::to_owned);
    let hosts = config.get_hosts().iter().map(|host| match host {
        tokio_postgres::config::Host::Tcp(name) => name.clone(),
        tokio_postgres::config::Host::Unix(path) => path.display().to_string(),
    });
    let addresses = config.get_hostaddrs().iter().map(ToString::to_string);
    named.chain(hosts).chain(addresses).find(|name| !name.is_empty())
}

async fn connect(url: &str) -> Result<Connection, diesel::ConnectionError> {
    let mut connection = Connection::establish(url).await?;
    let set = connection.batch_execute(SESSION).await;
    set.map_err(diesel::ConnectionError::CouldntSetupConfiguration)?;
    Ok(connection)
}

#[derive(Clone)]
pub struct Database {
    pool: diesel_async::pooled_connection::deadpool::Pool<Connection>,
    locks: std::sync::Arc<tokio_postgres::Config>,
    clock: std::sync::Arc<crate::transaction::Clock>,
    metrics: metrics::Recorder,
}

impl Database {
    pub fn build(
        url: &str,
        connections_max: std::num::NonZeroUsize,
        wait_timeout: WaitTimeout,
    ) -> Result<Self, crate::error::BuildError> {
        #[expect(
            clippy::disallowed_methods,
            reason = "the production clock, which each transaction reads once"
        )]
        let clock = std::sync::Arc::new(time::OffsetDateTime::now_utc);
        Self::with_clock(url, connections_max, wait_timeout, clock)
    }

    #[cfg(feature = "testing")]
    pub fn build_with_clock(
        url: &str,
        connections_max: std::num::NonZeroUsize,
        wait_timeout: WaitTimeout,
        clock: std::sync::Arc<crate::transaction::Clock>,
    ) -> Result<Self, crate::error::BuildError> {
        Self::with_clock(url, connections_max, wait_timeout, clock)
    }

    fn with_clock(
        url: &str,
        connections_max: std::num::NonZeroUsize,
        wait_timeout: WaitTimeout,
        clock: std::sync::Arc<crate::transaction::Clock>,
    ) -> Result<Self, crate::error::BuildError> {
        let config = url.parse::<tokio_postgres::Config>();
        let config = config.map_err(|error| {
            crate::error::BuildError(crate::error::BuildFailure::Unreadable(error))
        })?;

        if config.get_hosts().is_empty() && config.get_hostaddrs().is_empty() {
            return Err(crate::error::BuildError(crate::error::BuildFailure::NoHost));
        }
        let Some(pool_name) = pool_name(&config) else {
            return Err(crate::error::BuildError(crate::error::BuildFailure::NoHost));
        };

        if !matches!(
            config.get_ssl_mode(),
            tokio_postgres::config::SslMode::Disable | tokio_postgres::config::SslMode::Prefer
        ) {
            return Err(crate::error::BuildError(crate::error::BuildFailure::RequiresTls(
                "sslmode",
            )));
        }
        if !matches!(
            config.get_channel_binding(),
            tokio_postgres::config::ChannelBinding::Disable
                | tokio_postgres::config::ChannelBinding::Prefer
        ) {
            return Err(crate::error::BuildError(crate::error::BuildFailure::RequiresTls(
                "channel_binding",
            )));
        }

        let wait_timeout = wait_timeout.get();

        let mut manager_config = diesel_async::pooled_connection::ManagerConfig::default();
        manager_config.recycling_method =
            diesel_async::pooled_connection::RecyclingMethod::Verified;
        manager_config.custom_setup = Box::new(|url| Box::pin(connect(url)));
        let manager =
            diesel_async::pooled_connection::AsyncDieselConnectionManager::new_with_config(
                url,
                manager_config,
            );
        let pool = diesel_async::pooled_connection::deadpool::Pool::builder(manager)
            .runtime(deadpool::Runtime::Tokio1)
            .max_size(connections_max.get())
            .wait_timeout(Some(wait_timeout))
            .create_timeout(Some(wait_timeout))
            .recycle_timeout(Some(wait_timeout))
            .build();
        #[expect(clippy::expect_used, reason = "deadpool's build fails in no other way")]
        let pool = pool.expect("deadpool refuses timeouts with no runtime, and this names one");

        let metrics = metrics::Recorder::new(pool.clone(), &pool_name);
        let locks = std::sync::Arc::new(lock::keepalives(config));
        Ok(Self { pool, locks, clock, metrics })
    }

    pub async fn acquire(&self, lock: lock::Lock) -> Result<lock::Held, lock::Error> {
        lock::acquire(&self.locks, lock).await
    }

    pub async fn pending_migrations(&self) -> Result<Vec<String>, lock::MigrateError> {
        lock::pending(&self.locks).await
    }

    #[must_use]
    pub fn turns(&self, lock: lock::Lock) -> lock::Turns {
        lock::Turns::new(std::sync::Arc::clone(&self.locks), lock)
    }

    pub async fn listen(
        &self,
        channel: listen::Channel,
    ) -> Result<listen::Listener, listen::Error> {
        listen::listen(&self.locks, channel).await
    }

    async fn connection(
        &self,
    ) -> Result<diesel_async::pooled_connection::deadpool::Object<Connection>, crate::error::Error>
    {
        let waited = std::time::Instant::now();
        let connection = self.pool.get().await;
        self.metrics.get().waited(waited.elapsed().as_secs_f64());
        connection.map_err(crate::error::Error::Pool)
    }

    pub fn close(&self) {
        self.pool.close();
    }

    pub async fn read<T, Body>(&self, body: Body) -> Result<T, crate::error::Error>
    where
        Body: AsyncFn(&mut crate::connection::ReadConnection<'_>) -> Result<T, crate::error::Error>,
    {
        let mut connection = self.connection().await?;
        transaction::run::<transaction::Read, T>(
            &mut connection,
            &*self.clock,
            self.metrics.get(),
            body,
        )
        .await
    }

    pub async fn write<T, Body>(&self, body: Body) -> Result<T, crate::error::Error>
    where
        Body:
            AsyncFn(&mut crate::connection::WriteConnection<'_>) -> Result<T, crate::error::Error>,
    {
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
