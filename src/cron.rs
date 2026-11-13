use std::{
    any::Any,
    fmt,
    future::poll_fn,
    num::NonZeroU16,
    panic::{self, AssertUnwindSafe},
    pin::Pin,
    sync::Arc,
    task::{self, Poll},
    time::Duration,
};

pub use database::queries::cron_runs::{OVERDUE_AFTER, TIMEOUT_MAX, TIMEOUT_MIN};
use database::{
    Database,
    queries::cron_runs::{self, Claim, Claimed, CronError, Ended, Interval, Key, Timeout},
};
use stop::{Drain, Draining, Failure, Stop, Tasks};
use tokio::{
    sync::Mutex,
    time::{Instant, sleep, sleep_until},
};
use tracing::{Instrument as _, field::Empty};

use crate::panics::panic_text;

#[derive(Clone)]
pub struct Context {
    pub database: Database,
}

pub type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobEnd {
    Finished,
    Interrupted,
}

pub type JobFuture = Pin<Box<dyn Future<Output = Result<JobEnd, Error>> + Send>>;

pub type Job = fn(Context, Stop) -> JobFuture;

pub const STOP_WAIT: Duration = Duration::from_secs(10);

pub const WRITE_AFTER_STOP: Duration = Duration::from_secs(4);

const FINISHED_SPARE: Duration = Duration::from_secs(1);

pub const FINISHED_WITHIN: Duration =
    STOP_WAIT.checked_add(WRITE_AFTER_STOP).unwrap().checked_add(FINISHED_SPARE).unwrap();

pub const CRONS_MAX: usize = stop::TASKS_MAX;

const RETRY_AFTER: Duration = Duration::from_secs(5);

pub struct Cron {
    key: Key,
    interval: Interval,
    timeout: Timeout,
    job: Job,
}

impl Cron {
    #[must_use]
    pub const fn new(key: &'static str, interval: Duration, timeout: Duration, job: Job) -> Self {
        let (key, interval, timeout) =
            (Key::new(key), Interval::new(interval), Timeout::new(timeout));
        Self { key, interval, timeout, job }
    }
}

static PRUNE: Cron =
    Cron::new("prune-cron-runs", PRUNE_INTERVAL, Duration::from_secs(60), |context, stop| {
        Box::pin(prune(context, stop))
    });

const PRUNE_INTERVAL: Duration = Duration::from_hours(1);

pub const PRUNE_AFTER: Duration = Duration::from_hours(30 * 24);

pub const PRUNE_BATCH_ROWS_MAX: NonZeroU16 = NonZeroU16::new(1000).unwrap();

pub const PRUNE_BATCHES_MAX: NonZeroU16 = NonZeroU16::new(200).unwrap();

#[expect(clippy::as_conversions, reason = "two u16s to a u64, which widens, as `From` isn't const")]
pub const RUNS_PER_PRUNE_MAX: u64 =
    PRUNE_BATCH_ROWS_MAX.get() as u64 * PRUNE_BATCHES_MAX.get() as u64 / 2;

async fn prune(context: Context, stop: Stop) -> Result<JobEnd, Error> {
    let abandon = async |connection: &mut database::WriteConnection<'_>| {
        cron_runs::abandon_all_overdue(connection, PRUNE_BATCH_ROWS_MAX).await
    };
    let abandoned = context.database.write(abandon).await?;
    let batch = || {
        context.database.write(async |connection| {
            let before = connection.now().get() - PRUNE_AFTER;
            cron_runs::prune_finished_before(connection, before, PRUNE_BATCH_ROWS_MAX).await
        })
    };
    let deleted = delete_in_batches(&stop, PRUNE_BATCH_ROWS_MAX, PRUNE_BATCHES_MAX, batch).await?;
    tracing::info!(
        abandoned,
        pruned = deleted.rows,
        "abandoned the overdue runs that no claim did, and pruned those that finished long ago"
    );
    Ok(deleted.end)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deleted {
    pub rows: u64,
    pub end: JobEnd,
}

pub async fn delete_in_batches<B, F>(
    stop: &Stop,
    batch_rows_max: NonZeroU16,
    batches_max: NonZeroU16,
    mut batch: B,
) -> Result<Deleted, database::Error>
where
    B: FnMut() -> F,
    F: Future<Output = Result<usize, database::Error>>,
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

pub struct Schedule {
    crons: Vec<&'static Cron>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScheduleError {
    SameKey(Key),
    TooMany(usize),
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
        let runs: u64 = crons.iter().map(|cron| runs_per_prune(cron.interval)).sum();
        if runs > RUNS_PER_PRUNE_MAX {
            return Err(ScheduleError::TooFrequent(runs));
        }
        Ok(Self { crons })
    }
}

fn runs_per_prune(interval: Interval) -> u64 {
    let slots = PRUNE_INTERVAL.as_millis().div_ceil(interval.get().as_millis());
    let runs = u64::try_from(slots).unwrap_or_else(|_| unreachable!("{slots}")) + 2;
    assert!(runs >= 3);
    runs
}

pub async fn run(
    schedule: Schedule,
    context: Context,
    draining: Draining,
    stop: Stop,
) -> Result<(), stop::Error> {
    let turn = Arc::new(Mutex::new(()));
    let mut tasks = Tasks::new();
    let (crons_draining, crons_drain) = Draining::within(&tasks);
    for cron in schedule.crons {
        let (context, turn, draining) = (context.clone(), turn.clone(), crons_draining.clone());
        tasks.spawn(cron.key.get(), |stop| async move {
            let writes = Writes { database: context.database.clone(), turn, stop: stop.clone() };
            keep(cron, &context, &writes, &draining, &stop).await;
            stop.closed().await;
            Ok(())
        });
    }
    let failure = run_until_stopped(&mut tasks, &draining, crons_drain, &stop).await;
    assert!(crons_draining.has_begun());
    if failure.is_none() {
        assert!(stop.is_closed());
    }
    let stopping = tasks.stop();
    let waited = stopping.wait(Instant::now() + FINISHED_WITHIN).await;
    let mut errors: Vec<String> = failure.iter().map(ToString::to_string).collect();
    if let Err(failures) = waited {
        errors.extend(failures.iter().map(ToString::to_string));
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ").into()) }
}

async fn run_until_stopped(
    tasks: &mut Tasks,
    draining: &Draining,
    crons_drain: Drain,
    stop: &Stop,
) -> Option<Failure> {
    tokio::select! {
        biased;
        () = draining.begun() => {},
        failure = tasks.failure() => return Some(failure),
        () = stop.closed() => unreachable!("the stop came before the drain"),
    }
    drop(crons_drain);
    tokio::select! {
        () = stop.closed() => None,
        failure = tasks.failure() => Some(failure),
    }
}

async fn keep(
    cron: &'static Cron,
    context: &Context,
    writes: &Writes,
    draining: &Draining,
    stop: &Stop,
) {
    while !draining.has_begun() {
        let span = tracing::info_span!(
            "cron slot",
            cron.key = cron.key.get(),
            cron.slot = Empty,
            cron.claimed = Empty,
        );
        let next = slot(cron, context, writes, draining, stop).instrument(span).await;
        tokio::select! {
            biased;
            () = draining.begun() => return,
            () = sleep_until(next) => {},
        }
    }
}

async fn slot(
    cron: &'static Cron,
    context: &Context,
    writes: &Writes,
    draining: &Draining,
    stop: &Stop,
) -> Instant {
    let woke = Instant::now();
    let claimed = writes.claim(cron).await;
    let answered = Instant::now();
    let claim = match claimed {
        Ok(claim) => claim,
        Err(error) => {
            let retry_after = RETRY_AFTER.min(cron.interval.get());
            let retry_ms = retry_after.as_millis();
            tracing::warn!(%error, retry_ms, "the slot's claim has no answer, so the pod skips it");
            return answered + retry_after;
        },
    };
    assert!(claim.slot <= claim.now, "{} before its slot {}", claim.now, claim.slot);
    let span = tracing::Span::current();
    span.record("cron.slot", tracing::field::display(claim.slot));
    span.record("cron.claimed", claim.run.is_some());
    if claim.abandoned {
        tracing::warn!("a run that was overdue, of a pod that looks dead, is abandoned");
    }
    if let Some(run) = &claim.run {
        let claimed = ClaimedSlot { cron, run: run.clone(), deadline: woke + cron.timeout.get() };
        claimed.run(context.clone(), writes, draining, stop.clone()).await;
    }
    next_slot_at(answered, &claim, cron.interval, Instant::now())
}

struct Writes {
    database: Database,
    turn: Arc<Mutex<()>>,
    stop: Stop,
}

impl Writes {
    async fn claim(&self, cron: &'static Cron) -> Result<Claim, WriteError> {
        let (key, interval, timeout) = (cron.key, cron.interval, cron.timeout);
        let claim = self.database.write(async move |connection| {
            cron_runs::claim(connection, key, interval, timeout).await
        });
        self.in_turn(claim).await
    }

    async fn finish(&self, run: &Claimed, ended: Ended) -> Result<bool, WriteError> {
        let run = run.clone();
        let finish = self
            .database
            .write(async move |connection| cron_runs::finish(connection, &run, &ended).await);
        self.in_turn(finish).await
    }

    async fn in_turn<T>(
        &self,
        write: impl Future<Output = Result<T, database::Error>>,
    ) -> Result<T, WriteError> {
        let written = async {
            let turn = self.turn.lock().await;
            let written = write.await;
            drop(turn);
            written
        };
        let cut = async {
            self.stop.closed().await;
            sleep(WRITE_AFTER_STOP).await;
        };
        tokio::select! {
            written = written => written.map_err(WriteError::Database),
            () = cut => Err(WriteError::CutShort),
        }
    }
}

#[derive(Debug)]
enum WriteError {
    Database(database::Error),
    CutShort,
}

impl fmt::Display for WriteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => error.fmt(formatter),
            Self::CutShort => write!(
                formatter,
                "dropped {}s after the stop, still waiting",
                WRITE_AFTER_STOP.as_secs()
            ),
        }
    }
}

fn next_slot_at(answered: Instant, claim: &Claim, interval: Interval, at: Instant) -> Instant {
    let interval = interval.get();
    let until = claim.slot + interval - claim.now;
    assert!(until.is_positive(), "{until} from {} to {}", claim.now, claim.slot);
    let until = Duration::try_from(until).unwrap_or_else(|_| unreachable!("{until}"));
    let next = answered + until;
    if next > at {
        return next;
    }
    let behind = at.duration_since(next).as_nanos() / interval.as_nanos();
    let skipped = u32::try_from(behind + 1).unwrap_or_else(|_| unreachable!("{behind}"));
    let next = next + interval * skipped;
    assert!(next > at);
    next
}

struct ClaimedSlot {
    cron: &'static Cron,
    run: Claimed,
    deadline: Instant,
}

impl ClaimedSlot {
    async fn run(self, context: Context, writes: &Writes, draining: &Draining, stop: Stop) {
        if stop.is_closed() {
            assert!(draining.has_begun(), "the drain begins by the stop at the latest");
        }
        let ended = if draining.has_begun() {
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

    async fn job(&self, context: Context, stop: Stop) -> Ended {
        if Instant::now() >= self.deadline {
            return timed_out(self.cron.timeout.get());
        }
        let called =
            panic::catch_unwind(AssertUnwindSafe(|| (self.cron.job)(context, stop.clone())));
        let job = match called {
            Ok(job) => caught(job),
            Err(payload) => return panicked(&*payload),
        };
        let stop_wait_over = async move {
            stop.closed().await;
            sleep(STOP_WAIT).await;
        };
        tokio::select! {
            ended = job => ended,
            () = sleep_until(self.deadline) => timed_out(self.cron.timeout.get()),
            () = stop_wait_over => Ended::Interrupted,
        }
    }

    async fn finish(&self, writes: &Writes, ended: Ended) {
        match writes.finish(&self.run, ended).await {
            Ok(true) => {},
            Ok(false) => tracing::warn!("the run was closed already, so its end is left out"),
            Err(error) => tracing::warn!(%error, "the run's end wasn't written"),
        }
    }
}

fn caught(job: JobFuture) -> impl Future<Output = Ended> + Send {
    let mut job = Guarded(Some(job));
    poll_fn(move |context| {
        let polled = panic::catch_unwind(AssertUnwindSafe(|| job.poll(context)));
        polled.unwrap_or_else(|payload| Poll::Ready(panicked(&*payload)))
    })
}

struct Guarded(Option<JobFuture>);

impl Guarded {
    fn poll(&mut self, context: &mut task::Context<'_>) -> Poll<Ended> {
        let Some(job) = self.0.as_mut() else {
            unreachable!("a job's future is held until dropped")
        };
        match job.as_mut().poll(context) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(JobEnd::Finished)) => Poll::Ready(Ended::Success),
            Poll::Ready(Ok(JobEnd::Interrupted)) => Poll::Ready(Ended::Interrupted),
            Poll::Ready(Err(error)) => {
                Poll::Ready(Ended::Failure(CronError::cut(&error.to_string())))
            },
        }
    }
}

impl Drop for Guarded {
    fn drop(&mut self) {
        let job = self.0.take();
        if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(move || drop(job))) {
            let panic = panic_text(&*payload);
            tracing::warn!(panic, "the job's future panicked as it was dropped");
        }
    }
}

fn timed_out(timeout: Duration) -> Ended {
    Ended::Failure(CronError::cut(&format!("timed out after {timeout:?}")))
}

fn panicked(payload: &(dyn Any + Send)) -> Ended {
    Ended::Failure(CronError::cut(&format!("panicked: {}", panic_text(payload))))
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, future::ready, num::NonZeroU16, time::Duration};

    use time::OffsetDateTime;
    use tokio::time::Instant;

    use super::{
        Claim, Cron, Deleted, Interval, JobEnd, JobFuture, RUNS_PER_PRUNE_MAX, Schedule,
        ScheduleError, WriteError, caught, delete_in_batches, next_slot_at, runs_per_prune,
    };

    fn at(seconds: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(seconds)
    }

    fn claim(now: OffsetDateTime, slot: OffsetDateTime) -> Claim {
        Claim { now, slot, run: None, abandoned: false }
    }

    #[test]
    fn the_next_slot_is_the_first_that_starts_after_now() {
        let interval = Duration::from_millis(300);
        let every = Interval::new(interval);
        let answered = Instant::now();
        let claimed = claim(at(10) + time::Duration::milliseconds(50), at(10));
        let next = answered + Duration::from_millis(250);

        assert_eq!(next_slot_at(answered, &claimed, every, answered), next);
        let almost = next - Duration::from_millis(1);
        assert_eq!(next_slot_at(answered, &claimed, every, almost), next);
        assert_eq!(next_slot_at(answered, &claimed, every, next), next + interval);
        let late = next + Duration::from_millis(299);
        assert_eq!(next_slot_at(answered, &claimed, every, late), next + interval);
        let later = next + Duration::from_millis(300);
        assert_eq!(next_slot_at(answered, &claimed, every, later), next + interval * 2);
        let much_later = next + Duration::from_millis(1_000);
        assert_eq!(next_slot_at(answered, &claimed, every, much_later), next + interval * 4);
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

    static TOO_FREQUENT: [Cron; 1] =
        [Cron::new("too-frequent", Duration::from_millis(10), Duration::from_millis(10), finished)];

    fn finished(_: super::Context, _: stop::Stop) -> super::JobFuture {
        Box::pin(async { Ok(JobEnd::Finished) })
    }

    #[test]
    fn an_interval_of_a_week_and_a_timeout_of_a_day_are_the_most() {
        let week = Duration::from_hours(7 * 24);
        let day = Duration::from_hours(24);
        let cron = Cron::new("most", week, day, finished);
        assert_eq!((cron.interval.get(), cron.timeout.get()), (week, day));
        let least =
            Cron::new("least", Duration::from_millis(1), Duration::from_millis(1), finished);
        assert_eq!(
            (least.interval.get(), least.timeout.get()),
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
    #[should_panic = "an interval of whole milliseconds"]
    fn an_interval_of_part_of_a_millisecond_is_refused() {
        let _ = Cron::new("part", Duration::from_micros(1_500), Duration::from_secs(1), finished);
    }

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

    #[test]
    fn the_runs_in_a_prune_s_interval_are_its_slots_and_two() {
        assert_eq!(runs_per_prune(Interval::new(Duration::from_hours(1))), 3);
        assert_eq!(runs_per_prune(Interval::new(Duration::from_hours(7 * 24))), 3);
        assert_eq!(runs_per_prune(Interval::new(Duration::from_secs(1))), 3_602);
        assert_eq!(runs_per_prune(Interval::new(Duration::from_millis(7))), 514_288);
        assert_eq!(RUNS_PER_PRUNE_MAX, 100_000);
    }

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
    fn a_write_cut_short_says_how_long_after_the_stop() {
        assert_eq!(WriteError::CutShort.to_string(), "dropped 4s after the stop, still waiting");
    }

    struct PanicsAsDropped;

    impl Drop for PanicsAsDropped {
        fn drop(&mut self) {
            panic!("a bug in the job's drop");
        }
    }

    #[test]
    fn a_job_dropped_before_its_first_poll_panics_within_the_catch() {
        let dropped = PanicsAsDropped;
        let job: JobFuture = Box::pin(async move {
            let _dropped = dropped;
            Ok(JobEnd::Finished)
        });
        drop(caught(job));
    }
}
