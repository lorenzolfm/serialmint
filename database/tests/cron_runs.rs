#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use proptest::strategy::Strategy as _;
const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

const KEY: database::queries::cron_runs::Key = database::queries::cron_runs::Key::new("a-cron");
const OTHER: database::queries::cron_runs::Key =
    database::queries::cron_runs::Key::new("another-cron");

const EVERY: database::queries::cron_runs::Interval =
    database::queries::cron_runs::Interval::new(std::time::Duration::from_secs(60));

const TIMEOUT: database::queries::cron_runs::Timeout =
    database::queries::cron_runs::Timeout::new(std::time::Duration::from_secs(60));

fn at(seconds: i64) -> time::OffsetDateTime {
    time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1_762_599_960 + seconds)
}

struct Setup {
    _test_database: database::testing::TestDatabase,
    database: database_runtime::Database,
    seconds: std::sync::Arc<std::sync::atomic::AtomicI64>,
    client: tokio_postgres::Client,
}

impl Setup {
    async fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let test_database = database::testing::test_database().await;
        let seconds = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0));
        let read = std::sync::Arc::clone(&seconds);
        let clock = std::sync::Arc::new(move || at(read.load(std::sync::atomic::Ordering::SeqCst)));
        let connections = std::num::NonZeroU16::MIN;
        let (database, _close) = database_runtime::Database::build_with_clock(
            test_database.database_url(),
            database_runtime::PoolOptions::new("test", connections, CONNECTION_WAIT_MAX),
            clock,
            database::Budgeting::WhenScoped,
        );
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await?;
        tokio::spawn(connection);
        let switcher = database::testing::Switcher::new(test_database.url()).await?;
        switcher.on(&["a-cron", "another-cron", "third", "finished", "open"]).await?;
        Ok(Self { _test_database: test_database, database, seconds, client })
    }

    fn at(&self, seconds: i64) {
        self.seconds.store(seconds, std::sync::atomic::Ordering::SeqCst);
    }

    async fn claim(
        &self,
        key: database::queries::cron_runs::Key,
    ) -> Result<database::queries::cron_runs::Claim, database::Error> {
        self.claim_for(key, TIMEOUT).await
    }

    async fn claim_for(
        &self,
        key: database::queries::cron_runs::Key,
        timeout: database::queries::cron_runs::Timeout,
    ) -> Result<database::queries::cron_runs::Claim, database::Error> {
        let claim = self.database.write(async |connection| {
            database::queries::cron_runs::claim(connection, key, EVERY, timeout, false).await
        });
        claim.await
    }

    async fn claimed(
        &self,
        key: database::queries::cron_runs::Key,
    ) -> Result<Option<database::queries::cron_runs::Claimed>, database::Error> {
        match self.claim(key).await?.run {
            database::queries::cron_runs::SlotRun::Claimed(run) => Ok(Some(run)),
            database::queries::cron_runs::SlotRun::Taken => Ok(None),
            database::queries::cron_runs::SlotRun::SwitchedOff => {
                unreachable!("{}: every cron here is switched on", key.get())
            },
        }
    }

    async fn finish(
        &self,
        run: &database::queries::cron_runs::Claimed,
        ended: database::queries::cron_runs::Ended,
    ) -> Result<bool, database::Error> {
        let finish = self.database.write(async |connection| {
            database::queries::cron_runs::finish(connection, run, &ended).await
        });
        finish.await
    }

    async fn abandon_all_overdue(
        &self,
        batch: std::num::NonZeroU16,
    ) -> Result<Vec<String>, database::Error> {
        let abandon = self.database.write(async |connection| {
            database::queries::cron_runs::abandon_all_overdue(connection, batch).await
        });
        let abandoned = abandon.await?;
        Ok(abandoned.iter().map(|key| key.name().as_str().to_owned()).collect())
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

fn open(key: database::queries::cron_runs::Key, slot: i64, started: i64) -> Row {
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

fn finished(
    run: Row,
    finished: i64,
    outcome: database::queries::cron_runs::Outcome,
    error: Option<&str>,
) -> Row {
    let (outcome, error) = (Some(outcome.label().to_owned()), error.map(str::to_owned));
    Row { finished_at: Some(micros_at(finished)), outcome, error, ..run }
}

#[tokio::test]
async fn a_slot_is_claimed_once_and_none_while_its_key_has_a_run_open() {
    let setup = Setup::new().await.unwrap();

    setup.at(5);
    let claim = setup.claim(KEY).await.unwrap();
    assert_eq!((claim.now, claim.slot, claim.abandoned), (at(5), at(0), false));
    let database::queries::cron_runs::SlotRun::Claimed(first) = claim.run else {
        unreachable!("{claim:?}")
    };
    assert_eq!(setup.claim(KEY).await.unwrap().run, database::queries::cron_runs::SlotRun::Taken);
    setup.at(65);
    let next = setup.claim(KEY).await.unwrap();
    assert_eq!((next.slot, next.run), (at(60), database::queries::cron_runs::SlotRun::Taken));
    assert_eq!(setup.claim(OTHER).await.unwrap().slot, at(60));
    assert_eq!(setup.runs().await.unwrap(), [open(KEY, 0, 5), open(OTHER, 60, 65)]);

    setup.at(70);
    assert!(setup.finish(&first, database::queries::cron_runs::Ended::Success).await.unwrap());
    setup.at(6);
    assert_eq!(setup.claim(KEY).await.unwrap().run, database::queries::cron_runs::SlotRun::Taken);
    setup.at(70);
    let next = setup.claim(KEY).await.unwrap();
    assert_eq!(next.slot, at(60));
    assert!(matches!(next.run, database::queries::cron_runs::SlotRun::Claimed(_)));
    let first = finished(open(KEY, 0, 5), 70, database::queries::cron_runs::Outcome::Success, None);
    assert_eq!(setup.runs().await.unwrap(), [first, open(KEY, 60, 70), open(OTHER, 60, 65)]);
}

#[tokio::test]
async fn a_finish_ends_an_open_run_once_as_it_ended() {
    let setup = Setup::new().await.unwrap();
    let ends = [
        (
            database::queries::cron_runs::Ended::Success,
            database::queries::cron_runs::Outcome::Success,
            None,
        ),
        (
            database::queries::cron_runs::Ended::Failure(
                database::queries::cron_runs::CronError::cut("refused"),
            ),
            database::queries::cron_runs::Outcome::Failure,
            Some("refused"),
        ),
        (
            database::queries::cron_runs::Ended::Interrupted,
            database::queries::cron_runs::Outcome::Interrupted,
            None,
        ),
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
        assert!(
            !setup
                .finish(
                    run,
                    database::queries::cron_runs::Ended::Failure(
                        database::queries::cron_runs::CronError::cut("late")
                    )
                )
                .await
                .unwrap()
        );
    }
    assert_eq!(setup.runs().await.unwrap(), expected);
}

#[tokio::test]
async fn the_longest_timeout_s_deadline_is_one_that_the_table_takes() {
    let setup = Setup::new().await.unwrap();

    setup.at(5);
    let claim = setup
        .claim_for(
            KEY,
            database::queries::cron_runs::Timeout::new(database::queries::cron_runs::TIMEOUT_MAX),
        )
        .await
        .unwrap();
    assert!(matches!(claim.run, database::queries::cron_runs::SlotRun::Claimed(_)));
    let day = i64::try_from(database::queries::cron_runs::TIMEOUT_MAX.as_micros()).unwrap();
    let run = Row { deadline: micros_at(5) + day, ..open(KEY, 0, 5) };
    assert_eq!(setup.runs().await.unwrap(), [run]);
}

#[test]
fn a_run_is_overdue_two_minutes_past_its_deadline() {
    assert_eq!(database::queries::cron_runs::OVERDUE_AFTER, std::time::Duration::from_secs(120));
}

#[tokio::test]
async fn a_claim_closes_its_key_s_run_once_it_is_two_minutes_past_its_deadline() {
    let setup = Setup::new().await.unwrap();
    setup.at(5);
    let run = setup.claimed(KEY).await.unwrap().unwrap();
    let _other = setup.claimed(OTHER).await.unwrap().unwrap();
    let overdue_at = 5 + 60 + 120;

    setup.at(overdue_at);
    let claim = setup.claim(KEY).await.unwrap();
    assert_eq!((claim.abandoned, claim.run), (false, database::queries::cron_runs::SlotRun::Taken));
    assert_eq!(setup.runs().await.unwrap(), [open(KEY, 0, 5), open(OTHER, 0, 5)]);

    setup.at(overdue_at + 1);
    let claim = setup.claim(KEY).await.unwrap();
    assert_eq!((claim.abandoned, claim.slot), (true, at(180)));
    assert!(matches!(claim.run, database::queries::cron_runs::SlotRun::Claimed(_)));
    let abandoned = finished(
        open(KEY, 0, 5),
        overdue_at + 1,
        database::queries::cron_runs::Outcome::Abandoned,
        None,
    );
    let runs = [abandoned, open(KEY, 180, overdue_at + 1), open(OTHER, 0, 5)];
    assert_eq!(setup.runs().await.unwrap(), runs);

    setup.at(overdue_at + 5);
    assert!(!setup.finish(&run, database::queries::cron_runs::Ended::Success).await.unwrap());
    assert_eq!(setup.runs().await.unwrap(), runs);
}

#[tokio::test]
async fn the_overdue_runs_of_any_key_are_closed_due_longest_ago_first_a_batch_at_most() {
    let setup = Setup::new().await.unwrap();
    let (third, finished_key) = (
        database::queries::cron_runs::Key::new("third"),
        database::queries::cron_runs::Key::new("finished"),
    );
    setup.at(0);
    let done = setup.claimed(finished_key).await.unwrap().unwrap();
    setup.at(1);
    assert!(setup.finish(&done, database::queries::cron_runs::Ended::Success).await.unwrap());
    setup.at(0);
    let _first = setup.claimed(KEY).await.unwrap().unwrap();
    setup.at(30);
    let _second = setup.claimed(OTHER).await.unwrap().unwrap();
    setup.at(100);
    let _third = setup.claimed(third).await.unwrap().unwrap();
    let done =
        finished(open(finished_key, 0, 0), 1, database::queries::cron_runs::Outcome::Success, None);

    setup.at(211);
    let one = setup.abandon_all_overdue(std::num::NonZeroU16::MIN).await.unwrap();
    assert_eq!(one, [KEY.get()]);
    let first =
        finished(open(KEY, 0, 0), 211, database::queries::cron_runs::Outcome::Abandoned, None);
    let runs = [first.clone(), open(OTHER, 0, 30), done.clone(), open(third, 60, 100)];
    assert_eq!(setup.runs().await.unwrap(), runs);

    setup.at(212);
    let ten = std::num::NonZeroU16::new(10).unwrap();
    let rest = setup.abandon_all_overdue(ten).await.unwrap();
    assert_eq!(rest, [OTHER.get()]);
    let none = setup.abandon_all_overdue(ten).await.unwrap();
    assert_eq!(none, [""; 0]);
    let second =
        finished(open(OTHER, 0, 30), 212, database::queries::cron_runs::Outcome::Abandoned, None);
    assert_eq!(setup.runs().await.unwrap(), [first, second, done, open(third, 60, 100)]);
}

#[tokio::test]
async fn a_prune_deletes_only_the_runs_that_finished_before_its_time() {
    let setup = Setup::new().await.unwrap();
    for (key, slot, end) in [(KEY, 0, 10), (OTHER, 0, 20), (KEY, 60, 70)] {
        setup.at(slot);
        let run = setup.claimed(key).await.unwrap().unwrap();
        setup.at(end);
        assert!(setup.finish(&run, database::queries::cron_runs::Ended::Success).await.unwrap());
    }
    setup.at(0);
    let _open =
        setup.claimed(database::queries::cron_runs::Key::new("open")).await.unwrap().unwrap();
    let runs = setup.runs().await.unwrap();

    setup.at(1_000);
    let prune = async |before, batch| {
        let (before, batch) = (at(before), std::num::NonZeroU16::new(batch).unwrap());
        let pruned = setup.database.write(async |connection| {
            database::queries::cron_runs::prune_finished_before(connection, before, batch).await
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
        assert!(setup.finish(&run, database::queries::cron_runs::Ended::Success).await.unwrap());
    }
    let runs = setup.runs().await.unwrap();

    setup.at(1_000);
    let before = at(1_000);
    let batch = std::num::NonZeroU16::new(2).unwrap();
    let prune = async || {
        let pruned = setup.database.write(async |connection| {
            database::queries::cron_runs::prune_finished_before(connection, before, batch).await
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

fn kind(key: &str) -> &'static str {
    if key.is_empty() {
        "empty"
    } else if key.len() > database::queries::cron_runs::KEY_SIZE_MAX {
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
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let setup = runtime.block_on(Setup::new()).unwrap();
    let isolation = "SET default_transaction_isolation = 'read committed'";
    runtime.block_on(setup.client.batch_execute(isolation)).unwrap();
    let insert = "INSERT INTO cron_runs (
                    key, interval_ms, slot, started_at, deadline, finished_at, outcome
                  ) VALUES ($1::text, 1000, to_timestamp($2), to_timestamp($2),
                            to_timestamp($2 + 1), to_timestamp($2), 'success')";

    let config = proptest::test_runner::Config {
        cases: 512,
        failure_persistence: None,
        ..proptest::test_runner::Config::default()
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let seen = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let slot = std::cell::Cell::new(0.0_f64);
    let bytes = proptest::prop_oneof![
        4 => proptest::sample::select(b"az09-".to_vec()),
        1 => proptest::sample::select(b"AZ_ .`{/:".to_vec()),
    ];
    let short = proptest::collection::vec(bytes.clone(), 0..8);
    let long = proptest::collection::vec(
        proptest::prop_oneof![9 => proptest::strategy::Just(b'a'), 1 => bytes],
        60..70,
    );
    let keys = proptest::prop_oneof![short, long]
        .prop_map(|bytes| bytes.into_iter().map(char::from).collect::<String>());
    runner
        .run(&keys, |key| {
            seen.borrow_mut().insert(kind(&key));
            slot.set(slot.get() + 1.0);
            let inserted = runtime.block_on(setup.client.execute(insert, &[&key, &slot.get()]));
            let taken = match inserted {
                Ok(_) => true,
                Err(error)
                    if error.code() == Some(&tokio_postgres::error::SqlState::CHECK_VIOLATION) =>
                {
                    false
                },
                Err(error) => {
                    return Err(proptest::test_runner::TestCaseError::fail(error.to_string()));
                },
            };
            proptest::prop_assert_eq!(
                database::queries::cron_runs::Key::is_valid(&key),
                taken,
                "{:?}",
                key
            );
            Ok(())
        })
        .unwrap();

    let kinds = ["empty", "long", "a dash out of place", "words", "another byte"];
    assert_eq!(seen.into_inner(), kinds.into_iter().collect());
}

fn error() -> impl proptest::strategy::Strategy<Value = String> {
    let chars = proptest::sample::select(vec!['x', ' ', '\0', '\u{e9}', '\u{20ac}']);
    let short = proptest::collection::vec(chars.clone(), 0..8);
    let long = proptest::collection::vec(
        proptest::prop_oneof![9 => proptest::strategy::Just('x'), 1 => chars],
        1000..1100,
    );
    proptest::prop_oneof![short, long].prop_map(|chars| chars.into_iter().collect())
}

#[test]
fn a_cut_error_is_one_that_the_domain_takes_and_is_the_text_where_it_takes_that() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let setup = runtime.block_on(Setup::new()).unwrap();
    let select = "SELECT $1::text::cron_error";
    let domain_takes = async |text: &str| match setup.client.query_one(select, &[&text]).await {
        Ok(_) => Ok(true),
        Err(error) => match error.code() {
            Some(
                &tokio_postgres::error::SqlState::CHECK_VIOLATION
                | &tokio_postgres::error::SqlState::CHARACTER_NOT_IN_REPERTOIRE,
            ) => Ok(false),
            _ => Err(error),
        },
    };

    let config = proptest::test_runner::Config {
        cases: 512,
        failure_persistence: None,
        ..proptest::test_runner::Config::default()
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let (kept, changed) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    runner
        .run(&error(), |text| {
            let cut = database::queries::cron_runs::CronError::cut(&text);
            let as_is = runtime
                .block_on(domain_takes(&text))
                .map_err(|error| proptest::test_runner::TestCaseError::fail(error.to_string()))?;
            proptest::prop_assert!(runtime.block_on(domain_takes(&cut)).unwrap(), "{:?}", text);
            if as_is {
                kept.set(kept.get() + 1);
                proptest::prop_assert_eq!(&*cut, text.as_str());
            } else {
                changed.set(changed.get() + 1);
                proptest::prop_assert!(cut.len() <= database::queries::cron_runs::ERROR_SIZE_MAX);
            }
            Ok(())
        })
        .unwrap();

    assert!(kept.get() > 0 && changed.get() > 0, "{} {}", kept.get(), changed.get());
}

#[test]
fn the_slot_of_a_time_is_the_one_that_the_table_takes() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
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
            Err(error)
                if error.code() == Some(&tokio_postgres::error::SqlState::CHECK_VIOLATION) =>
            {
                Ok(false)
            },
            Err(error) => Err(proptest::test_runner::TestCaseError::fail(error.to_string())),
        }
    };
    let week_ms = i32::try_from(database::queries::cron_runs::INTERVAL_MAX.as_millis()).unwrap();
    let intervals = proptest::prop_oneof![1..=1_000_i32, 1..=week_ms];
    let times = 0..4_000_000_000_000_000_i64;

    let config = proptest::test_runner::Config {
        cases: 256,
        failure_persistence: None,
        ..proptest::test_runner::Config::default()
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    runner
        .run(&(intervals, times), |(interval_ms, now)| {
            let milliseconds = u64::try_from(interval_ms).unwrap();
            let interval = database::queries::cron_runs::Interval::new(
                std::time::Duration::from_millis(milliseconds),
            );
            let at = time::OffsetDateTime::UNIX_EPOCH + time::Duration::microseconds(now);
            let slot = interval.slot_of(at) - time::OffsetDateTime::UNIX_EPOCH;
            let slot = i64::try_from(slot.whole_microseconds()).unwrap();
            let interval_micros = i64::from(interval_ms) * 1_000;
            proptest::prop_assert!(!runtime.block_on(takes(
                interval_ms,
                slot - interval_micros,
                now
            ))?);
            proptest::prop_assert!(!runtime.block_on(takes(interval_ms, slot + 1, now))?);
            proptest::prop_assert!(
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

#[tokio::test]
async fn latest_returns_each_cron_s_newest_slot_in_requested_order() {
    let setup = Setup::new().await.unwrap();
    let third = database::queries::cron_runs::Key::new("third");
    let never = database::queries::cron_runs::Key::new("never-ran");
    let unasked = database::queries::cron_runs::Key::new("finished");

    setup.at(5);
    let first_key = setup.claimed(KEY).await.unwrap().unwrap();
    let first_other = setup.claimed(OTHER).await.unwrap().unwrap();
    let _running_third = setup.claimed(third).await.unwrap().unwrap();
    let unasked_run = setup.claimed(unasked).await.unwrap().unwrap();

    setup.at(10);
    assert!(
        setup
            .finish(
                &first_key,
                database::queries::cron_runs::Ended::Failure(
                    database::queries::cron_runs::CronError::cut("first failed")
                )
            )
            .await
            .unwrap()
    );
    assert!(
        setup
            .finish(
                &first_other,
                database::queries::cron_runs::Ended::Failure(
                    database::queries::cron_runs::CronError::cut("rpc timeout")
                )
            )
            .await
            .unwrap()
    );
    assert!(
        setup.finish(&unasked_run, database::queries::cron_runs::Ended::Success).await.unwrap()
    );

    setup.at(65);
    let second_key = setup.claimed(KEY).await.unwrap().unwrap();
    setup.at(70);
    assert!(setup.finish(&second_key, database::queries::cron_runs::Ended::Success).await.unwrap());

    let empty = database::queries::crons::Keys::new(vec![]).unwrap();
    let no_runs = setup
        .database
        .read(async move |connection| {
            database::queries::cron_runs::latest(connection, &empty).await
        })
        .await
        .unwrap();
    assert_eq!(no_runs.len(), 0);

    let asked = database::queries::crons::Keys::new(vec![OTHER, never, third, KEY]).unwrap();
    let latest = setup
        .database
        .read(async move |connection| {
            database::queries::cron_runs::latest(connection, &asked).await
        })
        .await
        .unwrap();

    assert_eq!(
        latest,
        vec![
            Some(database::queries::cron_runs::LatestRun {
                slot: at(0),
                started_at: at(5),
                deadline: at(65),
                state: database::queries::cron_runs::RunState::Failure {
                    finished_at: at(10),
                    error: database::queries::cron_runs::CronError::cut("rpc timeout"),
                },
            }),
            None,
            Some(database::queries::cron_runs::LatestRun {
                slot: at(0),
                started_at: at(5),
                deadline: at(65),
                state: database::queries::cron_runs::RunState::Running,
            }),
            Some(database::queries::cron_runs::LatestRun {
                slot: at(60),
                started_at: at(65),
                deadline: at(125),
                state: database::queries::cron_runs::RunState::Success { finished_at: at(70) },
            }),
        ]
    );
}
