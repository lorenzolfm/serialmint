use std::{fmt, str::FromStr, time::Duration};

use database::{Database, lock::Lock};
use tokio::time::sleep;

use crate::shutdown::Signals;

pub(crate) const MIGRATE_WAIT_MAX: Duration = Duration::from_secs(600);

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
