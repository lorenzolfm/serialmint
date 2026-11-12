//! `Database::read` and `Database::write` from where a feature stands, on the real cluster that
//! `dev test` starts. Where a test needs the server to refuse something, the server refuses it:
//! `fail_with` raises a real SQLSTATE, and no test makes up a database's error in Rust.

use std::{
    io::{self, Read as _, Write as _},
    net::TcpListener,
    num::NonZeroUsize,
    os::unix::net::UnixStream,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering},
    },
    time::Duration,
};

use database::{
    ATTEMPTS_MAX, Database, Error, Found, PoolError, ReadConnection, WaitTimeout, WriteConnection,
    prelude::*, testing::TestDatabase,
};
use deadpool::managed::TimeoutType;
use diesel::{
    result::{DatabaseErrorKind, Error as DieselError},
    sql_types::{Bool, Integer, Nullable, Text},
};
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_sdk::{
    metrics::{
        InMemoryMetricExporter, PeriodicReader, SdkMeterProvider,
        data::{AggregatedMetrics, MetricData, ResourceMetrics, ScopeMetrics},
    },
    trace::{InMemorySpanExporter, SdkTracerProvider},
};
use time::{OffsetDateTime, UtcOffset};
use tokio::sync::{Barrier, Notify};
use tokio_postgres::{Client, NoTls, config::Host};
use tracing_subscriber::layer::SubscriberExt as _;

diesel::table! {
    items (id) {
        id -> Int4,
        at -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    numbers (id) {
        id -> Int4,
    }
}

diesel::table! {
    doctors (name) {
        name -> Text,
        on_call -> Bool,
    }
}

#[declare_sql_function]
extern "SQL" {
    /// Fails with `sqlstate`, which the server gives as it would any other error of that kind.
    fn fail_with(sqlstate: Text) -> Integer;

    /// As `fail_with`, half a second later, or 1 then if `sqlstate` is null.
    fn slow_fail_with(sqlstate: Nullable<Text>) -> Integer;

    fn pg_backend_pid() -> Integer;

    /// Sets `setting_name` for the session where `is_local` is false: a commit keeps it, and a
    /// rollback takes it back.
    fn set_config(setting_name: Text, new_value: Text, is_local: Bool) -> Text;

    /// `setting_name`, or null where the session has never had it and `missing_ok` is true.
    fn current_setting(setting_name: Text, missing_ok: Bool) -> Nullable<Text>;
}

/// SQLSTATE 40001, the one a retry can get past.
const SERIALIZATION_FAILURE: &str = "40001";

/// Any other, here `raise_exception`, what `RAISE` gives when it names none.
const OTHER_FAILURE: &str = "P0001";

/// Far more than any test here waits for a connection, so that only the tests of the timeout meet
/// it.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

/// Short, for the tests of the timeout, which wait it out.
const WAIT_SHORT: WaitTimeout = WaitTimeout::new(Duration::from_millis(100)).unwrap();

/// What each test starts from: a database of its own, and a client to it that is no part of any
/// `Database`, which sets it up and looks at it from outside.
///
/// Sessions on it default to `read committed`, where the tests' cluster defaults to `serializable`,
/// as a dev or production server does. So only `Database`'s `BEGIN` makes a transaction here
/// serializable, and a test that a weaker level would fail does fail without it.
async fn setup() -> Result<(TestDatabase, Client), tokio_postgres::Error> {
    let test_database = database::testing::test_database().await;
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await?;
    tokio::spawn(connection);

    client
        .batch_execute(
            "DO $$ BEGIN
               EXECUTE format('ALTER DATABASE %I SET default_transaction_isolation = %L',
                              current_database(), 'read committed');
             END $$;

             CREATE TABLE items (id INT PRIMARY KEY, at TIMESTAMPTZ);

             CREATE TABLE doctors (name TEXT PRIMARY KEY, on_call BOOLEAN NOT NULL);
             INSERT INTO doctors VALUES ('alice', true), ('bob', true);

             CREATE TABLE numbers (id INT NOT NULL);
             INSERT INTO numbers VALUES (1), (2);

             CREATE FUNCTION fail_with(sqlstate TEXT) RETURNS INT LANGUAGE plpgsql AS $body$
             BEGIN
               RAISE EXCEPTION 'failed on purpose' USING ERRCODE = sqlstate;
             END $body$;

             CREATE FUNCTION slow_fail_with(sqlstate TEXT) RETURNS INT LANGUAGE plpgsql AS $body$
             BEGIN
               PERFORM pg_sleep(0.5);
               IF sqlstate IS NULL THEN
                 RETURN 1;
               END IF;
               RAISE EXCEPTION 'failed on purpose' USING ERRCODE = sqlstate;
             END $body$;",
        )
        .await?;

    Ok((test_database, client))
}

const ONE: NonZeroUsize = NonZeroUsize::MIN;
const TWO: NonZeroUsize = ONE.saturating_add(1);

fn database_of(
    test_database: &TestDatabase,
    connections_max: NonZeroUsize,
) -> Result<Database, database::BuildError> {
    Database::build(test_database.url(), connections_max, CONNECTION_WAIT_MAX)
}

/// The next attempt's number, counting from 1.
fn next(attempts: &AtomicU8) -> u8 {
    attempts.fetch_add(1, Ordering::SeqCst) + 1
}

/// A closure that would run past the last attempt returns this, which isn't retried, so that a
/// retry with no end fails the test at once and doesn't run out its time limit.
fn past_the_last_attempt() -> Error {
    let message = format!("ran past the last of {ATTEMPTS_MAX} attempts");
    Error::Query(DieselError::QueryBuilderError(message.into()))
}

fn is_serialization_failure(error: &Error) -> bool {
    matches!(
        error,
        Error::Query(DieselError::DatabaseError(DatabaseErrorKind::SerializationFailure, _))
    )
}

async fn fail(connection: &mut ReadConnection<'_>, sqlstate: &str) -> Result<i32, Error> {
    diesel::select(fail_with(sqlstate)).load_one(connection).await
}

async fn insert(connection: &mut WriteConnection<'_>, id: i32) -> Result<(), Error> {
    let at = connection.now();
    diesel::insert_into(items::table)
        .values((items::id.eq(id), items::at.eq(at)))
        .execute_exact(connection, 1)
        .await
}

async fn item_ids(client: &Client) -> Result<Vec<i32>, tokio_postgres::Error> {
    let rows = client.query("SELECT id FROM items ORDER BY id", &[]).await?;
    rows.iter().map(|row| row.try_get(0)).collect()
}

/// Where a doctor's transaction waits for the other's.
#[derive(Clone)]
enum Gate {
    /// For the other doctor to get to the same place.
    Meet(Arc<Barrier>),
    /// For the other doctor's whole write, its commit included.
    Committed(Arc<Notify>),
}

impl Gate {
    async fn pass(&self) {
        match self {
            Self::Meet(barrier) => {
                barrier.wait().await;
            },
            Self::Committed(committed) => committed.notified().await,
        }
    }
}

async fn pass(gates: &[Gate]) {
    for gate in gates {
        gate.pass().await;
    }
}

/// Write skew. Each takes its doctor off call if the other is still on, which keeps one on call in
/// any serial order, and breaks in an order that isn't one: both read two, and both write. The
/// gates decide where the server catches it.
struct OffCall {
    database: Database,
    name: String,
    /// On the first attempt.
    after_read: Vec<Gate>,
    /// On the first attempt.
    after_write: Vec<Gate>,
    /// At the start of every attempt after the first, before it reads.
    before_retry: Vec<Gate>,
}

/// What one doctor's transaction did.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Ran {
    went_off_call: bool,
    attempts: u8,
    /// The attempts whose update the server took, which then returned `Ok(true)`.
    updated: u8,
    /// The attempts whose update the server refused, as it couldn't serialize it.
    refused_at_update: u8,
}

impl OffCall {
    fn new(database: &Database, name: &str, after_read: Vec<Gate>, after_write: Vec<Gate>) -> Self {
        Self {
            database: database.clone(),
            name: name.to_owned(),
            after_read,
            after_write,
            before_retry: vec![],
        }
    }

    async fn run(self) -> Result<Ran, Error> {
        let Self { database, name, after_read, after_write, before_retry } = self;
        let [attempts, updated, refused] = [(); 3].map(|()| Arc::new(AtomicU8::new(0)));
        let counts = [&attempts, &updated, &refused].map(Arc::clone);

        // `move`, and nothing borrowed, as `Database::write` says.
        let went_off_call = database
            .write(async move |connection| {
                let [attempts, updated, refused] = &counts;
                let attempt = next(attempts);
                if attempt > ATTEMPTS_MAX {
                    return Err(past_the_last_attempt());
                }
                let first = attempt == 1;
                if !first {
                    pass(&before_retry).await;
                }

                let on_call: i64 =
                    doctors::table.filter(doctors::on_call).count().load_one(connection).await?;
                if first {
                    pass(&after_read).await;
                }
                if on_call < 2 {
                    return Ok(false);
                }

                let update = diesel::update(doctors::table.find(&name))
                    .set(doctors::on_call.eq(false))
                    .execute_exact(connection, 1)
                    .await;
                if update.as_ref().is_err_and(is_serialization_failure) {
                    next(refused);
                }
                update?;
                next(updated);

                if first {
                    pass(&after_write).await;
                }
                Ok(true)
            })
            .await?;

        let [attempts, updated, refused_at_update] =
            [attempts, updated, refused].map(|count| count.load(Ordering::SeqCst));
        Ok(Ran { went_off_call, attempts, updated, refused_at_update })
    }
}

async fn on_call(client: &Client) -> Result<Vec<String>, tokio_postgres::Error> {
    let rows = client.query("SELECT name FROM doctors WHERE on_call ORDER BY name", &[]).await?;
    rows.iter().map(|row| row.try_get(0)).collect()
}

/// Both write before either commits, so the first to commit dooms the other, which fails at its
/// `COMMIT`. That one's first attempt had its update taken and returned `Ok`, and still a second
/// attempt ran. Which of the two it is, the server decides.
///
/// The retry waits for the other's whole write. A retry that started at once could read before the
/// other's commit shows, while the server has already counted it, and be refused again: 2 of 3,400
/// runs of this under load spent all three attempts that way.
#[tokio::test]
async fn a_write_skew_caught_at_commit_is_retried_and_the_invariant_holds() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, TWO).unwrap();
    let both_read = Gate::Meet(Arc::new(Barrier::new(2)));
    let both_wrote = Gate::Meet(Arc::new(Barrier::new(2)));
    let done = [(); 2].map(|()| Arc::new(Notify::new()));

    // Spawned, as a feature's handler is, which a future that isn't `Send` can't be.
    let doctors = [("alice", 0), ("bob", 1)].map(|(name, me)| {
        let mut off_call =
            OffCall::new(&database, name, vec![both_read.clone()], vec![both_wrote.clone()]);
        off_call.before_retry = vec![Gate::Committed(Arc::clone(&done[1 - me]))];
        let done = Arc::clone(&done[me]);
        tokio::spawn(async move {
            let ran = off_call.run().await;
            done.notify_one();
            ran
        })
    });
    let mut ran = Vec::new();
    for doctor in doctors {
        ran.push(doctor.await.unwrap().unwrap());
    }

    ran.sort_unstable();
    let refused_at_commit =
        Ran { went_off_call: false, attempts: 2, updated: 1, refused_at_update: 0 };
    let committed = Ran { went_off_call: true, attempts: 1, updated: 1, refused_at_update: 0 };
    assert_eq!(ran, [refused_at_commit, committed]);
    assert_eq!(on_call(&client).await.unwrap().len(), 1);
}

/// Alice commits after both have read, and before Bob writes, so the server refuses Bob's update
/// itself, and his closure gets the failure from that statement.
#[tokio::test]
async fn a_write_skew_caught_at_the_write_is_retried_and_the_invariant_holds() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, TWO).unwrap();
    let both_read = Gate::Meet(Arc::new(Barrier::new(2)));
    let alice_committed = Arc::new(Notify::new());

    let alice = OffCall::new(&database, "alice", vec![both_read.clone()], Vec::new());
    let alice = tokio::spawn({
        let alice_committed = Arc::clone(&alice_committed);
        async move {
            let ran = alice.run().await;
            alice_committed.notify_one();
            ran
        }
    });
    let bob = OffCall::new(
        &database,
        "bob",
        vec![both_read, Gate::Committed(alice_committed)],
        Vec::new(),
    );
    let bob = tokio::spawn(bob.run());

    let alice = alice.await.unwrap().unwrap();
    let bob = bob.await.unwrap().unwrap();

    assert_eq!(alice, Ran { went_off_call: true, attempts: 1, updated: 1, refused_at_update: 0 });
    assert_eq!(bob, Ran { went_off_call: false, attempts: 2, updated: 0, refused_at_update: 1 });
    assert_eq!(on_call(&client).await.unwrap(), ["bob"]);
}

/// What `ATTEMPTS_MAX` costs at most: three runs of the closure, and the last one's error.
#[tokio::test]
async fn a_serialization_failure_that_keeps_coming_stops_after_three_attempts() {
    let (test_database, _client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let (reads, writes) = (AtomicU8::new(0), AtomicU8::new(0));

    let read = database
        .read(async |connection| {
            if next(&reads) > ATTEMPTS_MAX {
                return Err(past_the_last_attempt());
            }
            fail(connection, SERIALIZATION_FAILURE).await
        })
        .await;
    let write = database
        .write(async |connection| {
            if next(&writes) > ATTEMPTS_MAX {
                return Err(past_the_last_attempt());
            }
            fail(connection, SERIALIZATION_FAILURE).await
        })
        .await;

    assert!(read.as_ref().is_err_and(is_serialization_failure), "{read:?}");
    assert!(write.as_ref().is_err_and(is_serialization_failure), "{write:?}");
    assert_eq!([reads.into_inner(), writes.into_inner()], [ATTEMPTS_MAX, ATTEMPTS_MAX]);
}

/// A retry is for what a retry can get past, and no other failure is that.
#[tokio::test]
async fn any_other_failure_is_not_retried() {
    let (test_database, _client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let [reads, writes, own_reads, own_writes] = [(); 4].map(|()| AtomicU8::new(0));

    let read = database
        .read(async |connection| {
            next(&reads);
            fail(connection, OTHER_FAILURE).await
        })
        .await;
    let write = database
        .write(async |connection| {
            next(&writes);
            fail(connection, OTHER_FAILURE).await
        })
        .await;
    // A read commits this, and a write rolls it back.
    let own_read: Result<(), _> = database
        .read(async |_connection| {
            next(&own_reads);
            Err(Error::RowCount { expected: 1..=1, found: Found::Exactly(0) })
        })
        .await;
    let own_write: Result<(), _> = database
        .write(async |_connection| {
            next(&own_writes);
            Err(Error::RowCount { expected: 1..=1, found: Found::Exactly(0) })
        })
        .await;

    for failed in [read, write] {
        let failed = failed.map(|_| ());
        let unknown = matches!(
            failed,
            Err(Error::Query(DieselError::DatabaseError(DatabaseErrorKind::Unknown, _)))
        );
        assert!(unknown, "{failed:?}");
    }
    for own in [own_read, own_write] {
        let own_error = matches!(own, Err(Error::RowCount { found: Found::Exactly(0), .. }));
        assert!(own_error, "{own:?}");
    }
    let attempts = [reads, writes, own_reads, own_writes].map(AtomicU8::into_inner);
    assert_eq!(attempts, [1, 1, 1, 1]);
}

/// What a closure that returns an error wrote goes with the transaction.
#[tokio::test]
async fn a_write_that_returns_an_error_leaves_nothing_behind() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();

    let written: Result<(), _> = database
        .write(async |connection| {
            insert(connection, 1).await?;
            Err(Error::RowCount { expected: 1..=1, found: Found::PastMax })
        })
        .await;

    let own_error = matches!(written, Err(Error::RowCount { found: Found::PastMax, .. }));
    assert!(own_error, "{written:?}");
    assert_eq!(item_ids(&client).await.unwrap(), [0_i32; 0]);
}

/// What a read read holds only once it has committed, so a read commits whatever its closure
/// returns, an error too, and a write rolls back on one. A read writes nothing to tell the two
/// apart by, but a setting of the session, which a commit keeps and a rollback takes back, does.
/// One connection, so the read after each is on the session that set it.
#[tokio::test]
async fn a_read_that_returns_an_error_commits_and_a_write_rolls_back() {
    let (test_database, _client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let own_error = || Error::RowCount { expected: 1..=1, found: Found::Exactly(0) };

    let read: Result<(), _> = database
        .read(async |connection| {
            let set = set_config("scaffold.read", "set", false);
            diesel::select(set).load_one::<String>(connection).await?;
            Err(own_error())
        })
        .await;
    let written: Result<(), _> = database
        .write(async |connection| {
            let set = set_config("scaffold.write", "set", false);
            diesel::select(set).load_one::<String>(connection).await?;
            Err(own_error())
        })
        .await;
    let settings = database
        .read(async |connection| {
            let setting = |name| diesel::select(current_setting(name, true));
            let read = setting("scaffold.read").load_one::<Option<String>>(connection).await?;
            let written = setting("scaffold.write").load_one::<Option<String>>(connection).await?;
            Ok((read, written))
        })
        .await
        .unwrap();

    for own in [read, written] {
        assert!(matches!(own, Err(Error::RowCount { found: Found::Exactly(0), .. })), "{own:?}");
    }
    let (read, written) = settings;
    assert_eq!(read.as_deref(), Some("set"));
    assert_ne!(written.as_deref(), Some("set"), "{written:?}");
}

/// The statement failed, the closure went on, and returned `Ok`. The server had already given up
/// on the transaction, so `COMMIT` would have rolled it back and said nothing of it. This says so.
#[tokio::test]
async fn a_closure_that_swallows_a_failed_statement_commits_nothing_and_fails() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let attempts = AtomicU8::new(0);

    let written = database
        .write(async |connection| {
            next(&attempts);
            insert(connection, 1).await?;
            let again = insert(connection, 1).await;
            assert!(again.is_err(), "the second insert of one key has to fail");
            Ok("committed")
        })
        .await;

    // A read writes nothing, and its `Ok` would be a value that the failure took the place of.
    let read = database
        .read(async |connection| {
            let failed = fail(connection, OTHER_FAILURE).await;
            assert!(failed.is_err(), "fail_with has to fail");
            Ok("read")
        })
        .await;

    let aborted = matches!(written, Err(Error::Aborted(DatabaseErrorKind::UniqueViolation)));
    assert!(aborted, "{written:?}");
    assert_eq!(attempts.into_inner(), 1);
    assert_eq!(item_ids(&client).await.unwrap(), [0_i32; 0]);
    assert!(matches!(read, Err(Error::Aborted(DatabaseErrorKind::Unknown))), "{read:?}");
}

/// The insert-or-get of autocommit. The insert is refused, and the server then refuses the get with
/// "current transaction is aborted", which names no cause. So the get fails with the insert's
/// refusal, and so does the write that passes it on.
#[tokio::test]
async fn a_statement_after_a_refused_one_fails_with_that_refusal() {
    let (test_database, client) = setup().await.unwrap();
    client.batch_execute("INSERT INTO items (id) VALUES (1)").await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();

    let got = database
        .write(async |connection| {
            let inserted = insert(connection, 1).await;
            let taken = matches!(
                inserted,
                Err(Error::Query(DieselError::DatabaseError(
                    DatabaseErrorKind::UniqueViolation,
                    _
                )))
            );
            assert!(taken, "{inserted:?}");
            items::table.select(items::id).filter(items::id.eq(1)).load_one::<i32>(connection).await
        })
        .await;

    let aborted = matches!(got, Err(Error::Aborted(DatabaseErrorKind::UniqueViolation)));
    assert!(aborted, "{got:?}");
    assert_eq!(item_ids(&client).await.unwrap(), [1]);
}

/// The server took nothing after the failure, and refused each statement with "current transaction
/// is aborted", which isn't a failure to serialize. The first failure is the cause, and a retry
/// gets past it, whatever the closure did after it, and whatever it returned.
#[tokio::test]
async fn a_swallowed_serialization_failure_is_retried_whatever_the_closure_returns() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();

    for (id, returns_ok) in [(1, true), (2, false)] {
        let attempts = AtomicU8::new(0);
        let written = database
            .write(async |connection| {
                let attempt = next(&attempts);
                if attempt > ATTEMPTS_MAX {
                    return Err(past_the_last_attempt());
                }
                if attempt > 1 {
                    return insert(connection, id).await;
                }

                let failed = fail(connection, SERIALIZATION_FAILURE).await;
                assert!(failed.as_ref().is_err_and(is_serialization_failure), "{failed:?}");
                let ignored = insert(connection, id).await;
                assert!(ignored.is_err(), "the server takes nothing after a failure");
                if returns_ok {
                    Ok(())
                } else {
                    Err(Error::RowCount { expected: 1..=1, found: Found::Exactly(0) })
                }
            })
            .await;

        assert!(written.is_ok(), "returns ok: {returns_ok}, {written:?}");
        assert_eq!(attempts.into_inner(), 2, "returns ok: {returns_ok}");
    }
    assert_eq!(item_ids(&client).await.unwrap(), [1, 2]);
}

/// What a closure does after the failure it swallowed.
#[derive(Debug)]
enum After {
    ReturnsOk,
    ReturnsItsOwnError,
    RunsAnotherStatement,
}

/// What the closure returned after the 40001 is in doubt with the rest of its attempt. So once the
/// attempts run out, the write fails with the 40001, and not with what came after it, such as the
/// server's "current transaction is aborted" for the next statement.
#[tokio::test]
async fn a_swallowed_serialization_failure_that_keeps_coming_is_what_the_write_fails_with() {
    let (test_database, _client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();

    for after in [After::ReturnsOk, After::ReturnsItsOwnError, After::RunsAnotherStatement] {
        let attempts = AtomicU8::new(0);
        let written = database
            .write(async |connection| {
                if next(&attempts) > ATTEMPTS_MAX {
                    return Err(past_the_last_attempt());
                }
                let failed = fail(connection, SERIALIZATION_FAILURE).await;
                assert!(failed.as_ref().is_err_and(is_serialization_failure), "{failed:?}");
                match after {
                    After::ReturnsOk => Ok(()),
                    After::ReturnsItsOwnError => {
                        Err(Error::RowCount { expected: 1..=1, found: Found::Exactly(0) })
                    },
                    After::RunsAnotherStatement => {
                        let refused = insert(connection, 1).await;
                        assert!(refused.is_err(), "the server takes nothing after a failure");
                        refused
                    },
                }
            })
            .await;

        let failed =
            matches!(written, Err(Error::Aborted(DatabaseErrorKind::SerializationFailure)));
        assert!(failed, "{after:?}: {written:?}");
        assert_eq!(attempts.into_inner(), ATTEMPTS_MAX, "{after:?}");
    }
}

/// A clock for a test: a second further on at each read, and 123,456,789 ns past that, at an offset
/// other than UTC. A `timestamptz` holds the first 123,456 µs of those. Counts its reads in
/// `reads`.
fn stepping_clock(reads: Arc<AtomicI64>, offset: UtcOffset) -> Arc<database::Clock> {
    Arc::new(move || {
        let read = reads.fetch_add(1, Ordering::SeqCst);
        let at = OffsetDateTime::UNIX_EPOCH
            + time::Duration::seconds(read)
            + time::Duration::nanoseconds(123_456_789);
        at.to_offset(offset)
    })
}

/// One read of the clock for each attempt. In UTC, and in whole microseconds, so that the rows
/// written with it read back as equal to it, and a filter on it finds them.
#[tokio::test]
async fn now_is_one_time_for_each_attempt_and_a_new_one_for_the_next() {
    let (test_database, _client) = setup().await.unwrap();
    let reads = Arc::new(AtomicI64::new(0));
    let clock = stepping_clock(Arc::clone(&reads), UtcOffset::from_hms(3, 0, 0).unwrap());
    let database =
        Database::build_with_clock(test_database.url(), ONE, CONNECTION_WAIT_MAX, clock).unwrap();
    let attempts = AtomicU8::new(0);
    let seen = Mutex::new(Vec::new());

    let committed = database
        .write(async |connection| {
            let attempt = next(&attempts);
            let at_start = connection.now();
            insert(connection, 1).await?;
            insert(connection, 2).await?;
            seen.lock().unwrap().push((at_start, connection.now()));
            if attempt == 1 {
                fail(connection, SERIALIZATION_FAILURE).await?;
            }
            Ok(connection.now())
        })
        .await
        .unwrap();
    let (stored, found) = database
        .read(async |connection| {
            let stored: Vec<Option<OffsetDateTime>> =
                items::table.select(items::at).order(items::id).load_exact(connection, 2).await?;
            let found: i64 =
                items::table.filter(items::at.eq(committed)).count().load_one(connection).await?;
            Ok((stored, found))
        })
        .await
        .unwrap();

    let [(first, first_again), (second, second_again)] = seen.into_inner().unwrap()[..] else {
        panic!("two attempts");
    };
    assert_eq!(first, first_again);
    assert_eq!(second, second_again);
    assert_ne!(first, second);
    assert_eq!(committed, second);
    // Two attempts at the write, and one read.
    assert_eq!(reads.load(Ordering::SeqCst), 3);

    let expected = OffsetDateTime::UNIX_EPOCH
        + time::Duration::seconds(1)
        + time::Duration::microseconds(123_456);
    assert_eq!(committed.get(), expected);
    assert_eq!(committed.get().offset(), UtcOffset::UTC);
    assert_eq!(stored, [Some(expected), Some(expected)]);
    assert_eq!(found, 2);
}

/// The server ran the statement, so the transaction goes on, and the statements after it run. But
/// what the write did is other than its query said, so the transaction rolls back however the
/// closure ends, and with the first miscount, where it returned `Ok`.
#[tokio::test]
async fn a_write_that_miscounts_rolls_back_whatever_the_closure_returns() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();

    let written = database
        .write(async |connection| {
            insert(connection, 1).await?;
            let now = connection.now();
            let clear = || diesel::update(items::table).set(items::at.eq(now));
            let first = clear().execute_exact(connection, 2).await;
            assert!(matches!(first, Err(Error::RowCount { .. })), "{first:?}");
            clear().execute_exact(connection, 1).await?;
            let second = clear().execute_command(connection).await;
            assert!(matches!(second, Err(Error::RowCount { .. })), "{second:?}");
            Ok(())
        })
        .await;

    let first = matches!(
        written,
        Err(Error::RowCount { ref expected, found: Found::Exactly(1) }) if *expected == (2..=2)
    );
    assert!(first, "{written:?}");
    assert_eq!(item_ids(&client).await.unwrap(), [0_i32; 0]);
}

/// A read has nothing to roll back, so one that miscounts, in a write too, leaves the closure to
/// decide. Here it goes on to commit.
#[tokio::test]
async fn a_read_that_miscounts_in_a_write_leaves_the_transaction_alive() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();

    let disagreed = database
        .write(async |connection| {
            insert(connection, 1).await?;
            let disagreed = items::table.select(items::id).load_exact::<i32>(connection, 2).await;
            Ok(disagreed)
        })
        .await
        .unwrap();

    let expected = matches!(
        disagreed,
        Err(Error::RowCount { ref expected, found: Found::Exactly(1) }) if *expected == (2..=2)
    );
    assert!(expected, "{disagreed:?}");
    assert_eq!(item_ids(&client).await.unwrap(), [1]);
}

/// A refusal after a miscount is the server's own reason for aborting the transaction, and a
/// failure to serialize is one that a retry gets past, so the write runs again.
#[tokio::test]
async fn a_serialization_failure_after_a_miscount_is_retried() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let attempts = AtomicU8::new(0);

    let written = database
        .write(async |connection| {
            let attempt = next(&attempts);
            if attempt > ATTEMPTS_MAX {
                return Err(past_the_last_attempt());
            }
            if attempt > 1 {
                return insert(connection, 1).await;
            }

            let now = connection.now();
            let none = diesel::update(items::table).set(items::at.eq(now));
            let miscounted = none.execute_one(connection).await;
            assert!(matches!(miscounted, Err(Error::RowCount { .. })), "{miscounted:?}");
            let failed = fail(connection, SERIALIZATION_FAILURE).await;
            assert!(failed.as_ref().is_err_and(is_serialization_failure), "{failed:?}");
            Ok(())
        })
        .await;

    assert!(written.is_ok(), "{written:?}");
    assert_eq!(attempts.into_inner(), 2);
    assert_eq!(item_ids(&client).await.unwrap(), [1]);
}

/// A failure on this side, in reading a row, is one that the server never saw, so the transaction
/// goes on. Last, so that the check before the end, and not a statement after it, finds the
/// transaction alive.
#[tokio::test]
async fn a_row_that_does_not_decode_leaves_the_transaction_alive() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();

    let undecodable = database
        .write(async |connection| {
            insert(connection, 1).await?;
            #[expect(clippy::disallowed_methods, reason = "one column, a NULL of type int")]
            let null = diesel::dsl::sql::<Integer>("NULL::int");
            let undecodable = diesel::select(null).load_one::<i32>(connection).await;
            Ok(undecodable)
        })
        .await
        .unwrap();

    let decode = matches!(undecodable, Err(Error::Query(DieselError::DeserializationError(_))));
    assert!(decode, "{undecodable:?}");
    assert_eq!(item_ids(&client).await.unwrap(), [1]);
}

/// The first row doesn't decode, so reading stops there, and the server refuses the statement at
/// the second, which this side never reads. A `COMMIT` would roll back and call it a success. The
/// check before the end finds the transaction aborted, so the write fails, and nothing commits.
#[tokio::test]
async fn a_refusal_after_a_row_that_does_not_decode_commits_nothing_and_fails() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let attempts = AtomicU8::new(0);

    let written = database
        .write(async |connection| {
            next(&attempts);
            insert(connection, 1).await?;
            // In the order they were inserted, as a scan of a table this small reads them.
            let row = "CASE WHEN id = 1 THEN NULL ELSE fail_with('P0001') END";
            #[expect(clippy::disallowed_methods, reason = "one column, a CASE diesel can't write")]
            let rows = numbers::table
                .select(diesel::dsl::sql::<Integer>(row))
                .load_exact::<i32>(connection, 2);
            let rows = rows.await;
            let decode = matches!(rows, Err(Error::Query(DieselError::DeserializationError(_))));
            assert!(decode, "{rows:?}");
            Ok(())
        })
        .await;

    let aborted = matches!(written, Err(Error::Aborted(DatabaseErrorKind::Unknown)));
    assert!(aborted, "{written:?}");
    assert_eq!(attempts.into_inner(), 1);
    assert_eq!(item_ids(&client).await.unwrap(), [0_i32; 0]);
}

/// Waits until `pid` runs `slow_fail_with`, as the outside `client` sees it.
async fn running_slowly(client: &Client, pid: i32) -> Result<(), tokio_postgres::Error> {
    let running = "SELECT EXISTS (SELECT FROM pg_stat_activity
                     WHERE pid = $1 AND state = 'active' AND query LIKE '%slow_fail_with%')";
    while !client.query_one(running, &[&pid]).await?.get::<_, bool>(0) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Ok(())
}

/// The closure drops a statement's future while the server runs it, as a timeout around it would,
/// and returns `Ok`. What the server answered, the closure never read.
async fn drop_a_slow_statement(
    database: &Database,
    client: &Client,
    sqlstate: Option<&'static str>,
) -> Result<(), Error> {
    database
        .write(async |connection| {
            insert(connection, 1).await?;
            let pid: i32 = diesel::select(pg_backend_pid()).load_one(connection).await?;
            let slow = diesel::select(slow_fail_with(sqlstate)).load_one::<i32>(connection);
            // A failure of the test's own, as `past_the_last_attempt` is, which nothing retries.
            let failed =
                |message: String| Error::Query(DieselError::QueryBuilderError(message.into()));
            tokio::select! {
                ran = slow => Err(failed(format!("ran to its end before it was dropped: {ran:?}"))),
                running = running_slowly(client, pid) => {
                    running.map_err(|error| failed(error.to_string()))
                },
            }
        })
        .await
}

/// The server refuses the dropped statement, after the closure has gone on. The check before the
/// end finds the transaction aborted, so the write fails, and nothing commits.
#[tokio::test]
async fn a_dropped_statement_that_the_server_refuses_commits_nothing_and_fails() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();

    let written = drop_a_slow_statement(&database, &client, Some(OTHER_FAILURE)).await;

    let aborted = matches!(written, Err(Error::Aborted(DatabaseErrorKind::Unknown)));
    assert!(aborted, "{written:?}");
    assert_eq!(item_ids(&client).await.unwrap(), [0_i32; 0]);
}

/// The server runs the dropped statement to its end. The check finds the transaction alive, so the
/// write commits.
#[tokio::test]
async fn a_dropped_statement_that_the_server_takes_commits() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();

    let written = drop_a_slow_statement(&database, &client, None).await;

    written.unwrap();
    assert_eq!(item_ids(&client).await.unwrap(), [1]);
}

/// At startup, and not at each transaction after it. What the error says names the part that is
/// wrong, and not the password.
#[test]
fn a_url_that_the_client_cannot_read_fails_the_build() {
    let built = Database::build(
        "postgres://postgres:hunter2@127.0.0.1:x/scaffold",
        ONE,
        CONNECTION_WAIT_MAX,
    );

    let Err(error) = built else { panic!("a port of `x` built") };
    let message = error.to_string();
    assert!(message.contains("`port`"), "{message}");
    assert!(!message.contains("hunter2"), "{message}");
}

/// The client reads each of these as a URL with no host, or with hosts that are all empty, and
/// connecting to it fails every time.
#[test]
fn a_url_that_names_no_host_fails_the_build() {
    for url in ["", "dbname=scaffold password=hunter2", "postgres://,"] {
        let built = Database::build(url, ONE, CONNECTION_WAIT_MAX);

        let Err(error) = built else { panic!("{url:?} built") };
        let message = error.to_string();
        assert_eq!(message, "the database URL names no host, so every connection would fail");
    }
}

/// The client has no TLS, so a URL that requires it would fail every connection, after the build
/// and at every transaction. It fails the build, and the error names the setting.
#[test]
fn a_url_that_requires_tls_fails_the_build() {
    for setting in ["sslmode", "channel_binding"] {
        let url = format!("postgres://postgres:hunter2@127.0.0.1:5432/scaffold?{setting}=require");
        let built = Database::build(&url, ONE, CONNECTION_WAIT_MAX);

        let Err(error) = built else { panic!("{setting}=require built") };
        let message = error.to_string();
        assert!(message.contains(&format!("{setting}=require")), "{message}");
        assert!(!message.contains("hunter2"), "{message}");
    }
}

/// No connection can be made in no time.
#[test]
fn a_wait_timeout_of_zero_is_none() {
    assert_eq!(WaitTimeout::new(Duration::ZERO), None);
    let shortest = WaitTimeout::new(Duration::from_nanos(1)).map(WaitTimeout::get);
    assert_eq!(shortest, Some(Duration::from_nanos(1)));
}

/// One connection, which a transaction holds, so the next waits for it, and only for as long as
/// the pool's `wait_timeout`.
#[tokio::test]
async fn a_transaction_waits_for_a_connection_no_longer_than_the_timeout() {
    let (test_database, _client) = setup().await.unwrap();
    let database = Database::build(test_database.url(), ONE, WAIT_SHORT).unwrap();
    let (held, released) = (Notify::new(), Notify::new());

    let first = database.read(async |_connection| {
        held.notify_one();
        released.notified().await;
        Ok(())
    });
    let second = async {
        held.notified().await;
        let second = database.read(async |_connection| Ok(())).await;
        released.notify_one();
        second
    };
    let (first, second) = tokio::join!(first, second);

    first.unwrap();
    let timed_out = matches!(second, Err(Error::Pool(PoolError::Timeout(TimeoutType::Wait))));
    assert!(timed_out, "{second:?}");
}

/// A server that takes the connection and never answers, so making one waits, and only for as long
/// as `wait_timeout`.
#[tokio::test]
async fn a_server_that_never_answers_is_given_up_on_at_the_timeout() {
    // Bound and never accepted, so the kernel completes the handshake, and nothing reads what the
    // client sends.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let url = format!("postgres://postgres@127.0.0.1:{port}/scaffold");
    let database = Database::build(&url, ONE, WAIT_SHORT).unwrap();

    let read = database.read(async |_connection| Ok(())).await;

    let timed_out = matches!(read, Err(Error::Pool(PoolError::Timeout(TimeoutType::Create))));
    assert!(timed_out, "{read:?}");
    drop(listener);
}

/// Long enough for a connection through [`holding_proxy`] to be made, and short for a test to wait
/// out.
const WAIT_PROXIED: WaitTimeout = WaitTimeout::new(Duration::from_secs(1)).unwrap();

/// A server that takes the connection and diesel-async's setup of it, and never answers the
/// session's settings, which are the last part of making it. So making one waits, and only for as
/// long as `wait_timeout`.
#[tokio::test]
async fn a_server_that_never_answers_the_session_settings_is_given_up_on_at_the_timeout() {
    let (test_database, _client) = setup().await.unwrap();
    let held = Arc::new(AtomicBool::new(false));
    let url = holding_proxy(test_database.url(), "statement_timeout", Arc::clone(&held)).unwrap();
    let database = Database::build(&url, ONE, WAIT_PROXIED).unwrap();

    let read = database.read(async |_connection| Ok(())).await;

    let timed_out = matches!(read, Err(Error::Pool(PoolError::Timeout(TimeoutType::Create))));
    assert!(timed_out, "{read:?}");
    // And not at the handshake, or a test that a slow machine timed out early would pass.
    assert!(held.load(Ordering::SeqCst), "the timeout came before the settings were sent");
}

/// A URL to a proxy on loopback, which passes one connection through to `url`'s socket until the
/// client sends `marker`. It keeps those bytes and all after them from the server, and sets `held`.
fn holding_proxy(url: &str, marker: &'static str, held: Arc<AtomicBool>) -> io::Result<String> {
    let config: tokio_postgres::Config = url.parse().map_err(io::Error::other)?;
    let (Some(user), Some(dbname), [Host::Unix(directory)], [port]) =
        (config.get_user(), config.get_dbname(), config.get_hosts(), config.get_ports())
    else {
        return Err(io::Error::other(format!("not one socket: {url}")));
    };
    let socket = directory.join(format!(".s.PGSQL.{port}"));
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let proxied = format!("postgres://{user}@127.0.0.1:{}/{dbname}", listener.local_addr()?.port());
    std::thread::spawn(move || pass_through(&listener, &socket, marker.as_bytes(), &held));
    Ok(proxied)
}

/// What [`holding_proxy`] runs, on threads, as it blocks.
fn pass_through(
    listener: &TcpListener,
    socket: &Path,
    marker: &[u8],
    held: &AtomicBool,
) -> io::Result<()> {
    let (client, _) = listener.accept()?;
    let server = UnixStream::connect(socket)?;
    let (mut from_server, mut to_client) = (server.try_clone()?, client.try_clone()?);
    std::thread::spawn(move || io::copy(&mut from_server, &mut to_client));

    let (mut from_client, mut to_server) = (client, server);
    // All the client sent, so that `marker` is found across two reads too.
    let mut sent = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let read = from_client.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        sent.extend_from_slice(&buffer[..read]);
        if sent.windows(marker.len()).any(|window| window == marker) {
            held.store(true, Ordering::SeqCst);
        }
        if !held.load(Ordering::SeqCst) {
            to_server.write_all(&buffer[..read])?;
        }
    }
}

/// The connection goes during the transaction, after a failure that a retry could get past. Its
/// rollback fails, so no retry runs on a connection that can't take one, and the failure is the one
/// the closure got. The next transaction runs on another backend, as the pool drops a connection
/// whose socket has closed, before it would check one with a `SELECT 1`.
#[tokio::test]
async fn a_connection_that_dies_in_a_transaction_is_not_retried_on() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let attempts = AtomicU8::new(0);
    let killed = Mutex::new(Vec::new());

    let written = database
        .write(async |connection| {
            next(&attempts);
            let pid: i32 = diesel::select(pg_backend_pid()).load_one(connection).await?;
            killed.lock().unwrap().push(pid);

            let failed = fail(connection, SERIALIZATION_FAILURE).await;
            // Waits until the backend has gone, for up to ten seconds.
            let ended = client.query_one("SELECT pg_terminate_backend($1, 10000)", &[&pid]).await;
            assert!(ended.unwrap().get::<_, bool>(0), "{pid} didn't end");
            failed
        })
        .await;
    let next_pid = database
        .read(async |connection| diesel::select(pg_backend_pid()).load_one::<i32>(connection).await)
        .await;

    assert!(written.as_ref().is_err_and(is_serialization_failure), "{written:?}");
    assert_eq!(attempts.into_inner(), 1);
    let killed = killed.into_inner().unwrap();
    assert_eq!(killed.len(), 1);
    assert_ne!(killed[0], next_pid.unwrap());
}

/// The server checks a deferred key at `COMMIT` and refuses it there, with a kind that diesel
/// names, so the transaction rolled back. The write fails with that refusal, after one attempt.
#[tokio::test]
async fn a_commit_that_the_server_refuses_fails_with_the_refusal() {
    let (test_database, client) = setup().await.unwrap();
    client
        .batch_execute(
            "ALTER TABLE items DROP CONSTRAINT items_pkey,
               ADD CONSTRAINT items_id_key UNIQUE (id) DEFERRABLE INITIALLY DEFERRED",
        )
        .await
        .unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let attempts = AtomicU8::new(0);

    let written = database
        .write(async |connection| {
            next(&attempts);
            insert(connection, 1).await?;
            insert(connection, 1).await
        })
        .await;

    let refused = matches!(
        written,
        Err(Error::Query(DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, _)))
    );
    assert!(refused, "{written:?}");
    assert_eq!(attempts.into_inner(), 1);
    assert_eq!(item_ids(&client).await.unwrap(), [0_i32; 0]);
}

/// The session ends inside its `COMMIT`, as a deferred trigger ends its own backend, so no refusal
/// comes that diesel names. From this side that is a `COMMIT` that may have committed, so the write
/// says so, and doesn't run again.
#[tokio::test]
async fn a_commit_that_ends_with_no_refusal_is_unknown_and_not_retried() {
    let (test_database, client) = setup().await.unwrap();
    client
        .batch_execute(
            "CREATE FUNCTION end_session() RETURNS trigger LANGUAGE plpgsql AS $body$
             BEGIN
               PERFORM pg_terminate_backend(pg_backend_pid());
               RETURN NULL;
             END $body$;

             CREATE CONSTRAINT TRIGGER end_session_at_commit AFTER INSERT ON items
               DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION end_session();",
        )
        .await
        .unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let attempts = AtomicU8::new(0);

    let written = database
        .write(async |connection| {
            next(&attempts);
            insert(connection, 1).await
        })
        .await;

    assert!(matches!(written, Err(Error::CommitUnknown(_))), "{written:?}");
    assert_eq!(attempts.into_inner(), 1);
}

/// Each attempt is a span with its number, and one that failed to serialize says so. The metrics
/// count each failure to serialize, each transaction that gave up after its last attempt, and the
/// wait for each transaction's connection, and they read how many of the pool's are in use. Here
/// a write that gets through at its third attempt, and a read that never does.
#[tokio::test]
async fn each_attempt_is_a_span_and_the_retries_and_the_pool_are_counted() {
    let metrics = InMemoryMetricExporter::default();
    let meters = SdkMeterProvider::builder()
        .with_reader(PeriodicReader::builder(metrics.clone()).build())
        .build();
    opentelemetry::global::set_meter_provider(meters.clone());
    let spans = InMemorySpanExporter::default();
    let traces = SdkTracerProvider::builder().with_simple_exporter(spans.clone()).build();
    let layer = tracing_opentelemetry::layer().with_tracer(traces.tracer("test"));
    // The test's runtime has one thread, this one.
    let _subscriber = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));

    let (test_database, _client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let (reads, writes) = (AtomicU8::new(0), AtomicU8::new(0));
    let written = database
        .write(async |connection| {
            if next(&writes) < ATTEMPTS_MAX {
                fail(connection, SERIALIZATION_FAILURE).await?;
            }
            Ok(())
        })
        .await;
    written.unwrap();
    let read = database
        .read(async |connection| {
            if next(&reads) > ATTEMPTS_MAX {
                return Err(past_the_last_attempt());
            }
            fail(connection, SERIALIZATION_FAILURE).await
        })
        .await;
    assert!(read.as_ref().is_err_and(is_serialization_failure), "{read:?}");

    meters.force_flush().unwrap();
    let exported = metrics.get_finished_metrics().unwrap();
    // The value of each data point of the counter `name`, by its `db.transaction.mode`.
    let counted = |metrics: &[ResourceMetrics], name: &str| {
        let mut counted = Vec::new();
        let last = metrics.last().unwrap();
        for metric in last.scope_metrics().flat_map(ScopeMetrics::metrics) {
            if metric.name() != name {
                continue;
            }
            let AggregatedMetrics::U64(MetricData::Sum(sum)) = metric.data() else {
                panic!("{name}");
            };
            for point in sum.data_points() {
                let mode = point
                    .attributes()
                    .find(|key_value| key_value.key.as_str() == "db.transaction.mode");
                counted.push((mode.unwrap().value.to_string(), point.value()));
            }
        }
        counted.sort();
        counted
    };
    let failures = counted(&exported, "db.transaction.serialization_failures");
    assert_eq!(failures, [("read".to_owned(), 3), ("write".to_owned(), 2)]);
    let exhausted = counted(&exported, "db.transaction.exhausted");
    assert_eq!(exhausted, [("read".to_owned(), 1)]);

    let last = exported.last().unwrap();
    let all: Vec<_> = last.scope_metrics().flat_map(ScopeMetrics::metrics).collect();
    let named = |name: &str| *all.iter().find(|metric| metric.name() == name).unwrap();
    let AggregatedMetrics::F64(MetricData::Histogram(waits)) =
        named("db.client.connection.wait_time").data()
    else {
        panic!("db.client.connection.wait_time");
    };
    let waits: Vec<_> = waits.data_points().collect();
    assert_eq!(waits.len(), 1);
    assert_eq!(waits[0].count(), 2);
    let pool = waits[0]
        .attributes()
        .find(|key_value| key_value.key.as_str() == "db.client.connection.pool.name");
    assert!(pool.is_some_and(|pool| !pool.value.as_str().is_empty()), "{pool:?}");
    let AggregatedMetrics::I64(MetricData::Sum(connections)) =
        named("db.client.connection.count").data()
    else {
        panic!("db.client.connection.count");
    };
    let mut by_state: Vec<_> = connections
        .data_points()
        .map(|point| {
            let state = point
                .attributes()
                .find(|key_value| key_value.key.as_str() == "db.client.connection.state");
            (state.unwrap().value.to_string(), point.value())
        })
        .collect();
    by_state.sort();
    // The one connection, idle between the two transactions and after them.
    assert_eq!(by_state, [("idle".to_owned(), 1), ("used".to_owned(), 0)]);

    let attempts: Vec<_> = spans
        .get_finished_spans()
        .unwrap()
        .into_iter()
        .map(|span| {
            let attribute = |key: &str| {
                let found = span.attributes.iter().find(|key_value| key_value.key.as_str() == key);
                found.map(|key_value| key_value.value.to_string())
            };
            let failure = (attribute("error.type"), attribute("db.response.status_code"));
            (span.name.into_owned(), attribute("db.transaction.attempt"), failure)
        })
        .collect();
    // By the name a statement's event gives it, and by its SQLSTATE.
    let attempt = |name: &str, number: &str, failed: bool| {
        let failure = if failed {
            (Some("serialization_failure".to_owned()), Some("40001".to_owned()))
        } else {
            (None, None)
        };
        (name.to_owned(), Some(number.to_owned()), failure)
    };
    assert_eq!(
        attempts,
        [
            attempt("write transaction", "1", true),
            attempt("write transaction", "2", true),
            attempt("write transaction", "3", false),
            attempt("read transaction", "1", true),
            attempt("read transaction", "2", true),
            attempt("read transaction", "3", true),
        ],
    );
}

/// Once the pool closes, the server sees its idle connection end, and a transaction after it fails
/// with no connection taken.
#[tokio::test]
async fn a_closed_pool_ends_its_connections_and_takes_no_more() {
    let (test_database, client) = setup().await.unwrap();
    let database = database_of(&test_database, ONE).unwrap();
    let pid = database
        .read(async |connection| diesel::select(pg_backend_pid()).load_one(connection).await)
        .await;
    let pid: i32 = pid.unwrap();
    let alive = "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE pid = $1)";
    assert!(client.query_one(alive, &[&pid]).await.unwrap().get::<_, bool>(0));

    database.clone().close();
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        while client.query_one(alive, &[&pid]).await.unwrap().get::<_, bool>(0) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    ended.await.unwrap();

    let read = database
        .read(async |connection| diesel::select(pg_backend_pid()).load_one(connection).await)
        .await;
    assert!(matches!(read, Err::<i32, _>(Error::Pool(PoolError::Closed))), "{read:?}");
}
