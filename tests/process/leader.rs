//! One process at a time, against the real binary, two of them on one database where it takes two:
//! the migrations that the boot runs under their lock, and the leader, which holds its lock and
//! hands it over as a rollout stops one process and starts the next. Who holds what is read from
//! `pg_locks`, through a session of the test's own, outside any transaction.

use std::time::Duration;

use database::lock::Lock;
use opentelemetry_proto::tonic::{
    metrics::v1::{metric::Data, number_data_point::Value},
    resource::v1::Resource,
};
use tokio::time::{Instant, sleep, timeout};
use tokio_postgres::{Client, NoTls};

use super::{
    BLIND_INDEX, LOG, REGULAR, SENSITIVE, VERSION, WAIT_MAX, binary,
    booted::{Booted, rest, sample_json},
    collector::{self, Collector},
    directory, hold,
};

/// What the leader logs once it holds its lock, and once its tasks have stopped, just before it
/// lets the lock go.
const LEADING: &str = " leading";
const STOPPED: &str = "the leader's tasks stopped, so its lock goes";

/// Long enough to show that a process waits for a lock that another holds.
const PENDING_FOR: Duration = Duration::from_secs(1);

async fn look(database_url: &str) -> Client {
    let (client, connection) = tokio_postgres::connect(database_url, NoTls).await.unwrap();
    tokio::spawn(connection);
    client
}

/// The migrations' lock and the leader's, `0x5343_4146_0000_0001` and `0x5343_4146_0000_0002`, as
/// `pg_locks` names an advisory lock of one `bigint`: its high 32 bits as `classid`, its low 32 as
/// `objid`, and `objsubid` 1. Not the outbox's, which its worker takes for each claim, and which
/// comes and goes.
const LOCKS: &str = "locktype = 'advisory' AND classid = 1396916550 AND objid IN (1, 2) \
                     AND objsubid = 1";

/// How many sessions of the test's database hold the migrations' lock or the leader's, and how many
/// wait for one.
async fn advisory(client: &Client) -> (i64, i64) {
    let row = client
        .query_one(
            &format!(
                "SELECT count(*) FILTER (WHERE granted), count(*) FILTER (WHERE NOT granted)
                 FROM pg_locks
                 WHERE {LOCKS} AND database = (
                   SELECT oid FROM pg_database WHERE datname = current_database()
                 )"
            ),
            &[],
        )
        .await
        .unwrap();
    (row.get(0), row.get(1))
}

/// Until `pg_locks` shows `expected`, as [`advisory`] counts it.
async fn until_advisory(client: &Client, expected: (i64, i64)) {
    let waited = timeout(WAIT_MAX, async {
        while advisory(client).await != expected {
            sleep(Duration::from_millis(20)).await;
        }
    });
    let found = || async { advisory(client).await };
    assert!(waited.await.is_ok(), "{:?}, where {expected:?} was waited for", found().await);
}

/// Each version that `stdout` says it ran, in order.
fn migrations_run(stdout: &str) -> Vec<String> {
    let versions = stdout.lines().filter_map(|line| {
        let (_, after) = line.split_once(" migration run version=")?;
        Some(after.trim().to_owned())
    });
    versions.collect()
}

/// When a line was written, as the binary's stdout starts each with its time, RFC 3339 in UTC to
/// the microsecond, which sorts as the times do.
fn written_at(line: &str) -> &str {
    line.split_whitespace().next().unwrap()
}

/// A leader, then a standby, on `database_url`, once the leader holds the lock and the standby
/// waits for it.
async fn leader_and_standby(
    name: &str,
    database_url: &str,
    environment: &[(&str, &str)],
    look: &Client,
) -> (Booted, Booted) {
    leader_and_standby_apart(name, database_url, environment, environment, look).await
}

/// As [`leader_and_standby`], with the leader's environment and the standby's.
async fn leader_and_standby_apart(
    name: &str,
    database_url: &str,
    leader_environment: &[(&str, &str)],
    standby_environment: &[(&str, &str)],
    look: &Client,
) -> (Booted, Booted) {
    let leader = Booted::start(&format!("{name}_leader"), database_url, leader_environment).await;
    leader.line(LEADING).await;
    let standby =
        Booted::start(&format!("{name}_standby"), database_url, standby_environment).await;
    until_advisory(look, (1, 1)).await;
    (leader, standby)
}

/// Ends the session that holds the leader's lock, where `granted`, or the one that waits for it.
async fn end_the_session(look: &Client, granted: bool) {
    let ended = look
        .query_one(
            &format!(
                "SELECT pg_terminate_backend(pid) FROM pg_locks
                 WHERE {LOCKS} AND granted = $1 AND database = (
                   SELECT oid FROM pg_database WHERE datname = current_database()
                 )"
            ),
            &[&granted],
        )
        .await
        .unwrap();
    assert!(ended.get::<_, bool>(0));
}

/// The two boot at once, one waits for the other to migrate, and finds nothing left to run.
#[tokio::test]
async fn two_that_boot_together_on_an_empty_database_both_get_ready_and_each_migration_ran_once() {
    let test_database = database::testing::empty_test_database().await;
    let (first, second) = tokio::join!(
        Booted::start("boot_together_first", test_database.url(), &[]),
        Booted::start("boot_together_second", test_database.url(), &[]),
    );

    let (first, second) = tokio::join!(first.terminate(), second.terminate());
    first.well();
    second.well();
    let (first, second) = (migrations_run(&first.stdout), migrations_run(&second.stdout));
    let recorded: Vec<String> = look(test_database.url())
        .await
        .query("SELECT version FROM __diesel_schema_migrations ORDER BY version", &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    assert_ne!(recorded.len(), 0);
    assert!(
        (first == recorded && second.is_empty()) || (first.is_empty() && second == recorded),
        "{first:?} and {second:?}, where {recorded:?} ran"
    );
}

#[tokio::test]
async fn one_that_boots_while_another_holds_the_migrations_lock_waits_then_runs_none() {
    let test_database = database::testing::test_database().await;
    let look = look(test_database.url()).await;
    let held = hold(test_database.url(), Lock::Migrations).await;

    let url = test_database.url().to_owned();
    let mut booting =
        tokio::spawn(async move { Booted::start("waits_to_migrate", &url, &[]).await });
    until_advisory(&look, (1, 1)).await;
    assert!(timeout(PENDING_FOR, &mut booting).await.is_err(), "ready while the lock was held");

    drop(held);
    let booted = booting.await.unwrap();
    let ended = booted.terminate().await;
    ended.well();
    assert_eq!(migrations_run(&ended.stdout), Vec::<String>::new());
    assert!(ended.stdout.contains(" migrated count=0\n"), "{}", ended.stdout);
}

/// Through the telemetry, as each error after its setup is, and with 1.
#[tokio::test]
async fn one_that_cant_take_the_migrations_lock_before_its_deadline_exits_1() {
    let test_database = database::testing::test_database().await;
    let _held = hold(test_database.url(), Lock::Migrations).await;
    let directory = directory("cant_take_the_migrations_lock");
    let environment = [
        ("GRPC_SOCKET", "127.0.0.1:0"),
        ("REST_SOCKET", "127.0.0.1:0"),
        ("DATABASE_URL", test_database.url()),
        SENSITIVE,
        REGULAR,
        BLIND_INDEX,
        LOG,
        VERSION,
        ("DRAIN_SECONDS", "0"),
        ("MIGRATE_WAIT_SECONDS", "1"),
    ];

    let started = Instant::now();
    let output = timeout(WAIT_MAX, binary(&directory, &environment).output()).await.unwrap();
    let output = output.unwrap();
    let took = started.elapsed();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(1), "{}: {stdout}", output.status);
    assert!(took >= Duration::from_secs(1), "{took:?}");
    let line = "stopped error=MIGRATE_WAIT_SECONDS=1: the migrations' lock was held for all of it";
    assert!(stdout.contains(line), "{stdout}");
    assert!(!stdout.contains("listening"), "{stdout}");
    assert_eq!(output.stderr, b"");
}

/// Readiness doesn't wait for the lock, so the standby serves the whole time.
#[tokio::test]
async fn of_two_that_run_one_holds_the_leaders_lock_and_both_are_ready() {
    let test_database = database::testing::test_database().await;
    let look = look(test_database.url()).await;
    let (leader, standby) = leader_and_standby("two_run", test_database.url(), &[], &look).await;

    for booted in [&leader, &standby] {
        let ready = rest(booted.rest_address, "GET", "/readyz", &[], "").await;
        assert!(ready.starts_with("HTTP/1.1 200 OK\r\n"), "{ready}");
    }
    assert_eq!(advisory(&look).await, (1, 1));

    let (leader, standby) = tokio::join!(leader.terminate(), standby.terminate());
    leader.well();
    standby.well();
    assert!(!standby.stdout.contains(LEADING), "{}", standby.stdout);
}

#[tokio::test]
async fn at_sigterm_to_the_leader_the_standby_takes_the_lock_once_the_leaders_tasks_stopped() {
    let test_database = database::testing::test_database().await;
    let look = look(test_database.url()).await;
    let (leader, standby) = leader_and_standby("handover", test_database.url(), &[], &look).await;

    let ended = leader.terminate().await;
    ended.well();
    let took_over = standby.line(LEADING).await;
    let stopped = super::line_of(&ended.stdout, STOPPED);
    assert!(written_at(stopped) < written_at(&took_over), "{stopped}\n{took_over}");
    until_advisory(&look, (1, 0)).await;

    standby.terminate().await.well();
}

/// The wait loses the race to the signal at once, so the lock that the leader lets go during the
/// standby's drain window isn't taken, and the standby serves through the window as it would
/// otherwise.
#[tokio::test]
async fn at_sigterm_to_a_standby_it_exits_within_the_drain_window_and_never_takes_the_lock() {
    let drain = Duration::from_secs(2);
    let test_database = database::testing::test_database().await;
    let look = look(test_database.url()).await;
    let standby_environment = [("DRAIN_SECONDS", "2")];
    let (leader, mut standby) =
        leader_and_standby_apart("standby", test_database.url(), &[], &standby_environment, &look)
            .await;

    let signalled = standby.signal("TERM").await;
    standby.line(" draining").await;
    leader.terminate().await.well();
    until_advisory(&look, (0, 0)).await;
    assert!(standby.runs(), "exited after {:?}", signalled.elapsed());

    let ended = standby.ended(signalled).await;
    ended.well();
    assert!(ended.took >= drain, "{:?}", ended.took);
    assert!(ended.took < drain + Duration::from_secs(2), "{:?}", ended.took);
    assert!(!ended.stdout.contains(LEADING), "{}", ended.stdout);
}

/// The lock went with the session, and another process may hold it by now, so the leader stops its
/// tasks, and ends with 1, to come back as a standby. The standby takes the lock meanwhile.
#[tokio::test]
async fn a_leader_whose_session_ends_stops_its_tasks_and_exits_1() {
    let test_database = database::testing::test_database().await;
    let look = look(test_database.url()).await;
    let (leader, standby) =
        leader_and_standby("session_ends", test_database.url(), &[], &look).await;

    end_the_session(&look, true).await;
    standby.line(LEADING).await;
    let ended = leader.ended(Instant::now()).await;
    assert_eq!(ended.status.code(), Some(1), "{}: {}", ended.status, ended.stdout);
    super::line_of(&ended.stdout, STOPPED);
    let stopped = super::line_of(&ended.stdout, "stopped error=leader: the session that held");
    assert!(stopped.contains(" ERROR "), "{stopped}");
    until_advisory(&look, (1, 0)).await;

    standby.terminate().await.well();
}

/// A wait whose session ends, as when the server restarts, is said, and the standby waits again,
/// and serves meanwhile.
#[tokio::test]
async fn a_standby_whose_wait_fails_waits_again() {
    let test_database = database::testing::test_database().await;
    let look = look(test_database.url()).await;
    let (leader, standby) = leader_and_standby("wait_fails", test_database.url(), &[], &look).await;

    end_the_session(&look, false).await;
    let failed = standby.line("no wait for the leader's lock").await;
    assert!(failed.contains(" WARN ") && failed.contains(" retry_seconds=5"), "{failed}");
    until_advisory(&look, (1, 0)).await;
    until_advisory(&look, (1, 1)).await;
    let ready = rest(standby.rest_address, "GET", "/readyz", &[], "").await;
    assert!(ready.starts_with("HTTP/1.1 200 OK\r\n"), "{ready}");

    let (leader, standby) = tokio::join!(leader.terminate(), standby.terminate());
    leader.well();
    standby.well();
    assert!(!standby.stdout.contains(LEADING), "{}", standby.stdout);
}

/// Nothing the leader does lets the lock go: the server does, as it sees the session end.
#[tokio::test]
async fn at_sigkill_to_the_leader_the_standby_takes_the_lock_once_the_server_sees_it_gone() {
    let test_database = database::testing::test_database().await;
    let look = look(test_database.url()).await;
    let (leader, standby) = leader_and_standby("killed", test_database.url(), &[], &look).await;

    let killed = leader.signal("KILL").await;
    let ended = leader.ended(killed).await;
    assert_eq!(ended.status.code(), None, "{}", ended.status);
    assert!(!ended.stdout.contains(STOPPED), "{}", ended.stdout);
    standby.line(LEADING).await;
    until_advisory(&look, (1, 0)).await;

    standby.terminate().await.well();
}

/// Both export, and only the leader's resource has the gauges, at what the database holds. The
/// sample is made first, by a process that exports nothing, as the leader counts at once and then
/// only every ten seconds. So is a message of each state, in place of the sample's own, which a
/// worker may have handled by then: one that a handler takes, due later, so that none claims it, a
/// dead one, and one that no handler takes, which no worker would end.
#[tokio::test]
async fn the_gauges_come_from_the_leader_alone() {
    let test_database = database::testing::test_database().await;
    let maker = Booted::start("gauge_maker", test_database.url(), &[]).await;
    let created = rest(maker.rest_address, "POST", "/samples", &[], &sample_json("a")).await;
    assert!(created.starts_with("HTTP/1.1 201 Created\r\n"), "{created}");
    maker.terminate().await.well();

    let collector = Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let look = look(test_database.url()).await;
    let messages = "DELETE FROM outbox;
                    INSERT INTO outbox (
                      address, payload, created_at, attempts, available_at, last_error, dead_at
                    ) VALUES
                      ('sample-created', '{}', now(), 0, now() + INTERVAL '1 day', NULL, NULL),
                      ('sample-created', '{}', now(), 12, now(), 'refused', now()),
                      ('a-removed-message', '{}', now(), 0, now(), NULL, NULL)";
    look.batch_execute(messages).await.unwrap();
    let (leader, standby) =
        leader_and_standby("gauge", test_database.url(), &environment, &look).await;
    // So that the standby has metrics of its own to export: the pool's.
    let listed = rest(standby.rest_address, "GET", "/samples", &[], "").await;
    assert!(listed.starts_with("HTTP/1.1 200 OK\r\n"), "{listed}");
    // The standby first, so that the leader still leads at its own flush.
    standby.terminate().await.well();
    leader.terminate().await.well();

    let instance =
        |resource: &Resource| collector::attribute(&resource.attributes, "service.instance.id");
    let logs = collector.logs();
    let leading = logs.iter().find(|(_, record)| collector::body(record) == "leading");
    let leader_instance = instance(&leading.unwrap().0).unwrap();
    let metrics = collector.metrics();
    let instances: Vec<_> = metrics.iter().filter_map(|(resource, _)| instance(resource)).collect();
    assert!(instances.iter().any(|exported| *exported != leader_instance), "{instances:?}");

    // The last export of the gauge `name`, each point by its attribute `state`, of the leader's
    // alone.
    let last_points = |name: &str, state: &str| {
        let gauges: Vec<_> = metrics.iter().filter(|(_, metric)| metric.name == name).collect();
        assert_ne!(gauges.len(), 0, "{name}: {metrics:?}");
        for (resource, _) in &gauges {
            assert_eq!(instance(resource).as_deref(), Some(leader_instance.as_str()), "{name}");
        }
        let (_, last) = gauges.last().unwrap();
        let Some(Data::Gauge(gauge)) = &last.data else { panic!("{last:?}") };
        let mut points: Vec<(String, i64)> = gauge
            .data_points
            .iter()
            .map(|point| {
                let state = collector::attribute(&point.attributes, state).unwrap();
                let Some(Value::AsInt(count)) = point.value else { panic!("{point:?}") };
                (state, count)
            })
            .collect();
        points.sort();
        points
    };
    let samples = last_points("scaffold.samples", "sample.state");
    assert_eq!(samples, [("active".to_owned(), 1), ("archived".to_owned(), 0)]);
    let outbox = last_points("scaffold.outbox", "message.state");
    let each = [("dead", 1), ("unhandled", 1), ("waiting", 1)];
    assert_eq!(outbox, each.map(|(state, count)| (state.to_owned(), count)));
}
