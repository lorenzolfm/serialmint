//! The migrations, which the boot runs under their lock, and how long it waits for that lock.
//!
//! The pods of a rollout start side by side, and each runs the migrations as it boots. The lock
//! has them do it in turn, so the first runs what is pending, and each after it finds nothing left
//! to run. One that can't take the lock within [`MigrateWait`] ends its boot with 1, so that the
//! rollout stalls where it can be seen, and not with a pod that waits for good.

use std::{fmt, str::FromStr, time::Duration};

use database::{Database, lock::Lock};
use tokio::time::sleep;

use crate::shutdown::Signals;

/// The most that `MIGRATE_WAIT_SECONDS` may be: Kubernetes's default `progressDeadlineSeconds`,
/// past which a rollout is said to have failed whatever its pods do.
pub(crate) const MIGRATE_WAIT_MAX: Duration = Duration::from_secs(600);

/// `MIGRATE_WAIT_SECONDS`: how long the boot waits for the migrations' lock, while another process
/// runs them. Whole seconds, from 1 to [`MIGRATE_WAIT_MAX`], as with none the lock is taken only if
/// it is free at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MigrateWait(Duration);

impl MigrateWait {
    pub(crate) const fn get(self) -> Duration {
        self.0
    }
}

impl FromStr for MigrateWait {
    type Err = MigrateWaitError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let seconds: u64 = text.parse().map_err(|_| MigrateWaitError::NotSeconds)?;
        if seconds == 0 {
            return Err(MigrateWaitError::Zero);
        }
        if seconds > MIGRATE_WAIT_MAX.as_secs() {
            return Err(MigrateWaitError::PastMax);
        }
        Ok(Self(Duration::from_secs(seconds)))
    }
}

/// Why a `MIGRATE_WAIT_SECONDS` was refused.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MigrateWaitError {
    NotSeconds,
    Zero,
    PastMax,
}

impl fmt::Display for MigrateWaitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSeconds => formatter.write_str("a whole number of seconds"),
            Self::Zero => formatter.write_str("at least 1, so that the lock can be waited for"),
            Self::PastMax => write!(
                formatter,
                "at most {}, past which a rollout has failed anyway",
                MIGRATE_WAIT_MAX.as_secs()
            ),
        }
    }
}

/// Each pending migration on the database of `database`, once its lock is free, waited for for at
/// most `wait`. A signal ends the wait, and the boot with it. A signal that comes while the
/// migrations run is left to the boot's next step, as a migration is left to finish: dropping it
/// would leave its transaction for the server to roll back once it saw the session end. The error
/// is the line that the boot ends with.
pub(crate) async fn migrate(
    database: &Database,
    wait: MigrateWait,
    signals: &mut Signals,
) -> Result<(), String> {
    let acquired = tokio::select! {
        biased;
        signal = signals.next() => return Err(format!("{} during the boot", signal.name())),
        () = sleep(wait.get()) => {
            return Err(format!(
                "MIGRATE_WAIT_SECONDS={}: the migrations' lock was held for all of it",
                wait.get().as_secs(),
            ));
        },
        acquired = database.acquire(Lock::Migrations) => acquired,
    };
    let held = acquired.map_err(|error| format!("the migrations' lock: {error}"))?;
    let ran = held.migrate().await.map_err(|error| error.to_string())?;
    for version in &ran {
        tracing::info!(%version, "migration run");
    }
    tracing::info!(count = ran.len(), "migrated");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{MIGRATE_WAIT_MAX, MigrateWait, MigrateWaitError};

    #[test]
    fn a_migrate_wait_is_whole_seconds_from_one_to_its_most() {
        assert_eq!("1".parse(), Ok(MigrateWait(Duration::from_secs(1))));
        assert_eq!(
            MIGRATE_WAIT_MAX.as_secs().to_string().parse(),
            Ok(MigrateWait(MIGRATE_WAIT_MAX))
        );
        assert_eq!("0".parse::<MigrateWait>(), Err(MigrateWaitError::Zero));
        let past = (MIGRATE_WAIT_MAX.as_secs() + 1).to_string();
        assert_eq!(past.parse::<MigrateWait>(), Err(MigrateWaitError::PastMax));
        for text in ["-1", "1.5", "1s", " 1", ""] {
            assert_eq!(text.parse::<MigrateWait>(), Err(MigrateWaitError::NotSeconds), "{text}");
        }
    }
}
