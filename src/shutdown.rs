//! The times of the shutdown, the drain window that a deployment sets, and the signals that start
//! the shutdown and cut it short.
//!
//! From the signal, the process has [`SHUTDOWN_MAX`] to exit. The drain window comes first, then
//! the tasks finish what they have in flight, by [`FINISHED_BY`] after the signal, and the last
//! [`FLUSH_MAX`] is kept for closing the pool and flushing the telemetry, whatever the rest took.

use std::{fmt, io, str::FromStr, time::Duration};

use stop::{Guard, Stop, Tasks};
use tokio::signal::unix::{self, SignalKind, signal};

/// From the signal to the exit, at most. Under the 30 seconds that Kubernetes waits by default
/// before it kills a container, so that the process ends itself and says why. A client that never
/// lets its connection finish would otherwise keep it from ending at all.
pub(crate) const SHUTDOWN_MAX: Duration = Duration::from_secs(25);

/// What [`SHUTDOWN_MAX`] keeps at its end, whatever the rest takes: to close the pool and export
/// what is left of the telemetry.
pub(crate) const FLUSH_MAX: Duration = Duration::from_secs(5);

/// From the signal, when every task is to have finished: the drain window and the wait share it.
/// Exact, to the nanosecond, and a build that fails if the flush would take more than the whole.
pub(crate) const FINISHED_BY: Duration = SHUTDOWN_MAX.checked_sub(FLUSH_MAX).unwrap();

/// The most that `DRAIN_SECONDS` may be, so that the tasks have at least [`WAIT_MIN`] after it.
pub(crate) const DRAIN_MAX: Duration = Duration::from_secs(4);

/// What the tasks have at the least to finish what they have in flight, from the end of the
/// longest drain window to [`FINISHED_BY`]. Exact too, and never none.
pub(crate) const WAIT_MIN: Duration = FINISHED_BY.checked_sub(DRAIN_MAX).unwrap();

const _: () = assert!(!WAIT_MIN.is_zero());

/// What the leader's tasks have to finish once the stop has come, after which the leader lets its
/// lock go whatever they do. Under [`WAIT_MIN`], so that the leader's own task, which lets the lock
/// go, still ends in the wait after the longest drain window, and the next leader isn't kept
/// waiting for the deadline of every task.
pub(crate) const LEADER_WAIT: Duration = Duration::from_secs(10);

const _: () = assert!(LEADER_WAIT.as_secs() < WAIT_MIN.as_secs());

/// `DRAIN_SECONDS`: how long the process keeps serving after the signal, saying it isn't ready, so
/// that a load balancer sees it and stops sending it requests before the listeners close. Whole
/// seconds, from 0, where nothing in front of the process needs telling, to [`DRAIN_MAX`].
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

/// Why a `DRAIN_SECONDS` was refused.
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

/// Whether the drain has begun: from the signal on, for good, the process says that it isn't ready,
/// and still serves. Clones share it. The drop of its [`Drain`] begins it, and so does the stop of
/// the set that it is within, so no stop comes before it. A drain and not a stop, which comes after
/// it, so a name of its own, though a [`Stop`] is under it.
#[derive(Clone, Debug)]
pub(crate) struct Draining(Stop);

impl Draining {
    /// A drain within `tasks` that hasn't begun, and the one [`Drain`] that begins it before the
    /// set's stop.
    #[must_use = "dropping the drain begins it"]
    pub(crate) fn within(tasks: &Tasks) -> (Self, Drain) {
        let (stop, guard) = tasks.child();
        (Self(stop), Drain { _guard: guard })
    }

    /// Whether the drain has begun. Once it has, it has for good.
    pub(crate) fn has_begun(&self) -> bool {
        self.0.is_closed()
    }

    /// Resolves once the drain has begun, at once if it has. Holds a clone and no borrow, as
    /// [`Stop::closed`] does.
    pub(crate) fn begun(&self) -> impl Future<Output = ()> + Send + 'static + use<> {
        self.0.closed()
    }
}

/// The one way to begin the drain of its [`Draining`]: its drop, which every clone sees at once,
/// as a [`Guard`]'s brings its stop.
#[derive(Debug)]
pub(crate) struct Drain {
    _guard: Guard,
}

/// A signal that [`Signals`] takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    /// SIGTERM, which a deployment sends.
    Terminate,
    /// SIGINT, which ctrl-c does.
    Interrupt,
}

impl Signal {
    /// Its name, as `kill -l` gives it with `SIG` before it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Terminate => "SIGTERM",
            Self::Interrupt => "SIGINT",
        }
    }
}

/// SIGTERM, which a deployment sends, and SIGINT, which ctrl-c does: the first of either starts the
/// shutdown, and the next cuts it short. Handled from when this is made, so that neither ends the
/// process as the system's default would.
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

    /// The next signal to come, or one that came already and hasn't been taken. Cancel-safe, so a
    /// `select!` can race it with what else ends a phase.
    pub(crate) async fn next(&mut self) -> Signal {
        let (received, signal) = tokio::select! {
            received = self.terminate.recv() => (received, Signal::Terminate),
            received = self.interrupt.recv() => (received, Signal::Interrupt),
        };
        // `None` is the runtime's signal driver gone, which it never is while this is awaited. Read
        // as a signal, it would come again at every call, a shutdown that no one sent.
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
