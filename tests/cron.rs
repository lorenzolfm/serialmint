const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(30);

const EVERY: std::time::Duration = std::time::Duration::from_millis(200);

const CHILD_DATABASE_URL: &str = "CRON_TEST_CHILD_DATABASE_URL";

const SWITCHED_ON: [&str; 27] = [
    "prune-cron-runs",
    "expire-quotes",
    "expire-totp-enrolments",
    "expire-passkey-challenges",
    "once-a-slot",
    "two-pods",
    "outlasts-its-interval",
    "fails-then-panics",
    "past-its-budget",
    "panics-beside-its-poll",
    "hangs-past-its-timeout",
    "panics-past-the-catch",
    "claimed-past-its-timeout",
    "sees-the-stop",
    "ignores-the-stop",
    "would-start",
    "would-claim",
    "runs-through-the-drain",
    "queued-behind-the-prune",
    "retries",
    "killed-mid-run",
    "long-ago",
    "not-so-long-ago",
    "switched-off",
    "left-on",
    "in-flight",
    "beside-the-unswitched",
];

async fn setup()
-> (database::testing::TestDatabase, tokio_postgres::Client, database::testing::Switcher) {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("SET default_transaction_isolation = 'read committed'").await.unwrap();
    let switcher = database::testing::Switcher::new(test_database.url()).await.unwrap();
    switcher.on(&SWITCHED_ON).await.unwrap();
    (test_database, client, switcher)
}

fn database_ahead(url: &str, offset: time::Duration) -> database_runtime::Database {
    let clock = std::sync::Arc::new(move || {
        #[expect(clippy::disallowed_methods, reason = "a pod's clock, which this moves on")]
        let now = time::OffsetDateTime::now_utc();
        now + offset
    });
    database_with_clock(url, clock)
}

fn database_at(url: &str, now: time::OffsetDateTime) -> database_runtime::Database {
    database_with_clock(url, std::sync::Arc::new(move || now))
}

fn database_with_clock(
    url: &str,
    clock: std::sync::Arc<database_runtime::Clock>,
) -> database_runtime::Database {
    let connections = std::num::NonZeroU16::new(4).unwrap();
    let url: database_runtime::Url = url.parse().unwrap();
    let (database, _close) = database_runtime::Database::build_with_clock(
        &url,
        database_runtime::PoolOptions::new("test", connections, CONNECTION_WAIT_MAX),
        clock,
        database::Budgeting::Required,
    );
    database
}

struct Scheduler {
    drain: Option<stop::Drain>,
    tasks: stop::Tasks,
}

impl Scheduler {
    fn start(
        crons: &'static [serialmint::cron::Cron],
        database: database_runtime::Database,
    ) -> Self {
        let schedule = std::sync::Arc::new(serialmint::cron::Schedule::new(crons).unwrap());
        let mut tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        tasks.spawn("crons", |stop| {
            serialmint::cron::run(
                schedule,
                serialmint::cron::Context {
                    database,
                    lightning: std::sync::Arc::new(serialmint::lightning::FakeLightning::new()),
                    mint_keys: std::sync::Arc::new(
                        features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
                    ),
                    paying_account: None,
                    mint_limits: features::mint::MintLimits::DEFAULT,
                },
                draining,
                stop,
            )
        });
        Self { drain: Some(drain), tasks }
    }

    fn on(crons: &'static [serialmint::cron::Cron], url: &str) -> Self {
        Self::start(crons, database_ahead(url, time::Duration::ZERO))
    }

    async fn stop(self) {
        let Self { drain, tasks } = self;
        drop(drain);
        tasks.stop().wait(tokio::time::Instant::now() + WAIT_MAX).await.unwrap();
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

async fn runs(client: &tokio_postgres::Client, key: &str) -> Vec<Row> {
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

async fn until(
    client: &tokio_postgres::Client,
    key: &str,
    done: impl Fn(&[Row]) -> bool,
) -> Vec<Row> {
    let waited = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let runs = runs(client, key).await;
            if done(&runs) {
                return runs;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });
    match waited.await {
        Ok(runs) => runs,
        Err(elapsed) => panic!("{key}, {elapsed}: {:?}", runs(client, key).await),
    }
}

async fn until_finished(client: &tokio_postgres::Client, key: &str, count: usize) -> Vec<Row> {
    let finished = |runs: &[Row]| runs.iter().filter(|run| run.finished_at.is_some()).count();
    until(client, key, |runs| finished(runs) >= count).await
}

fn steps(runs: &[Row]) -> Vec<i64> {
    runs.windows(2).map(|pair| pair[1].slot - pair[0].slot).collect()
}

fn whole_slots_apart(runs: &[Row], interval: std::time::Duration) -> bool {
    let interval = microseconds(interval);
    steps(runs).iter().all(|step| *step > 0 && step % interval == 0)
}

fn microseconds(duration: std::time::Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap()
}

fn success(run: &Row) -> bool {
    run.outcome.as_deref() == Some("success") && run.error.is_none()
}

fn pruned_once_an_hour(pruned: &[Row]) {
    let hour = microseconds(std::time::Duration::from_hours(1));
    assert!(matches!(pruned.len(), 1 | 2), "{pruned:?}");
    assert!(pruned.windows(2).all(|pair| pair[1].slot == pair[0].slot + hour), "{pruned:?}");
}

fn successes(runs: &[Row], pods: usize) -> usize {
    let other: Vec<_> = runs.iter().filter(|run| !success(run)).collect();
    assert!(other.len() <= pods, "{runs:?}");
    let interrupted =
        |run: &&Row| run.outcome.as_deref() == Some("interrupted") && run.error.is_none();
    assert!(other.iter().all(interrupted), "{runs:?}");
    runs.len() - other.len()
}

static ONCE_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ONCE: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "once-a-slot",
    EVERY,
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(0),
    |_, _| {
        Box::pin(async {
            ONCE_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(serialmint::cron::JobEnd::Finished)
        })
    },
)];

#[tokio::test]
async fn a_cron_runs_once_a_slot_with_a_row_for_each() {
    let (test_database, client, _switcher) = setup().await;
    let scheduler = Scheduler::on(&ONCE, test_database.url());
    until_finished(&client, "once-a-slot", 5).await;
    scheduler.stop().await;

    let runs = runs(&client, "once-a-slot").await;
    assert_eq!(ONCE_CALLS.load(std::sync::atomic::Ordering::SeqCst), successes(&runs, 1));
    assert!(whole_slots_apart(&runs, EVERY), "{runs:?}");
    let pruned = crate::runs(&client, "prune-cron-runs").await;
    pruned_once_an_hour(&pruned);
    assert!(success(&pruned[0]), "{pruned:?}");
}

static TWO_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static TWO: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "two-pods",
    EVERY,
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(0),
    |_, _| {
        Box::pin(async {
            TWO_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(serialmint::cron::JobEnd::Finished)
        })
    },
)];

#[tokio::test]
async fn two_schedulers_on_one_database_run_each_slot_once() {
    let (test_database, client, _switcher) = setup().await;
    let first = Scheduler::on(&TWO, test_database.url());
    let second = Scheduler::on(&TWO, test_database.url());
    until_finished(&client, "two-pods", 15).await;
    first.stop().await;
    second.stop().await;

    let runs = runs(&client, "two-pods").await;
    assert!(runs.len() >= 15, "{runs:?}");
    assert_eq!(TWO_CALLS.load(std::sync::atomic::Ordering::SeqCst), successes(&runs, 2));
    assert!(whole_slots_apart(&runs, EVERY), "{runs:?}");
    pruned_once_an_hour(&crate::runs(&client, "prune-cron-runs").await);
}

static LONG_RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LONG_MOST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LONG_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

const LONG_TAKES: std::time::Duration = std::time::Duration::from_millis(700);

const LONG_STEP_MIN: std::time::Duration = EVERY.checked_mul(3).unwrap();

const _: () = assert!(LONG_TAKES.as_micros() > LONG_STEP_MIN.as_micros());

static LONG: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "outlasts-its-interval",
    EVERY,
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(0),
    |_, _| {
        Box::pin(async {
            LONG_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let running = LONG_RUNNING.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            LONG_MOST.fetch_max(running, std::sync::atomic::Ordering::SeqCst);
            tokio::time::sleep(LONG_TAKES).await;
            LONG_RUNNING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            Ok(serialmint::cron::JobEnd::Finished)
        })
    },
)];

#[tokio::test]
async fn a_run_that_outlasts_its_interval_skips_the_next_slots_and_never_overlaps() {
    let (test_database, client, _switcher) = setup().await;
    let first = Scheduler::on(&LONG, test_database.url());
    let second = Scheduler::on(&LONG, test_database.url());
    until_finished(&client, "outlasts-its-interval", 4).await;
    first.stop().await;
    second.stop().await;

    let runs = runs(&client, "outlasts-its-interval").await;
    assert_eq!(LONG_CALLS.load(std::sync::atomic::Ordering::SeqCst), successes(&runs, 2));
    assert_eq!(LONG_MOST.load(std::sync::atomic::Ordering::SeqCst), 1);
    let step_min = microseconds(LONG_STEP_MIN);
    assert!(steps(&runs).iter().all(|step| *step >= step_min), "{runs:?}");
    for pair in runs.windows(2) {
        assert!(pair[1].started_at >= pair[0].finished_at.unwrap(), "{pair:?}");
    }
}

static FAILING_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static FAILING: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "fails-then-panics",
    EVERY,
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(0),
    |_, _| {
        Box::pin(async {
            match FAILING_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => Err("the partner refused".into()),
                1 => panic!("a bug in the job"),
                _ => Ok(serialmint::cron::JobEnd::Finished),
            }
        })
    },
)];

#[tokio::test]
async fn a_job_that_returns_an_error_or_panics_is_a_failure_and_the_next_slot_runs() {
    let (test_database, client, _switcher) = setup().await;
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
    assert!(whole_slots_apart(&runs[..3], EVERY), "{runs:?}");
}

static OVER_BUDGET_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static OVER_BUDGET_FIRST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static OVER_BUDGET_SECOND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static OVER_BUDGET: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "past-its-budget",
    EVERY,
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(1),
    |context, _| {
        Box::pin(async move {
            let call = OVER_BUDGET_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            context
                .database
                .read(async |_| {
                    OVER_BUDGET_FIRST.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                })
                .await?;
            if call == 0 {
                context
                    .database
                    .read(async |_| {
                        OVER_BUDGET_SECOND.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Ok(())
                    })
                    .await?;
            }
            Ok(serialmint::cron::JobEnd::Finished)
        })
    },
)];

#[tokio::test]
async fn a_job_past_its_transaction_budget_is_a_failure_and_the_next_slot_runs() {
    let (test_database, client, _switcher) = setup().await;
    let scheduler = Scheduler::on(&OVER_BUDGET, test_database.url());
    until_finished(&client, "past-its-budget", 2).await;
    scheduler.stop().await;

    let runs = runs(&client, "past-its-budget").await;
    let ends: Vec<_> =
        runs.iter().map(|run| (run.outcome.as_deref(), run.error.as_deref())).collect();
    assert_eq!(
        ends[..2],
        [
            (Some("failure"), Some("panicked: transaction 2 of a budget of 1")),
            (Some("success"), None),
        ],
    );
    assert!(OVER_BUDGET_FIRST.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    assert_eq!(OVER_BUDGET_SECOND.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[derive(Debug)]
struct PanicsInWords;

impl std::fmt::Display for PanicsInWords {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        panic!("a bug in the error's words")
    }
}

impl std::error::Error for PanicsInWords {}

static BESIDE_DROPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct PanicsAsDropped;

impl Drop for PanicsAsDropped {
    fn drop(&mut self) {
        BESIDE_DROPPED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        panic!("a bug in the job's drop");
    }
}

const BESIDE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

static BESIDE_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static BESIDE: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "panics-beside-its-poll",
    EVERY,
    BESIDE_TIMEOUT,
    false,
    database::Budget::of(0),
    |_, _| {
        let job: serialmint::cron::JobFuture =
            match BESIDE_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => panic!("a bug in the job's call"),
                1 => Box::pin(async { Err(Box::new(PanicsInWords).into()) }),
                2 => Box::pin(async {
                    let _dropped = PanicsAsDropped;
                    std::future::pending::<()>().await;
                    Ok(serialmint::cron::JobEnd::Finished)
                }),
                _ => Box::pin(async { Ok(serialmint::cron::JobEnd::Finished) }),
            };
        job
    },
)];

#[tokio::test]
async fn a_job_that_panics_beside_its_poll_is_a_failure_and_the_scheduler_runs_on() {
    let (test_database, client, _switcher) = setup().await;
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
            (Some("failure"), Some("timed out after 5s")),
            (Some("success"), None),
        ],
    );
    assert_eq!(BESIDE_DROPPED.load(std::sync::atomic::Ordering::SeqCst), 1);
}

static HUNG_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static HUNG_DROPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Dropped;

impl Drop for Dropped {
    fn drop(&mut self) {
        HUNG_DROPPED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

const HUNG_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(300);

static HUNG: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "hangs-past-its-timeout",
    std::time::Duration::from_millis(500),
    HUNG_TIMEOUT,
    false,
    database::Budget::of(0),
    |_, _| {
        HUNG_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dropped = Dropped;
        Box::pin(async move {
            let _dropped = dropped;
            std::future::pending::<()>().await;
            Ok(serialmint::cron::JobEnd::Finished)
        })
    },
)];

struct PanicsPastTheCatch;

impl Drop for PanicsPastTheCatch {
    fn drop(&mut self) {
        panic!("a bug past the catch");
    }
}

static PAST_THE_CATCH: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "panics-past-the-catch",
    EVERY,
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(0),
    |_, _| {
        let job: serialmint::cron::JobFuture = Box::pin(async {
            std::panic::panic_any(PanicsPastTheCatch);
            #[expect(unreachable_code, reason = "the job's type, after the panic")]
            Ok(serialmint::cron::JobEnd::Finished)
        });
        job
    },
)];

#[tokio::test]
async fn a_cron_s_task_that_fails_ends_the_others_and_fails_the_scheduler() {
    let (test_database, client, _switcher) = setup().await;
    let mut scheduler = Scheduler::on(&PAST_THE_CATCH, test_database.url());
    let failure = tokio::time::timeout(WAIT_MAX, scheduler.tasks.failure()).await.unwrap();
    scheduler.stop().await;

    assert_eq!(failure.to_string(), "crons: panics-past-the-catch panicked");
    pruned_once_an_hour(&runs(&client, "prune-cron-runs").await);
}

static LATE_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

static LATE: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "claimed-past-its-timeout",
    std::time::Duration::from_hours(1),
    std::time::Duration::from_millis(100),
    false,
    database::Budget::of(0),
    |_, _| {
        LATE_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async { Ok(serialmint::cron::JobEnd::Finished) })
    },
)];

#[tokio::test]
async fn a_claim_answered_past_the_timeout_calls_no_job() {
    let (test_database, client, _switcher) = setup().await;
    client.batch_execute("BEGIN; LOCK TABLE cron_runs IN EXCLUSIVE MODE").await.unwrap();
    let scheduler = Scheduler::on(&LATE, test_database.url());
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    client.batch_execute("COMMIT").await.unwrap();
    let runs = until_finished(&client, "claimed-past-its-timeout", 1).await;
    scheduler.stop().await;

    assert_eq!(runs.len(), 1, "{runs:?}");
    let ended = (runs[0].outcome.as_deref(), runs[0].error.as_deref());
    assert_eq!(ended, (Some("failure"), Some("timed out after 100ms")));
    assert_eq!(LATE_CALLS.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_job_past_its_timeout_is_dropped_and_its_run_is_a_failure() {
    let (test_database, client, _switcher) = setup().await;
    let scheduler = Scheduler::on(&HUNG, test_database.url());
    let dropped = || HUNG_DROPPED.load(std::sync::atomic::Ordering::SeqCst);
    until(&client, "hangs-past-its-timeout", |runs| {
        dropped() >= 2 && runs.iter().filter(|run| run.finished_at.is_some()).count() >= 2
    })
    .await;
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
        assert!(
            took < microseconds(HUNG_TIMEOUT + std::time::Duration::from_millis(200)),
            "{run:?}"
        );
    }
    assert_eq!(dropped(), HUNG_CALLS.load(std::sync::atomic::Ordering::SeqCst));
    assert!(dropped() <= runs.len(), "{runs:?}");
}

static STOPPING_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static STOPPING_IGNORED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static STOPPING: [serialmint::cron::Cron; 3] = [
    serialmint::cron::Cron::new(
        "sees-the-stop",
        std::time::Duration::from_hours(1),
        std::time::Duration::from_mins(1),
        false,
        database::Budget::of(0),
        |_, stop| {
            Box::pin(async move {
                stop.closed().await;
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                Ok(serialmint::cron::JobEnd::Interrupted)
            })
        },
    ),
    serialmint::cron::Cron::new(
        "ignores-the-stop",
        std::time::Duration::from_hours(1),
        std::time::Duration::from_mins(1),
        false,
        database::Budget::of(0),
        |_, _| {
            Box::pin(async {
                STOPPING_IGNORED.store(true, std::sync::atomic::Ordering::SeqCst);
                std::future::pending::<()>().await;
                Ok(serialmint::cron::JobEnd::Finished)
            })
        },
    ),
    serialmint::cron::Cron::new(
        "would-start",
        std::time::Duration::from_millis(100),
        std::time::Duration::from_secs(5),
        false,
        database::Budget::of(0),
        |_, _| {
            Box::pin(async {
                STOPPING_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(serialmint::cron::JobEnd::Finished)
            })
        },
    ),
];

#[tokio::test]
async fn at_the_stop_no_run_starts_and_a_job_cut_short_is_interrupted() {
    let (test_database, client, _switcher) = setup().await;
    let scheduler = Scheduler::on(&STOPPING, test_database.url());
    until_finished(&client, "would-start", 3).await;
    for key in ["sees-the-stop", "ignores-the-stop"] {
        until(&client, key, |runs| matches!(runs, [run] if run.finished_at.is_none())).await;
    }
    tokio::time::timeout(WAIT_MAX, async {
        while !STOPPING_IGNORED.load(std::sync::atomic::Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let calls = STOPPING_CALLS.load(std::sync::atomic::Ordering::SeqCst);
    let stopped = tokio::time::Instant::now();
    scheduler.stop().await;
    let took = stopped.elapsed();

    assert!(took >= serialmint::cron::STOP_WAIT, "{took:?}");
    assert!(took < serialmint::cron::FINISHED_WITHIN, "{took:?}");
    assert_eq!(STOPPING_CALLS.load(std::sync::atomic::Ordering::SeqCst), calls);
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

static DRAINING_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

static DRAINING: [serialmint::cron::Cron; 2] = [
    serialmint::cron::Cron::new(
        "runs-through-the-drain",
        std::time::Duration::from_hours(1),
        std::time::Duration::from_mins(1),
        false,
        database::Budget::of(0),
        |_, stop| {
            Box::pin(async move {
                stop.closed().await;
                Ok(serialmint::cron::JobEnd::Interrupted)
            })
        },
    ),
    serialmint::cron::Cron::new(
        "would-claim",
        std::time::Duration::from_millis(100),
        std::time::Duration::from_secs(5),
        false,
        database::Budget::of(0),
        |_, _| {
            Box::pin(async {
                DRAINING_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(serialmint::cron::JobEnd::Finished)
            })
        },
    ),
];

#[tokio::test]
async fn in_the_drain_no_run_starts_and_a_job_that_runs_runs_on() {
    let (test_database, client, _switcher) = setup().await;
    let mut scheduler = Scheduler::on(&DRAINING, test_database.url());
    until_finished(&client, "would-claim", 3).await;
    until(
        &client,
        "runs-through-the-drain",
        |runs| matches!(runs, [run] if run.finished_at.is_none()),
    )
    .await;
    drop(scheduler.drain.take());
    let calls = DRAINING_CALLS.load(std::sync::atomic::Ordering::SeqCst);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    assert_eq!(DRAINING_CALLS.load(std::sync::atomic::Ordering::SeqCst), calls);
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

static QUEUED: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "queued-behind-the-prune",
    EVERY,
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(0),
    |_, _| Box::pin(async { Ok(serialmint::cron::JobEnd::Finished) }),
)];

#[tokio::test]
async fn at_the_stop_a_write_that_still_waits_is_dropped_in_time() {
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url: database_runtime::Url =
        format!("postgres://cron@{}/cron", silent.local_addr().unwrap()).parse().unwrap();
    let (database, _close) = database_runtime::Database::build(
        &url,
        database_runtime::PoolOptions::new(
            "test",
            std::num::NonZeroU16::new(4).unwrap(),
            CONNECTION_WAIT_MAX,
        ),
    );
    let scheduler = Scheduler::start(&QUEUED, database);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let stopped = tokio::time::Instant::now();
    scheduler.stop().await;
    let took = stopped.elapsed();

    assert!(took >= serialmint::cron::WRITE_AFTER_STOP, "{took:?}");
    assert!(
        took < serialmint::cron::WRITE_AFTER_STOP + std::time::Duration::from_secs(1),
        "{took:?}"
    );
}

const HANGS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

const HANGS_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

static HANGS: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "killed-mid-run",
    HANGS_EVERY,
    HANGS_TIMEOUT,
    false,
    database::Budget::of(0),
    |_, _| {
        Box::pin(async {
            std::future::pending::<()>().await;
            Ok(serialmint::cron::JobEnd::Finished)
        })
    },
)];

static AFTER_KILL_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static AFTER_KILL: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "killed-mid-run",
    HANGS_EVERY,
    HANGS_TIMEOUT,
    false,
    database::Budget::of(0),
    |_, _| {
        Box::pin(async {
            AFTER_KILL_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(serialmint::cron::JobEnd::Finished)
        })
    },
)];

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
    let (test_database, client, _switcher) = setup().await;
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_whose_job_hangs", "--ignored", "--nocapture"])
        .env(CHILD_DATABASE_URL, test_database.url())
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let open = tokio::time::timeout(WAIT_MAX, async {
        loop {
            if let [run] = &runs(&client, "killed-mid-run").await[..] {
                return run.clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });
    let open = open.await.unwrap();
    child.start_kill().unwrap();
    child.wait().await.unwrap();
    assert_eq!(runs(&client, "killed-mid-run").await, std::slice::from_ref(&open));
    assert_eq!(open.finished_at, None);

    let started =
        time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(open.started_at) * 1_000);
    let overdue_at = started.unwrap() + HANGS_TIMEOUT + serialmint::cron::OVERDUE_AFTER;
    let almost = overdue_at - time::Duration::seconds(1);
    let almost_overdue = Scheduler::start(&AFTER_KILL, database_at(test_database.url(), almost));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    almost_overdue.stop().await;
    assert_eq!(runs(&client, "killed-mid-run").await, std::slice::from_ref(&open));
    assert_eq!(AFTER_KILL_CALLS.load(std::sync::atomic::Ordering::SeqCst), 0);

    #[expect(clippy::disallowed_methods, reason = "how far on a clock is, from the run's start")]
    let now = time::OffsetDateTime::now_utc();
    let past = overdue_at - now + HANGS_EVERY;
    let after = Scheduler::start(&AFTER_KILL, database_ahead(test_database.url(), past));
    let runs = until_finished(&client, "killed-mid-run", 2).await;
    after.stop().await;

    let closed = &runs[0];
    assert_eq!((closed.slot, closed.started_at), (open.slot, open.started_at));
    assert_eq!((closed.outcome.as_deref(), closed.error.as_deref()), (Some("abandoned"), None));
    let next = runs.last().unwrap();
    assert!(next.slot > closed.slot && success(next), "{runs:?}");
    assert!(AFTER_KILL_CALLS.load(std::sync::atomic::Ordering::SeqCst) >= 1);
}

static RETRIES: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "retries",
    std::time::Duration::from_secs(30),
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(0),
    |_, _| Box::pin(async { Ok(serialmint::cron::JobEnd::Finished) }),
)];

#[tokio::test]
async fn a_claim_that_fails_is_tried_again_after_a_pause() {
    let (test_database, client, _switcher) = setup().await;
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

    let now = || {
        #[expect(clippy::disallowed_methods, reason = "when the claim was blocked, by the wall")]
        time::OffsetDateTime::now_utc()
    };
    let blocked = || async {
        let row = client
            .query_one(
                "WITH held AS (
                   SELECT transactionid
                   FROM pg_locks
                   WHERE pid = pg_backend_pid()
                     AND locktype = 'transactionid'
                     AND granted
                 )
                 SELECT
                   EXISTS (SELECT 1 FROM held),
                   EXISTS (
                     SELECT 1
                     FROM held
                     JOIN pg_locks AS waiting
                       ON waiting.locktype = 'transactionid'
                      AND waiting.transactionid = held.transactionid
                      AND NOT waiting.granted
                   )",
                &[],
            )
            .await
            .unwrap();
        let (holding, waiting): (bool, bool) = (row.get(0), row.get(1));
        assert!(holding, "the test transaction still holds its transactionid lock");
        waiting
    };
    let scheduler = Scheduler::on(&RETRIES, test_database.url());
    let first_blocked_at = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let at = now();
            if blocked().await {
                return at;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the claim blocked on the held lock");
    let blocked_at = tokio::time::timeout(WAIT_MAX, async {
        let mut last = first_blocked_at;
        loop {
            let at = now();
            if blocked().await {
                last = at;
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            } else {
                return last;
            }
        }
    })
    .await
    .expect("the blocked claim cleared on lock_timeout");
    client.batch_execute("ROLLBACK").await.unwrap();
    let runs = until_finished(&client, "retries", 2).await;
    scheduler.stop().await;

    assert_eq!(runs[0].outcome.as_deref(), Some("abandoned"), "{runs:?}");
    assert!(success(&runs[1]), "{runs:?}");
    let blocked_at =
        i64::try_from((blocked_at - time::OffsetDateTime::UNIX_EPOCH).whole_microseconds())
            .unwrap();
    let after = runs[1].started_at - blocked_at;
    assert!(
        (microseconds(std::time::Duration::from_millis(4_900))..microseconds(WAIT_MAX))
            .contains(&after),
        "{after}us"
    );
}

static OLD: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "long-ago",
    EVERY,
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(0),
    |_, _| Box::pin(async { Ok(serialmint::cron::JobEnd::Finished) }),
)];

static RECENT: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "not-so-long-ago",
    EVERY,
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(0),
    |_, _| Box::pin(async { Ok(serialmint::cron::JobEnd::Finished) }),
)];

#[tokio::test]
async fn prune_cron_runs_deletes_the_runs_that_finished_30_days_ago_and_no_later_one() {
    let (test_database, client, _switcher) = setup().await;
    let on_day = |day| database_ahead(test_database.url(), time::Duration::days(day));
    let first = Scheduler::start(&OLD, on_day(0));
    until_finished(&client, "long-ago", 2).await;
    first.stop().await;
    let later = Scheduler::start(&RECENT, on_day(25));
    until_finished(&client, "not-so-long-ago", 2).await;
    later.stop().await;
    let recent = runs(&client, "not-so-long-ago").await;

    let last = Scheduler::start(&[], on_day(31));
    let day_after =
        recent.last().unwrap().started_at + microseconds(std::time::Duration::from_hours(24));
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
    let (test_database, client, _switcher) = setup().await;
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
async fn expire_quotes_deletes_the_unpaid_quotes_past_their_life_and_no_other() {
    let (test_database, client, _switcher) = setup().await;
    let at = |minutes| database_ahead(test_database.url(), time::Duration::minutes(minutes));
    let mut quoted = Vec::new();
    for minutes in [0, 15, 45] {
        let pool = at(minutes).pool();
        let unit = database::queries::keysets::MintUnit::Sat;
        let outcome = database::within(
            database::Budget::of(1),
            features::mint::quote(&pool, unit, 21, None, None),
        )
        .await
        .unwrap();
        let features::mint::QuoteOutcome::Quoted { quote_id, .. } = outcome else {
            panic!("{outcome:?}")
        };
        quoted.push(quote_id);
    }

    let settle_context = serialmint::cron::Context {
        database: at(50),
        lightning: std::sync::Arc::new(serialmint::lightning::FakeLightning::new()),
        mint_keys: std::sync::Arc::new(
            features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
        ),
        paying_account: None,
        mint_limits: features::mint::MintLimits::DEFAULT,
    };
    let serialmint::crons::MintInvoicesSettled::Reconciled(synced) = database::within(
        database::Budget::of(2),
        serialmint::crons::settle_mint_invoices_once(&settle_context),
    )
    .await
    .unwrap() else {
        panic!("expected a reconcile");
    };
    assert_eq!((synced.credited, synced.unmatched, synced.cursor), (0, 0, None));

    let scheduler = Scheduler::start(serialmint::crons::CRONS, at(50));
    until_finished(&client, "expire-quotes", 1).await;
    scheduler.stop().await;

    let pool = at(50).pool();
    let mut left = Vec::new();
    for quote_id in quoted {
        let found =
            database::within(database::Budget::of(1), features::mint::find_quote(&pool, quote_id))
                .await
                .unwrap();
        left.push(matches!(found, features::mint::FindQuoteOutcome::Found(_)));
    }
    assert_eq!(left, [false, false, true]);
    let expired = runs(&client, "expire-quotes").await;
    assert!(expired.iter().all(success), "{expired:?}");
}

static SWITCHED_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static SWITCHED: [serialmint::cron::Cron; 2] = [
    serialmint::cron::Cron::new(
        "switched-off",
        EVERY,
        std::time::Duration::from_secs(5),
        false,
        database::Budget::of(0),
        |_, _| {
            Box::pin(async {
                SWITCHED_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(serialmint::cron::JobEnd::Finished)
            })
        },
    ),
    serialmint::cron::Cron::new(
        "left-on",
        EVERY,
        std::time::Duration::from_secs(5),
        false,
        database::Budget::of(0),
        |_, _| Box::pin(async { Ok(serialmint::cron::JobEnd::Finished) }),
    ),
];

#[tokio::test]
async fn a_cron_switched_off_claims_no_slot_and_runs_again_once_switched_on() {
    let (test_database, client, switcher) = setup().await;
    switcher.switch("switched-off", false).await.unwrap();
    let scheduler = Scheduler::on(&SWITCHED, test_database.url());
    until_finished(&client, "left-on", 4).await;

    assert_eq!(SWITCHED_CALLS.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(runs(&client, "switched-off").await, []);
    switcher.switch("switched-off", true).await.unwrap();
    until_finished(&client, "switched-off", 2).await;
    scheduler.stop().await;

    let runs = runs(&client, "switched-off").await;
    assert_eq!(SWITCHED_CALLS.load(std::sync::atomic::Ordering::SeqCst), successes(&runs, 1));
}

static IN_FLIGHT_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static IN_FLIGHT_RELEASED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static IN_FLIGHT: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "in-flight",
    EVERY,
    std::time::Duration::from_secs(5),
    false,
    database::Budget::of(0),
    |_, _| {
        Box::pin(async {
            IN_FLIGHT_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            while !IN_FLIGHT_RELEASED.load(std::sync::atomic::Ordering::SeqCst) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            Ok(serialmint::cron::JobEnd::Finished)
        })
    },
)];

#[tokio::test]
async fn a_run_in_flight_as_its_cron_is_switched_off_finishes_and_no_slot_after_runs() {
    let (test_database, client, switcher) = setup().await;
    let scheduler = Scheduler::on(&IN_FLIGHT, test_database.url());
    until(&client, "in-flight", |runs| matches!(runs, [run] if run.finished_at.is_none())).await;

    switcher.switch("in-flight", false).await.unwrap();
    IN_FLIGHT_RELEASED.store(true, std::sync::atomic::Ordering::SeqCst);
    until_finished(&client, "in-flight", 1).await;
    tokio::time::sleep(EVERY * 4).await;
    scheduler.stop().await;

    let runs = runs(&client, "in-flight").await;
    assert!(matches!(&runs[..], [run] if success(run)), "{runs:?}");
    assert_eq!(IN_FLIGHT_CALLS.load(std::sync::atomic::Ordering::SeqCst), 1);
}

static UNSWITCHED_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static UNSWITCHED: [serialmint::cron::Cron; 2] = [
    serialmint::cron::Cron::new(
        "never-switched",
        EVERY,
        std::time::Duration::from_secs(5),
        true,
        database::Budget::of(0),
        |_, _| {
            Box::pin(async {
                UNSWITCHED_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(serialmint::cron::JobEnd::Finished)
            })
        },
    ),
    serialmint::cron::Cron::new(
        "beside-the-unswitched",
        EVERY,
        std::time::Duration::from_secs(5),
        true,
        database::Budget::of(0),
        |_, _| Box::pin(async { Ok(serialmint::cron::JobEnd::Finished) }),
    ),
];

#[tokio::test]
async fn a_cron_no_admin_switched_runs_by_default_and_its_claims_write_no_switch() {
    let (test_database, client, _switcher) = setup().await;
    let scheduler = Scheduler::on(&UNSWITCHED, test_database.url());
    until_finished(&client, "never-switched", 2).await;
    until_finished(&client, "beside-the-unswitched", 2).await;
    scheduler.stop().await;

    let runs = runs(&client, "never-switched").await;
    let completed = successes(&runs, 1);
    assert!(completed >= 2, "{runs:?}");
    assert_eq!(UNSWITCHED_CALLS.load(std::sync::atomic::Ordering::SeqCst), completed);
    let rows = client.query("SELECT FROM crons WHERE key = 'never-switched'", &[]).await.unwrap();
    assert_eq!(rows.len(), 0);
}

static DEFAULT_ON_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static DEFAULT_ON: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
    "default-on",
    EVERY,
    std::time::Duration::from_secs(5),
    true,
    database::Budget::of(0),
    |_, _| {
        Box::pin(async {
            DEFAULT_ON_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(serialmint::cron::JobEnd::Finished)
        })
    },
)];

#[tokio::test]
async fn a_default_on_cron_runs_with_zero_rows_in_crons_until_switched_off() {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("SET default_transaction_isolation = 'read committed'").await.unwrap();
    let rows = client.query("SELECT FROM crons", &[]).await.unwrap();
    assert_eq!(rows.len(), 0);

    let scheduler = Scheduler::on(&DEFAULT_ON, test_database.url());
    until_finished(&client, "default-on", 2).await;
    until_finished(&client, "prune-cron-runs", 1).await;
    let rows = client.query("SELECT FROM crons", &[]).await.unwrap();
    assert_eq!(rows.len(), 0);

    let switcher = database::testing::Switcher::new(test_database.url()).await.unwrap();
    switcher.switch("default-on", false).await.unwrap();
    let count_after_off = until_finished(&client, "default-on", 2).await.len();
    tokio::time::sleep(EVERY * 3).await;
    scheduler.stop().await;

    let final_runs = runs(&client, "default-on").await;
    assert!(final_runs.len() <= count_after_off + 1, "{final_runs:?}");
    assert!(DEFAULT_ON_CALLS.load(std::sync::atomic::Ordering::SeqCst) >= 2);
}
