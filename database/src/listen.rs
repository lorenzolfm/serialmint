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

pub const DRAIN_MAX: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Outbox,
    Watch,
}

impl Channel {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Outbox => "outbox",
            Self::Watch => "watch",
        }
    }

    const fn application_name(self) -> &'static str {
        match self {
            Self::Outbox => "outbox listener",
            Self::Watch => "watch listener",
        }
    }
}

pub use crate::lock::Error;

pub(crate) async fn listen(
    config: &tokio_postgres::Config,
    channel: Channel,
) -> Result<Listener, Error> {
    let mut config = config.clone();
    config.application_name(channel.application_name());
    let mut connection = crate::lock::connect(&config).await?;
    let name = channel.name();
    assert!(name.bytes().all(|byte| byte.is_ascii_lowercase()), "{name}");
    connection.batch_execute(&format!("LISTEN {name}")).await.map_err(Error::Query)?;
    Ok(Listener { connection, channel })
}

pub struct Listener {
    connection: Connection,
    channel: Channel,
}

impl Listener {
    pub async fn notified(&mut self) -> Result<(), Ended> {
        self.next().await.map(drop)
    }

    pub async fn next(&mut self) -> Result<String, Ended> {
        let mut notifications = pin!(self.connection.notifications_stream());
        let next = poll_fn(|context| notifications.as_mut().poll_next(context)).await;
        heard(self.channel, next)
    }

    pub fn drain(&mut self) -> Result<usize, Ended> {
        for drained in 0..DRAIN_MAX {
            let Some(next) = self.try_next() else {
                return Ok(drained);
            };
            next?;
        }
        Ok(DRAIN_MAX)
    }

    pub fn try_next(&mut self) -> Option<Result<String, Ended>> {
        let mut notifications = pin!(self.connection.notifications_stream());
        let mut context = Context::from_waker(Waker::noop());
        match notifications.as_mut().poll_next(&mut context) {
            Poll::Pending => None,
            Poll::Ready(next) => Some(heard(self.channel, next)),
        }
    }
}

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
