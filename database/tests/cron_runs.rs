use std::{
    num::{NonZeroU16, NonZeroUsize},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use database::{
    Database, Error, WaitTimeout,
    queries::cron_runs::{
        self, Claim, Claimed, CronError, ERROR_SIZE_MAX, Ended, INTERVAL_MAX, Interval,
        KEY_SIZE_MAX, Key, OVERDUE_AFTER, Outcome, TIMEOUT_MAX, Timeout,
    },
    testing::TestDatabase,
};
use proptest::{
    prelude::*,
    test_runner::{Config, TestRunner},
};
use time::OffsetDateTime;
use tokio::runtime::Runtime;
use tokio_postgres::{Client, NoTls, error::SqlState};

const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

const KEY: Key = Key::new("a-cron");
const OTHER: Key = Key::new("another-cron");

const EVERY: Interval = Interval::new(Duration::from_secs(60));

const TIMEOUT: Timeout = Timeout::new(Duration::from_secs(60));

fn at(seconds: i64) -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1_762_599_960 + seconds)
}

struct Setup {
    _test_database: TestDatabase,
    database: Database,
    seconds: Arc<AtomicI64>,
    client: Client,
}

impl Setup {
    async fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let test_database = database::testing::test_database().await;
        let seconds = Arc::new(AtomicI64::new(0));
        let read = Arc::clone(&seconds);
        let clock = Arc::new(move || at(read.load(Ordering::SeqCst)));
        let connections = NonZeroUsize::MIN;
        let database = Database::build_with_clock(
            test_database.url(),
            connections,
            CONNECTION_WAIT_MAX,
            clock,
        );
        let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await?;
        tokio::spawn(connection);
        Ok(Self { _test_database: test_database, database: database?, seconds, client })
    }

    fn at(&self, seconds: i64) {
        self.seconds.store(seconds, Ordering::SeqCst);
    }

    async fn claim(&self, key: Key) -> Result<Claim, Error> {
        self.claim_for(key, TIMEOUT).await
    }

    async fn claim_for(&self, key: Key, timeout: Timeout) -> Result<Claim, Error> {
        let claim = self
            .database
            .write(async |connection| cron_runs::claim(connection, key, EVERY, timeout).await);
        claim.await
    }

    async fn claimed(&self, key: Key) -> Result<Option<Claimed>, Error> {
        Ok(self.claim(key).await?.run)
    }

    async fn finish(&self, run: &Claimed, ended: Ended) -> Result<bool, Error> {
        let finish = self
            .database
            .write(async |connection| cron_runs::finish(connection, run, &ended).await);
        finish.await
    }

    async fn abandon_all_overdue(&self, batch: NonZeroU16) -> Result<usize, Error> {
        let abandon = self
            .database
            .write(async |connection| cron_runs::abandon_all_overdue(connection, batch).await);
        abandon.await
    }

    async fn runs(&self) -> Result<Vec<Row>, tokio_postgres::Error> {
        let rows = self
            .client
            .query(
                "SELECT key, (EXTRACT(EPOCH FROM slot) * 1000000)::bigint,
                   (EXTRACT(EPOCH FROM started_at) * 1000000)::bigint,
                   (EXTRACT(EPOCH FROM deadline) * 1000000)::bigint,
                   (EXTRACT(EPOCH FROM finished_at) * 1000000)::bigint, outcome::text, error::text
                 FROM cron_runs ORDER BY key, slot",
                &[],
            )
            .await?;
        let row = |row: &tokio_postgres::Row| Row {
            key: row.get(0),
            slot: row.get(1),
            started_at: row.get(2),
            deadline: row.get(3),
            finished_at: row.get(4),
            outcome: row.get(5),
            error: row.get(6),
        };
        Ok(rows.iter().map(row).collect())
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    key: String,
    slot: i64,
    started_at: i64,
    deadline: i64,
    finished_at: Option<i64>,
    outcome: Option<String>,
    error: Option<String>,
}

fn micros_at(seconds: i64) -> i64 {
    (1_762_599_960 + seconds) * 1_000_000
}

fn open(key: Key, slot: i64, started: i64) -> Row {
    let started_at = micros_at(started);
    Row {
        key: key.get().to_owned(),
        slot: micros_at(slot),
        started_at,
        deadline: started_at + i64::try_from(TIMEOUT.get().as_micros()).unwrap_or(i64::MAX),
        finished_at: None,
        outcome: None,
        error: None,
    }
}

fn finished(run: Row, finished: i64, outcome: Outcome, error: Option<&str>) -> Row {
    let (outcome, error) = (Some(outcome.label().to_owned()), error.map(str::to_owned));
    Row { finished_at: Some(micros_at(finished)), outcome, error, ..run }
}

#[tokio::test]
async fn a_slot_is_claimed_once_and_none_while_its_key_has_a_run_open() {
    let setup = Setup::new().await.unwrap();

    setup.at(5);
    let claim = setup.claim(KEY).await.unwrap();
    assert_eq!((claim.now, claim.slot, claim.abandoned), (at(5), at(0), false));
    let first = claim.run.unwrap();
    assert_eq!(setup.claim(KEY).await.unwrap().run, None);
    setup.at(65);
    let next = setup.claim(KEY).await.unwrap();
    assert_eq!((next.slot, next.run), (at(60), None));
    assert_eq!(setup.claim(OTHER).await.unwrap().slot, at(60));
    assert_eq!(setup.runs().await.unwrap(), [open(KEY, 0, 5), open(OTHER, 60, 65)]);

    setup.at(70);
    assert!(setup.finish(&first, Ended::Success).await.unwrap());
    setup.at(6);
    assert_eq!(setup.claim(KEY).await.unwrap().run, None);
    setup.at(70);
    let next = setup.claim(KEY).await.unwrap();
    assert_eq!(next.slot, at(60));
    assert!(next.run.is_some());
    let first = finished(open(KEY, 0, 5), 70, Outcome::Success, None);
    assert_eq!(setup.runs().await.unwrap(), [first, open(KEY, 60, 70), open(OTHER, 60, 65)]);
}

#[tokio::test]
async fn a_finish_ends_an_open_run_once_as_it_ended() {
    let setup = Setup::new().await.unwrap();
    let ends = [
        (Ended::Success, Outcome::Success, None),
        (Ended::Failure(CronError::cut("refused")), Outcome::Failure, Some("refused")),
        (Ended::Interrupted, Outcome::Interrupted, None),
    ];

    let (mut runs, mut expected) = (Vec::new(), Vec::new());
    for (slot, (ended, outcome, error)) in (0..).step_by(60).zip(ends) {
        setup.at(slot);
        let run = setup.claimed(KEY).await.unwrap().unwrap();
        setup.at(slot + 1);
        assert!(setup.finish(&run, ended).await.unwrap());
        runs.push(run);
        expected.push(finished(open(KEY, slot, slot), slot + 1, outcome, error));
    }
    assert_eq!(setup.runs().await.unwrap(), expected);

    setup.at(200);
    for run in &runs {
        assert!(!setup.finish(run, Ended::Failure(CronError::cut("late"))).await.unwrap());
    }
    assert_eq!(setup.runs().await.unwrap(), expected);
}

#[tokio::test]
async fn the_longest_timeout_s_deadline_is_one_that_the_table_takes() {
    let setup = Setup::new().await.unwrap();

    setup.at(5);
    let claim = setup.claim_for(KEY, Timeout::new(TIMEOUT_MAX)).await.unwrap();
    assert!(claim.run.is_some());
    let day = i64::try_from(TIMEOUT_MAX.as_micros()).unwrap();
    let run = Row { deadline: micros_at(5) + day, ..open(KEY, 0, 5) };
    assert_eq!(setup.runs().await.unwrap(), [run]);
}

#[test]
fn a_run_is_overdue_a_minute_past_its_deadline() {
    assert_eq!(OVERDUE_AFTER, Duration::from_secs(60));
}

#[tokio::test]
async fn a_claim_closes_its_key_s_run_once_it_is_a_minute_past_its_deadline() {
    let setup = Setup::new().await.unwrap();
    setup.at(5);
    let run = setup.claimed(KEY).await.unwrap().unwrap();
    let _other = setup.claimed(OTHER).await.unwrap().unwrap();
    let overdue_at = 5 + 60 + 60;

    setup.at(overdue_at);
    let claim = setup.claim(KEY).await.unwrap();
    assert_eq!((claim.abandoned, claim.run), (false, None));
    assert_eq!(setup.runs().await.unwrap(), [open(KEY, 0, 5), open(OTHER, 0, 5)]);

    setup.at(overdue_at + 1);
    let claim = setup.claim(KEY).await.unwrap();
    assert_eq!((claim.abandoned, claim.slot), (true, at(120)));
    assert!(claim.run.is_some());
    let abandoned = finished(open(KEY, 0, 5), overdue_at + 1, Outcome::Abandoned, None);
    let runs = [abandoned, open(KEY, 120, overdue_at + 1), open(OTHER, 0, 5)];
    assert_eq!(setup.runs().await.unwrap(), runs);

    setup.at(overdue_at + 5);
    assert!(!setup.finish(&run, Ended::Success).await.unwrap());
    assert_eq!(setup.runs().await.unwrap(), runs);
}

#[tokio::test]
async fn the_overdue_runs_of_any_key_are_closed_due_longest_ago_first_a_batch_at_most() {
    let setup = Setup::new().await.unwrap();
    let (third, finished_key) = (Key::new("third"), Key::new("finished"));
    setup.at(0);
    let done = setup.claimed(finished_key).await.unwrap().unwrap();
    setup.at(1);
    assert!(setup.finish(&done, Ended::Success).await.unwrap());
    setup.at(0);
    let _first = setup.claimed(KEY).await.unwrap().unwrap();
    setup.at(30);
    let _second = setup.claimed(OTHER).await.unwrap().unwrap();
    setup.at(100);
    let _third = setup.claimed(third).await.unwrap().unwrap();
    let done = finished(open(finished_key, 0, 0), 1, Outcome::Success, None);

    setup.at(151);
    assert_eq!(setup.abandon_all_overdue(NonZeroU16::MIN).await.unwrap(), 1);
    let first = finished(open(KEY, 0, 0), 151, Outcome::Abandoned, None);
    let runs = [first.clone(), open(OTHER, 0, 30), done.clone(), open(third, 60, 100)];
    assert_eq!(setup.runs().await.unwrap(), runs);

    setup.at(152);
    let ten = NonZeroU16::new(10).unwrap();
    assert_eq!(setup.abandon_all_overdue(ten).await.unwrap(), 1);
    assert_eq!(setup.abandon_all_overdue(ten).await.unwrap(), 0);
    let second = finished(open(OTHER, 0, 30), 152, Outcome::Abandoned, None);
    assert_eq!(setup.runs().await.unwrap(), [first, second, done, open(third, 60, 100)]);
}

#[tokio::test]
async fn a_prune_deletes_only_the_runs_that_finished_before_its_time() {
    let setup = Setup::new().await.unwrap();
    for (key, slot, end) in [(KEY, 0, 10), (OTHER, 0, 20), (KEY, 60, 70)] {
        setup.at(slot);
        let run = setup.claimed(key).await.unwrap().unwrap();
        setup.at(end);
        assert!(setup.finish(&run, Ended::Success).await.unwrap());
    }
    setup.at(0);
    let _open = setup.claimed(Key::new("open")).await.unwrap().unwrap();
    let runs = setup.runs().await.unwrap();

    setup.at(1_000);
    let prune = async |before, batch| {
        let (before, batch) = (at(before), NonZeroU16::new(batch).unwrap());
        let pruned = setup.database.write(async |connection| {
            cron_runs::prune_finished_before(connection, before, batch).await
        });
        pruned.await.unwrap()
    };
    assert_eq!(prune(10, 10).await, 0);
    assert_eq!(setup.runs().await.unwrap(), runs);
    assert_eq!(prune(21, 10).await, 2);
    assert_eq!(setup.runs().await.unwrap(), [runs[1].clone(), runs[3].clone()]);
    assert_eq!(prune(1_000, 10).await, 1);
    assert_eq!(setup.runs().await.unwrap(), [runs[3].clone()]);
}

#[tokio::test]
async fn a_prune_deletes_a_batch_of_the_oldest_at_most() {
    let setup = Setup::new().await.unwrap();
    for (key, slot, end) in [(KEY, 60, 70), (OTHER, 0, 80), (KEY, 120, 130)] {
        setup.at(slot);
        let run = setup.claimed(key).await.unwrap().unwrap();
        setup.at(end);
        assert!(setup.finish(&run, Ended::Success).await.unwrap());
    }
    let runs = setup.runs().await.unwrap();

    setup.at(1_000);
    let before = at(1_000);
    let batch = NonZeroU16::new(2).unwrap();
    let prune = async || {
        let pruned = setup.database.write(async |connection| {
            cron_runs::prune_finished_before(connection, before, batch).await
        });
        pruned.await.unwrap()
    };
    assert_eq!(prune().await, 2);
    let finished_last = runs.iter().find(|run| run.key == "a-cron" && run.slot == micros_at(120));
    assert_eq!(setup.runs().await.unwrap(), [finished_last.unwrap().clone()]);
    assert_eq!(prune().await, 1);
    assert_eq!(prune().await, 0);
    assert_eq!(setup.runs().await.unwrap(), []);
}

fn key() -> impl Strategy<Value = String> {
    let bytes = prop_oneof![
        4 => proptest::sample::select(b"az09-".to_vec()),
        1 => proptest::sample::select(b"AZ_ .`{/:".to_vec()),
    ];
    let short = proptest::collection::vec(bytes.clone(), 0..8);
    let long = proptest::collection::vec(prop_oneof![9 => Just(b'a'), 1 => bytes], 60..70);
    prop_oneof![short, long].prop_map(|bytes| bytes.into_iter().map(char::from).collect())
}

fn kind(key: &str) -> &'static str {
    if key.is_empty() {
        "empty"
    } else if key.len() > KEY_SIZE_MAX {
        "long"
    } else if key.starts_with('-') || key.ends_with('-') || key.contains("--") {
        "a dash out of place"
    } else if key
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        "words"
    } else {
        "another byte"
    }
}

#[test]
fn a_key_is_valid_exactly_when_the_table_takes_it() {
    let runtime = Runtime::new().unwrap();
    let setup = runtime.block_on(Setup::new()).unwrap();
    let isolation = "SET default_transaction_isolation = 'read committed'";
    runtime.block_on(setup.client.batch_execute(isolation)).unwrap();
    let insert = "INSERT INTO cron_runs (
                    key, interval_ms, slot, started_at, deadline, finished_at, outcome
                  ) VALUES ($1::text, 1000, to_timestamp($2), to_timestamp($2),
                            to_timestamp($2 + 1), to_timestamp($2), 'success')";

    let config = Config { cases: 512, failure_persistence: None, ..Config::default() };
    let mut runner = TestRunner::new(config);
    let seen = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let slot = std::cell::Cell::new(0.0_f64);
    runner
        .run(&key(), |key| {
            seen.borrow_mut().insert(kind(&key));
            slot.set(slot.get() + 1.0);
            let inserted = runtime.block_on(setup.client.execute(insert, &[&key, &slot.get()]));
            let taken = match inserted {
                Ok(_) => true,
                Err(error) if error.code() == Some(&SqlState::CHECK_VIOLATION) => false,
                Err(error) => return Err(TestCaseError::fail(error.to_string())),
            };
            prop_assert_eq!(Key::is_valid(&key), taken, "{:?}", key);
            Ok(())
        })
        .unwrap();

    let kinds = ["empty", "long", "a dash out of place", "words", "another byte"];
    assert_eq!(seen.into_inner(), kinds.into_iter().collect());
}

fn error() -> impl Strategy<Value = String> {
    let chars = proptest::sample::select(vec!['x', ' ', '\0', '\u{e9}', '\u{20ac}']);
    let short = proptest::collection::vec(chars.clone(), 0..8);
    let long = proptest::collection::vec(prop_oneof![9 => Just('x'), 1 => chars], 1000..1100);
    prop_oneof![short, long].prop_map(|chars| chars.into_iter().collect())
}

#[test]
fn a_cut_error_is_one_that_the_domain_takes_and_is_the_text_where_it_takes_that() {
    let runtime = Runtime::new().unwrap();
    let setup = runtime.block_on(Setup::new()).unwrap();
    let select = "SELECT $1::text::cron_error";
    let domain_takes = async |text: &str| match setup.client.query_one(select, &[&text]).await {
        Ok(_) => Ok(true),
        Err(error) => match error.code() {
            Some(&SqlState::CHECK_VIOLATION | &SqlState::CHARACTER_NOT_IN_REPERTOIRE) => Ok(false),
            _ => Err(error),
        },
    };

    let config = Config { cases: 512, failure_persistence: None, ..Config::default() };
    let mut runner = TestRunner::new(config);
    let (kept, changed) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    runner
        .run(&error(), |text| {
            let cut = CronError::cut(&text);
            let as_is = runtime
                .block_on(domain_takes(&text))
                .map_err(|error| TestCaseError::fail(error.to_string()))?;
            prop_assert!(runtime.block_on(domain_takes(&cut)).unwrap(), "{:?}", text);
            if as_is {
                kept.set(kept.get() + 1);
                prop_assert_eq!(&*cut, text.as_str());
            } else {
                changed.set(changed.get() + 1);
                prop_assert!(cut.len() <= ERROR_SIZE_MAX);
            }
            Ok(())
        })
        .unwrap();

    assert!(kept.get() > 0 && changed.get() > 0, "{} {}", kept.get(), changed.get());
}

#[test]
fn the_slot_of_a_time_is_the_one_that_the_table_takes() {
    let runtime = Runtime::new().unwrap();
    let setup = runtime.block_on(Setup::new()).unwrap();
    let isolation = "SET default_transaction_isolation = 'read committed'";
    runtime.block_on(setup.client.batch_execute(isolation)).unwrap();
    let insert = "INSERT INTO cron_runs (
                    key, interval_ms, slot, started_at, deadline, finished_at, outcome
                  ) SELECT 'a-cron', $1::int, slot, started_at, started_at + INTERVAL '1 second',
                      started_at, 'success'
                    FROM (
                      SELECT TIMESTAMPTZ 'epoch' + $2::bigint * INTERVAL '1 microsecond' AS slot,
                        TIMESTAMPTZ 'epoch' + $3::bigint * INTERVAL '1 microsecond' AS started_at
                    ) AS times";
    let takes = async |interval_ms: i32, slot: i64, started_at: i64| {
        let inserted = setup.client.execute(insert, &[&interval_ms, &slot, &started_at]).await;
        match inserted {
            Ok(_) => Ok(true),
            Err(error) if error.code() == Some(&SqlState::CHECK_VIOLATION) => Ok(false),
            Err(error) => Err(TestCaseError::fail(error.to_string())),
        }
    };
    let week_ms = i32::try_from(INTERVAL_MAX.as_millis()).unwrap();
    let intervals = prop_oneof![1..=1_000_i32, 1..=week_ms];
    let times = 0..4_000_000_000_000_000_i64;

    let config = Config { cases: 256, failure_persistence: None, ..Config::default() };
    let mut runner = TestRunner::new(config);
    runner
        .run(&(intervals, times), |(interval_ms, now)| {
            let milliseconds = u64::try_from(interval_ms).unwrap();
            let interval = Interval::new(Duration::from_millis(milliseconds));
            let at = OffsetDateTime::UNIX_EPOCH + time::Duration::microseconds(now);
            let slot = interval.slot_of(at) - OffsetDateTime::UNIX_EPOCH;
            let slot = i64::try_from(slot.whole_microseconds()).unwrap();
            let interval_micros = i64::from(interval_ms) * 1_000;
            prop_assert!(!runtime.block_on(takes(interval_ms, slot - interval_micros, now))?);
            prop_assert!(!runtime.block_on(takes(interval_ms, slot + 1, now))?);
            prop_assert!(
                runtime.block_on(takes(interval_ms, slot, now))?,
                "{} {}",
                interval_ms,
                now
            );
            runtime.block_on(setup.client.execute("DELETE FROM cron_runs", &[])).unwrap();
            Ok(())
        })
        .unwrap();
}
