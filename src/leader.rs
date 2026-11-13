use std::time::Duration;

use database::{
    Database,
    lock::{Held, Lock},
};
use scaffold::{
    features::samples,
    outbox::{self, Address},
};
use stop::{Draining, Stop, Tasks};
use tokio::time::{Instant, sleep};

use crate::shutdown::LEADER_WAIT;

const RETRY_AFTER: Duration = Duration::from_secs(5);

pub(crate) async fn lead(
    database: Database,
    outbox_addresses: Vec<Address>,
    draining: Draining,
    stop: Stop,
) -> Result<(), stop::Error> {
    let Some(mut held) = wait(&database, &draining).await else {
        stop.closed().await;
        return Ok(());
    };
    tracing::info!("leading");

    let mut tasks = Tasks::new();
    let samples_database = database.clone();
    tasks.spawn("samples gauge", |stop| async move {
        samples::gauge(samples_database, stop).await;
        Ok(())
    });
    tasks.spawn("outbox gauge", |stop| async move {
        outbox::gauge(database, outbox_addresses, stop).await;
        Ok(())
    });
    let cut_short = tokio::select! {
        () = stop.closed() => None,
        failure = tasks.failure() => Some(failure.to_string()),
        lost = held.lost() => Some(lost.to_string()),
    };
    let waited = tasks.stop().wait(Instant::now() + LEADER_WAIT).await;
    let failures: Vec<String> = match waited {
        Ok(()) => {
            tracing::info!("the leader's tasks stopped, so its lock goes");
            Vec::new()
        },
        Err(failures) => {
            tracing::warn!("not every task of the leader's stopped well, and its lock goes");
            failures.iter().map(ToString::to_string).collect()
        },
    };
    drop(held);

    let errors: Vec<String> = cut_short.into_iter().chain(failures).collect();
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ").into()) }
}

async fn wait(database: &Database, draining: &Draining) -> Option<Held> {
    loop {
        let acquired = tokio::select! {
            biased;
            () = draining.begun() => return None,
            acquired = database.acquire(Lock::Leader) => acquired,
        };
        match acquired {
            Ok(held) => return Some(held),
            Err(error) => {
                let retry_seconds = RETRY_AFTER.as_secs();
                tracing::warn!(%error, retry_seconds, "no wait for the leader's lock");
            },
        }
        tokio::select! {
            biased;
            () = draining.begun() => return None,
            () = sleep(RETRY_AFTER) => {},
        }
    }
}
