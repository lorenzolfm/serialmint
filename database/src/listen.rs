//! A session that listens on a channel, on a connection of its own and outside the pool, as
//! `LISTEN` is the session's: on one of the pool's, the next transaction to take that connection
//! would get the notifications, and the listener none.
//! [`Database::listen`](crate::Database::listen) gives a [`Listener`], which owns the connection,
//! so it listens exactly as long as the `Listener` lasts.
//!
//! A notification is a wake-up and nothing more. Postgres delivers it as its transaction commits,
//! and drops it with a rollback, but it isn't durable: a listener that is down, reconnecting or not
//! started yet misses it, and nothing sends it again. So what a notification is about is in a
//! table, and a listener reads that table after each `LISTEN`, and on an interval besides.
//!
//! It is made as a lock's connection is, by [`crate::lock::connect`], so it takes the same session
//! settings, and the TCP keepalives of both ends: a listener whose server is gone without a word,
//! as across a partition, sees its session end in seconds, and listens again, and not in the two
//! hours of the system's defaults, through which it would miss each notification. Those settings
//! leave `idle_session_timeout` at none too, as an idle session is the point. Each connection
//! counts against the server's `max_connections`, beside the pool's.

use std::{
    fmt,
    future::poll_fn,
    pin::pin,
    task::{Context, Poll, Waker},
};

use diesel::result::Error as DieselError;
use diesel_async::SimpleAsyncConnection as _;
use futures_core::Stream as _;

use crate::Connection;

/// The most notifications that one [`Listener::drain`] takes.
pub const DRAIN_MAX: usize = 1024;

/// Each channel there is, so that nothing outside `database` writes a channel's name, and each is
/// the one that the trigger which notifies it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// The trigger `outbox_notify` notifies it as each statement that sends a message commits.
    Outbox,
    /// The trigger `watch_notify` notifies it as each change of a watched row commits, with the
    /// watch's topic and the row's key as the payload.
    Watch,
}

impl Channel {
    /// Its name, as `pg_notify` and `LISTEN` take it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Outbox => "outbox",
            Self::Watch => "watch",
        }
    }

    /// The `application_name` of its session, so that `pg_stat_activity` tells a listener from the
    /// pool's connections.
    const fn application_name(self) -> &'static str {
        match self {
            Self::Outbox => "outbox listener",
            Self::Watch => "watch listener",
        }
    }
}

/// What [`Database::listen`](crate::Database::listen) fails with, as a lock does: the
/// connection, which wasn't made, or a statement on it.
pub use crate::lock::Error;

/// A session that listens on `channel`, on a connection of its own to `config`, which
/// [`crate::lock::keepalives`] gave. Through [`Database::listen`](crate::Database::listen), so that
/// the URL, which can hold a password, never leaves `database`. Each notification that commits
/// after this returns reaches the [`Listener`].
pub(crate) async fn listen(
    config: &tokio_postgres::Config,
    channel: Channel,
) -> Result<Listener, Error> {
    let mut config = config.clone();
    config.application_name(channel.application_name());
    let mut connection = crate::lock::connect(&config).await?;
    // The name is a constant of this module's, which `Channel` holds to letters.
    let name = channel.name();
    assert!(name.bytes().all(|byte| byte.is_ascii_lowercase()), "{name}");
    connection.batch_execute(&format!("LISTEN {name}")).await.map_err(Error::Query)?;
    Ok(Listener { connection, channel })
}

/// A session that listens on a channel, for as long as this lasts. Its drop closes the connection,
/// which ends the session, and with it the `LISTEN`.
pub struct Listener {
    connection: Connection,
    channel: Channel,
}

impl Listener {
    /// Resolves at the next notification on the channel, at once if one came already, or once the
    /// session has ended, as when the server restarts or an administrator ends it, after which it
    /// hears nothing and the caller listens again. Cancel-safe, as the notifications wait in a
    /// queue that this only reads, so a `select!` can race it with what else wakes the caller.
    pub async fn notified(&mut self) -> Result<(), Ended> {
        self.next().await.map(drop)
    }

    /// As [`Listener::notified`], and gives the notification's payload, for a channel whose
    /// trigger says in it what changed, as [`Channel::Watch`]'s does. Cancel-safe, as that is.
    pub async fn next(&mut self) -> Result<String, Ended> {
        let mut notifications = pin!(self.connection.notifications_stream());
        let next = poll_fn(|context| notifications.as_mut().poll_next(context)).await;
        heard(self.channel, next)
    }

    /// Takes the notifications that came already, without waiting, [`DRAIN_MAX`] at most, and says
    /// how many: one wake-up is enough for them all. Any left past the most wake the caller again.
    /// The session's end, if it came among them.
    pub fn drain(&mut self) -> Result<usize, Ended> {
        for drained in 0..DRAIN_MAX {
            let Some(next) = self.try_next() else {
                return Ok(drained);
            };
            next?;
        }
        Ok(DRAIN_MAX)
    }

    /// The payload of a notification that came already, without waiting, or `None` where none
    /// has, or the session's end, where it came.
    pub fn try_next(&mut self) -> Option<Result<String, Ended>> {
        let mut notifications = pin!(self.connection.notifications_stream());
        let mut context = Context::from_waker(Waker::noop());
        match notifications.as_mut().poll_next(&mut context) {
            Poll::Pending => None,
            Poll::Ready(next) => Some(heard(self.channel, next)),
        }
    }
}

/// What the stream gave: a notification on `channel`, with its payload, or the session's end.
/// diesel-async ends the stream, or gives it an error, when the connection ends, and the session
/// listens on `channel` alone.
fn heard(
    channel: Channel,
    next: Option<Result<diesel::pg::PgNotification, DieselError>>,
) -> Result<String, Ended> {
    match next {
        None => Err(Ended(None)),
        Some(Err(error)) => Err(Ended(Some(error))),
        Some(Ok(notification)) => {
            assert_eq!(notification.channel, channel.name(), "a session that listens on one");
            Ok(notification.payload)
        },
    }
}

/// How a [`Listener`]'s session ended: the error that ended it, if the connection gave one.
#[derive(Debug)]
pub struct Ended(Option<DieselError>);

impl fmt::Display for Ended {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the session that listened ended")?;
        match &self.0 {
            Some(error) => write!(formatter, ": {error}"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for Ended {}
