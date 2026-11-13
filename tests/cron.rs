use std::{
    fmt,
    num::NonZeroUsize,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use database::{Database, WaitTimeout, testing::TestDatabase};
use scaffold::{
    cron::{self, Context, Cron, JobEnd, OVERDUE_AFTER, STOP_WAIT, Schedule, WRITE_AFTER_STOP},
    crons::CRONS,
    features::samples::{self, ArchiveOutcome, CreateOutcome},
};
use stop::{Drain, Draining, Failure, Tasks};
use time::OffsetDateTime;
use tokio::{
    net::TcpListener,
    process::Command,
    time::{Instant, sleep, timeout},
};
use tokio_postgres::{Client, NoTls};

const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

const WAIT_MAX: Duration = Duration::from_secs(30);

const EVERY: Duration = Duration::from_millis(200);

const CHILD_DATABASE_URL: &str = "CRON_TEST_CHILD_DATABASE_URL";

async fn setup() -> (TestDatabase, Client) {
    let test_database = database::testing::test_database().await;
    let client = look(test_database.url()).await;
    (test_database, client)
}

async fn look(url: &str) -> Client {
    let (client, connection) = tokio_postgres::connect(url, NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("SET default_transaction_isolation = 'read committed'").await.unwrap();
    client
}

fn database_ahead(url: &str, offset: time::Duration) -> Database {
    let clock = Arc::new(move || {
        #[expect(clippy::disallowed_methods, reason = "a pod's clock, which this moves on")]
        let now = OffsetDateTime::now_utc();
        now + offset
    });
    let connections = NonZeroUsize::new(4).unwrap();
    Database::build_with_clock(url, connections, CONNECTION_WAIT_MAX, clock).unwrap()
}

struct Scheduler {
    drain: Option<Drain>,
    tasks: Tasks,
}

impl Scheduler {
    fn start(crons: &'static [Cron], database: Database) -> Self {
        let schedule = Schedule::new(crons).unwrap();
        let mut tasks = Tasks::new();
        let (draining, drain) = Draining::within(&tasks);
        tasks.spawn("crons", |stop| cron::run(schedule, Context { database }, draining, stop));
        Self { drain: Some(drain), tasks }
    }

    fn on(crons: &'static [Cron], url: &str) -> Self {
        Self::start(crons, database_ahead(url, time::Duration::ZERO))
    }

    fn drain(&mut self) {
        self.drain = None;
    }

    async fn failure(&mut self) -> Failure {
        timeout(WAIT_MAX, self.tasks.failure()).await.unwrap()
    }

    async fn stop(self) {
        let Self { drain, tasks } = self;
        drop(drain);
        tasks.stop().wait(Instant::now() + WAIT_MAX).await.unwrap();
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    slot: i64,
    started_at: i64,
    finished_at: Option<i64>,
    outcome: Option<String>,
    error: Option<String>,
}

async fn runs(client: &Client, key: &str) -> Vec<Row> {
    let rows = client
        .query(
            "SELECT (EXTRACT(EPOCH FROM slot) * 1000000)::bigint,
               (EXTRACT(EPOCH FROM started_at) * 1000000)::bigint,
               (EXTRACT(EPOCH FROM finished_at) * 1000000)::bigint, outcome::text, error::text
             FROM cron_runs WHERE key = $1 ORDER BY slot",
            &[&key],
        )
        .await
        .unwrap();
    let row = |row: &tokio_postgres::Row| Row {
        slot: row.get(0),
        started_at: row.get(1),
        finished_at: row.get(2),
        outcome: row.get(3),
        error: row.get(4),
    };
    rows.iter().map(row).collect()
}

async fn until(client: &Client, key: &str, done: impl Fn(&[Row]) -> bool) -> Vec<Row> {
    let waited = timeout(WAIT_MAX, async {
        loop {
            let runs = runs(client, key).await;
            if done(&runs) {
                return runs;
            }
            sleep(Duration::from_millis(20)).await;
        }
    });
    match waited.await {
        Ok(runs) => runs,
        Err(elapsed) => panic!("{key}, {elapsed}: {:?}", runs(client, key).await),
    }
}

async fn until_finished(client: &Client, key: &str, count: usize) -> Vec<Row> {
    let finished = |runs: &[Row]| runs.iter().filter(|run| run.finished_at.is_some()).count();
    until(client, key, |runs| finished(runs) >= count).await
}

fn steps(runs: &[Row]) -> Vec<i64> {
    runs.windows(2).map(|pair| pair[1].slot - pair[0].slot).collect()
}

fn microseconds(duration: Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap()
}

fn success(run: &Row) -> bool {
    run.outcome.as_deref() == Some("success") && run.error.is_none()
}

fn successes(runs: &[Row], pods: usize) -> usize {
    let other: Vec<_> = runs.iter().filter(|run| !success(run)).collect();
    assert!(other.len() <= pods, "{runs:?}");
    let interrupted =
        |run: &&Row| run.outcome.as_deref() == Some("interrupted") && run.error.is_none();
    assert!(other.iter().all(interrupted), "{runs:?}");
    runs.len() - other.len()
}

static ONCE_CALLS: AtomicUsize = AtomicUsize::new(0);
static ONCE: [Cron; 1] = [Cron::new("once-a-slot", EVERY, Duration::from_secs(5), |_, _| {
    Box::pin(async {
        ONCE_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(JobEnd::Finished)
    })
})];

#[tokio::test]
async fn a_cron_runs_once_a_slot_with_a_row_for_each() {
    let (test_database, client) = setup().await;
    let scheduler = Scheduler::on(&ONCE, test_database.url());
    until_finished(&client, "once-a-slot", 5).await;
    scheduler.stop().await;

    let runs = runs(&client, "once-a-slot").await;
    assert_eq!(ONCE_CALLS.load(Ordering::SeqCst), successes(&runs, 1));
    assert!(steps(&runs).iter().all(|step| *step == microseconds(EVERY)), "{runs:?}");
    let pruned = self::runs(&client, "prune-cron-runs").await;
    assert_eq!(pruned.len(), 1, "{pruned:?}");
    assert!(success(&pruned[0]), "{pruned:?}");
}

static TWO_CALLS: AtomicUsize = AtomicUsize::new(0);
static TWO: [Cron; 1] = [Cron::new("two-pods", EVERY, Duration::from_secs(5), |_, _| {
    Box::pin(async {
        TWO_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(JobEnd::Finished)
    })
})];

#[tokio::test]
async fn two_schedulers_on_one_database_run_each_slot_once() {
    let (test_database, client) = setup().await;
    let first = Scheduler::on(&TWO, test_database.url());
    let second = Scheduler::on(&TWO, test_database.url());
    until_finished(&client, "two-pods", 15).await;
    first.stop().await;
    second.stop().await;

    let runs = runs(&client, "two-pods").await;
    assert!(runs.len() >= 15, "{runs:?}");
    assert_eq!(TWO_CALLS.load(Ordering::SeqCst), successes(&runs, 2));
    assert!(steps(&runs).iter().all(|step| *step == microseconds(EVERY)), "{runs:?}");
    assert_eq!(self::runs(&client, "prune-cron-runs").await.len(), 1);
}

static LONG_RUNNING: AtomicUsize = AtomicUsize::new(0);
static LONG_MOST: AtomicUsize = AtomicUsize::new(0);
static LONG_CALLS: AtomicUsize = AtomicUsize::new(0);

const LONG_TAKES: Duration = Duration::from_millis(500);

static LONG: [Cron; 1] =
    [Cron::new("outlasts-its-interval", EVERY, Duration::from_secs(5), |_, _| {
        Box::pin(async {
            LONG_CALLS.fetch_add(1, Ordering::SeqCst);
            let running = LONG_RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
            LONG_MOST.fetch_max(running, Ordering::SeqCst);
            sleep(LONG_TAKES).await;
            LONG_RUNNING.fetch_sub(1, Ordering::SeqCst);
            Ok(JobEnd::Finished)
        })
    })];

#[tokio::test]
async fn a_run_that_outlasts_its_interval_skips_the_next_slots_and_never_overlaps() {
    let (test_database, client) = setup().await;
    let first = Scheduler::on(&LONG, test_database.url());
    let second = Scheduler::on(&LONG, test_database.url());
    until_finished(&client, "outlasts-its-interval", 4).await;
    first.stop().await;
    second.stop().await;

    let runs = runs(&client, "outlasts-its-interval").await;
    assert_eq!(LONG_CALLS.load(Ordering::SeqCst), successes(&runs, 2));
    assert_eq!(LONG_MOST.load(Ordering::SeqCst), 1);
    assert!(steps(&runs).iter().all(|step| *step >= 3 * microseconds(EVERY)), "{runs:?}");
    for pair in runs.windows(2) {
        assert!(pair[1].started_at >= pair[0].finished_at.unwrap(), "{pair:?}");
    }
}

static FAILING_CALLS: AtomicUsize = AtomicUsize::new(0);
static FAILING: [Cron; 1] =
    [Cron::new("fails-then-panics", EVERY, Duration::from_secs(5), |_, _| {
        Box::pin(async {
            match FAILING_CALLS.fetch_add(1, Ordering::SeqCst) {
                0 => Err("the partner refused".into()),
                1 => panic!("a bug in the job"),
                _ => Ok(JobEnd::Finished),
            }
        })
    })];

#[tokio::test]
async fn a_job_that_returns_an_error_or_panics_is_a_failure_and_the_next_slot_runs() {
    let (test_database, client) = setup().await;
    let scheduler = Scheduler::on(&FAILING, test_database.url());
    until_finished(&client, "fails-then-panics", 3).await;
    scheduler.stop().await;

    let runs = runs(&client, "fails-then-panics").await;
    let ends: Vec<_> =
        runs.iter().map(|run| (run.outcome.as_deref(), run.error.as_deref())).collect();
    assert_eq!(
        ends[..3],
        [
            (Some("failure"), Some("the partner refused")),
            (Some("failure"), Some("panicked: a bug in the job")),
            (Some("success"), None),
        ],
    );
    assert_eq!(steps(&runs[..3]), [microseconds(EVERY); 2]);
}

#[derive(Debug)]
struct PanicsInWords;

impl fmt::Display for PanicsInWords {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        panic!("a bug in the error's words")
    }
}

impl std::error::Error for PanicsInWords {}

struct PanicsAsDropped;

impl Drop for PanicsAsDropped {
    fn drop(&mut self) {
        panic!("a bug in the job's drop");
    }
}

const BESIDE_TIMEOUT: Duration = Duration::from_millis(300);

static BESIDE_CALLS: AtomicUsize = AtomicUsize::new(0);
static BESIDE: [Cron; 1] = [Cron::new("panics-beside-its-poll", EVERY, BESIDE_TIMEOUT, |_, _| {
    let job: cron::JobFuture = match BESIDE_CALLS.fetch_add(1, Ordering::SeqCst) {
        0 => panic!("a bug in the job's call"),
        1 => Box::pin(async { Err(Box::new(PanicsInWords).into()) }),
        2 => Box::pin(async {
            let _dropped = PanicsAsDropped;
            std::future::pending::<()>().await;
            Ok(JobEnd::Finished)
        }),
        _ => Box::pin(async { Ok(JobEnd::Finished) }),
    };
    job
})];

#[tokio::test]
async fn a_job_that_panics_beside_its_poll_is_a_failure_and_the_scheduler_runs_on() {
    let (test_database, client) = setup().await;
    let scheduler = Scheduler::on(&BESIDE, test_database.url());
    until_finished(&client, "panics-beside-its-poll", 4).await;
    scheduler.stop().await;

    let runs = runs(&client, "panics-beside-its-poll").await;
    let ends: Vec<_> =
        runs.iter().map(|run| (run.outcome.as_deref(), run.error.as_deref())).collect();
    assert_eq!(
        ends[..4],
        [
            (Some("failure"), Some("panicked: a bug in the job's call")),
            (Some("failure"), Some("panicked: a bug in the error's words")),
            (Some("failure"), Some("timed out after 300ms")),
            (Some("success"), None),
        ],
    );
}

static HUNG_DROPPED: AtomicUsize = AtomicUsize::new(0);

struct Dropped;

impl Drop for Dropped {
    fn drop(&mut self) {
        HUNG_DROPPED.fetch_add(1, Ordering::SeqCst);
    }
}

const HUNG_TIMEOUT: Duration = Duration::from_millis(300);

static HUNG: [Cron; 1] =
    [Cron::new("hangs-past-its-timeout", Duration::from_millis(500), HUNG_TIMEOUT, |_, _| {
        Box::pin(async {
            let _dropped = Dropped;
            std::future::pending::<()>().await;
            Ok(JobEnd::Finished)
        })
    })];

struct PanicsPastTheCatch;

impl Drop for PanicsPastTheCatch {
    fn drop(&mut self) {
        panic!("a bug past the catch");
    }
}

static PAST_THE_CATCH: [Cron; 1] =
    [Cron::new("panics-past-the-catch", EVERY, Duration::from_secs(5), |_, _| {
        let job: cron::JobFuture = Box::pin(async {
            std::panic::panic_any(PanicsPastTheCatch);
            #[expect(unreachable_code, reason = "the job's type, after the panic")]
            Ok(JobEnd::Finished)
        });
        job
    })];

#[tokio::test]
async fn a_cron_s_task_that_fails_ends_the_others_and_fails_the_scheduler() {
    let (test_database, client) = setup().await;
    let mut scheduler = Scheduler::on(&PAST_THE_CATCH, test_database.url());
    let failure = scheduler.failure().await;
    scheduler.stop().await;

    assert_eq!(failure.to_string(), "crons: panics-past-the-catch panicked");
    assert_eq!(runs(&client, "prune-cron-runs").await.len(), 1);
}

static LATE_CALLS: AtomicUsize = AtomicUsize::new(0);

static LATE: [Cron; 1] = [Cron::new(
    "claimed-past-its-timeout",
    Duration::from_hours(1),
    Duration::from_millis(100),
    |_, _| {
        LATE_CALLS.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(JobEnd::Finished) })
    },
)];

#[tokio::test]
async fn a_claim_answered_past_the_timeout_calls_no_job() {
    let (test_database, client) = setup().await;
    client.batch_execute("BEGIN; LOCK TABLE cron_runs IN EXCLUSIVE MODE").await.unwrap();
    let scheduler = Scheduler::on(&LATE, test_database.url());
    sleep(Duration::from_millis(500)).await;
    client.batch_execute("COMMIT").await.unwrap();
    let runs = until_finished(&client, "claimed-past-its-timeout", 1).await;
    scheduler.stop().await;

    assert_eq!(runs.len(), 1, "{runs:?}");
    let ended = (runs[0].outcome.as_deref(), runs[0].error.as_deref());
    assert_eq!(ended, (Some("failure"), Some("timed out after 100ms")));
    assert_eq!(LATE_CALLS.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_job_past_its_timeout_is_dropped_and_its_run_is_a_failure() {
    let (test_database, client) = setup().await;
    let scheduler = Scheduler::on(&HUNG, test_database.url());
    until_finished(&client, "hangs-past-its-timeout", 2).await;
    scheduler.stop().await;

    let runs = runs(&client, "hangs-past-its-timeout").await;
    let (failed, other): (Vec<_>, Vec<_>) =
        runs.iter().partition(|run| run.outcome.as_deref() == Some("failure"));
    assert!(failed.len() >= 2, "{runs:?}");
    assert!(other.iter().all(|run| run.outcome.as_deref() == Some("interrupted")), "{runs:?}");
    for run in &failed {
        assert_eq!(run.outcome.as_deref(), Some("failure"), "{run:?}");
        assert_eq!(run.error.as_deref(), Some("timed out after 300ms"), "{run:?}");
        let took = run.finished_at.unwrap() - run.started_at;
        assert!(took < microseconds(HUNG_TIMEOUT + Duration::from_millis(200)), "{run:?}");
    }
    assert_eq!(HUNG_DROPPED.load(Ordering::SeqCst), failed.len());
}

static STOPPING_CALLS: AtomicUsize = AtomicUsize::new(0);
static STOPPING_IGNORED: AtomicBool = AtomicBool::new(false);

static STOPPING: [Cron; 3] = [
    Cron::new("sees-the-stop", Duration::from_hours(1), Duration::from_secs(60), |_, stop| {
        Box::pin(async move {
            stop.closed().await;
            sleep(Duration::from_millis(500)).await;
            Ok(JobEnd::Interrupted)
        })
    }),
    Cron::new("ignores-the-stop", Duration::from_hours(1), Duration::from_secs(60), |_, _| {
        Box::pin(async {
            STOPPING_IGNORED.store(true, Ordering::SeqCst);
            std::future::pending::<()>().await;
            Ok(JobEnd::Finished)
        })
    }),
    Cron::new("would-start", Duration::from_millis(100), Duration::from_secs(5), |_, _| {
        Box::pin(async {
            STOPPING_CALLS.fetch_add(1, Ordering::SeqCst);
            Ok(JobEnd::Finished)
        })
    }),
];

#[tokio::test]
async fn at_the_stop_no_run_starts_and_a_job_cut_short_is_interrupted() {
    let (test_database, client) = setup().await;
    let scheduler = Scheduler::on(&STOPPING, test_database.url());
    until_finished(&client, "would-start", 3).await;
    for key in ["sees-the-stop", "ignores-the-stop"] {
        until(&client, key, |runs| matches!(runs, [run] if run.finished_at.is_none())).await;
    }
    timeout(WAIT_MAX, async {
        while !STOPPING_IGNORED.load(Ordering::SeqCst) {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let calls = STOPPING_CALLS.load(Ordering::SeqCst);
    let stopped = Instant::now();
    scheduler.stop().await;
    let took = stopped.elapsed();

    assert!(took >= STOP_WAIT, "{took:?}");
    assert!(took < cron::FINISHED_WITHIN, "{took:?}");
    assert_eq!(STOPPING_CALLS.load(Ordering::SeqCst), calls);
    for key in ["sees-the-stop", "ignores-the-stop"] {
        let runs = runs(&client, key).await;
        let ends: Vec<_> =
            runs.iter().map(|run| (run.outcome.as_deref(), run.error.as_deref())).collect();
        assert_eq!(ends, [(Some("interrupted"), None)], "{key}");
    }
    let runs = runs(&client, "would-start").await;
    assert_eq!(runs.iter().filter(|run| success(run)).count(), calls, "{runs:?}");
    let other = runs.iter().filter(|run| !success(run));
    assert!(other.into_iter().all(|run| run.outcome.as_deref() == Some("interrupted")), "{runs:?}");
}

static DRAINING_CALLS: AtomicUsize = AtomicUsize::new(0);

static DRAINING: [Cron; 2] = [
    Cron::new(
        "runs-through-the-drain",
        Duration::from_hours(1),
        Duration::from_secs(60),
        |_, stop| {
            Box::pin(async move {
                stop.closed().await;
                Ok(JobEnd::Interrupted)
            })
        },
    ),
    Cron::new("would-claim", Duration::from_millis(100), Duration::from_secs(5), |_, _| {
        Box::pin(async {
            DRAINING_CALLS.fetch_add(1, Ordering::SeqCst);
            Ok(JobEnd::Finished)
        })
    }),
];

#[tokio::test]
async fn in_the_drain_no_run_starts_and_a_job_that_runs_runs_on() {
    let (test_database, client) = setup().await;
    let mut scheduler = Scheduler::on(&DRAINING, test_database.url());
    until_finished(&client, "would-claim", 3).await;
    until(
        &client,
        "runs-through-the-drain",
        |runs| matches!(runs, [run] if run.finished_at.is_none()),
    )
    .await;
    scheduler.drain();
    let calls = DRAINING_CALLS.load(Ordering::SeqCst);
    sleep(Duration::from_millis(500)).await;

    assert_eq!(DRAINING_CALLS.load(Ordering::SeqCst), calls);
    let open = runs(&client, "runs-through-the-drain").await;
    assert!(matches!(&open[..], [run] if run.finished_at.is_none()), "{open:?}");
    scheduler.stop().await;

    let through = runs(&client, "runs-through-the-drain").await;
    assert_eq!(through.len(), 1, "{through:?}");
    assert_eq!((through[0].outcome.as_deref(), &through[0].error), (Some("interrupted"), &None));
    let claimed = runs(&client, "would-claim").await;
    assert_eq!(claimed.iter().filter(|run| success(run)).count(), calls, "{claimed:?}");
    let other: Vec<_> = claimed.iter().filter(|run| !success(run)).collect();
    assert!(other.len() <= 1, "{claimed:?}");
    assert!(other.iter().all(|run| run.outcome.as_deref() == Some("interrupted")), "{claimed:?}");
}

async fn silent() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}

static QUEUED: [Cron; 1] =
    [Cron::new("queued-behind-the-prune", EVERY, Duration::from_secs(5), |_, _| {
        Box::pin(async { Ok(JobEnd::Finished) })
    })];

#[tokio::test]
async fn at_the_stop_a_write_that_still_waits_is_dropped_in_time() {
    let silent = silent().await;
    let url = format!("postgres://cron@{}/cron", silent.local_addr().unwrap());
    let database =
        Database::build(&url, NonZeroUsize::new(4).unwrap(), CONNECTION_WAIT_MAX).unwrap();
    let scheduler = Scheduler::start(&QUEUED, database);
    sleep(Duration::from_millis(500)).await;
    let stopped = Instant::now();
    scheduler.stop().await;
    let took = stopped.elapsed();

    assert!(took >= WRITE_AFTER_STOP, "{took:?}");
    assert!(took < WRITE_AFTER_STOP + Duration::from_secs(1), "{took:?}");
}

const HANGS_TIMEOUT: Duration = Duration::from_secs(30);

const HANGS_EVERY: Duration = Duration::from_secs(10);

static HANGS: [Cron; 1] = [Cron::new("killed-mid-run", HANGS_EVERY, HANGS_TIMEOUT, |_, _| {
    Box::pin(async {
        std::future::pending::<()>().await;
        Ok(JobEnd::Finished)
    })
})];

static AFTER_KILL_CALLS: AtomicUsize = AtomicUsize::new(0);
static AFTER_KILL: [Cron; 1] = [Cron::new("killed-mid-run", HANGS_EVERY, HANGS_TIMEOUT, |_, _| {
    Box::pin(async {
        AFTER_KILL_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(JobEnd::Finished)
    })
})];

#[tokio::test]
#[ignore = "the child process of a test, which runs it with its database"]
async fn child_whose_job_hangs() {
    #[expect(clippy::disallowed_methods, reason = "the URL of the test that runs this as a child")]
    let Ok(url) = std::env::var(CHILD_DATABASE_URL) else {
        return;
    };
    let _scheduler = Scheduler::on(&HANGS, &url);
    std::future::pending::<()>().await;
}

#[tokio::test]
async fn a_pod_killed_mid_run_leaves_its_run_open_until_another_closes_it_once_overdue() {
    let (test_database, client) = setup().await;
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_whose_job_hangs", "--ignored", "--nocapture"])
        .env(CHILD_DATABASE_URL, test_database.url())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let open = timeout(WAIT_MAX, async {
        loop {
            if let [run] = &runs(&client, "killed-mid-run").await[..] {
                return run.clone();
            }
            sleep(Duration::from_millis(20)).await;
        }
    });
    let open = open.await.unwrap();
    child.start_kill().unwrap();
    child.wait().await.unwrap();
    assert_eq!(runs(&client, "killed-mid-run").await, std::slice::from_ref(&open));
    assert_eq!(open.finished_at, None);

    #[expect(clippy::disallowed_methods, reason = "how far on a clock is, from the run's start")]
    let now = OffsetDateTime::now_utc();
    let started = OffsetDateTime::from_unix_timestamp_nanos(i128::from(open.started_at) * 1_000);
    let to_overdue = started.unwrap() + HANGS_TIMEOUT + OVERDUE_AFTER - now;
    let almost = to_overdue - time::Duration::seconds(1);
    let almost_overdue = Scheduler::start(&AFTER_KILL, database_ahead(test_database.url(), almost));
    sleep(Duration::from_millis(300)).await;
    almost_overdue.stop().await;
    assert_eq!(runs(&client, "killed-mid-run").await, std::slice::from_ref(&open));
    assert_eq!(AFTER_KILL_CALLS.load(Ordering::SeqCst), 0);

    let past = to_overdue + HANGS_EVERY;
    let after = Scheduler::start(&AFTER_KILL, database_ahead(test_database.url(), past));
    let runs = until_finished(&client, "killed-mid-run", 2).await;
    after.stop().await;

    let closed = &runs[0];
    assert_eq!((closed.slot, closed.started_at), (open.slot, open.started_at));
    assert_eq!((closed.outcome.as_deref(), closed.error.as_deref()), (Some("abandoned"), None));
    let next = runs.last().unwrap();
    assert!(next.slot > closed.slot && success(next), "{runs:?}");
    assert!(AFTER_KILL_CALLS.load(Ordering::SeqCst) >= 1);
}

static RETRIES: [Cron; 1] =
    [Cron::new("retries", Duration::from_secs(30), Duration::from_secs(5), |_, _| {
        Box::pin(async { Ok(JobEnd::Finished) })
    })];

#[tokio::test]
async fn a_claim_that_fails_is_tried_again_after_a_pause() {
    let (test_database, client) = setup().await;
    client
        .batch_execute(
            "INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline)
             SELECT 'retries', 30000, slot, slot, slot + interval '1 second'
             FROM (SELECT date_trunc('minute', now() - interval '1 hour') AS slot) AS hour_ago",
        )
        .await
        .unwrap();
    client
        .batch_execute("BEGIN; SELECT * FROM cron_runs WHERE key = 'retries' FOR UPDATE")
        .await
        .unwrap();

    #[expect(clippy::disallowed_methods, reason = "when the scheduler started, by the wall")]
    let started = OffsetDateTime::now_utc();
    let scheduler = Scheduler::on(&RETRIES, test_database.url());
    sleep(Duration::from_millis(2_500)).await;
    client.batch_execute("ROLLBACK").await.unwrap();
    let runs = until(&client, "retries", |runs| runs.len() == 2 && runs[1].finished_at.is_some());
    let runs = runs.await;
    scheduler.stop().await;

    assert_eq!(runs[0].outcome.as_deref(), Some("abandoned"), "{runs:?}");
    assert!(success(&runs[1]), "{runs:?}");
    let started =
        i64::try_from((started - OffsetDateTime::UNIX_EPOCH).whole_microseconds()).unwrap();
    let after = runs[1].started_at - started;
    assert!(
        (microseconds(Duration::from_millis(4_900))..microseconds(WAIT_MAX)).contains(&after),
        "{after}us"
    );
}

static OLD: [Cron; 1] = [Cron::new("long-ago", EVERY, Duration::from_secs(5), |_, _| {
    Box::pin(async { Ok(JobEnd::Finished) })
})];

static RECENT: [Cron; 1] = [Cron::new("not-so-long-ago", EVERY, Duration::from_secs(5), |_, _| {
    Box::pin(async { Ok(JobEnd::Finished) })
})];

#[tokio::test]
async fn prune_cron_runs_deletes_the_runs_that_finished_30_days_ago_and_no_later_one() {
    let (test_database, client) = setup().await;
    let on_day = |day| database_ahead(test_database.url(), time::Duration::days(day));
    let first = Scheduler::start(&OLD, on_day(0));
    until_finished(&client, "long-ago", 2).await;
    first.stop().await;
    let later = Scheduler::start(&RECENT, on_day(25));
    until_finished(&client, "not-so-long-ago", 2).await;
    later.stop().await;
    let recent = runs(&client, "not-so-long-ago").await;

    let last = Scheduler::start(&[], on_day(31));
    let day_after = recent.last().unwrap().started_at + microseconds(Duration::from_hours(24));
    let pruned = until(&client, "prune-cron-runs", |runs| {
        runs.iter().any(|run| run.started_at > day_after && run.finished_at.is_some())
    });
    pruned.await;
    last.stop().await;

    assert_eq!(runs(&client, "long-ago").await, []);
    assert_eq!(runs(&client, "not-so-long-ago").await, recent);
    let pruned = runs(&client, "prune-cron-runs").await;
    assert_eq!(pruned.len(), 2, "{pruned:?}");
    assert!(pruned.iter().all(success), "{pruned:?}");
}

#[tokio::test]
async fn prune_cron_runs_closes_the_overdue_run_of_a_key_that_no_cron_claims() {
    let (test_database, client) = setup().await;
    client
        .batch_execute(
            "INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline)
             SELECT 'removed', 60000, slot, slot, slot + interval '1 second'
             FROM (SELECT date_trunc('minute', now() - interval '1 hour') AS slot) AS hour_ago;
             INSERT INTO cron_runs (key, interval_ms, slot, started_at, deadline)
             SELECT 'removed-too', 60000, slot, slot, now() + interval '1 hour'
             FROM (SELECT date_trunc('minute', now()) AS slot) AS this_minute",
        )
        .await
        .unwrap();

    let scheduler = Scheduler::on(&[], test_database.url());
    until_finished(&client, "prune-cron-runs", 1).await;
    scheduler.stop().await;

    let removed = runs(&client, "removed").await;
    assert_eq!(removed.len(), 1, "{removed:?}");
    assert_eq!((removed[0].outcome.as_deref(), &removed[0].error), (Some("abandoned"), &None));
    let removed_too = runs(&client, "removed-too").await;
    assert_eq!(removed_too.len(), 1, "{removed_too:?}");
    assert_eq!(removed_too[0].finished_at, None, "{removed_too:?}");
}

#[tokio::test]
async fn purge_archived_samples_deletes_the_samples_archived_past_the_age_and_no_other() {
    let (test_database, client) = setup().await;
    let cipher = seal::testing::cipher();
    let indexes = blind_index::testing::indexes();
    let at = |days| database_ahead(test_database.url(), time::Duration::days(days));
    let sample = || database::queries::samples::NewSample {
        non_empty_text: database::types::NonEmptyText::try_from("a".to_owned()).unwrap(),
        non_empty_bytea: database::types::NonEmptyBytea::try_from(vec![0]).unwrap(),
        positive_smallint: database::types::PositiveSmallint::try_from(1).unwrap(),
        positive_integer: database::types::PositiveInteger::try_from(1).unwrap(),
        positive_bigint: database::types::PositiveBigint::try_from(1).unwrap(),
        non_negative_smallint: database::types::NonNegativeSmallint::try_from(0).unwrap(),
        non_negative_integer: database::types::NonNegativeInteger::try_from(0).unwrap(),
        non_negative_bigint: database::types::NonNegativeBigint::try_from(0).unwrap(),
        tautology: database::types::Tautology,
        uuidv7: database::types::Uuidv7::try_from(uuid::Uuid::from_u128(
            0x0190_0000_0000_7000_8000_0000_0000_0000,
        ))
        .unwrap(),
    };
    let mut created = Vec::new();
    for secret in ["a secret", "another secret", "a third secret"] {
        let secret = database::types::NonEmptyText::try_from(secret.to_owned()).unwrap();
        let outcome = samples::create(&at(0), &cipher, &indexes, sample(), secret, None).await;
        let outcome = outcome.unwrap();
        let CreateOutcome::Created(stored) = outcome else { panic!("{outcome:?}") };
        created.push(stored);
    }
    let archived = samples::archive(&at(0), &cipher, &indexes, created[0].public_id).await.unwrap();
    assert!(matches!(archived, ArchiveOutcome::Archived(_)), "{archived:?}");
    let archived =
        samples::archive(&at(10), &cipher, &indexes, created[1].public_id).await.unwrap();
    assert!(matches!(archived, ArchiveOutcome::Archived(_)), "{archived:?}");

    let scheduler = Scheduler::start(CRONS, at(31));
    until_finished(&client, "purge-archived-samples", 1).await;
    scheduler.stop().await;

    let left = client.query("SELECT public_id::text FROM samples ORDER BY id", &[]).await.unwrap();
    let left: Vec<String> = left.iter().map(|row| row.get(0)).collect();
    let expected: Vec<_> = created[1..].iter().map(|sample| sample.public_id.to_string()).collect();
    assert_eq!(left, expected);
    let purged = runs(&client, "purge-archived-samples").await;
    assert!(purged.iter().all(success), "{purged:?}");
}
