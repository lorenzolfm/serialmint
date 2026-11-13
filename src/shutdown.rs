use std::{fmt, io, str::FromStr, time::Duration};

use tokio::signal::unix::{self, SignalKind, signal};

pub(crate) const SHUTDOWN_MAX: Duration = Duration::from_secs(25);

pub(crate) const FLUSH_MAX: Duration = Duration::from_secs(5);

pub(crate) const FINISHED_BY: Duration = SHUTDOWN_MAX.checked_sub(FLUSH_MAX).unwrap();

pub(crate) const DRAIN_MAX: Duration = Duration::from_secs(4);

pub(crate) const WAIT_MIN: Duration = FINISHED_BY.checked_sub(DRAIN_MAX).unwrap();

const _: () = assert!(!WAIT_MIN.is_zero());

pub(crate) const LEADER_WAIT: Duration = Duration::from_secs(10);

const _: () = assert!(LEADER_WAIT.as_secs() < WAIT_MIN.as_secs());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DrainWindow(Duration);

impl DrainWindow {
    pub(crate) const fn get(self) -> Duration {
        self.0
    }
}

impl FromStr for DrainWindow {
    type Err = DrainError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let seconds: u64 = text.parse().map_err(|_| DrainError::NotSeconds)?;
        if seconds > DRAIN_MAX.as_secs() {
            return Err(DrainError::PastMax);
        }
        Ok(Self(Duration::from_secs(seconds)))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DrainError {
    NotSeconds,
    PastMax,
}

impl fmt::Display for DrainError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSeconds => formatter.write_str("a whole number of seconds"),
            Self::PastMax => write!(
                formatter,
                "at most {}, so that what is in flight has {}s to finish within the shutdown's {}s",
                DRAIN_MAX.as_secs(),
                WAIT_MIN.as_secs(),
                SHUTDOWN_MAX.as_secs(),
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    Terminate,
    Interrupt,
}

impl Signal {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Terminate => "SIGTERM",
            Self::Interrupt => "SIGINT",
        }
    }
}

pub(crate) struct Signals {
    terminate: unix::Signal,
    interrupt: unix::Signal,
}

impl Signals {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            terminate: signal(SignalKind::terminate())?,
            interrupt: signal(SignalKind::interrupt())?,
        })
    }

    pub(crate) async fn next(&mut self) -> Signal {
        let (received, signal) = tokio::select! {
            received = self.terminate.recv() => (received, Signal::Terminate),
            received = self.interrupt.recv() => (received, Signal::Interrupt),
        };
        let name = signal.name();
        assert!(received.is_some(), "{name}: the signal driver outlives every wait for a signal");
        signal
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{DRAIN_MAX, DrainError, DrainWindow};

    #[test]
    fn a_drain_window_is_whole_seconds_up_to_its_most() {
        assert_eq!("0".parse(), Ok(DrainWindow(Duration::ZERO)));
        assert_eq!(DRAIN_MAX.as_secs().to_string().parse(), Ok(DrainWindow(DRAIN_MAX)));
        let past = (DRAIN_MAX.as_secs() + 1).to_string();
        assert_eq!(past.parse::<DrainWindow>(), Err(DrainError::PastMax));
        for text in ["-1", "1.5", "1s", " 1", ""] {
            assert_eq!(text.parse::<DrainWindow>(), Err(DrainError::NotSeconds), "{text}");
        }
        assert_eq!(
            DrainError::PastMax.to_string(),
            "at most 4, so that what is in flight has 16s to finish within the shutdown's 25s",
        );
    }
}
