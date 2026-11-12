//! The work that runs on one process at a time: the leader's, which only the process that holds
//! [`Lock::Leader`] runs.
//!
//! Every process waits for the lock once it is ready, and serves the whole time, as readiness
//! doesn't wait for it: one that waits is a standby. So in a rollout, a new pod serves as soon as
//! it boots, and takes the lock once the old one lets it go. The wait is raced with the drain, so a
//! standby that is asked to stop never takes the lock during its own drain. The leader runs its
//! tasks until the stop, and lets the lock go only once they have finished, or once
//! [`LEADER_WAIT`] has passed and they were aborted, so the next leader's tasks never overlap with
//! this one's.
//!
//! Only work that no row can claim runs here, such as a gauge of what the database holds, which
//! each process that reported it would add to the sum. What a row can claim, such as the
//! occurrences of a cron or the messages of an outbox, is claimed instead, as two ways of keeping
//! one piece of work to one process lead to each being half on.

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

/// The pause after a wait for the lock that failed, as one does while the server is down, before
/// the next wait.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// From the ready phase to the stop, as a task of the process's: the leader's tasks while this
/// process holds the lock on the database of `database`, over it, and nothing while it stands by.
/// The outbox's gauge counts by the addresses of this release's handlers, `outbox_addresses`.
/// `draining` is the process's drain, which begins by `stop`, the task's own, at the latest. Fails
/// where a task of the leader's does, or where the lock's session ends under it, as another process
/// may lead by then: the process then ends with 1, and comes back as a standby.
///
/// Not a standby again in place, as what the leader recorded would outlive its leading: a gauge
/// keeps its last value, and each export after would carry it beside the next leader's. And not
/// a leader that stops at once: its tasks have [`LEADER_WAIT`] to finish, which the next leader
/// may already be leading in, as nothing fences the work of a lock that is gone.
pub(crate) async fn lead(
    database: Database,
    outbox_addresses: Vec<Address>,
    draining: Draining,
    stop: Stop,
) -> Result<(), stop::Error> {
    let Some(mut held) = wait(&database, &draining).await else {
        // A standby to the end, which runs until the stop, as each task does.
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
    // Said first, so that the line comes before the next leader's. The lock goes only once every
    // task of the leader's has ended, so that the next leader's start after. One still running at
    // the deadline was aborted as the wait ended, which takes effect at its next await, and not
    // before the lock goes: the line says so, and the failure names it.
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

/// The lock, once this process takes it, or `None` where the drain begins first, even in the same
/// instant. The stop needs no race of its own, as it begins the drain too. A wait that fails, as on
/// a server that is down, is logged, and the next starts [`RETRY_AFTER`] it.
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
