//! Crons: jobs declared in code, each run on a fixed interval, in the same process as the servers,
//! and each occurrence of one run once across every pod. No pod leads: the table `cron_runs`
//! decides, by its keys, as `db::queries::cron_runs` says.
//!
//! A cron is a [`Cron`] in one `static` list, `crate::crons::CRONS`: a key, an interval, a timeout
//! and the job, an async fn that takes the [`Context`] and a [`Stop`]. [`Schedule::new`] takes the
//! list, with the scheduler's own `prune-cron-runs` before it, and refuses two crons of one key, or
//! crons that would finish more runs than the prune keeps up with, which fails the boot. [`run`]
//! runs each cron in a task of its own until the stop.
//!
//! # A slot, and its claim
//!
//! A cron's slots are the intervals counted from the Unix epoch, so every pod agrees on where each
//! begins, and the claim works out which, as `cron_runs::Interval` says, so no caller can name a
//! slot that no interval starts. At the start of each slot, and once as it boots, a pod claims the
//! slot that its clock is in, in a transaction of its own that commits before the job runs. The
//! claim inserts the run, and inserts nothing where another pod has the slot, or where the cron has
//! a run still open, so a run that outlasts its interval makes the next slot skip, and two runs of
//! one cron never overlap. A pod that inserted nothing skips the slot. There is no catch-up: a pod
//! that boots after slots that no pod ran runs the one it is in, and not one for each that it
//! missed.
//!
//! A pod makes its claims and its runs' ends one at a time, as two at once, of two crons, fail each
//! other to serialize on so small a table. Pods still race each other for a slot, which a claim's
//! attempts get past: the one that loses sees the winner's run when it runs again.
//!
//! The slot is of the pod's clock, `conn.now()`, as every time here is. A pod whose clock is `s`
//! off the others' can claim a slot `s` early or late, so the worst that skew does is two slots run
//! `s` apart, and never both at once.
//!
//! # A run's end
//!
//! The job runs outside any transaction, and its writes are transactions of its own. Its end is a
//! write of its own too, guarded by the run being open, so a run that another pod closed (below)
//! keeps that end. A job that returns an error or panics is a `failure`, with what it said. One
//! that sees its [`Stop`] and returns [`JobEnd::Interrupted`], with work left, is `interrupted`.
//! Nothing runs it again within its slot, and the next slot runs as usual.
//!
//! # Timeouts, and the pods that die
//!
//! The scheduler drops a job's future at its timeout, counted from before the claim, and records a
//! `failure`. So a live pod never runs a job past its run's deadline, which is the claim's time
//! plus the timeout. A run still open [`OVERDUE_AFTER`] past its deadline is then a dead pod's, as
//! that also covers the skew of two clocks and the write of the end, and the next claim of its key
//! closes it as `interrupted` and takes the slot. A key that no cron claims any more, as a deploy
//! removed it, has its overdue run closed by the prune instead.
//!
//! What that misses is a pod that freezes past the deadline, such as a VM that is paused: a future
//! that was polled last before the freeze is dropped only once the pod thaws, so its job can run on
//! until its next `.await` while another pod runs the next slot. A job that can't take that, or
//! one whose writes would conflict with the next run's, holds a lock of its own.
//!
//! A pod that loses the answer to its claim's `COMMIT` doesn't know whether it claimed the slot,
//! and skips it. Where the claim did commit, the run stays open until it is overdue, and is closed
//! as `interrupted` with no job having run.
//!
//! # The stop
//!
//! At the stop, no cron claims again. A job that runs sees its [`Stop`], and has [`STOP_WAIT`] to
//! return, after which its future is dropped, and the run is `interrupted`. Each run's end is
//! written before [`run`] returns, which [`FINISHED_WITHIN`] after the stop bounds.
//!
//! # Its telemetry
//!
//! Each slot that a pod claims, or tries to, is a trace of its own, a `cron slot` span with the
//! cron's key, the slot, and whether this pod took it. Its claim, and its run's job and end, are
//! under it, the lines that say how the run went too.
//!
//! # The prune
//!
//! `prune-cron-runs` closes, each hour, the overdue runs of any key, and then deletes the runs that
//! finished more than [`PRUNE_AFTER`] ago, a batch in each transaction, as [`delete_in_batches`]
//! does, so that no statement has to delete a backlog whole within `statement_timeout`.
//! [`Schedule::new`] holds the runs that a schedule's crons finish in an hour to half of what one
//! prune deletes, so the next catches up on one that failed.

use std::{
    any::Any,
    fmt,
    future::poll_fn,
    num::NonZeroU16,
    panic::{self, AssertUnwindSafe},
    pin::{Pin, pin},
    sync::Arc,
    task::Poll,
    time::Duration,
};

pub use db::queries::cron_runs::OVERDUE_AFTER;
use db::{
    Db,
    queries::cron_runs::{self, Claim, Claimed, CronError, Ended, Interval, Key},
};
use stop::{Stop, Tasks};
use tokio::{
    sync::Mutex,
    time::{Instant, sleep, sleep_until},
};
use tracing::{Instrument as _, field::Empty};

/// What a job gets: what the process holds that a job may need. Cheap to clone, as each run gets
/// one.
#[derive(Clone)]
pub struct Context {
    pub db: Db,
}

/// What a job fails with, as its run's `error`.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// How a job ended, where it didn't fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobEnd {
    /// Its work is done: the run is a `success`.
    Finished,
    /// It saw its [`Stop`] and returned with work left: the run is `interrupted`.
    Interrupted,
}

/// What a job's call gives, boxed, so that each cron in the list is of one type.
pub type JobFuture = Pin<Box<dyn Future<Output = Result<JobEnd, Error>> + Send>>;

/// A cron's job: an async fn, boxed by a closure that captures nothing, which coerces to this.
pub type Job = fn(Context, Stop) -> JobFuture;

/// The least that a job may run for.
pub const TIMEOUT_MIN: Duration = Duration::from_millis(1);

/// The most that a job may run for.
pub const TIMEOUT_MAX: Duration = Duration::from_hours(24);

/// What a job has after the stop to return, before its future is dropped and its run is
/// `interrupted`.
pub const STOP_WAIT: Duration = Duration::from_secs(10);

/// What each cron has after the stop to end, its run's end written: [`STOP_WAIT`], and five seconds
/// for the write. One still running then is aborted, and its run is left open, for the next claim
/// to close once it is overdue.
pub const FINISHED_WITHIN: Duration = Duration::from_secs(15);

const _: () = assert!(STOP_WAIT.as_secs() < FINISHED_WITHIN.as_secs());

/// The most crons that a schedule holds, the scheduler's own among them: a task each, in a set that
/// holds as many.
pub const CRONS_MAX: usize = stop::TASKS_MAX;

/// The pause before a cron claims again, from the answer of a claim that failed, as one does while
/// the server is down, or its interval where that is shorter. From the answer, and not from the
/// wake, as a claim that fails slowly, waiting for a connection, would then try again at once.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// A job that runs once in each `interval`, for at most `timeout` each time, as `key`.
pub struct Cron {
    key: Key,
    interval: Interval,
    timeout: Duration,
    job: Job,
}

impl Cron {
    /// Panics where `key` isn't a [`Key`], `interval` isn't an [`Interval`], or `timeout` is less
    /// than [`TIMEOUT_MIN`], past [`TIMEOUT_MAX`], or not a whole number of milliseconds, so a
    /// `static` or a `const` that holds one fails to build.
    #[must_use]
    pub const fn new(key: &'static str, interval: Duration, timeout: Duration, job: Job) -> Self {
        assert!(timeout.as_millis() >= TIMEOUT_MIN.as_millis(), "a timeout of 1ms at least");
        assert!(timeout.as_millis() <= TIMEOUT_MAX.as_millis(), "a timeout of a day at most");
        assert!(timeout.subsec_nanos() % 1_000_000 == 0, "a timeout of whole milliseconds");
        Self { key: Key::new(key), interval: Interval::new(interval), timeout, job }
    }
}

/// The scheduler's own cron: it closes the overdue runs of any key, and deletes the runs that
/// finished more than [`PRUNE_AFTER`] ago, so that a cron of a minute doesn't add half a million
/// rows a year.
static PRUNE: Cron =
    Cron::new("prune-cron-runs", PRUNE_INTERVAL, Duration::from_secs(60), |context, stop| {
        Box::pin(prune(context, stop))
    });

/// How often the prune runs, which [`Schedule::new`] counts the runs that crons finish over.
const PRUNE_INTERVAL: Duration = Duration::from_hours(1);

/// How long a finished run is kept.
pub const PRUNE_AFTER: Duration = Duration::from_hours(30 * 24);

/// The most runs that one transaction of the prune deletes, which an index read of the oldest
/// finds, well within `statement_timeout`.
pub const PRUNE_BATCH_ROWS_MAX: NonZeroU16 = NonZeroU16::new(1000).unwrap();

/// The most batches that one prune deletes: 200,000 runs, at a few milliseconds a batch, well
/// within the prune's timeout.
pub const PRUNE_BATCHES_MAX: NonZeroU16 = NonZeroU16::new(200).unwrap();

/// The most runs that the crons of a schedule may finish in a [`PRUNE_INTERVAL`]: half of what one
/// prune deletes, so that the next prune catches up on one that failed, as well as its own.
#[expect(clippy::as_conversions, reason = "two u16s to a u64, which widens, as `From` isn't const")]
pub const RUNS_PER_PRUNE_MAX: u64 =
    PRUNE_BATCH_ROWS_MAX.get() as u64 * PRUNE_BATCHES_MAX.get() as u64 / 2;

async fn prune(context: Context, stop: Stop) -> Result<JobEnd, Error> {
    // One batch: each key has one open run at most, so a batch is as many keys that a deploy
    // removed while a dead pod's run of each was open, and the next prune closes any past it.
    let interrupt = async |conn: &mut db::WriteConn<'_>| {
        cron_runs::interrupt_all_overdue(conn, PRUNE_BATCH_ROWS_MAX).await
    };
    let interrupted = context.db.write(interrupt).await?;
    let batch = || {
        context.db.write(async |conn| {
            let before = conn.now().get() - PRUNE_AFTER;
            cron_runs::prune_finished_before(conn, before, PRUNE_BATCH_ROWS_MAX).await
        })
    };
    let deleted = delete_in_batches(&stop, PRUNE_BATCH_ROWS_MAX, PRUNE_BATCHES_MAX, batch).await?;
    tracing::info!(
        interrupted,
        pruned = deleted.rows,
        "closed the overdue runs that no claim did, and pruned those that finished long ago"
    );
    Ok(deleted.end)
}

/// What [`delete_in_batches`] deleted, and how its job ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deleted {
    pub rows: u64,
    pub end: JobEnd,
}

/// A cron's delete of what is past an age, a batch at a time, as `batch` makes each, a transaction
/// of its own that deletes `batch_rows_max` rows at most, oldest first: until a batch deletes
/// fewer, which leaves none, `batches_max` have run, or the stop comes, which ends the job as
/// [`JobEnd::Interrupted`]. A delete of it all at once has no bound, so a backlog, once it took
/// longer than `statement_timeout`, would fail each run after. One that ran its batches leaves the
/// rest for the next run, and says so.
pub async fn delete_in_batches<B, F>(
    stop: &Stop,
    batch_rows_max: NonZeroU16,
    batches_max: NonZeroU16,
    mut batch: B,
) -> Result<Deleted, db::Error>
where
    B: FnMut() -> F,
    F: Future<Output = Result<usize, db::Error>>,
{
    let rows_max = u64::from(batch_rows_max.get());
    let mut rows: u64 = 0;
    for _ in 0..batches_max.get() {
        if stop.is_closed() {
            return Ok(Deleted { rows, end: JobEnd::Interrupted });
        }
        let deleted = u64::try_from(batch().await?).unwrap_or_else(|_| unreachable!());
        assert!(deleted <= rows_max, "{deleted} rows in a batch of {rows_max} at most");
        rows += deleted;
        assert!(rows <= rows_max * u64::from(batches_max.get()));
        if deleted < rows_max {
            return Ok(Deleted { rows, end: JobEnd::Finished });
        }
    }
    tracing::warn!(rows, "a delete ran its batches, and leaves the rest to its next run");
    Ok(Deleted { rows, end: JobEnd::Finished })
}

/// The crons that [`run`] runs: the scheduler's own, then a list's, each of a key of its own, and
/// [`CRONS_MAX`] at most.
pub struct Schedule {
    crons: Vec<&'static Cron>,
}

/// Why a list of crons is no [`Schedule`].
#[derive(Debug, PartialEq, Eq)]
pub enum ScheduleError {
    /// Two crons have this key.
    SameKey(Key),
    /// More crons than [`CRONS_MAX`], the scheduler's own among them.
    TooMany(usize),
    /// Crons that finish this many runs in a [`PRUNE_INTERVAL`] at most, past
    /// [`RUNS_PER_PRUNE_MAX`].
    TooFrequent(u64),
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SameKey(key) => write!(formatter, "two crons have the key {}", key.get()),
            Self::TooMany(count) => write!(
                formatter,
                "{count} crons, with the scheduler's own, where {CRONS_MAX} at most can run"
            ),
            Self::TooFrequent(runs) => write!(
                formatter,
                "crons that finish {runs} runs an hour, where the prune keeps up with \
                 {RUNS_PER_PRUNE_MAX}"
            ),
        }
    }
}

impl std::error::Error for ScheduleError {}

impl Schedule {
    /// The scheduler's `prune-cron-runs`, then `crons`, in order.
    pub fn new(crons: &'static [Cron]) -> Result<Self, ScheduleError> {
        let crons: Vec<&'static Cron> = std::iter::once(&PRUNE).chain(crons).collect();
        if crons.len() > CRONS_MAX {
            return Err(ScheduleError::TooMany(crons.len()));
        }
        for (index, cron) in crons.iter().enumerate() {
            if crons[..index].iter().any(|before| before.key == cron.key) {
                return Err(ScheduleError::SameKey(cron.key));
            }
        }
        let runs: u64 = crons.iter().map(|cron| runs_per_prune(cron.interval.get())).sum();
        if runs > RUNS_PER_PRUNE_MAX {
            return Err(ScheduleError::TooFrequent(runs));
        }
        Ok(Self { crons })
    }
}

/// The most runs of a cron of `interval` that finish within a [`PRUNE_INTERVAL`]. A cron's runs
/// never overlap, so each after the first to finish in it started after that one finished, in a
/// slot from the one before the window's start to its end: one for each slot that starts in the
/// window, and two more. Each pod's clock is its own, so the count is good to within their skew.
fn runs_per_prune(interval: Duration) -> u64 {
    assert!(!interval.is_zero());
    let slots = PRUNE_INTERVAL.as_millis().div_ceil(interval.as_millis());
    let runs = u64::try_from(slots).unwrap_or_else(|_| unreachable!("{slots}")) + 2;
    assert!(runs >= 3);
    runs
}

/// From the ready phase to the stop, as a task of the process's: each cron of `schedule`, in a task
/// of its own, over `context`. At the stop, each claims no more, and its job, if one runs, sees
/// the stop too. Each then has [`FINISHED_WITHIN`] to end. Fails where a cron's task does, which
/// only a bug of the scheduler's would make it, as each run's failure is the run's.
pub async fn run(schedule: Schedule, context: Context, stop: Stop) -> Result<(), stop::Error> {
    let writes = Writes { db: context.db.clone(), turn: Arc::new(Mutex::new(())) };
    let mut tasks = Tasks::new();
    for cron in schedule.crons {
        let (context, writes) = (context.clone(), writes.clone());
        tasks.spawn(cron.key.get(), |stop| async move {
            keep(cron, &context, &writes, &stop).await;
            Ok(())
        });
    }
    let failure = tokio::select! {
        () = stop.closed() => None,
        failure = tasks.failure() => Some(failure.to_string()),
    };
    let waited = tasks.stop().wait(Instant::now() + FINISHED_WITHIN).await;
    let failures = waited
        .err()
        .into_iter()
        .flat_map(|failures| failures.iter().map(ToString::to_string).collect::<Vec<_>>());
    let errors: Vec<String> = failure.into_iter().chain(failures).collect();
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ").into()) }
}

/// One cron, from the boot to the stop: a claim of the slot that the pod is in, the run if the
/// claim took it, and a sleep until the next slot, over and over.
async fn keep(cron: &'static Cron, context: &Context, writes: &Writes, stop: &Stop) {
    while !stop.is_closed() {
        // A trace for each slot that this pod claims, or tries to: the claim, and the run's job
        // and end, if it took it.
        let span = tracing::info_span!(
            "cron slot",
            cron.key = cron.key.get(),
            cron.slot = Empty,
            cron.claimed = Empty,
        );
        let next = slot(cron, context, writes, stop).instrument(span).await;
        tokio::select! {
            biased;
            () = stop.closed() => return,
            () = sleep_until(next) => {},
        }
    }
}

/// The claim of the slot that the pod is in, and its run, if this took it, and when the next slot
/// starts. The span that this is in has the slot, and whether this took it.
async fn slot(cron: &'static Cron, context: &Context, writes: &Writes, stop: &Stop) -> Instant {
    let woke = Instant::now();
    let claimed = writes.claim(cron).await;
    let answered = Instant::now();
    let claim = match claimed {
        Ok(claim) => claim,
        Err(error) => {
            let retry_after = RETRY_AFTER.min(cron.interval.get());
            let retry_ms = retry_after.as_millis();
            tracing::warn!(%error, retry_ms, "the slot wasn't claimed");
            return answered + retry_after;
        },
    };
    let span = tracing::Span::current();
    span.record("cron.slot", tracing::field::display(claim.slot));
    span.record("cron.claimed", claim.run.is_some());
    if claim.interrupted {
        tracing::warn!("a run that was overdue, of a pod that looks dead, is interrupted");
    }
    if let Some(run) = &claim.run {
        let claimed = ClaimedSlot { cron, run: run.clone(), deadline: woke + cron.timeout };
        claimed.run(context.clone(), writes, stop.clone()).await;
    }
    next_slot_at(answered, &claim, cron.interval.get(), Instant::now())
}

/// The scheduler's own writes, a claim or a run's end, which this pod makes one at a time. Two at
/// once, of two crons, as every cron claims as the pod boots, and those of one interval at each
/// start of it, would fail each other to serialize: the table is small, so the rows that one reads
/// share an index page, or the whole table, with those that the other writes. Pods still race
/// each other, which the attempts of each write, and a claim's retry, get past. Cheap to clone, as
/// clones share the turn.
#[derive(Clone)]
struct Writes {
    db: Db,
    turn: Arc<Mutex<()>>,
}

impl Writes {
    /// Claims the slot that the transaction's time is in, after closing the cron's run that is
    /// overdue, if there is one, as `cron_runs::claim` does.
    async fn claim(&self, cron: &'static Cron) -> Result<Claim, db::Error> {
        let (key, interval, timeout) = (cron.key, cron.interval, cron.timeout);
        let _turn = self.turn.lock().await;
        let claimed =
            self.db.write(async move |conn| cron_runs::claim(conn, key, interval, timeout).await);
        claimed.await
    }

    /// Finishes `run` as `ended`, and says whether it was still open.
    async fn finish(&self, run: &Claimed, ended: Ended) -> Result<bool, db::Error> {
        let _turn = self.turn.lock().await;
        let run = run.clone();
        let finished = self.db.write(async move |conn| cron_runs::finish(conn, &run, &ended).await);
        finished.await
    }
}

/// When the slot after `claim`'s starts, by the clock that `answered` and `at` are of: `answered`
/// was read once the claim's transaction ended, so its time is a little before `answered`, and the
/// next slot starts a little late here, never early, so its claim is never of the slot before. One
/// that `at` is past already, as after a run that outlasted its interval, is skipped, for the first
/// that starts after `at`.
fn next_slot_at(answered: Instant, claim: &Claim, interval: Duration, at: Instant) -> Instant {
    let until = claim.slot + interval - claim.now;
    assert!(until.is_positive(), "{until} from {} to {}", claim.now, claim.slot);
    let until = Duration::try_from(until).unwrap_or_else(|_| unreachable!("{until}"));
    let next = answered + until;
    if next > at {
        return next;
    }
    // The whole intervals that `at` is past `next` by, rounded down. `at` is past it by a run at
    // most, which its timeout of a day bounds, and the write of its end, in intervals of 1ms at the
    // least: some 10^8, well within a u32, and the skip within a run and an interval.
    let behind = at.duration_since(next).as_nanos() / interval.as_nanos();
    let skipped = u32::try_from(behind + 1).unwrap_or_else(|_| unreachable!("{behind}"));
    let next = next + interval * skipped;
    assert!(next > at);
    next
}

/// A slot that this pod claimed, which it runs, and then writes how the run ended.
struct ClaimedSlot {
    cron: &'static Cron,
    run: Claimed,
    /// Where the job's future is dropped, by the timeout: no later than the run's deadline, as
    /// the run started after this clock was read.
    deadline: Instant,
}

impl ClaimedSlot {
    /// The job, over `context`, until `stop`, then its end, through `writes`.
    async fn run(self, context: Context, writes: &Writes, stop: Stop) {
        // A stop that came while the slot was claimed starts no job.
        let ended = if stop.is_closed() {
            Ended::Interrupted
        } else {
            tracing::info!("cron run started");
            self.job(context.clone(), stop).await
        };
        let outcome = ended.outcome().label();
        match &ended {
            Ended::Failure(error) => tracing::warn!(outcome, error = &**error, "cron run ended"),
            Ended::Success | Ended::Interrupted => tracing::info!(outcome, "cron run ended"),
        }
        self.finish(writes, ended).await;
    }

    /// The job's end: what it returned, its panic, its timeout, or the stop's wait run out.
    async fn job(&self, context: Context, stop: Stop) -> Ended {
        let job = caught((self.cron.job)(context, stop.clone()));
        let stopped = async move {
            stop.closed().await;
            sleep(STOP_WAIT).await;
        };
        tokio::select! {
            caught = job => match caught {
                Ok(Ok(JobEnd::Finished)) => Ended::Success,
                Ok(Ok(JobEnd::Interrupted)) => Ended::Interrupted,
                Ok(Err(error)) => Ended::Failure(CronError::cut(&error.to_string())),
                Err(panic) => Ended::Failure(CronError::cut(&format!("panicked: {panic}"))),
            },
            () = sleep_until(self.deadline) => {
                let timeout = self.cron.timeout;
                Ended::Failure(CronError::cut(&format!("timed out after {timeout:?}")))
            },
            () = stopped => Ended::Interrupted,
        }
    }

    /// Writes `ended`, unless the run is closed already, as one that another pod took for a dead
    /// pod's. A write that fails leaves the run open, until the next claim finds it overdue.
    async fn finish(&self, writes: &Writes, ended: Ended) {
        match writes.finish(&self.run, ended).await {
            Ok(true) => {},
            Ok(false) => tracing::warn!("the run was closed already, so its end is left out"),
            Err(error) => tracing::warn!(%error, "the run's end wasn't written"),
        }
    }
}

/// `future`'s output, or what it panicked with, as text. It is never polled after a panic.
async fn caught<F: Future>(future: F) -> Result<F::Output, String> {
    let mut future = pin!(future);
    poll_fn(|context| {
        let polled = panic::catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(context)));
        match polled {
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(payload) => Poll::Ready(Err(panic_text(&*payload))),
        }
    })
    .await
}

/// What `panic!` was given, which is text, unless it was `panic_any` of something else.
fn panic_text(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        return (*text).to_owned();
    }
    if let Some(text) = payload.downcast_ref::<String>() {
        return text.clone();
    }
    "a value that isn't text".to_owned()
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, future::ready, num::NonZeroU16, time::Duration};

    use time::OffsetDateTime;
    use tokio::time::Instant;

    use super::{
        Claim, Cron, Deleted, JobEnd, RUNS_PER_PRUNE_MAX, Schedule, ScheduleError,
        delete_in_batches, next_slot_at, panic_text, runs_per_prune,
    };

    fn at(seconds: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(seconds)
    }

    fn claim(now: OffsetDateTime, slot: OffsetDateTime) -> Claim {
        Claim { now, slot, run: None, interrupted: false }
    }

    /// The next slot is the time left in this one after the claim was answered, and one that has
    /// started already gives way to the first that hasn't.
    #[test]
    fn the_next_slot_is_the_first_that_starts_after_now() {
        let interval = Duration::from_millis(300);
        let answered = Instant::now();
        let claimed = claim(at(10) + time::Duration::milliseconds(50), at(10));
        let next = answered + Duration::from_millis(250);

        assert_eq!(next_slot_at(answered, &claimed, interval, answered), next);
        let almost = next - Duration::from_millis(1);
        assert_eq!(next_slot_at(answered, &claimed, interval, almost), next);
        assert_eq!(next_slot_at(answered, &claimed, interval, next), next + interval);
        let late = next + Duration::from_millis(299);
        assert_eq!(next_slot_at(answered, &claimed, interval, late), next + interval);
        let later = next + Duration::from_millis(300);
        assert_eq!(next_slot_at(answered, &claimed, interval, later), next + interval * 2);
        let much_later = next + Duration::from_millis(1_000);
        assert_eq!(next_slot_at(answered, &claimed, interval, much_later), next + interval * 4);
    }

    static UNIQUE: [Cron; 2] = [
        Cron::new("a", Duration::from_secs(1), Duration::from_secs(1), |_, _| {
            Box::pin(async { Ok(JobEnd::Finished) })
        }),
        Cron::new("b", Duration::from_secs(1), Duration::from_secs(1), |_, _| {
            Box::pin(async { Ok(JobEnd::Finished) })
        }),
    ];

    static SAME: [Cron; 3] = [
        Cron::new("a", Duration::from_secs(1), Duration::from_secs(1), |_, _| {
            Box::pin(async { Ok(JobEnd::Finished) })
        }),
        Cron::new("b", Duration::from_secs(1), Duration::from_secs(1), |_, _| {
            Box::pin(async { Ok(JobEnd::Finished) })
        }),
        Cron::new("a", Duration::from_secs(2), Duration::from_secs(1), |_, _| {
            Box::pin(async { Err("another".into()) })
        }),
    ];

    static PRUNE_AGAIN: [Cron; 1] =
        [Cron::new("prune-cron-runs", Duration::from_secs(1), Duration::from_secs(1), |_, _| {
            Box::pin(async { Ok(JobEnd::Finished) })
        })];

    static TOO_MANY: [Cron; 16] = {
        const SECOND: Duration = Duration::from_secs(1);
        [
            Cron::new("c0", SECOND, SECOND, finished),
            Cron::new("c1", SECOND, SECOND, finished),
            Cron::new("c2", SECOND, SECOND, finished),
            Cron::new("c3", SECOND, SECOND, finished),
            Cron::new("c4", SECOND, SECOND, finished),
            Cron::new("c5", SECOND, SECOND, finished),
            Cron::new("c6", SECOND, SECOND, finished),
            Cron::new("c7", SECOND, SECOND, finished),
            Cron::new("c8", SECOND, SECOND, finished),
            Cron::new("c9", SECOND, SECOND, finished),
            Cron::new("c10", SECOND, SECOND, finished),
            Cron::new("c11", SECOND, SECOND, finished),
            Cron::new("c12", SECOND, SECOND, finished),
            Cron::new("c13", SECOND, SECOND, finished),
            Cron::new("c14", SECOND, SECOND, finished),
            Cron::new("c15", SECOND, SECOND, finished),
        ]
    };

    /// A cron whose runs, beside the scheduler's own, are past what the prune keeps up with.
    static TOO_FREQUENT: [Cron; 1] =
        [Cron::new("too-frequent", Duration::from_millis(10), Duration::from_millis(10), finished)];

    fn finished(_: super::Context, _: stop::Stop) -> super::JobFuture {
        Box::pin(async { Ok(JobEnd::Finished) })
    }

    /// Each bound, as a literal, so that the constant is held and not only read: a week at most
    /// for the interval, and a day at most for the timeout.
    #[test]
    fn an_interval_of_a_week_and_a_timeout_of_a_day_are_the_most() {
        let week = Duration::from_hours(7 * 24);
        let day = Duration::from_hours(24);
        let cron = Cron::new("most", week, day, finished);
        assert_eq!((cron.interval.get(), cron.timeout), (week, day));
        let least =
            Cron::new("least", Duration::from_millis(1), Duration::from_millis(1), finished);
        assert_eq!(
            (least.interval.get(), least.timeout),
            (Duration::from_millis(1), Duration::from_millis(1))
        );
    }

    #[test]
    #[should_panic = "an interval of a week at most"]
    fn an_interval_past_a_week_is_refused() {
        let past = Duration::from_hours(7 * 24) + Duration::from_millis(1);
        let _ = Cron::new("past", past, Duration::from_secs(1), finished);
    }

    #[test]
    #[should_panic = "a timeout of a day at most"]
    fn a_timeout_past_a_day_is_refused() {
        let past = Duration::from_hours(24) + Duration::from_millis(1);
        let _ = Cron::new("past", Duration::from_secs(1), past, finished);
    }

    #[test]
    #[should_panic = "an interval of whole milliseconds"]
    fn an_interval_of_part_of_a_millisecond_is_refused() {
        let _ = Cron::new("part", Duration::from_micros(1_500), Duration::from_secs(1), finished);
    }

    /// The scheduler's own first, then the list's in order, each by a key of its own, and the
    /// boot's error names the key that two share, the scheduler's own too.
    #[test]
    fn a_schedule_is_the_scheduler_s_cron_then_the_list_s_each_of_a_key_of_its_own() {
        let schedule = Schedule::new(&UNIQUE).unwrap();
        let keys: Vec<_> = schedule.crons.iter().map(|cron| cron.key.get()).collect();
        assert_eq!(keys, ["prune-cron-runs", "a", "b"]);

        let same = Schedule::new(&SAME).err().unwrap();
        assert_eq!(same, ScheduleError::SameKey(SAME[0].key));
        assert_eq!(same.to_string(), "two crons have the key a");
        let again = Schedule::new(&PRUNE_AGAIN).err().unwrap();
        assert_eq!(again.to_string(), "two crons have the key prune-cron-runs");

        let too_many = Schedule::new(&TOO_MANY).err().unwrap();
        assert_eq!(too_many, ScheduleError::TooMany(17));
        assert!(Schedule::new(&TOO_MANY[..15]).is_ok());

        let too_frequent = Schedule::new(&TOO_FREQUENT).err().unwrap();
        assert_eq!(too_frequent, ScheduleError::TooFrequent(360_002 + 3));
        let said = "crons that finish 360005 runs an hour, where the prune keeps up with 100000";
        assert_eq!(too_frequent.to_string(), said);
    }

    /// A slot for each that starts in the prune's hour, and two more, which the most that one
    /// prune deletes keeps up with twice over: 100,000, as a literal, so that it is held.
    #[test]
    fn the_runs_in_a_prune_s_interval_are_its_slots_and_two() {
        assert_eq!(runs_per_prune(Duration::from_hours(1)), 3);
        assert_eq!(runs_per_prune(Duration::from_hours(7 * 24)), 3);
        assert_eq!(runs_per_prune(Duration::from_secs(1)), 3_602);
        assert_eq!(runs_per_prune(Duration::from_millis(7)), 514_288);
        assert_eq!(RUNS_PER_PRUNE_MAX, 100_000);
    }

    /// A batch at a time, until one comes back short, or the most have run, which leaves the
    /// rest, and none once the stop has come.
    #[tokio::test]
    async fn a_delete_in_batches_ends_at_a_short_batch_its_most_or_the_stop() {
        let rows_max = NonZeroU16::new(3).unwrap();
        let batches_max = NonZeroU16::new(4).unwrap();
        let delete = async |stop: &stop::Stop, rows: u64| {
            let (left, batches) = (Cell::new(rows), Cell::new(0_u16));
            let batch = || {
                let deleted = left.get().min(3);
                left.set(left.get() - deleted);
                batches.set(batches.get() + 1);
                ready(Ok(usize::try_from(deleted).unwrap()))
            };
            let deleted = delete_in_batches(stop, rows_max, batches_max, batch).await.unwrap();
            (deleted, batches.get(), left.get())
        };
        let (stop, guard) = stop::new();

        let finished = |rows| Deleted { rows, end: JobEnd::Finished };
        assert_eq!(delete(&stop, 7).await, (finished(7), 3, 0));
        assert_eq!(delete(&stop, 6).await, (finished(6), 3, 0));
        assert_eq!(delete(&stop, 0).await, (finished(0), 1, 0));
        assert_eq!(delete(&stop, 20).await, (finished(12), 4, 8));
        drop(guard);
        let interrupted = Deleted { rows: 0, end: JobEnd::Interrupted };
        assert_eq!(delete(&stop, 7).await, (interrupted, 0, 7));
    }

    #[test]
    fn a_panic_s_text_is_what_it_was_given() {
        assert_eq!(panic_text(&"a literal"), "a literal");
        assert_eq!(panic_text(&"formatted".to_owned()), "formatted");
        assert_eq!(panic_text(&7_u8), "a value that isn't text");
    }
}
