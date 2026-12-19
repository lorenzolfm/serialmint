pub use database::queries::cron_runs::{OVERDUE_AFTER, TIMEOUT_MAX, TIMEOUT_MIN};
pub use features::cron::{Scheduled, Spec};
use tracing::Instrument as _;

#[derive(Clone)]
pub struct Context {
    pub database: database_runtime::Database,
    pub lightning: std::sync::Arc<dyn crate::lightning::Lightning>,
    pub mint_keys: std::sync::Arc<features::keysets::MintKeys>,
}

pub type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobEnd {
    Finished,
    Interrupted,
}

pub type JobFuture = std::pin::Pin<Box<dyn Future<Output = Result<JobEnd, Error>> + Send>>;

pub type Job = fn(Context, stop::Stop) -> JobFuture;

pub const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

pub const WRITE_AFTER_STOP: std::time::Duration = std::time::Duration::from_secs(4);

const FINISHED_SPARE: std::time::Duration = std::time::Duration::from_secs(1);

pub const FINISHED_WITHIN: std::time::Duration =
    STOP_WAIT.checked_add(WRITE_AFTER_STOP).unwrap().checked_add(FINISHED_SPARE).unwrap();

const BUILT_IN_COUNT: usize = 1;

static BUILT_IN: [&Cron; BUILT_IN_COUNT] = [&PRUNE];

pub const CONNECTIONS_EXTRA: usize = BUILT_IN_COUNT + 1;

pub const CRONS_MAX: usize = stop::TASKS_MAX;

const _: () = assert!(CRONS_MAX <= database::queries::crons::SWITCHES_MAX);

const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

pub struct Cron {
    key: database::queries::cron_runs::Key,
    interval: database::queries::cron_runs::Interval,
    timeout: database::queries::cron_runs::Timeout,
    default_enabled: bool,
    transactions: database::Budget,
    job: Job,
}

impl Cron {
    #[must_use]
    pub const fn new(
        key: &'static str,
        interval: std::time::Duration,
        timeout: std::time::Duration,
        default_enabled: bool,
        transactions: database::Budget,
        job: Job,
    ) -> Self {
        let (key, interval, timeout) = (
            database::queries::cron_runs::Key::new(key),
            database::queries::cron_runs::Interval::new(interval),
            database::queries::cron_runs::Timeout::new(timeout),
        );
        Self { key, interval, timeout, default_enabled, transactions, job }
    }

    #[must_use]
    pub const fn key(&self) -> database::queries::cron_runs::Key {
        self.key
    }

    #[must_use]
    pub const fn interval(&self) -> database::queries::cron_runs::Interval {
        self.interval
    }

    #[must_use]
    pub const fn timeout(&self) -> database::queries::cron_runs::Timeout {
        self.timeout
    }

    #[must_use]
    pub const fn default_enabled(&self) -> bool {
        self.default_enabled
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) const fn transactions(&self) -> database::Budget {
        self.transactions
    }

    #[cfg(any(test, feature = "testing"))]
    pub async fn run_caught(
        &self,
        context: Context,
        stop: stop::Stop,
    ) -> database::queries::cron_runs::Ended {
        database::within(self.transactions, caught((self.job)(context, stop))).await
    }
}

static PRUNE: Cron = Cron::new(
    "prune-cron-runs",
    PRUNE_INTERVAL,
    std::time::Duration::from_secs(60),
    true,
    database::Budget::of(1 + PRUNE_BATCHES_MAX.get()),
    |context, stop| {
        Box::pin(async move {
            let abandon = async |connection: &mut database::WriteConnection<'_>| {
                database::queries::cron_runs::abandon_all_overdue(connection, PRUNE_BATCH_ROWS_MAX)
                    .await
            };
            let abandoned = context.database.write(abandon).await?;
            record_prune_abandoned(cron_metrics(), abandoned);
            let batch = || {
                context.database.write(async |connection| {
                    let before = connection.now().get() - PRUNE_AFTER;
                    database::queries::cron_runs::prune_finished_before(
                        connection,
                        before,
                        PRUNE_BATCH_ROWS_MAX,
                    )
                    .await
                })
            };
            let deleted =
                delete_in_batches(&stop, PRUNE_BATCH_ROWS_MAX, PRUNE_BATCHES_MAX, batch).await?;
            tracing::info!(
                abandoned,
                pruned = deleted.rows,
                "abandoned the overdue runs that no claim did, and pruned those that finished long \
                 ago"
            );
            Ok::<_, Error>(deleted.end)
        })
    },
);

const PRUNE_INTERVAL: std::time::Duration = std::time::Duration::from_hours(1);

pub const PRUNE_AFTER: std::time::Duration = std::time::Duration::from_hours(30 * 24);

pub const PRUNE_BATCH_ROWS_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(1000).unwrap();

pub const PRUNE_BATCHES_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(200).unwrap();

#[expect(clippy::as_conversions, reason = "two u16s to a u64, which widens, as `From` isn't const")]
pub const RUNS_PER_PRUNE_MAX: u64 =
    PRUNE_BATCH_ROWS_MAX.get() as u64 * PRUNE_BATCHES_MAX.get() as u64 / 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deleted {
    pub rows: u64,
    pub end: JobEnd,
}

pub async fn delete_in_batches<B, F>(
    stop: &stop::Stop,
    batch_rows_max: std::num::NonZeroU16,
    batches_max: std::num::NonZeroU16,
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
    specs: Vec<features::cron::Spec>,
    keys: database::queries::crons::Keys,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScheduleError {
    SameKey(database::queries::cron_runs::Key),
    TooMany(usize),
    TooFrequent(u64),
}

impl std::fmt::Display for ScheduleError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

impl features::cron::Schedule for Schedule {
    fn specs(&self) -> &[features::cron::Spec] {
        &self.specs
    }

    fn keys(&self) -> &database::queries::crons::Keys {
        &self.keys
    }
}

impl Schedule {
    pub fn new(crons: &'static [Cron]) -> Result<Self, ScheduleError> {
        let crons: Vec<&'static Cron> = BUILT_IN.into_iter().chain(crons).collect();
        if crons.len() > CRONS_MAX {
            return Err(ScheduleError::TooMany(crons.len()));
        }
        let specs: Vec<features::cron::Spec> = crons
            .iter()
            .map(|cron| features::cron::Spec {
                key: cron.key,
                interval: cron.interval,
                timeout: cron.timeout,
                default_enabled: cron.default_enabled,
            })
            .collect();
        let keys = database::queries::crons::Keys::new(specs.iter().map(|spec| spec.key).collect())
            .map_err(|error| match error {
                database::queries::crons::KeysError::SameKey(key) => ScheduleError::SameKey(key),
                database::queries::crons::KeysError::TooMany(count) => {
                    ScheduleError::TooMany(count)
                },
            })?;
        let runs: u64 = crons.iter().map(|cron| runs_per_prune(cron.interval)).sum();
        if runs > RUNS_PER_PRUNE_MAX {
            return Err(ScheduleError::TooFrequent(runs));
        }
        Ok(Self { crons, specs, keys })
    }

    #[must_use]
    pub fn crons(&self) -> &[&'static Cron] {
        &self.crons
    }

    #[must_use]
    pub const fn keys(&self) -> &database::queries::crons::Keys {
        &self.keys
    }

    #[must_use]
    pub fn find(
        &self,
        key: database::queries::cron_runs::KeyName<'_>,
    ) -> Option<features::cron::Scheduled<Self>> {
        features::cron::find(self, key)
    }
}

fn runs_per_prune(interval: database::queries::cron_runs::Interval) -> u64 {
    let slots = PRUNE_INTERVAL.as_millis().div_ceil(interval.get().as_millis());
    let runs = u64::try_from(slots).unwrap_or_else(|_| unreachable!("{slots}")) + 2;
    assert!(runs >= 3);
    runs
}

pub async fn run(
    schedule: std::sync::Arc<Schedule>,
    context: Context,
    draining: stop::Draining,
    stop: stop::Stop,
) -> Result<(), stop::Error> {
    let turn = std::sync::Arc::new(tokio::sync::Mutex::new(()));
    let mut tasks = stop::Tasks::new();
    let (crons_draining, crons_drain) = stop::Draining::within(&tasks);
    for &cron in schedule.crons() {
        let (context, turn, draining) = (context.clone(), turn.clone(), crons_draining.clone());
        tasks.spawn(cron.key.get(), |stop| async move {
            let writes = Writes { database: context.database.clone(), turn, stop: stop.clone() };
            while !draining.has_begun() {
                let span = tracing::info_span!(
                    "cron slot",
                    cron.key = cron.key.get(),
                    cron.slot = tracing::field::Empty,
                    cron.run = tracing::field::Empty,
                );
                let slot = async {
                    let woke = tokio::time::Instant::now();
                    let (key, interval, timeout, default_enabled) =
                        (cron.key, cron.interval, cron.timeout, cron.default_enabled);
                    let claimed = writes
                        .write(async move |connection| {
                            database::queries::cron_runs::claim(
                                connection,
                                key,
                                interval,
                                timeout,
                                default_enabled,
                            )
                            .await
                        })
                        .await;
                    let answered = tokio::time::Instant::now();
                    let claim = match claimed {
                        Ok(claim) => claim,
                        Err(error) => {
                            let retry_after = RETRY_AFTER.min(cron.interval.get());
                            record_claim_error(cron_metrics(), cron.key, &error, retry_after);
                            return answered + retry_after;
                        },
                    };
                    assert!(
                        claim.slot <= claim.now,
                        "{} before its slot {}",
                        claim.now,
                        claim.slot
                    );
                    let span = tracing::Span::current();
                    span.record("cron.slot", tracing::field::display(claim.slot));
                    span.record("cron.run", claim.run.label());
                    if claim.abandoned {
                        record_claim_abandoned(cron_metrics(), cron.key);
                    }
                    if let database::queries::cron_runs::SlotRun::Claimed(run) = &claim.run {
                        let started = tokio::time::Instant::now();
                        let deadline = woke + cron.timeout.get();
                        let ended = run_job(
                            cron.key,
                            cron.timeout.get(),
                            cron.transactions,
                            stop.clone(),
                            &draining,
                            deadline,
                            cron_metrics(),
                            || (cron.job)(context.clone(), stop.clone()),
                        )
                        .await;
                        record_ended(cron_metrics(), cron.key, &ended, started.elapsed());
                        let run = run.clone();
                        let finish = writes.write(async move |connection| {
                            database::queries::cron_runs::finish(connection, &run, &ended).await
                        });
                        record_finish_result(cron_metrics(), cron.key, &finish.await);
                    }
                    next_slot_at(answered, &claim, cron.interval, tokio::time::Instant::now())
                };
                let next = slot.instrument(span).await;
                tokio::select! {
                    biased;
                    () = draining.begun() => break,
                    () = tokio::time::sleep_until(next) => {},
                }
            }
            stop.closed().await;
            Ok(())
        });
    }
    let failure_before_the_drain = tokio::select! {
        biased;
        () = draining.begun() => None,
        failure = tasks.failure() => Some(failure),
        () = stop.closed() => unreachable!("the stop came before the drain"),
    };
    drop(crons_drain);
    let failure = if let Some(failure) = failure_before_the_drain {
        Some(failure)
    } else {
        tokio::select! {
            () = stop.closed() => None,
            failure = tasks.failure() => Some(failure),
        }
    };
    assert!(crons_draining.has_begun());
    if failure.is_none() {
        assert!(stop.is_closed());
    }
    let stopping = tasks.stop();
    let waited = stopping.wait(tokio::time::Instant::now() + FINISHED_WITHIN).await;
    let mut errors: Vec<String> = failure.iter().map(ToString::to_string).collect();
    if let Err(failures) = waited {
        errors.extend(failures.iter().map(ToString::to_string));
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ").into()) }
}

struct Writes {
    database: database_runtime::Database,
    turn: std::sync::Arc<tokio::sync::Mutex<()>>,
    stop: stop::Stop,
}

impl Writes {
    async fn write<T, Body>(&self, body: Body) -> Result<T, WriteError>
    where
        Body: AsyncFn(&mut database::WriteConnection<'_>) -> Result<T, database::Error>,
    {
        let written = async {
            let turn = self.turn.lock().await;
            let written =
                database::within(database::Budget::of(1), self.database.write(body)).await;
            drop(turn);
            written
        };
        let cut = async {
            self.stop.closed().await;
            tokio::time::sleep(WRITE_AFTER_STOP).await;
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

impl std::fmt::Display for WriteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

fn next_slot_at(
    answered: tokio::time::Instant,
    claim: &database::queries::cron_runs::Claim,
    interval: database::queries::cron_runs::Interval,
    at: tokio::time::Instant,
) -> tokio::time::Instant {
    let interval = interval.get();
    let until = claim.slot + interval - claim.now;
    assert!(until.is_positive(), "{until} from {} to {}", claim.now, claim.slot);
    let until = std::time::Duration::try_from(until).unwrap_or_else(|_| unreachable!("{until}"));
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

const RUNS_METRIC: &str = "serialmint.cron.runs";
const RUN_DURATION_METRIC: &str = "serialmint.cron.run.duration";
const ERRORS_METRIC: &str = "serialmint.cron.errors";

#[derive(Clone)]
struct CronMetrics {
    runs: opentelemetry::metrics::Counter<u64>,
    run_duration: opentelemetry::metrics::Histogram<f64>,
    errors: opentelemetry::metrics::Counter<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ErrorStage {
    Claim,
    Finish,
    FinishClosed,
    DropPanic,
}

impl ErrorStage {
    const fn label(self) -> &'static str {
        match self {
            Self::Claim => "claim",
            Self::Finish => "finish",
            Self::FinishClosed => "finish_closed",
            Self::DropPanic => "drop_panic",
        }
    }
}

impl CronMetrics {
    fn new(meter: &opentelemetry::metrics::Meter) -> Self {
        Self {
            runs: meter
                .u64_counter(RUNS_METRIC)
                .with_unit("{run}")
                .with_description("Cron runs by key and outcome")
                .build(),
            run_duration: meter
                .f64_histogram(RUN_DURATION_METRIC)
                .with_unit("s")
                .with_description("Duration of claimed cron runs")
                .build(),
            errors: meter
                .u64_counter(ERRORS_METRIC)
                .with_unit("{error}")
                .with_description("Cron runner coordination errors by key and stage")
                .build(),
        }
    }

    fn record_run(
        &self,
        key: database::queries::cron_runs::Key,
        outcome: database::queries::cron_runs::Outcome,
        duration: std::time::Duration,
    ) {
        let attributes = [
            opentelemetry::KeyValue::new("cron.key", key.get()),
            opentelemetry::KeyValue::new("cron.outcome", outcome.label()),
        ];
        self.runs.add(1, &attributes);
        self.run_duration.record(duration.as_secs_f64(), &attributes);
    }

    fn record_abandoned(&self, key: database::queries::cron_runs::Key, count: u64) {
        self.runs.add(
            count,
            &[
                opentelemetry::KeyValue::new("cron.key", key.get()),
                opentelemetry::KeyValue::new(
                    "cron.outcome",
                    database::queries::cron_runs::Outcome::Abandoned.label(),
                ),
            ],
        );
    }

    fn record_error(&self, key: database::queries::cron_runs::Key, stage: ErrorStage) {
        self.errors.add(
            1,
            &[
                opentelemetry::KeyValue::new("cron.key", key.get()),
                opentelemetry::KeyValue::new("cron.stage", stage.label()),
            ],
        );
    }
}

fn cron_metrics() -> &'static CronMetrics {
    static METRICS: std::sync::OnceLock<CronMetrics> = std::sync::OnceLock::new();
    METRICS.get_or_init(|| {
        let meter = opentelemetry::global::meter(env!("CARGO_PKG_NAME"));
        CronMetrics::new(&meter)
    })
}

fn record_claim_error(
    metrics: &CronMetrics,
    key: database::queries::cron_runs::Key,
    error: &WriteError,
    retry_after: std::time::Duration,
) {
    metrics.record_error(key, ErrorStage::Claim);
    let retry_ms = retry_after.as_millis();
    tracing::warn!(
        cron.key = key.get(),
        %error,
        retry_ms,
        "the slot's claim has no answer, so the pod skips it"
    );
}

fn record_claim_abandoned(metrics: &CronMetrics, key: database::queries::cron_runs::Key) {
    metrics.record_abandoned(key, 1);
    tracing::error!(
        cron.key = key.get(),
        "a run that was overdue, of a pod that looks dead, is abandoned"
    );
}

fn record_prune_abandoned(metrics: &CronMetrics, abandoned: usize) {
    if abandoned > 0 {
        let count = u64::try_from(abandoned).unwrap_or_else(|_| unreachable!());
        metrics.record_abandoned(PRUNE.key, count);
        tracing::error!(
            cron.key = PRUNE.key.get(),
            abandoned,
            "abandoned overdue runs that no claim did"
        );
    }
}

fn record_ended(
    metrics: &CronMetrics,
    key: database::queries::cron_runs::Key,
    ended: &database::queries::cron_runs::Ended,
    duration: std::time::Duration,
) {
    let outcome = ended.outcome();
    metrics.record_run(key, outcome, duration);
    let outcome_label = outcome.label();
    match ended {
        database::queries::cron_runs::Ended::Failure(error) => {
            tracing::error!(
                cron.key = key.get(),
                outcome = outcome_label,
                error = &**error,
                "cron run ended"
            );
        },
        database::queries::cron_runs::Ended::Success
        | database::queries::cron_runs::Ended::Interrupted => {
            tracing::info!(outcome = outcome_label, "cron run ended");
        },
    }
}

fn record_finish_result(
    metrics: &CronMetrics,
    key: database::queries::cron_runs::Key,
    finished: &Result<bool, WriteError>,
) {
    match finished {
        Ok(true) => {},
        Ok(false) => {
            metrics.record_error(key, ErrorStage::FinishClosed);
            tracing::error!(
                cron.key = key.get(),
                "the run was closed already, so its end is left out"
            );
        },
        Err(error) => {
            metrics.record_error(key, ErrorStage::Finish);
            tracing::error!(cron.key = key.get(), %error, "the run's end wasn't written");
        },
    }
}

async fn run_job(
    key: database::queries::cron_runs::Key,
    timeout: std::time::Duration,
    transactions: database::Budget,
    stop: stop::Stop,
    draining: &stop::Draining,
    deadline: tokio::time::Instant,
    metrics: &CronMetrics,
    make_job: impl FnOnce() -> JobFuture,
) -> database::queries::cron_runs::Ended {
    if stop.is_closed() {
        assert!(draining.has_begun(), "the drain begins by the stop at the latest");
    }
    if draining.has_begun() {
        return database::queries::cron_runs::Ended::Interrupted;
    }
    tracing::info!("cron run started");
    if tokio::time::Instant::now() >= deadline {
        return timed_out(timeout);
    }
    let called = std::panic::catch_unwind(std::panic::AssertUnwindSafe(make_job));
    let job = match called {
        Ok(job) => database::within(transactions, caught(key, metrics.clone(), job)),
        Err(payload) => return panicked(&*payload),
    };
    let stop_wait_over = async {
        stop.closed().await;
        tokio::time::sleep(STOP_WAIT).await;
    };
    tokio::select! {
        ended = job => ended,
        () = tokio::time::sleep_until(deadline) => timed_out(timeout),
        () = stop_wait_over => database::queries::cron_runs::Ended::Interrupted,
    }
}

fn caught(
    key: database::queries::cron_runs::Key,
    metrics: CronMetrics,
    job: JobFuture,
) -> impl Future<Output = database::queries::cron_runs::Ended> + Send {
    let mut guarded = Guarded { key, metrics, job: Some(job) };
    std::future::poll_fn(move |context| {
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Some(job) = guarded.job.as_mut() else {
                unreachable!("a job's future is held until dropped")
            };
            match job.as_mut().poll(context) {
                std::task::Poll::Pending => std::task::Poll::Pending,
                std::task::Poll::Ready(Ok(JobEnd::Finished)) => {
                    std::task::Poll::Ready(database::queries::cron_runs::Ended::Success)
                },
                std::task::Poll::Ready(Ok(JobEnd::Interrupted)) => {
                    std::task::Poll::Ready(database::queries::cron_runs::Ended::Interrupted)
                },
                std::task::Poll::Ready(Err(error)) => {
                    std::task::Poll::Ready(database::queries::cron_runs::Ended::Failure(
                        database::queries::cron_runs::CronError::cut(&error.to_string()),
                    ))
                },
            }
        }));
        polled.unwrap_or_else(|payload| std::task::Poll::Ready(panicked(&*payload)))
    })
}

struct Guarded {
    key: database::queries::cron_runs::Key,
    metrics: CronMetrics,
    job: Option<JobFuture>,
}

impl Drop for Guarded {
    fn drop(&mut self) {
        let job = self.job.take();
        if let Err(payload) =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(job)))
        {
            let panic = crate::panics::panic_text(&*payload);
            self.metrics.record_error(self.key, ErrorStage::DropPanic);
            tracing::error!(
                cron.key = self.key.get(),
                panic,
                "the job's future panicked as it was dropped"
            );
        }
    }
}

fn timed_out(timeout: std::time::Duration) -> database::queries::cron_runs::Ended {
    database::queries::cron_runs::Ended::Failure(database::queries::cron_runs::CronError::cut(
        &format!("timed out after {timeout:?}"),
    ))
}

fn panicked(payload: &(dyn std::any::Any + Send)) -> database::queries::cron_runs::Ended {
    database::queries::cron_runs::Ended::Failure(database::queries::cron_runs::CronError::cut(
        &format!("panicked: {}", crate::panics::panic_text(payload)),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_crons_pool_has_a_connection_for_each_built_in_job_and_one_for_the_runner() {
        assert_eq!(crate::cron::CONNECTIONS_EXTRA, crate::cron::BUILT_IN.len() + 1);
    }

    fn at(seconds: i64) -> time::OffsetDateTime {
        time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(seconds)
    }

    #[test]
    fn the_next_slot_is_the_first_that_starts_after_now() {
        let interval = std::time::Duration::from_millis(300);
        let every = database::queries::cron_runs::Interval::new(interval);
        let answered = tokio::time::Instant::now();
        let claimed = database::queries::cron_runs::Claim {
            now: at(10) + time::Duration::milliseconds(50),
            slot: at(10),
            run: database::queries::cron_runs::SlotRun::Taken,
            abandoned: false,
        };
        let next = answered + std::time::Duration::from_millis(250);

        assert_eq!(crate::cron::next_slot_at(answered, &claimed, every, answered), next);
        let almost = next - std::time::Duration::from_millis(1);
        assert_eq!(crate::cron::next_slot_at(answered, &claimed, every, almost), next);
        assert_eq!(crate::cron::next_slot_at(answered, &claimed, every, next), next + interval);
        let late = next + std::time::Duration::from_millis(299);
        assert_eq!(crate::cron::next_slot_at(answered, &claimed, every, late), next + interval);
        let later = next + std::time::Duration::from_millis(300);
        assert_eq!(
            crate::cron::next_slot_at(answered, &claimed, every, later),
            next + interval * 2
        );
        let much_later = next + std::time::Duration::from_millis(1_000);
        assert_eq!(
            crate::cron::next_slot_at(answered, &claimed, every, much_later),
            next + interval * 4
        );
    }

    static UNIQUE: [crate::cron::Cron; 2] = [
        crate::cron::Cron::new(
            "a",
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(1),
            false,
            database::Budget::of(0),
            |_, _| Box::pin(async { Ok(crate::cron::JobEnd::Finished) }),
        ),
        crate::cron::Cron::new(
            "b",
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(1),
            false,
            database::Budget::of(0),
            |_, _| Box::pin(async { Ok(crate::cron::JobEnd::Finished) }),
        ),
    ];

    static SAME: [crate::cron::Cron; 3] = [
        crate::cron::Cron::new(
            "a",
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(1),
            false,
            database::Budget::of(0),
            |_, _| Box::pin(async { Ok(crate::cron::JobEnd::Finished) }),
        ),
        crate::cron::Cron::new(
            "b",
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(1),
            false,
            database::Budget::of(0),
            |_, _| Box::pin(async { Ok(crate::cron::JobEnd::Finished) }),
        ),
        crate::cron::Cron::new(
            "a",
            std::time::Duration::from_secs(2),
            std::time::Duration::from_secs(1),
            false,
            database::Budget::of(0),
            |_, _| Box::pin(async { Err("another".into()) }),
        ),
    ];

    static PRUNE_AGAIN: [crate::cron::Cron; 1] = [crate::cron::Cron::new(
        "prune-cron-runs",
        std::time::Duration::from_secs(1),
        std::time::Duration::from_secs(1),
        false,
        database::Budget::of(0),
        |_, _| Box::pin(async { Ok(crate::cron::JobEnd::Finished) }),
    )];

    static TOO_MANY: [crate::cron::Cron; 16] = {
        const SECOND: std::time::Duration = std::time::Duration::from_secs(1);
        [
            crate::cron::Cron::new("c0", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c1", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c2", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c3", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c4", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c5", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c6", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c7", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c8", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c9", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c10", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c11", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c12", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c13", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c14", SECOND, SECOND, false, database::Budget::of(0), finished),
            crate::cron::Cron::new("c15", SECOND, SECOND, false, database::Budget::of(0), finished),
        ]
    };

    static TOO_FREQUENT: [crate::cron::Cron; 1] = [crate::cron::Cron::new(
        "too-frequent",
        std::time::Duration::from_millis(10),
        std::time::Duration::from_millis(10),
        false,
        database::Budget::of(0),
        finished,
    )];

    fn finished(_: crate::cron::Context, _: stop::Stop) -> crate::cron::JobFuture {
        Box::pin(async { Ok(crate::cron::JobEnd::Finished) })
    }

    #[test]
    fn an_interval_of_a_week_and_a_timeout_of_a_day_are_the_most() {
        let week = std::time::Duration::from_hours(7 * 24);
        let day = std::time::Duration::from_hours(24);
        let cron =
            crate::cron::Cron::new("most", week, day, false, database::Budget::of(0), finished);
        assert_eq!((cron.interval.get(), cron.timeout.get()), (week, day));
        assert!(!cron.default_enabled());
        assert!(crate::cron::PRUNE.default_enabled());
        let least = crate::cron::Cron::new(
            "least",
            std::time::Duration::from_millis(1),
            std::time::Duration::from_millis(1),
            false,
            database::Budget::of(0),
            finished,
        );
        assert_eq!(
            (least.interval.get(), least.timeout.get()),
            (std::time::Duration::from_millis(1), std::time::Duration::from_millis(1))
        );
    }

    #[test]
    #[should_panic = "an interval of a week at most"]
    fn an_interval_past_a_week_is_refused() {
        let past = std::time::Duration::from_hours(7 * 24) + std::time::Duration::from_millis(1);
        let _ = crate::cron::Cron::new(
            "past",
            past,
            std::time::Duration::from_secs(1),
            false,
            database::Budget::of(0),
            finished,
        );
    }

    #[test]
    #[should_panic = "an interval of whole milliseconds"]
    fn an_interval_of_part_of_a_millisecond_is_refused() {
        let _ = crate::cron::Cron::new(
            "part",
            std::time::Duration::from_micros(1_500),
            std::time::Duration::from_secs(1),
            false,
            database::Budget::of(0),
            finished,
        );
    }

    #[test]
    fn a_schedule_is_the_scheduler_s_cron_then_the_list_s_each_of_a_key_of_its_own() {
        let schedule = crate::cron::Schedule::new(&UNIQUE).unwrap();
        let keys: Vec<_> = schedule.crons.iter().map(|cron| cron.key.get()).collect();
        assert_eq!(keys, ["prune-cron-runs", "a", "b"]);

        let same = crate::cron::Schedule::new(&SAME).err().unwrap();
        assert_eq!(same, crate::cron::ScheduleError::SameKey(SAME[0].key));
        assert_eq!(same.to_string(), "two crons have the key a");
        let again = crate::cron::Schedule::new(&PRUNE_AGAIN).err().unwrap();
        assert_eq!(again.to_string(), "two crons have the key prune-cron-runs");

        let too_many = crate::cron::Schedule::new(&TOO_MANY).err().unwrap();
        assert_eq!(too_many, crate::cron::ScheduleError::TooMany(17));
        assert!(crate::cron::Schedule::new(&TOO_MANY[..15]).is_ok());

        let too_frequent = crate::cron::Schedule::new(&TOO_FREQUENT).err().unwrap();
        assert_eq!(too_frequent, crate::cron::ScheduleError::TooFrequent(360_002 + 3));
        let said = "crons that finish 360005 runs an hour, where the prune keeps up with 100000";
        assert_eq!(too_frequent.to_string(), said);
    }

    #[test]
    fn a_schedule_finds_each_of_its_crons_by_key_and_no_other() {
        let schedule = crate::cron::Schedule::new(&UNIQUE).unwrap();

        for key in ["prune-cron-runs", "a", "b"] {
            let parsed = database::queries::cron_runs::KeyName::parse(key).unwrap();
            let found = schedule.find(parsed).map(|cron| cron.key().get());
            assert_eq!(found, Some(key));
        }
        for key in ["c", "a-removed-cron"] {
            let parsed = database::queries::cron_runs::KeyName::parse(key).unwrap();
            assert!(schedule.find(parsed).is_none(), "{key}");
        }
        for key in ["Not A Key", ""] {
            assert!(database::queries::cron_runs::KeyName::parse(key).is_none(), "{key}");
        }
    }

    #[test]
    fn the_runs_in_a_prune_s_interval_are_its_slots_and_two() {
        assert_eq!(
            crate::cron::runs_per_prune(database::queries::cron_runs::Interval::new(
                std::time::Duration::from_hours(1)
            )),
            3
        );
        assert_eq!(
            crate::cron::runs_per_prune(database::queries::cron_runs::Interval::new(
                std::time::Duration::from_hours(7 * 24)
            )),
            3
        );
        assert_eq!(
            crate::cron::runs_per_prune(database::queries::cron_runs::Interval::new(
                std::time::Duration::from_secs(1)
            )),
            3_602
        );
        assert_eq!(
            crate::cron::runs_per_prune(database::queries::cron_runs::Interval::new(
                std::time::Duration::from_millis(7)
            )),
            514_288
        );
        assert_eq!(crate::cron::RUNS_PER_PRUNE_MAX, 100_000);
    }

    #[test]
    fn prune_budgets_its_abandon_write_and_each_delete_batch() {
        assert_eq!(crate::cron::PRUNE.transactions, database::Budget::of(201));
    }

    #[tokio::test]
    async fn a_delete_in_batches_ends_at_a_short_batch_its_most_or_the_stop() {
        let rows_max = std::num::NonZeroU16::new(3).unwrap();
        let batches_max = std::num::NonZeroU16::new(4).unwrap();
        let delete = async |stop: &stop::Stop, rows: u64| {
            let (left, batches) = (std::cell::Cell::new(rows), std::cell::Cell::new(0_u16));
            let batch = || {
                let deleted = left.get().min(3);
                left.set(left.get() - deleted);
                batches.set(batches.get() + 1);
                std::future::ready(Ok(usize::try_from(deleted).unwrap()))
            };
            let deleted =
                crate::cron::delete_in_batches(stop, rows_max, batches_max, batch).await.unwrap();
            (deleted, batches.get(), left.get())
        };
        let (stop, guard) = stop::new();

        let finished = |rows| crate::cron::Deleted { rows, end: crate::cron::JobEnd::Finished };
        assert_eq!(delete(&stop, 7).await, (finished(7), 3, 0));
        assert_eq!(delete(&stop, 6).await, (finished(6), 3, 0));
        assert_eq!(delete(&stop, 0).await, (finished(0), 1, 0));
        assert_eq!(delete(&stop, 20).await, (finished(12), 4, 8));
        drop(guard);
        let interrupted = crate::cron::Deleted { rows: 0, end: crate::cron::JobEnd::Interrupted };
        assert_eq!(delete(&stop, 7).await, (interrupted, 0, 7));
    }

    #[test]
    fn a_write_cut_short_says_how_long_after_the_stop() {
        assert_eq!(
            crate::cron::WriteError::CutShort.to_string(),
            "dropped 4s after the stop, still waiting"
        );
    }

    struct PanicsAsDropped;

    impl Drop for PanicsAsDropped {
        fn drop(&mut self) {
            panic!("a bug in the job's drop");
        }
    }

    #[test]
    fn a_job_dropped_before_its_first_poll_panics_within_the_catch() {
        let harness = MetricHarness::new();
        let events = EventCapture::new();
        let key = database::queries::cron_runs::Key::new("settle-mint-invoices");
        let dropped = PanicsAsDropped;
        let job: crate::cron::JobFuture = Box::pin(async move {
            let _dropped = dropped;
            Ok(crate::cron::JobEnd::Finished)
        });
        tracing::subscriber::with_default(events.subscriber(), || {
            drop(crate::cron::caught(key, harness.metrics.clone(), job));
        });

        let errors = harness.sum_points(crate::cron::ERRORS_METRIC, "{error}");
        assert_eq!(
            errors,
            vec![(
                std::collections::BTreeMap::from([
                    ("cron.key".to_owned(), "settle-mint-invoices".to_owned()),
                    ("cron.stage".to_owned(), "drop_panic".to_owned()),
                ]),
                1,
            )]
        );
        let captured = events.events();
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].level, tracing::Level::ERROR);
        assert_eq!(
            captured[0].fields.get("cron.key").map(String::as_str),
            Some("settle-mint-invoices")
        );
        assert!(
            captured[0]
                .fields
                .get("panic")
                .is_some_and(|value| value.contains("a bug in the job's drop"))
        );
    }

    struct MetricHarness {
        exporter: opentelemetry_sdk::metrics::InMemoryMetricExporter,
        provider: opentelemetry_sdk::metrics::SdkMeterProvider,
        metrics: crate::cron::CronMetrics,
    }

    impl MetricHarness {
        fn new() -> Self {
            use opentelemetry::metrics::MeterProvider as _;

            let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
            let reader =
                opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
            let provider =
                opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
            let meter = provider.meter(env!("CARGO_PKG_NAME"));
            let metrics = crate::cron::CronMetrics::new(&meter);
            Self { exporter, provider, metrics }
        }

        fn sum_points(
            &self,
            name: &str,
            expected_unit: &str,
        ) -> Vec<(std::collections::BTreeMap<String, String>, u64)> {
            self.provider.force_flush().unwrap();
            let exported = self.exporter.get_finished_metrics().unwrap();
            let Some(last) = exported.last() else {
                return Vec::new();
            };
            last.scope_metrics()
                .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
                .filter(|metric| metric.name() == name)
                .flat_map(|metric| {
                    assert_eq!(metric.unit(), expected_unit);
                    let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                        opentelemetry_sdk::metrics::data::MetricData::Sum(sum),
                    ) = metric.data()
                    else {
                        panic!("{name} must be a u64 counter");
                    };
                    sum.data_points()
                        .map(|point| {
                            let attrs = point
                                .attributes()
                                .map(|kv| (kv.key.as_str().to_owned(), kv.value.to_string()))
                                .collect();
                            (attrs, point.value())
                        })
                        .collect::<Vec<_>>()
                })
                .collect()
        }

        fn histogram_counts(
            &self,
            name: &str,
            expected_unit: &str,
        ) -> Vec<(std::collections::BTreeMap<String, String>, u64)> {
            self.provider.force_flush().unwrap();
            let exported = self.exporter.get_finished_metrics().unwrap();
            let Some(last) = exported.last() else {
                return Vec::new();
            };
            last.scope_metrics()
                .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
                .filter(|metric| metric.name() == name)
                .flat_map(|metric| {
                    assert_eq!(metric.unit(), expected_unit);
                    let opentelemetry_sdk::metrics::data::AggregatedMetrics::F64(
                        opentelemetry_sdk::metrics::data::MetricData::Histogram(histogram),
                    ) = metric.data()
                    else {
                        panic!("{name} must be an f64 histogram");
                    };
                    histogram
                        .data_points()
                        .map(|point| {
                            let attrs = point
                                .attributes()
                                .map(|kv| (kv.key.as_str().to_owned(), kv.value.to_string()))
                                .collect();
                            (attrs, point.count())
                        })
                        .collect::<Vec<_>>()
                })
                .collect()
        }
    }

    #[derive(Debug, Clone)]
    struct CapturedEvent {
        level: tracing::Level,
        fields: std::collections::BTreeMap<String, String>,
    }

    #[derive(Clone)]
    struct EventCapture {
        events: std::sync::Arc<std::sync::Mutex<Vec<CapturedEvent>>>,
    }

    impl EventCapture {
        fn new() -> Self {
            Self { events: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())) }
        }

        fn subscriber(&self) -> impl tracing::Subscriber + Send + Sync {
            use tracing_subscriber::layer::SubscriberExt as _;

            tracing_subscriber::registry().with(self.clone())
        }

        fn events(&self) -> Vec<CapturedEvent> {
            self.events.lock().unwrap().clone()
        }
    }

    struct FieldRecorder(std::collections::BTreeMap<String, String>);

    impl tracing::field::Visit for FieldRecorder {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            self.0.insert(field.name().to_owned(), value.to_owned());
        }

        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.insert(field.name().to_owned(), format!("{value:?}"));
        }
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for EventCapture {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let mut recorder = FieldRecorder(std::collections::BTreeMap::new());
            event.record(&mut recorder);
            self.events
                .lock()
                .unwrap()
                .push(CapturedEvent { level: *event.metadata().level(), fields: recorder.0 });
        }
    }

    #[tokio::test]
    async fn failure_timeout_and_panic_emit_metrics_and_error_logs() {
        use tracing::instrument::WithSubscriber as _;

        let harness = MetricHarness::new();
        let events = EventCapture::new();
        let (stop, _guard) = stop::new();
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let key = database::queries::cron_runs::Key::new("settle-pending-melts");

        let run_case = async {
            let started = tokio::time::Instant::now();
            let timeout = std::time::Duration::from_secs(1);
            let ended_err = crate::cron::run_job(
                key,
                timeout,
                database::Budget::of(0),
                stop.clone(),
                &draining,
                started + timeout,
                &harness.metrics,
                || Box::pin(async { Err("lnd unreachable".into()) }),
            )
            .await;
            crate::cron::record_ended(&harness.metrics, key, &ended_err, started.elapsed());

            let started = tokio::time::Instant::now();
            let short = std::time::Duration::from_millis(10);
            let ended_timeout = crate::cron::run_job(
                key,
                short,
                database::Budget::of(0),
                stop.clone(),
                &draining,
                started + short,
                &harness.metrics,
                || Box::pin(std::future::pending()),
            )
            .await;
            crate::cron::record_ended(&harness.metrics, key, &ended_timeout, started.elapsed());

            let started = tokio::time::Instant::now();
            let ended_panic = crate::cron::run_job(
                key,
                timeout,
                database::Budget::of(0),
                stop.clone(),
                &draining,
                started + timeout,
                &harness.metrics,
                || Box::pin(async { panic!("boom during poll") }),
            )
            .await;
            crate::cron::record_ended(&harness.metrics, key, &ended_panic, started.elapsed());

            let started = tokio::time::Instant::now();
            let ended_build_panic = crate::cron::run_job(
                key,
                timeout,
                database::Budget::of(0),
                stop.clone(),
                &draining,
                started + timeout,
                &harness.metrics,
                || panic!("boom during build"),
            )
            .await;
            crate::cron::record_ended(&harness.metrics, key, &ended_build_panic, started.elapsed());
        };
        run_case.with_subscriber(events.subscriber()).await;

        let expected_attrs = std::collections::BTreeMap::from([
            ("cron.key".to_owned(), "settle-pending-melts".to_owned()),
            ("cron.outcome".to_owned(), "failure".to_owned()),
        ]);
        assert_eq!(
            harness.sum_points(crate::cron::RUNS_METRIC, "{run}"),
            vec![(expected_attrs.clone(), 4)]
        );
        assert_eq!(
            harness.histogram_counts(crate::cron::RUN_DURATION_METRIC, "s"),
            vec![(expected_attrs, 4)]
        );

        let error_events: Vec<_> =
            events.events().into_iter().filter(|e| e.level == tracing::Level::ERROR).collect();
        assert_eq!(error_events.len(), 4);
        for event in &error_events {
            assert_eq!(
                event.fields.get("cron.key").map(String::as_str),
                Some("settle-pending-melts")
            );
            assert_eq!(event.fields.get("outcome").map(String::as_str), Some("failure"));
        }
        assert!(error_events[0].fields.get("error").is_some_and(|v| v.contains("lnd unreachable")));
        assert!(error_events[1].fields.get("error").is_some_and(|v| v.contains("timed out")));
        assert!(
            error_events[2].fields.get("error").is_some_and(|v| v.contains("boom during poll"))
        );
        assert!(
            error_events[3].fields.get("error").is_some_and(|v| v.contains("boom during build"))
        );
        assert!(std::ptr::eq(crate::cron::cron_metrics(), crate::cron::cron_metrics()));
    }

    #[tokio::test]
    async fn success_and_interrupted_emit_metrics_and_info_logs() {
        use tracing::instrument::WithSubscriber as _;

        let harness = MetricHarness::new();
        let events = EventCapture::new();
        let (stop, _guard) = stop::new();
        let tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let key = database::queries::cron_runs::Key::new("check-solvency");

        let run_case = async {
            let started = tokio::time::Instant::now();
            let timeout = std::time::Duration::from_secs(1);
            let ended_ok = crate::cron::run_job(
                key,
                timeout,
                database::Budget::of(0),
                stop.clone(),
                &draining,
                started + timeout,
                &harness.metrics,
                || Box::pin(async { Ok(crate::cron::JobEnd::Finished) }),
            )
            .await;
            crate::cron::record_ended(&harness.metrics, key, &ended_ok, started.elapsed());

            drop(drain);
            let started = tokio::time::Instant::now();
            let ended_interrupted = crate::cron::run_job(
                key,
                timeout,
                database::Budget::of(0),
                stop.clone(),
                &draining,
                started + timeout,
                &harness.metrics,
                || Box::pin(async { Ok(crate::cron::JobEnd::Finished) }),
            )
            .await;
            crate::cron::record_ended(&harness.metrics, key, &ended_interrupted, started.elapsed());
        };
        run_case.with_subscriber(events.subscriber()).await;

        let runs: std::collections::BTreeMap<_, _> =
            harness.sum_points(crate::cron::RUNS_METRIC, "{run}").into_iter().collect();
        let durations: std::collections::BTreeMap<_, _> =
            harness.histogram_counts(crate::cron::RUN_DURATION_METRIC, "s").into_iter().collect();
        let success_attrs = std::collections::BTreeMap::from([
            ("cron.key".to_owned(), "check-solvency".to_owned()),
            ("cron.outcome".to_owned(), "success".to_owned()),
        ]);
        let interrupted_attrs = std::collections::BTreeMap::from([
            ("cron.key".to_owned(), "check-solvency".to_owned()),
            ("cron.outcome".to_owned(), "interrupted".to_owned()),
        ]);
        assert_eq!(runs.get(&success_attrs), Some(&1));
        assert_eq!(runs.get(&interrupted_attrs), Some(&1));
        assert_eq!(durations.get(&success_attrs), Some(&1));
        assert_eq!(durations.get(&interrupted_attrs), Some(&1));

        let captured = events.events();
        assert!(captured.iter().all(|e| e.level == tracing::Level::INFO));
    }

    #[test]
    fn abandonment_emits_metric_and_error_logs() {
        let harness = MetricHarness::new();
        let events = EventCapture::new();
        let key = database::queries::cron_runs::Key::new("expire-quotes");

        tracing::subscriber::with_default(events.subscriber(), || {
            crate::cron::record_claim_abandoned(&harness.metrics, key);
            crate::cron::record_prune_abandoned(&harness.metrics, 0);
            crate::cron::record_prune_abandoned(&harness.metrics, 2);
        });

        let runs: std::collections::BTreeMap<_, _> =
            harness.sum_points(crate::cron::RUNS_METRIC, "{run}").into_iter().collect();
        let claim_attrs = std::collections::BTreeMap::from([
            ("cron.key".to_owned(), "expire-quotes".to_owned()),
            ("cron.outcome".to_owned(), "abandoned".to_owned()),
        ]);
        let prune_attrs = std::collections::BTreeMap::from([
            ("cron.key".to_owned(), "prune-cron-runs".to_owned()),
            ("cron.outcome".to_owned(), "abandoned".to_owned()),
        ]);
        assert_eq!(runs.get(&claim_attrs), Some(&1));
        assert_eq!(runs.get(&prune_attrs), Some(&2));

        let captured = events.events();
        assert_eq!(captured.len(), 2);
        assert_eq!(captured[0].level, tracing::Level::ERROR);
        assert_eq!(captured[0].fields.get("cron.key").map(String::as_str), Some("expire-quotes"));
        assert_eq!(captured[1].level, tracing::Level::ERROR);
        assert_eq!(captured[1].fields.get("cron.key").map(String::as_str), Some("prune-cron-runs"));
    }

    #[test]
    fn coordination_errors_emit_metrics_and_expected_log_levels() {
        let harness = MetricHarness::new();
        let events = EventCapture::new();
        let key = database::queries::cron_runs::Key::new("settle-mint-invoices");

        tracing::subscriber::with_default(events.subscriber(), || {
            crate::cron::record_claim_error(
                &harness.metrics,
                key,
                &crate::cron::WriteError::CutShort,
                std::time::Duration::from_secs(5),
            );
            crate::cron::record_finish_result(&harness.metrics, key, &Ok(true));
            crate::cron::record_finish_result(&harness.metrics, key, &Ok(false));
            crate::cron::record_finish_result(
                &harness.metrics,
                key,
                &Err(crate::cron::WriteError::CutShort),
            );
        });

        let errors: std::collections::BTreeMap<_, _> =
            harness.sum_points(crate::cron::ERRORS_METRIC, "{error}").into_iter().collect();
        for stage in ["claim", "finish_closed", "finish"] {
            let attrs = std::collections::BTreeMap::from([
                ("cron.key".to_owned(), "settle-mint-invoices".to_owned()),
                ("cron.stage".to_owned(), stage.to_owned()),
            ]);
            assert_eq!(errors.get(&attrs), Some(&1), "stage={stage}");
        }

        let captured = events.events();
        assert_eq!(captured.len(), 3);
        assert_eq!(captured[0].level, tracing::Level::WARN);
        assert_eq!(captured[1].level, tracing::Level::ERROR);
        assert_eq!(captured[2].level, tracing::Level::ERROR);
    }
}
