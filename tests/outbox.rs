//! The worker of `scaffold::outbox`, on a database of each test's own, in real time: each test
//! runs a worker or two, as pods would, and sends messages through `outbox::send` in a
//! `database.write`. A handler is a fn that captures nothing, so each reports what it did through
//! statics of its test, and each test runs in a process of its own. What the table holds is read
//! from outside, by a client of the test's own.
//!
//! A worker killed mid-handler is a child process, this binary again, that runs the one test that
//! is ignored, [`child_whose_handler_hangs`], until the test kills it.

use std::{
    collections::BTreeSet,
    num::NonZeroUsize,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use database::{
    Database, WaitTimeout, WriteConnection,
    prelude::*,
    queries::outbox::{CLAIM_FOR, TRIES_MAX, Try},
    testing::TestDatabase,
};
use scaffold::outbox::{
    self, Address, Context, Handler, InDatabase, Message, MessageId, Outbox, Outgoing, Outside,
};
use stop::Guard;
use time::OffsetDateTime;
use tokio::{
    process::Command,
    sync::Semaphore,
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};
use tokio_postgres::{Client, NoTls};

/// Far more than any test here waits for a connection.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

/// Far more than any test here waits for what the table holds.
const WAIT_MAX: Duration = Duration::from_secs(30);

/// What a test waits to see that something doesn't happen: many times what it takes when it does.
const QUIET: Duration = Duration::from_millis(500);

/// A poll that no test here waits for, so that what is handled was woken by its notification.
const HOUR: Duration = Duration::from_hours(1);

/// What the child that [`child_whose_handler_hangs`] runs reads its database's URL from.
const CHILD_DATABASE_URL: &str = "OUTBOX_TEST_CHILD_DATABASE_URL";

/// A database of the test's own, and a client that reads what committed, in READ COMMITTED, as it
/// takes no part in what the workers serialize.
async fn setup() -> (TestDatabase, Client) {
    let test_database = database::testing::test_database().await;
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("SET default_transaction_isolation = 'read committed'").await.unwrap();
    (test_database, client)
}

/// A `Database` on `url` whose clock is `clock`, as a pod's.
fn database_with(url: &str, clock: Arc<database::Clock>) -> Database {
    let connections = NonZeroUsize::new(8).unwrap();
    Database::build_with_clock(url, connections, CONNECTION_WAIT_MAX, clock).unwrap()
}

/// A `Database` on `url` whose clock is the system's, `offset` on, as a pod whose clock is ahead.
fn database_ahead(url: &str, offset: time::Duration) -> Database {
    let clock = Arc::new(move || {
        #[expect(clippy::disallowed_methods, reason = "a pod's clock, which this moves on")]
        let now = OffsetDateTime::now_utc();
        now + offset
    });
    database_with(url, clock)
}

fn database_on(url: &str) -> Database {
    database_ahead(url, time::Duration::ZERO)
}

/// A worker of `handlers`, as a pod runs it, on `database`, until [`Worker::stop`].
struct Worker {
    guard: Guard,
    running: JoinHandle<Result<(), stop::Error>>,
}

impl Worker {
    fn start(handlers: &'static [Handler], database: Database, poll_every: Duration) -> Self {
        let outbox = Outbox::new(handlers).unwrap().polling_every(poll_every);
        let (stop, guard) = stop::new();
        let running = tokio::spawn(outbox::run(outbox, Context { database }, stop));
        Self { guard, running }
    }

    /// Brings the stop, and waits for the worker to end, which it does well.
    async fn stop(self) {
        let Self { guard, running } = self;
        drop(guard);
        timeout(WAIT_MAX, running).await.unwrap().unwrap().unwrap();
    }
}

/// Sends `message` on `database`, in a write of its own, and gives back its id.
async fn send<M: Message>(database: &Database, message: &M) -> MessageId {
    let outgoing = Outgoing::new(message).unwrap();
    database.write(async |connection| outbox::send(connection, &outgoing).await).await.unwrap()
}

/// A message, as the table holds it: its id, tries, whether a claim holds it, its error, and
/// whether it is dead.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    id: String,
    attempts: i16,
    claimed: bool,
    last_error: Option<String>,
    dead: bool,
}

/// Each message, in the order of its id.
async fn rows(client: &Client) -> Vec<Row> {
    let rows = client
        .query(
            "SELECT id::text, attempts::smallint, claim IS NOT NULL, last_error::text,
               dead_at IS NOT NULL
             FROM outbox ORDER BY id",
            &[],
        )
        .await
        .unwrap();
    let row = |row: &tokio_postgres::Row| Row {
        id: row.get(0),
        attempts: row.get(1),
        claimed: row.get(2),
        last_error: row.get(3),
        dead: row.get(4),
    };
    rows.iter().map(row).collect()
}

/// Until `done` holds, which is polled, or [`WAIT_MAX`].
async fn until<T>(what: &str, mut done: impl AsyncFnMut() -> Option<T>) -> T {
    let waited = timeout(WAIT_MAX, async {
        loop {
            if let Some(done) = done().await {
                return done;
            }
            sleep(Duration::from_millis(10)).await;
        }
    });
    match waited.await {
        Ok(done) => done,
        Err(elapsed) => panic!("{what}: {elapsed}"),
    }
}

/// Until the outbox holds no message.
async fn until_empty(client: &Client) {
    until("an empty outbox", async || rows(client).await.is_empty().then_some(())).await;
}

/// How many sessions listen as the outbox's worker does.
async fn listeners(client: &Client) -> i64 {
    let row = client
        .query_one(
            "SELECT count(*) FROM pg_stat_activity
             WHERE application_name = 'outbox listener' AND datname = current_database()",
            &[],
        )
        .await
        .unwrap();
    row.get(0)
}

/// Until `count` sessions listen.
async fn until_listening(client: &Client, count: i64) {
    let listening = async || (listeners(client).await == count).then_some(());
    until("the workers listening", listening).await;
}

/// The calls of an outside handler, each by its message's id, in the order that they came.
static PINGED: Mutex<Vec<MessageId>> = Mutex::new(Vec::new());

fn pinged() -> Vec<MessageId> {
    PINGED.lock().unwrap().clone()
}

/// A message whose handler records that it ran.
#[derive(serde::Serialize, serde::Deserialize)]
struct Ping;

impl Message for Ping {
    const ADDRESS: Address = Address::new("ping");
}

impl Outside for Ping {
    fn handle(
        _: Context,
        id: MessageId,
        _: Self,
    ) -> impl Future<Output = Result<(), outbox::Error>> {
        PINGED.lock().unwrap().push(id);
        std::future::ready(Ok(()))
    }
}

static PINGS: [Handler; 1] = [Handler::outside::<Ping>()];

/// With a poll of an hour, a message that commits is handled within a second, so the notification
/// woke the worker, and it's gone from the table.
#[tokio::test]
async fn a_committed_message_is_handled_within_a_second_of_its_notification() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&PINGS, database.clone(), HOUR);
    until_listening(&client, 1).await;

    let sent_at = Instant::now();
    let id = send(&database, &Ping).await;
    until("the ping", async || (pinged() == [id]).then_some(())).await;
    let took = sent_at.elapsed();
    until_empty(&client).await;
    worker.stop().await;

    assert!(took < Duration::from_secs(1), "{took:?}");
    assert_eq!(pinged(), [id]);
}

/// The worker's session that listens is ended, and a message commits while it listens again: the
/// claim that follows each `LISTEN` reads it, with a poll of an hour.
#[tokio::test]
async fn a_message_that_commits_while_the_listener_reconnects_is_handled_without_the_poll() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&PINGS, database.clone(), HOUR);
    until_listening(&client, 1).await;

    let ended = client
        .query_one(
            "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity
             WHERE application_name = 'outbox listener' AND datname = current_database()",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(ended.get::<_, i64>(0), 1);
    let id = send(&database, &Ping).await;
    until("the ping", async || (pinged() == [id]).then_some(())).await;
    until_listening(&client, 1).await;
    worker.stop().await;
    assert_eq!(pinged(), [id]);
}

/// A send in a write that rolls back is never handled, and one in an attempt that fails to
/// serialize and runs again is one message, handled once.
#[tokio::test]
async fn a_rolled_back_send_is_never_handled_and_a_retried_one_once() {
    #[declare_sql_function]
    extern "SQL" {
        fn fail_with(sqlstate: diesel::sql_types::Text) -> diesel::sql_types::Integer;
    }

    let (test_database, client) = setup().await;
    client
        .batch_execute(
            "CREATE FUNCTION fail_with(sqlstate TEXT) RETURNS INT LANGUAGE plpgsql AS $$
             BEGIN
               RAISE EXCEPTION 'failed on purpose' USING ERRCODE = sqlstate;
             END $$",
        )
        .await
        .unwrap();
    let database = database_on(test_database.url());
    let worker = Worker::start(&PINGS, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let outgoing = Outgoing::new(&Ping).unwrap();

    let rolled_back = database.write(async |connection| {
        outbox::send(connection, &outgoing).await?;
        Err::<(), _>(database::Error::RowCount {
            expected: 1..=1,
            found: database::Found::Exactly(0),
        })
    });
    assert!(rolled_back.await.is_err());
    sleep(QUIET).await;
    assert_eq!(pinged(), []);

    let attempts = AtomicUsize::new(0);
    let retried = database.write(async |connection| {
        let id = outbox::send(connection, &outgoing).await?;
        if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
            diesel::select(fail_with("40001")).load_one::<i32>(connection).await?;
        }
        Ok(id)
    });
    let id = retried.await.unwrap();
    assert_eq!(attempts.into_inner(), 2);
    until("the ping", async || (pinged() == [id]).then_some(())).await;
    until_empty(&client).await;
    sleep(QUIET).await;
    worker.stop().await;
    assert_eq!(pinged(), [id]);
}

diesel::table! {
    /// Each message that [`Applied`]'s handler applied, a row for each time.
    applied (message) {
        message -> BigInt,
    }
}

/// A message whose handler's effect is a row in this database.
#[derive(serde::Serialize, serde::Deserialize)]
struct Applied {
    index: u32,
}

impl Message for Applied {
    const ADDRESS: Address = Address::new("applied");
}

impl InDatabase for Applied {
    async fn handle(
        connection: &mut WriteConnection<'_>,
        id: MessageId,
        _: &Self,
    ) -> Result<(), database::Error> {
        let insert = diesel::insert_into(applied::table).values(applied::message.eq(*id));
        insert.execute_one(connection).await
    }
}

/// The messages that [`Touched`]'s handler is in, which no other worker's should be in at once,
/// and how many times one was.
static TOUCHING: Mutex<BTreeSet<MessageId>> = Mutex::new(BTreeSet::new());
static OVERLAPS: AtomicUsize = AtomicUsize::new(0);
static TOUCHED: Mutex<Vec<MessageId>> = Mutex::new(Vec::new());

/// A message whose handler reaches outside, so it runs before its message is deleted, and would
/// run on both workers at once if both had claimed it.
#[derive(serde::Serialize, serde::Deserialize)]
struct Touched {
    index: u32,
}

impl Message for Touched {
    const ADDRESS: Address = Address::new("touched");
}

/// Takes the message out of [`TOUCHING`] however the handler ends, its future dropped too.
struct Touching(MessageId);

impl Drop for Touching {
    fn drop(&mut self) {
        TOUCHING.lock().unwrap().remove(&self.0);
    }
}

impl Outside for Touched {
    async fn handle(_: Context, id: MessageId, _: Self) -> Result<(), outbox::Error> {
        if !TOUCHING.lock().unwrap().insert(id) {
            OVERLAPS.fetch_add(1, Ordering::SeqCst);
        }
        let _touching = Touching(id);
        // Long enough for the other worker's claims to come while this one runs.
        sleep(Duration::from_millis(2)).await;
        TOUCHED.lock().unwrap().push(id);
        Ok(())
    }
}

static BOTH: [Handler; 2] = [Handler::in_database::<Applied>(), Handler::outside::<Touched>()];

/// Two workers over one table, as two pods, and many messages: the database-only handler applies
/// each of its own once, as its row and the message's delete commit together, and no message is
/// claimed by both at once, which the outside handler, which runs before the delete, would see.
#[tokio::test]
async fn two_workers_apply_each_message_once_and_never_claim_one_both() {
    const MESSAGES: u32 = 200;
    let (test_database, client) = setup().await;
    client.batch_execute("CREATE TABLE applied (message BIGINT NOT NULL)").await.unwrap();
    let database = database_on(test_database.url());
    let workers: Vec<_> =
        (0..2).map(|_| Worker::start(&BOTH, database_on(test_database.url()), HOUR)).collect();
    until_listening(&client, 2).await;

    let applied: Vec<_> =
        (0..MESSAGES).map(|index| Outgoing::new(&Applied { index }).unwrap()).collect();
    let touched: Vec<_> =
        (0..MESSAGES).map(|index| Outgoing::new(&Touched { index }).unwrap()).collect();
    let sent = database.write(async |connection| {
        let (mut applied_ids, mut touched_ids) = (Vec::new(), Vec::new());
        for (applied, touched) in applied.iter().zip(&touched) {
            applied_ids.push(outbox::send(connection, applied).await?);
            touched_ids.push(outbox::send(connection, touched).await?);
        }
        Ok((applied_ids, touched_ids))
    });
    let (applied_ids, touched_ids) = sent.await.unwrap();
    until_empty(&client).await;
    for worker in workers {
        worker.stop().await;
    }

    let rows = client.query("SELECT message::text FROM applied", &[]).await.unwrap();
    let rows: Vec<String> = rows.iter().map(|row| row.get(0)).collect();
    let once: BTreeSet<_> = rows.iter().cloned().collect();
    assert_eq!(once.len(), rows.len(), "a message applied twice");
    assert_eq!(once, applied_ids.iter().map(|id| id.to_string()).collect());
    let touched = TOUCHED.lock().unwrap().clone();
    let touched_once: BTreeSet<_> = touched.iter().copied().collect();
    assert_eq!(touched_once.len(), touched.len(), "a message handled twice");
    assert_eq!(touched_once, touched_ids.into_iter().collect());
    assert_eq!(OVERLAPS.load(Ordering::SeqCst), 0);
}

/// The calls of [`Refused`]'s handler, which fails each time.
static REFUSALS: AtomicUsize = AtomicUsize::new(0);

#[derive(serde::Serialize, serde::Deserialize)]
struct Refused;

impl Message for Refused {
    const ADDRESS: Address = Address::new("refused");
}

impl Outside for Refused {
    fn handle(
        _: Context,
        _: MessageId,
        _: Self,
    ) -> impl Future<Output = Result<(), outbox::Error>> {
        let call = REFUSALS.fetch_add(1, Ordering::SeqCst) + 1;
        std::future::ready(Err(format!("refused, call {call}").into()))
    }
}

static REFUSING: [Handler; 1] = [Handler::outside::<Refused>()];

/// When the message is due again, in microseconds of the epoch, by the table.
async fn available_at(client: &Client) -> i64 {
    let select = "SELECT (EXTRACT(EPOCH FROM available_at) * 1000000)::bigint FROM outbox";
    client.query_one(select, &[]).await.unwrap().get(0)
}

/// A handler that fails each time is tried again after each pause, which doubles, and not before,
/// and after its last try the message is dead and nothing runs it again, however late. On a clock
/// that the test sets, which it moves to each pause's end, and to just before it, with a worker
/// that polls every 10ms.
#[tokio::test]
async fn a_failing_handler_is_tried_after_each_pause_and_after_the_last_its_message_is_dead() {
    let (test_database, client) = setup().await;
    let start = 1_762_599_960_000_000_i64;
    let microseconds = Arc::new(AtomicI64::new(start));
    let read = Arc::clone(&microseconds);
    let clock = Arc::new(move || {
        let at = read.load(Ordering::SeqCst);
        OffsetDateTime::UNIX_EPOCH + time::Duration::microseconds(at)
    });
    let database = database_with(test_database.url(), clock);
    let worker = Worker::start(&REFUSING, database.clone(), Duration::from_millis(10));
    until_listening(&client, 1).await;
    send(&database, &Refused).await;

    for tries in 1..TRIES_MAX {
        let tried = usize::try_from(tries).unwrap();
        let put_back = async || {
            let rows = rows(&client).await;
            let [row] = &rows[..] else { return None };
            (row.attempts == tries && !row.claimed).then(|| row.clone())
        };
        let row = until("the try put back", put_back).await;
        assert_eq!(row.last_error, Some(format!("refused, call {tried}")));
        assert_eq!(REFUSALS.load(Ordering::SeqCst), tried);
        let pause = Try::new(tries).and_then(Try::pause).unwrap();
        let pause = i64::try_from(pause.as_micros()).unwrap();
        let now = microseconds.load(Ordering::SeqCst);
        assert_eq!(available_at(&client).await, now + pause);

        microseconds.store(now + pause - 1, Ordering::SeqCst);
        sleep(Duration::from_millis(100)).await;
        assert_eq!(REFUSALS.load(Ordering::SeqCst), tried, "tried before its pause ended");
        microseconds.store(now + pause, Ordering::SeqCst);
    }

    let dead = async || {
        let rows = rows(&client).await;
        let [row] = &rows[..] else { return None };
        row.dead.then(|| row.clone())
    };
    let row = until("the message dead", dead).await;
    let tries_max = usize::try_from(TRIES_MAX).unwrap();
    let state = (row.attempts, row.claimed, row.last_error.clone());
    assert_eq!(state, (TRIES_MAX, false, Some(format!("refused, call {tries_max}"))));

    let year = i64::try_from(Duration::from_hours(24 * 365).as_micros()).unwrap();
    microseconds.fetch_add(year, Ordering::SeqCst);
    sleep(QUIET).await;
    worker.stop().await;
    assert_eq!(REFUSALS.load(Ordering::SeqCst), tries_max);
    assert_eq!(rows(&client).await, [row]);
}

/// The calls of [`Hangs`]' handler, in this process.
static HANG_CALLS: AtomicUsize = AtomicUsize::new(0);

/// A message whose handler never returns in the child, and returns at once here.
#[derive(serde::Serialize, serde::Deserialize)]
struct Hangs;

impl Message for Hangs {
    const ADDRESS: Address = Address::new("hangs");
}

impl Outside for Hangs {
    async fn handle(_: Context, _: MessageId, _: Self) -> Result<(), outbox::Error> {
        HANG_CALLS.fetch_add(1, Ordering::SeqCst);
        #[expect(clippy::disallowed_methods, reason = "whether this runs as the child")]
        if std::env::var_os(CHILD_DATABASE_URL).is_some() {
            std::future::pending::<()>().await;
        }
        Ok(())
    }
}

static HANGING: [Handler; 1] = [Handler::outside::<Hangs>()];

/// The worker that [`a_worker_killed_mid_handler_leaves_its_message_until_its_claim_expires`]
/// kills: a worker of [`HANGING`], whose handler never ends, on the database that the variable
/// names. Ignored, so that only that test runs it, and with no variable it does nothing.
#[tokio::test]
#[ignore = "the child process of a test, which runs it with its database"]
async fn child_whose_handler_hangs() {
    #[expect(clippy::disallowed_methods, reason = "the URL of the test that runs this as a child")]
    let Ok(url) = std::env::var(CHILD_DATABASE_URL) else {
        return;
    };
    let _worker = Worker::start(&HANGING, database_on(&url), HOUR);
    std::future::pending::<()>().await;
}

/// A worker is killed with SIGKILL while its handler runs, so its message stays claimed, and no
/// worker takes it while the claim holds, here one whose clock is ten seconds short of its expiry.
/// One whose clock is past it takes it, as its second try, and handles it.
#[tokio::test]
async fn a_worker_killed_mid_handler_leaves_its_message_until_its_claim_expires() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    send(&database, &Hangs).await;
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_whose_handler_hangs", "--ignored", "--nocapture"])
        .env(CHILD_DATABASE_URL, test_database.url())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let claimed = async || {
        let rows = rows(&client).await;
        let [row] = &rows[..] else { return None };
        row.claimed.then(|| row.clone())
    };
    let held = until("the child's claim", claimed).await;
    // Past the child's claim, once its handler runs.
    sleep(Duration::from_millis(100)).await;
    child.start_kill().unwrap();
    child.wait().await.unwrap();
    assert_eq!(rows(&client).await, std::slice::from_ref(&held));
    assert_eq!(held.attempts, 1);

    let claim_for = time::Duration::try_from(CLAIM_FOR).unwrap();
    let almost = database_ahead(test_database.url(), claim_for - time::Duration::seconds(10));
    let early = Worker::start(&HANGING, almost, Duration::from_millis(10));
    until_listening(&client, 1).await;
    sleep(QUIET).await;
    early.stop().await;
    assert_eq!(rows(&client).await, [held]);
    assert_eq!(HANG_CALLS.load(Ordering::SeqCst), 0);

    let past = database_ahead(test_database.url(), claim_for + time::Duration::seconds(1));
    let late = Worker::start(&HANGING, past, Duration::from_millis(10));
    until_empty(&client).await;
    late.stop().await;
    assert_eq!(HANG_CALLS.load(Ordering::SeqCst), 1);
}

/// What [`Held`]'s handler waits on, which the test lets go of, and the calls that began.
static GATE: Semaphore = Semaphore::const_new(0);
static HELD_CALLS: AtomicUsize = AtomicUsize::new(0);

/// A message whose handler runs until the test lets it end.
#[derive(serde::Serialize, serde::Deserialize)]
struct Held;

impl Message for Held {
    const ADDRESS: Address = Address::new("held");
}

impl Outside for Held {
    async fn handle(_: Context, _: MessageId, _: Self) -> Result<(), outbox::Error> {
        HELD_CALLS.fetch_add(1, Ordering::SeqCst);
        GATE.acquire().await?.forget();
        Ok(())
    }
}

static HOLDING: [Handler; 1] = [Handler::outside::<Held>()];

/// At the stop, the worker takes no new message, and finishes the one it holds: its run ends once
/// that handler has, and the message sent after the stop is still there, never tried.
#[tokio::test]
async fn at_the_stop_the_worker_takes_no_new_message_and_finishes_the_one_it_holds() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let Worker { guard, running } =
        Worker::start(&HOLDING, database.clone(), Duration::from_millis(10));
    until_listening(&client, 1).await;
    let held = send(&database, &Held).await;
    until("the handler", async || (HELD_CALLS.load(Ordering::SeqCst) == 1).then_some(())).await;

    drop(guard);
    let after = send(&database, &Held).await;
    sleep(QUIET).await;
    assert!(!running.is_finished(), "the worker ended before the message that it holds");
    GATE.add_permits(1);
    timeout(WAIT_MAX, running).await.unwrap().unwrap().unwrap();

    assert_eq!(HELD_CALLS.load(Ordering::SeqCst), 1);
    let rows = rows(&client).await;
    let ids: Vec<_> = rows.iter().map(|row| row.id.clone()).collect();
    assert_eq!(ids, [after.to_string()]);
    assert_ne!(after, held);
    assert_eq!((rows[0].attempts, rows[0].claimed), (0, false));
    assert_eq!(listeners(&client).await, 0);
}

/// The size of the payload that [`Large`]'s handler took.
static LARGE_SIZE: AtomicUsize = AtomicUsize::new(0);

/// A message past the 8000 bytes that a notification can carry.
#[derive(serde::Serialize, serde::Deserialize)]
struct Large {
    text: String,
}

impl Message for Large {
    const ADDRESS: Address = Address::new("large");
}

impl Outside for Large {
    fn handle(
        _: Context,
        _: MessageId,
        large: Self,
    ) -> impl Future<Output = Result<(), outbox::Error>> {
        LARGE_SIZE.store(large.text.len(), Ordering::SeqCst);
        std::future::ready(Ok(()))
    }
}

static LARGES: [Handler; 1] = [Handler::outside::<Large>()];

/// A payload of 20,000 bytes is handled whole, as it travels in the row, and not in the
/// notification.
#[tokio::test]
async fn a_payload_past_what_a_notification_holds_is_handled() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&LARGES, database.clone(), HOUR);
    until_listening(&client, 1).await;
    send(&database, &Large { text: "x".repeat(20_000) }).await;
    until_empty(&client).await;
    worker.stop().await;
    assert_eq!(LARGE_SIZE.load(Ordering::SeqCst), 20_000);
}

/// A message whose handler panics, or never ends, or whose payload isn't its type, as a row
/// written by hand can hold.
#[derive(serde::Serialize, serde::Deserialize)]
struct Faulty {
    fault: Fault,
}

#[derive(serde::Serialize, serde::Deserialize)]
enum Fault {
    Panics,
    Hangs,
}

impl Message for Faulty {
    const ADDRESS: Address = Address::new("faulty");
}

impl Outside for Faulty {
    async fn handle(_: Context, _: MessageId, faulty: Self) -> Result<(), outbox::Error> {
        match faulty.fault {
            Fault::Panics => panic!("a handler's bug"),
            Fault::Hangs => std::future::pending().await,
        }
    }
}

static FAULTY: [Handler; 1] = [Handler::outside::<Faulty>()];

/// Until the one message is put back after its first try, and then how it failed.
async fn first_failure(client: &Client) -> String {
    let put_back = async || {
        let rows = rows(client).await;
        let [row] = &rows[..] else { return None };
        (row.attempts == 1 && !row.claimed).then(|| row.last_error.clone()).flatten()
    };
    until("the first try put back", put_back).await
}

/// A handler that panics fails its message, which goes back with what it said, and the worker's
/// task goes on, and ends well at the stop.
#[tokio::test]
async fn a_handler_that_panics_puts_its_message_back_and_the_worker_goes_on() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&FAULTY, database.clone(), HOUR);
    until_listening(&client, 1).await;
    send(&database, &Faulty { fault: Fault::Panics }).await;
    assert_eq!(first_failure(&client).await, "panicked: a handler's bug");
    worker.stop().await;
}

/// A payload that isn't its address's type, as a row that a hand wrote holds, fails its message
/// with what `serde` said, and goes back like any failure.
#[tokio::test]
async fn a_payload_that_is_not_its_type_puts_its_message_back() {
    let (test_database, client) = setup().await;
    client
        .batch_execute(
            "INSERT INTO outbox (address, payload, created_at, attempts, available_at)
             VALUES ('faulty', '{\"fault\": \"Unknown\"}', now(), 0, now())",
        )
        .await
        .unwrap();
    let worker = Worker::start(&FAULTY, database_on(test_database.url()), HOUR);
    let error = first_failure(&client).await;
    worker.stop().await;
    assert!(error.starts_with("the payload isn't a outbox::Faulty: unknown variant"), "{error}");
}

/// A handler that never ends is dropped at its deadline, `HANDLING_MAX` from its claim's
/// transaction, and its message goes back, the second try still to come.
#[tokio::test]
async fn a_handler_past_its_deadline_is_dropped_and_its_message_goes_back() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&FAULTY, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let sent = Instant::now();
    send(&database, &Faulty { fault: Fault::Hangs }).await;
    assert_eq!(first_failure(&client).await, "timed out after 10s");
    let took = sent.elapsed();
    worker.stop().await;
    assert!(took >= Duration::from_secs(10) && took < Duration::from_secs(12), "{took:?}");
}

/// A worker claims only in its turn: while another session holds the turn, as another pod's claim
/// does, a message waits, polled for or not, and once the turn is free it is handled.
#[tokio::test]
async fn a_worker_claims_only_in_its_turn() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let held = database.acquire(database::lock::Lock::OutboxClaim).await.unwrap();
    let worker = Worker::start(&PINGS, database.clone(), Duration::from_millis(10));
    until_listening(&client, 1).await;
    let id = send(&database, &Ping).await;
    sleep(QUIET).await;
    assert_eq!(pinged(), []);

    drop(held);
    until("the ping", async || (pinged() == [id]).then_some(())).await;
    worker.stop().await;
}

/// The handlers of [`Patient`] that began, a timed out try's again among them.
static PATIENT_STARTS: AtomicUsize = AtomicUsize::new(0);

/// A message whose handler takes 7s, most of its deadline.
#[derive(serde::Serialize, serde::Deserialize)]
struct Patient;

impl Message for Patient {
    const ADDRESS: Address = Address::new("patient");
}

impl Outside for Patient {
    async fn handle(_: Context, _: MessageId, _: Self) -> Result<(), outbox::Error> {
        PATIENT_STARTS.fetch_add(1, Ordering::SeqCst);
        sleep(Duration::from_secs(7)).await;
        Ok(())
    }
}

static PATIENTS: [Handler; 1] = [Handler::outside::<Patient>()];

/// The wait for the turn takes nothing from a handler: a message whose handler takes 7s, claimed
/// after 4s of waiting for the turn, is handled at its first try, where a deadline counted from
/// before the wait would have dropped it at 10s, 6s in.
#[tokio::test]
async fn the_wait_for_the_turn_takes_nothing_from_a_handler_s_deadline() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&PATIENTS, database.clone(), HOUR);
    until_listening(&client, 1).await;
    // Once the worker's first claim, at its boot, has let the turn go.
    let held = timeout(WAIT_MAX, database.acquire(database::lock::Lock::OutboxClaim))
        .await
        .unwrap()
        .unwrap();
    let sent = Instant::now();
    send(&database, &Patient).await;
    sleep(Duration::from_secs(4)).await;
    drop(held);

    until_empty(&client).await;
    let took = sent.elapsed();
    worker.stop().await;
    assert_eq!(PATIENT_STARTS.load(Ordering::SeqCst), 1);
    assert!(took >= Duration::from_secs(11), "the turn wasn't waited for: {took:?}");
}

/// At the stop, a worker that waits for its turn gives the wait up and ends, and claims nothing:
/// the message that it was woken for is never tried, though the turn is free just after.
#[tokio::test]
async fn at_the_stop_a_worker_that_waits_for_its_turn_ends_and_claims_nothing() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let Worker { guard, running } = Worker::start(&PINGS, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let held = timeout(WAIT_MAX, database.acquire(database::lock::Lock::OutboxClaim))
        .await
        .unwrap()
        .unwrap();
    send(&database, &Ping).await;
    // The worker's wait for the turn, which it takes on a session of its own.
    until("the worker waiting for its turn", async || {
        let waiting = "SELECT count(*) FROM pg_locks
                       WHERE locktype = 'advisory' AND NOT granted AND database = (
                         SELECT oid FROM pg_database WHERE datname = current_database()
                       )";
        (client.query_one(waiting, &[]).await.unwrap().get::<_, i64>(0) == 1).then_some(())
    })
    .await;

    drop(guard);
    // Well within the 5s that the wait has, after which it ends anyway.
    timeout(Duration::from_secs(2), running).await.unwrap().unwrap().unwrap();
    drop(held);
    sleep(QUIET).await;
    assert_eq!(pinged(), []);
    let rows = rows(&client).await;
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].attempts, rows[0].claimed), (0, false));
}

#[declare_sql_function]
extern "SQL" {
    /// Sleeps for `seconds`, as a statement that runs, and not a session that sits idle in its
    /// transaction, which `idle_in_transaction_session_timeout` would end.
    fn slept(seconds: diesel::sql_types::Double) -> diesel::sql_types::Integer;
}

/// [`slept`], on the test's database, beside the outbox.
async fn create_slept(client: &Client) {
    client
        .batch_execute(
            "CREATE FUNCTION slept(seconds FLOAT8) RETURNS INT LANGUAGE plpgsql AS $$
             BEGIN
               PERFORM pg_sleep(seconds);
               RETURN 1;
             END $$",
        )
        .await
        .unwrap();
}

/// The handlers of [`Slow`] that began, a failed try's again among them.
static SLOW_STARTS: AtomicUsize = AtomicUsize::new(0);

/// A message whose handler takes 4s of its write, under the 5s that a statement has: so two run
/// one after the other would take most of a deadline, and a third would run it out.
#[derive(serde::Serialize, serde::Deserialize)]
struct Slow;

impl Message for Slow {
    const ADDRESS: Address = Address::new("slow");
}

impl InDatabase for Slow {
    async fn handle(
        connection: &mut WriteConnection<'_>,
        _: MessageId,
        _: &Self,
    ) -> Result<(), database::Error> {
        SLOW_STARTS.fetch_add(1, Ordering::SeqCst);
        diesel::select(slept(4.0)).load_one::<i32>(connection).await.map(drop)
    }
}

static SLOWS: [Handler; 1] = [Handler::in_database::<Slow>()];

/// Three in-database messages sent at once are each handled at the first try, as a claim takes one:
/// in one claim, they would run one after the other in the pod's turn, under the one deadline, and
/// the third would start 8s in, and be dropped at 10s.
#[tokio::test]
async fn in_database_messages_are_claimed_one_at_a_time_so_none_runs_out_another_s_deadline() {
    let (test_database, client) = setup().await;
    create_slept(&client).await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&SLOWS, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let slows: Vec<_> = (0..3).map(|_| Outgoing::new(&Slow).unwrap()).collect();
    database
        .write(async |connection| {
            for slow in &slows {
                outbox::send(connection, slow).await?;
            }
            Ok(())
        })
        .await
        .unwrap();

    until_empty(&client).await;
    sleep(QUIET).await;
    worker.stop().await;
    assert_eq!(SLOW_STARTS.load(Ordering::SeqCst), 3);
}

/// How many times [`Quick`]'s handler ran.
static QUICK_CALLS: AtomicUsize = AtomicUsize::new(0);

/// A message whose handler reaches outside, briefly.
#[derive(serde::Serialize, serde::Deserialize)]
struct Quick;

impl Message for Quick {
    const ADDRESS: Address = Address::new("quick");
}

impl Outside for Quick {
    async fn handle(_: Context, _: MessageId, _: Self) -> Result<(), outbox::Error> {
        sleep(Duration::from_millis(200)).await;
        QUICK_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// A message whose in-database handler takes 12s of its write, past its deadline, holding the pod's
/// turn until then.
#[derive(serde::Serialize, serde::Deserialize)]
struct Stuck;

impl Message for Stuck {
    const ADDRESS: Address = Address::new("stuck");
}

impl InDatabase for Stuck {
    async fn handle(
        connection: &mut WriteConnection<'_>,
        _: MessageId,
        _: &Self,
    ) -> Result<(), database::Error> {
        for _ in 0..3 {
            diesel::select(slept(4.0)).load_one::<i32>(connection).await?;
        }
        Ok(())
    }
}

static QUICK_AND_STUCK: [Handler; 2] =
    [Handler::outside::<Quick>(), Handler::in_database::<Stuck>()];

/// An outside handler that is done, whose delete waits for the pod's turn while an in-database
/// handler holds it to its deadline, is deleted once the turn is free, and not put back as timed
/// out to run again: its deadline is its handler's, and not its delete's.
#[tokio::test]
async fn an_outside_message_s_delete_waits_past_its_deadline_and_it_is_not_put_back() {
    let (test_database, client) = setup().await;
    create_slept(&client).await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&QUICK_AND_STUCK, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let (quick, stuck) = (Outgoing::new(&Quick).unwrap(), Outgoing::new(&Stuck).unwrap());
    let sent = Instant::now();
    let quick = database
        .write(async |connection| {
            let stuck = outbox::send(connection, &stuck).await?;
            let quick = outbox::send(connection, &quick).await?;
            Ok((quick, stuck))
        })
        .await
        .unwrap()
        .0;

    let gone = async || rows(&client).await.iter().all(|row| row.id != quick.to_string());
    until("the quick message deleted", async || gone().await.then_some(())).await;
    let took = sent.elapsed();
    assert_eq!(QUICK_CALLS.load(Ordering::SeqCst), 1);
    assert!(took >= Duration::from_secs(10), "it didn't wait for the turn: {took:?}");
    worker.stop().await;
}
