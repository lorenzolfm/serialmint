use database::Run as _;
use diesel::expression_methods::ExpressionMethods as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(30);

const QUIET: std::time::Duration = std::time::Duration::from_millis(500);

const HOUR: std::time::Duration = std::time::Duration::from_hours(1);

const LAST: i16 = database::queries::outbox::Policy::DEFAULT.tries_max().cast_signed();

const CHILD_DATABASE_URL: &str = "OUTBOX_TEST_CHILD_DATABASE_URL";

async fn setup() -> (database::testing::TestDatabase, tokio_postgres::Client) {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("SET default_transaction_isolation = 'read committed'").await.unwrap();
    (test_database, client)
}

fn database_with(url: &str, clock: std::sync::Arc<database::Clock>) -> database::Database {
    let connections = std::num::NonZeroUsize::new(8).unwrap();
    database::Database::build_with_clock(url, connections, CONNECTION_WAIT_MAX, clock).unwrap()
}

fn database_ahead(url: &str, offset: time::Duration) -> database::Database {
    let clock = std::sync::Arc::new(move || {
        #[expect(clippy::disallowed_methods, reason = "a pod's clock, which this moves on")]
        let now = time::OffsetDateTime::now_utc();
        now + offset
    });
    database_with(url, clock)
}

fn database_on(url: &str) -> database::Database {
    database_ahead(url, time::Duration::ZERO)
}

struct Worker {
    guard: stop::Guard,
    running: tokio::task::JoinHandle<Result<(), stop::Error>>,
}

impl Worker {
    fn start(
        handlers: &'static [scaffold::outbox::Handler],
        database: database::Database,
        poll_every: std::time::Duration,
    ) -> Self {
        let outbox = scaffold::outbox::Outbox::new(handlers).unwrap().polling_every(poll_every);
        let (stop, guard) = stop::new();
        let running = tokio::spawn(scaffold::outbox::run(
            outbox,
            scaffold::outbox::Context { database },
            stop,
        ));
        Self { guard, running }
    }

    async fn stop(self) {
        let Self { guard, running } = self;
        drop(guard);
        tokio::time::timeout(WAIT_MAX, running).await.unwrap().unwrap().unwrap();
    }
}

async fn send<M: scaffold::outbox::Message>(
    database: &database::Database,
    message: &M,
) -> scaffold::outbox::MessageId {
    let outgoing = scaffold::outbox::Outgoing::new(message).unwrap();
    database
        .write(async |connection| scaffold::outbox::send(connection, &outgoing).await)
        .await
        .unwrap()
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    id: String,
    attempts: i16,
    claimed: bool,
    last_error: Option<String>,
    dead: bool,
    expired: bool,
}

async fn rows(client: &tokio_postgres::Client) -> Vec<Row> {
    let rows = client
        .query(
            "SELECT id::text, attempts::smallint, claim IS NOT NULL, last_error::text,
               dead_at IS NOT NULL, expired_at IS NOT NULL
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
        expired: row.get(5),
    };
    rows.iter().map(row).collect()
}

async fn until<T>(what: &str, mut done: impl AsyncFnMut() -> Option<T>) -> T {
    let waited = tokio::time::timeout(WAIT_MAX, async {
        loop {
            if let Some(done) = done().await {
                return done;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    match waited.await {
        Ok(done) => done,
        Err(elapsed) => panic!("{what}: {elapsed}"),
    }
}

async fn until_empty(client: &tokio_postgres::Client) {
    until("an empty outbox", async || rows(client).await.is_empty().then_some(())).await;
}

async fn listeners(client: &tokio_postgres::Client) -> i64 {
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

async fn until_listening(client: &tokio_postgres::Client, count: i64) {
    let listening = async || (listeners(client).await == count).then_some(());
    until("the workers listening", listening).await;
}

static PINGED: std::sync::Mutex<Vec<scaffold::outbox::MessageId>> =
    std::sync::Mutex::new(Vec::new());

fn pinged() -> Vec<scaffold::outbox::MessageId> {
    PINGED.lock().unwrap().clone()
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Ping;

impl scaffold::outbox::Message for Ping {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("ping");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::Outside for Ping {
    fn handle(
        _: scaffold::outbox::Context,
        id: scaffold::outbox::MessageId,
        _: Self,
    ) -> impl Future<Output = Result<(), scaffold::outbox::Error>> {
        PINGED.lock().unwrap().push(id);
        std::future::ready(Ok(()))
    }
}

static PINGS: [scaffold::outbox::Handler; 1] = [scaffold::outbox::Handler::outside::<Ping>()];

#[tokio::test]
async fn a_committed_message_is_handled_within_a_second_of_its_notification() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&PINGS, database.clone(), HOUR);
    until_listening(&client, 1).await;

    let sent_at = tokio::time::Instant::now();
    let id = send(&database, &Ping).await;
    until("the ping", async || (pinged() == [id]).then_some(())).await;
    let took = sent_at.elapsed();
    until_empty(&client).await;
    worker.stop().await;

    assert!(took < std::time::Duration::from_secs(1), "{took:?}");
    assert_eq!(pinged(), [id]);
}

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

#[tokio::test]
async fn a_rolled_back_send_is_never_handled_and_a_retried_one_once() {
    #[diesel::expression::functions::declare_sql_function]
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
    let outgoing = scaffold::outbox::Outgoing::new(&Ping).unwrap();

    let rolled_back = database.write(async |connection| {
        scaffold::outbox::send(connection, &outgoing).await?;
        Err::<(), _>(database::Error::RowCount {
            expected: 1..=1,
            found: database::Found::Exactly(0),
        })
    });
    assert!(rolled_back.await.is_err());
    tokio::time::sleep(QUIET).await;
    assert_eq!(pinged(), []);

    let attempts = std::sync::atomic::AtomicUsize::new(0);
    let retried = database.write(async |connection| {
        let id = scaffold::outbox::send(connection, &outgoing).await?;
        if attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            diesel::select(fail_with("40001")).load_one::<i32>(connection).await?;
        }
        Ok(id)
    });
    let id = retried.await.unwrap();
    assert_eq!(attempts.into_inner(), 2);
    until("the ping", async || (pinged() == [id]).then_some(())).await;
    until_empty(&client).await;
    tokio::time::sleep(QUIET).await;
    worker.stop().await;
    assert_eq!(pinged(), [id]);
}

diesel::table! {
    applied (message) {
        message -> BigInt,
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Applied {
    index: u32,
}

impl scaffold::outbox::Message for Applied {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("applied");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::InDatabase for Applied {
    async fn handle(
        connection: &mut database::WriteConnection<'_>,
        id: scaffold::outbox::MessageId,
        _: &Self,
    ) -> Result<(), database::Error> {
        let insert = diesel::insert_into(applied::table).values(applied::message.eq(*id));
        insert.execute_one(connection).await
    }
}

static TOUCHING: std::sync::Mutex<std::collections::BTreeSet<scaffold::outbox::MessageId>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());
static OVERLAPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static TOUCHED: std::sync::Mutex<Vec<scaffold::outbox::MessageId>> =
    std::sync::Mutex::new(Vec::new());

#[derive(serde::Serialize, serde::Deserialize)]
struct Touched {
    index: u32,
}

impl scaffold::outbox::Message for Touched {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("touched");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

struct Touching(scaffold::outbox::MessageId);

impl Drop for Touching {
    fn drop(&mut self) {
        TOUCHING.lock().unwrap().remove(&self.0);
    }
}

impl scaffold::outbox::Outside for Touched {
    async fn handle(
        _: scaffold::outbox::Context,
        id: scaffold::outbox::MessageId,
        _: Self,
    ) -> Result<(), scaffold::outbox::Error> {
        if !TOUCHING.lock().unwrap().insert(id) {
            OVERLAPS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        let _touching = Touching(id);
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        TOUCHED.lock().unwrap().push(id);
        Ok(())
    }
}

static BOTH: [scaffold::outbox::Handler; 2] = [
    scaffold::outbox::Handler::in_database::<Applied>(),
    scaffold::outbox::Handler::outside::<Touched>(),
];

#[tokio::test]
async fn two_workers_apply_each_message_once_and_never_claim_one_both() {
    const MESSAGES: u32 = 200;
    let (test_database, client) = setup().await;
    client.batch_execute("CREATE TABLE applied (message BIGINT NOT NULL)").await.unwrap();
    let database = database_on(test_database.url());
    let workers: Vec<_> =
        (0..2).map(|_| Worker::start(&BOTH, database_on(test_database.url()), HOUR)).collect();
    until_listening(&client, 2).await;

    let applied: Vec<_> = (0..MESSAGES)
        .map(|index| scaffold::outbox::Outgoing::new(&Applied { index }).unwrap())
        .collect();
    let touched: Vec<_> = (0..MESSAGES)
        .map(|index| scaffold::outbox::Outgoing::new(&Touched { index }).unwrap())
        .collect();
    let sent = database.write(async |connection| {
        let (mut applied_ids, mut touched_ids) = (Vec::new(), Vec::new());
        for (applied, touched) in applied.iter().zip(&touched) {
            applied_ids.push(scaffold::outbox::send(connection, applied).await?);
            touched_ids.push(scaffold::outbox::send(connection, touched).await?);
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
    let once: std::collections::BTreeSet<_> = rows.iter().cloned().collect();
    assert_eq!(once.len(), rows.len(), "a message applied twice");
    assert_eq!(once, applied_ids.iter().map(|id| id.to_string()).collect());
    let touched = TOUCHED.lock().unwrap().clone();
    let touched_once: std::collections::BTreeSet<_> = touched.iter().copied().collect();
    assert_eq!(touched_once.len(), touched.len(), "a message handled twice");
    assert_eq!(touched_once, touched_ids.into_iter().collect());
    assert_eq!(OVERLAPS.load(std::sync::atomic::Ordering::SeqCst), 0);
}

static REFUSALS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(serde::Serialize, serde::Deserialize)]
struct Refused;

impl scaffold::outbox::Message for Refused {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("refused");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::Outside for Refused {
    fn handle(
        _: scaffold::outbox::Context,
        _: scaffold::outbox::MessageId,
        _: Self,
    ) -> impl Future<Output = Result<(), scaffold::outbox::Error>> {
        let call = REFUSALS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        std::future::ready(Err(format!("refused, call {call}").into()))
    }
}

static REFUSING: [scaffold::outbox::Handler; 1] = [scaffold::outbox::Handler::outside::<Refused>()];

async fn available_at(client: &tokio_postgres::Client) -> i64 {
    let select = "SELECT (EXTRACT(EPOCH FROM available_at) * 1000000)::bigint FROM outbox";
    client.query_one(select, &[]).await.unwrap().get(0)
}

#[tokio::test]
async fn a_failing_handler_is_tried_after_each_pause_and_after_the_last_its_message_is_dead() {
    let (test_database, client) = setup().await;
    let start = 1_762_599_960_000_000_i64;
    let microseconds = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(start));
    let read = std::sync::Arc::clone(&microseconds);
    let clock = std::sync::Arc::new(move || {
        let at = read.load(std::sync::atomic::Ordering::SeqCst);
        time::OffsetDateTime::UNIX_EPOCH + time::Duration::microseconds(at)
    });
    let database = database_with(test_database.url(), clock);
    let worker = Worker::start(&REFUSING, database.clone(), std::time::Duration::from_millis(10));
    until_listening(&client, 1).await;
    send(&database, &Refused).await;

    for tries in 1..LAST {
        let tried = usize::try_from(tries).unwrap();
        let put_back = async || {
            let rows = rows(&client).await;
            let [row] = &rows[..] else { return None };
            (row.attempts == tries && !row.claimed).then(|| row.clone())
        };
        let row = until("the try put back", put_back).await;
        assert_eq!(row.last_error, Some(format!("refused, call {tried}")));
        assert_eq!(REFUSALS.load(std::sync::atomic::Ordering::SeqCst), tried);
        let pause =
            database::queries::outbox::Try::new(tries, database::queries::outbox::Policy::DEFAULT)
                .and_then(database::queries::outbox::Try::pause)
                .unwrap();
        let pause = i64::try_from(pause.as_micros()).unwrap();
        let now = microseconds.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(available_at(&client).await, now + pause);

        microseconds.store(now + pause - 1, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(
            REFUSALS.load(std::sync::atomic::Ordering::SeqCst),
            tried,
            "tried before its pause ended"
        );
        microseconds.store(now + pause, std::sync::atomic::Ordering::SeqCst);
    }

    let dead = async || {
        let rows = rows(&client).await;
        let [row] = &rows[..] else { return None };
        row.dead.then(|| row.clone())
    };
    let row = until("the message dead", dead).await;
    let tries_max = usize::try_from(LAST).unwrap();
    let state = (row.attempts, row.claimed, row.last_error.clone());
    assert_eq!(state, (LAST, false, Some(format!("refused, call {tries_max}"))));

    let year = i64::try_from(std::time::Duration::from_hours(24 * 365).as_micros()).unwrap();
    microseconds.fetch_add(year, std::sync::atomic::Ordering::SeqCst);
    tokio::time::sleep(QUIET).await;
    worker.stop().await;
    assert_eq!(REFUSALS.load(std::sync::atomic::Ordering::SeqCst), tries_max);
    assert_eq!(rows(&client).await, [row]);
}

static ONCE_CALLS: std::sync::Mutex<Vec<scaffold::outbox::MessageId>> =
    std::sync::Mutex::new(Vec::new());

#[derive(serde::Serialize, serde::Deserialize)]
struct Once;

impl scaffold::outbox::Message for Once {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("once");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
    const RETRY: scaffold::outbox::Policy = scaffold::outbox::Policy::of(
        1,
        scaffold::outbox::Policy::DEFAULT.pause_first(),
        scaffold::outbox::Policy::DEFAULT.pause_max(),
    );
}

impl scaffold::outbox::Outside for Once {
    fn handle(
        _: scaffold::outbox::Context,
        id: scaffold::outbox::MessageId,
        _: Self,
    ) -> impl Future<Output = Result<(), scaffold::outbox::Error>> {
        let mut calls = ONCE_CALLS.lock().unwrap();
        calls.push(id);
        let handled = if calls.len() == 1 { Err("refused, the first call".into()) } else { Ok(()) };
        std::future::ready(handled)
    }
}

static ONCES: [scaffold::outbox::Handler; 1] = [scaffold::outbox::Handler::outside::<Once>()];

#[tokio::test]
async fn a_message_of_one_try_dies_at_its_first_failure_and_revived_is_handled_under_its_id() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&ONCES, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let id = send(&database, &Once).await;

    let dead = async || {
        let rows = rows(&client).await;
        let [row] = &rows[..] else { return None };
        row.dead.then(|| row.clone())
    };
    let row = until("the message dead", dead).await;
    let state = (row.attempts, row.claimed, row.last_error.as_deref());
    assert_eq!(state, (1, false, Some("refused, the first call")));
    assert_eq!(*ONCE_CALLS.lock().unwrap(), [id]);

    let revived = database
        .write(async |connection| {
            database::queries::outbox::revive(
                connection,
                id,
                &[<Once as scaffold::outbox::Message>::ADDRESS],
            )
            .await
        })
        .await
        .unwrap();
    assert_eq!(revived, database::queries::outbox::Revival::Revived);
    until_empty(&client).await;
    worker.stop().await;
    assert_eq!(*ONCE_CALLS.lock().unwrap(), [id, id]);
}

static STALE_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(serde::Serialize, serde::Deserialize)]
struct Stale;

impl scaffold::outbox::Message for Stale {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("stale");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> =
        Some(scaffold::outbox::TimeToLive::new(std::time::Duration::from_secs(4)));
}

impl scaffold::outbox::Outside for Stale {
    fn handle(
        _: scaffold::outbox::Context,
        _: scaffold::outbox::MessageId,
        _: Self,
    ) -> impl Future<Output = Result<(), scaffold::outbox::Error>> {
        let call = STALE_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        std::future::ready(Err(format!("refused, call {call}").into()))
    }
}

static STALES: [scaffold::outbox::Handler; 1] = [scaffold::outbox::Handler::outside::<Stale>()];

fn set_clock() -> (std::sync::Arc<std::sync::atomic::AtomicI64>, std::sync::Arc<database::Clock>) {
    let microseconds =
        std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1_762_599_960_000_000_i64));
    let read = std::sync::Arc::clone(&microseconds);
    let clock = std::sync::Arc::new(move || {
        let at = read.load(std::sync::atomic::Ordering::SeqCst);
        time::OffsetDateTime::UNIX_EPOCH + time::Duration::microseconds(at)
    });
    (microseconds, clock)
}

async fn until_expired(client: &tokio_postgres::Client) -> Row {
    let expired = async || {
        let rows = rows(client).await;
        let [row] = &rows[..] else { return None };
        row.expired.then(|| row.clone())
    };
    until("the message expired", expired).await
}

#[tokio::test]
async fn a_failing_handler_s_message_expires_before_its_last_try_and_is_never_tried_again() {
    let (test_database, client) = setup().await;
    let (microseconds, clock) = set_clock();
    let start = microseconds.load(std::sync::atomic::Ordering::SeqCst);
    let database = database_with(test_database.url(), clock);
    let worker = Worker::start(&STALES, database.clone(), std::time::Duration::from_millis(10));
    until_listening(&client, 1).await;
    send(&database, &Stale).await;

    let second = i64::try_from(std::time::Duration::from_secs(1).as_micros()).unwrap();
    for (tries, due) in [(1, start + second), (2, start + 3 * second)] {
        let put_back = async || {
            let rows = rows(&client).await;
            let [row] = &rows[..] else { return None };
            (row.attempts == tries && !row.claimed).then(|| row.clone())
        };
        until("the try put back", put_back).await;
        assert_eq!(available_at(&client).await, due);
        microseconds.store(due, std::sync::atomic::Ordering::SeqCst);
    }

    let row = until_expired(&client).await;
    let state = (row.attempts, row.claimed, row.last_error.clone(), row.dead);
    assert_eq!(state, (3, false, Some("refused, call 3".to_owned()), false));
    let year = i64::try_from(std::time::Duration::from_hours(24 * 365).as_micros()).unwrap();
    microseconds.fetch_add(year, std::sync::atomic::Ordering::SeqCst);
    tokio::time::sleep(QUIET).await;
    worker.stop().await;
    assert_eq!(STALE_CALLS.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert_eq!(rows(&client).await, [row]);
}

#[tokio::test]
async fn a_message_whose_expiry_passes_with_no_worker_up_is_never_handled() {
    let (test_database, client) = setup().await;
    let (microseconds, clock) = set_clock();
    let database = database_with(test_database.url(), clock);
    send(&database, &Stale).await;
    let four = i64::try_from(std::time::Duration::from_secs(4).as_micros()).unwrap();
    microseconds.fetch_add(four, std::sync::atomic::Ordering::SeqCst);

    let worker = Worker::start(&STALES, database.clone(), HOUR);
    let row = until_expired(&client).await;
    worker.stop().await;
    let state = (row.attempts, row.claimed, row.last_error, row.dead);
    assert_eq!(state, (0, false, None, false));
    assert_eq!(STALE_CALLS.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_backlog_past_its_expiry_is_expired_whole_before_the_next_poll() {
    let (test_database, client) = setup().await;
    let (microseconds, clock) = set_clock();
    let database = database_with(test_database.url(), clock);
    let backlog = 2 * usize::from(database::queries::outbox::EXPIRED_MAX.get()) + 1;
    for _ in 0..backlog {
        send(&database, &Stale).await;
    }
    let four = i64::try_from(std::time::Duration::from_secs(4).as_micros()).unwrap();
    microseconds.fetch_add(four, std::sync::atomic::Ordering::SeqCst);

    let worker = Worker::start(&STALES, database.clone(), HOUR);
    let expired = async || {
        let rows = rows(&client).await;
        rows.iter().all(|row| row.expired).then_some(rows)
    };
    let rows = until("the backlog expired", expired).await;
    worker.stop().await;
    assert_eq!(rows.len(), backlog);
    assert!(rows.iter().all(|row| row.attempts == 0 && !row.dead), "{rows:?}");
    assert_eq!(STALE_CALLS.load(std::sync::atomic::Ordering::SeqCst), 0);
}

static HANG_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(serde::Serialize, serde::Deserialize)]
struct Hangs;

impl scaffold::outbox::Message for Hangs {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("hangs");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::Outside for Hangs {
    async fn handle(
        _: scaffold::outbox::Context,
        _: scaffold::outbox::MessageId,
        _: Self,
    ) -> Result<(), scaffold::outbox::Error> {
        HANG_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        #[expect(clippy::disallowed_methods, reason = "whether this runs as the child")]
        if std::env::var_os(CHILD_DATABASE_URL).is_some() {
            std::future::pending::<()>().await;
        }
        Ok(())
    }
}

static HANGING: [scaffold::outbox::Handler; 1] = [scaffold::outbox::Handler::outside::<Hangs>()];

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

#[tokio::test]
async fn a_worker_killed_mid_handler_leaves_its_message_until_its_claim_lapses() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    send(&database, &Hangs).await;
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_whose_handler_hangs", "--ignored", "--nocapture"])
        .env(CHILD_DATABASE_URL, test_database.url())
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let claimed = async || {
        let rows = rows(&client).await;
        let [row] = &rows[..] else { return None };
        row.claimed.then(|| row.clone())
    };
    let held = until("the child's claim", claimed).await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    child.start_kill().unwrap();
    child.wait().await.unwrap();
    assert_eq!(rows(&client).await, std::slice::from_ref(&held));
    assert_eq!(held.attempts, 1);

    let claim_for = time::Duration::try_from(database::queries::outbox::CLAIM_FOR).unwrap();
    let almost = database_ahead(test_database.url(), claim_for - time::Duration::seconds(10));
    let early = Worker::start(&HANGING, almost, std::time::Duration::from_millis(10));
    until_listening(&client, 1).await;
    tokio::time::sleep(QUIET).await;
    early.stop().await;
    assert_eq!(rows(&client).await, [held]);
    assert_eq!(HANG_CALLS.load(std::sync::atomic::Ordering::SeqCst), 0);

    let past = database_ahead(test_database.url(), claim_for + time::Duration::seconds(1));
    let late = Worker::start(&HANGING, past, std::time::Duration::from_millis(10));
    until_empty(&client).await;
    late.stop().await;
    assert_eq!(HANG_CALLS.load(std::sync::atomic::Ordering::SeqCst), 1);
}

static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(0);
static HELD_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(serde::Serialize, serde::Deserialize)]
struct Held;

impl scaffold::outbox::Message for Held {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("held");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::Outside for Held {
    async fn handle(
        _: scaffold::outbox::Context,
        _: scaffold::outbox::MessageId,
        _: Self,
    ) -> Result<(), scaffold::outbox::Error> {
        HELD_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        GATE.acquire().await?.forget();
        Ok(())
    }
}

static HOLDING: [scaffold::outbox::Handler; 1] = [scaffold::outbox::Handler::outside::<Held>()];

#[tokio::test]
async fn at_the_stop_the_worker_takes_no_new_message_and_finishes_the_one_it_holds() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let Worker { guard, running } =
        Worker::start(&HOLDING, database.clone(), std::time::Duration::from_millis(10));
    until_listening(&client, 1).await;
    let held = send(&database, &Held).await;
    until("the handler", async || {
        (HELD_CALLS.load(std::sync::atomic::Ordering::SeqCst) == 1).then_some(())
    })
    .await;

    drop(guard);
    let after = send(&database, &Held).await;
    tokio::time::sleep(QUIET).await;
    assert!(!running.is_finished(), "the worker ended before the message that it holds");
    GATE.add_permits(1);
    tokio::time::timeout(WAIT_MAX, running).await.unwrap().unwrap().unwrap();

    assert_eq!(HELD_CALLS.load(std::sync::atomic::Ordering::SeqCst), 1);
    let rows = rows(&client).await;
    let ids: Vec<_> = rows.iter().map(|row| row.id.clone()).collect();
    assert_eq!(ids, [after.to_string()]);
    assert_ne!(after, held);
    assert_eq!((rows[0].attempts, rows[0].claimed), (0, false));
    assert_eq!(listeners(&client).await, 0);
}

static LARGE_SIZE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(serde::Serialize, serde::Deserialize)]
struct Large {
    text: String,
}

impl scaffold::outbox::Message for Large {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("large");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::Outside for Large {
    fn handle(
        _: scaffold::outbox::Context,
        _: scaffold::outbox::MessageId,
        large: Self,
    ) -> impl Future<Output = Result<(), scaffold::outbox::Error>> {
        LARGE_SIZE.store(large.text.len(), std::sync::atomic::Ordering::SeqCst);
        std::future::ready(Ok(()))
    }
}

static LARGES: [scaffold::outbox::Handler; 1] = [scaffold::outbox::Handler::outside::<Large>()];

#[tokio::test]
async fn a_payload_past_what_a_notification_holds_is_handled() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&LARGES, database.clone(), HOUR);
    until_listening(&client, 1).await;
    send(&database, &Large { text: "x".repeat(20_000) }).await;
    until_empty(&client).await;
    worker.stop().await;
    assert_eq!(LARGE_SIZE.load(std::sync::atomic::Ordering::SeqCst), 20_000);
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Faulty {
    fault: Fault,
}

#[derive(serde::Serialize, serde::Deserialize)]
enum Fault {
    Panics,
    Hangs,
}

impl scaffold::outbox::Message for Faulty {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("faulty");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::Outside for Faulty {
    async fn handle(
        _: scaffold::outbox::Context,
        _: scaffold::outbox::MessageId,
        faulty: Self,
    ) -> Result<(), scaffold::outbox::Error> {
        match faulty.fault {
            Fault::Panics => panic!("a handler's bug"),
            Fault::Hangs => std::future::pending().await,
        }
    }
}

static FAULTY: [scaffold::outbox::Handler; 1] = [scaffold::outbox::Handler::outside::<Faulty>()];

async fn first_failure(client: &tokio_postgres::Client) -> String {
    let put_back = async || {
        let rows = rows(client).await;
        let [row] = &rows[..] else { return None };
        (row.attempts == 1 && !row.claimed).then(|| row.last_error.clone()).flatten()
    };
    until("the first try put back", put_back).await
}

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

#[tokio::test]
async fn a_payload_that_is_not_its_type_puts_its_message_back() {
    let (test_database, client) = setup().await;
    client
        .batch_execute(
            "INSERT INTO outbox (address, payload, created_at, attempts, available_at, tries_max,
               pause_first_ms, pause_max_ms, revivals)
             VALUES ('faulty', '{\"fault\": \"Unknown\"}', now(), 0, now(), 12, 1000, 600000, 0)",
        )
        .await
        .unwrap();
    let worker = Worker::start(&FAULTY, database_on(test_database.url()), HOUR);
    let error = first_failure(&client).await;
    worker.stop().await;
    assert!(error.starts_with("the payload isn't a outbox::Faulty: unknown variant"), "{error}");
}

#[tokio::test]
async fn a_handler_past_its_deadline_is_dropped_and_its_message_goes_back() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&FAULTY, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let sent = tokio::time::Instant::now();
    send(&database, &Faulty { fault: Fault::Hangs }).await;
    assert_eq!(first_failure(&client).await, "timed out after 10s");
    let took = sent.elapsed();
    worker.stop().await;
    assert!(
        took >= std::time::Duration::from_secs(10) && took < std::time::Duration::from_secs(12),
        "{took:?}"
    );
}

#[tokio::test]
async fn a_worker_claims_only_in_its_turn() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let held = database.acquire(database::lock::Lock::OutboxClaim).await.unwrap();
    let worker = Worker::start(&PINGS, database.clone(), std::time::Duration::from_millis(10));
    until_listening(&client, 1).await;
    let id = send(&database, &Ping).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(pinged(), []);

    drop(held);
    until("the ping", async || (pinged() == [id]).then_some(())).await;
    worker.stop().await;
}

static PATIENT_STARTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(serde::Serialize, serde::Deserialize)]
struct Patient;

impl scaffold::outbox::Message for Patient {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("patient");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::Outside for Patient {
    async fn handle(
        _: scaffold::outbox::Context,
        _: scaffold::outbox::MessageId,
        _: Self,
    ) -> Result<(), scaffold::outbox::Error> {
        PATIENT_STARTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_secs(7)).await;
        Ok(())
    }
}

static PATIENTS: [scaffold::outbox::Handler; 1] = [scaffold::outbox::Handler::outside::<Patient>()];

#[tokio::test]
async fn the_wait_for_the_turn_takes_nothing_from_a_handler_s_deadline() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&PATIENTS, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let held = tokio::time::timeout(WAIT_MAX, database.acquire(database::lock::Lock::OutboxClaim))
        .await
        .unwrap()
        .unwrap();
    let sent = tokio::time::Instant::now();
    send(&database, &Patient).await;
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
    drop(held);

    until_empty(&client).await;
    let took = sent.elapsed();
    worker.stop().await;
    assert_eq!(PATIENT_STARTS.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(took >= std::time::Duration::from_secs(11), "the turn wasn't waited for: {took:?}");
}

#[tokio::test]
async fn at_the_stop_a_worker_that_waits_for_its_turn_ends_and_claims_nothing() {
    let (test_database, client) = setup().await;
    let database = database_on(test_database.url());
    let Worker { guard, running } = Worker::start(&PINGS, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let held = tokio::time::timeout(WAIT_MAX, database.acquire(database::lock::Lock::OutboxClaim))
        .await
        .unwrap()
        .unwrap();
    send(&database, &Ping).await;
    until("the worker waiting for its turn", async || {
        let waiting = "SELECT count(*) FROM pg_locks
                       WHERE locktype = 'advisory' AND NOT granted AND database = (
                         SELECT oid FROM pg_database WHERE datname = current_database()
                       )";
        (client.query_one(waiting, &[]).await.unwrap().get::<_, i64>(0) == 1).then_some(())
    })
    .await;

    drop(guard);
    tokio::time::timeout(std::time::Duration::from_secs(2), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(held);
    tokio::time::sleep(QUIET).await;
    assert_eq!(pinged(), []);
    let rows = rows(&client).await;
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].attempts, rows[0].claimed), (0, false));
}

#[diesel::expression::functions::declare_sql_function]
extern "SQL" {
    fn slept(seconds: diesel::sql_types::Double) -> diesel::sql_types::Integer;
}

async fn create_slept(client: &tokio_postgres::Client) {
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

static SLOW_STARTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(serde::Serialize, serde::Deserialize)]
struct Slow;

impl scaffold::outbox::Message for Slow {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("slow");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::InDatabase for Slow {
    async fn handle(
        connection: &mut database::WriteConnection<'_>,
        _: scaffold::outbox::MessageId,
        _: &Self,
    ) -> Result<(), database::Error> {
        SLOW_STARTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        diesel::select(slept(4.0)).load_one::<i32>(connection).await.map(drop)
    }
}

static SLOWS: [scaffold::outbox::Handler; 1] = [scaffold::outbox::Handler::in_database::<Slow>()];

#[tokio::test]
async fn in_database_messages_are_claimed_one_at_a_time_so_none_runs_out_another_s_deadline() {
    let (test_database, client) = setup().await;
    create_slept(&client).await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&SLOWS, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let slows: Vec<_> = (0..3).map(|_| scaffold::outbox::Outgoing::new(&Slow).unwrap()).collect();
    database
        .write(async |connection| {
            for slow in &slows {
                scaffold::outbox::send(connection, slow).await?;
            }
            Ok(())
        })
        .await
        .unwrap();

    until_empty(&client).await;
    tokio::time::sleep(QUIET).await;
    worker.stop().await;
    assert_eq!(SLOW_STARTS.load(std::sync::atomic::Ordering::SeqCst), 3);
}

static QUICK_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(serde::Serialize, serde::Deserialize)]
struct Quick;

impl scaffold::outbox::Message for Quick {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("quick");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::Outside for Quick {
    async fn handle(
        _: scaffold::outbox::Context,
        _: scaffold::outbox::MessageId,
        _: Self,
    ) -> Result<(), scaffold::outbox::Error> {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        QUICK_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Stuck;

impl scaffold::outbox::Message for Stuck {
    const ADDRESS: scaffold::outbox::Address = scaffold::outbox::Address::new("stuck");
    const TIME_TO_LIVE: Option<scaffold::outbox::TimeToLive> = None;
}

impl scaffold::outbox::InDatabase for Stuck {
    async fn handle(
        connection: &mut database::WriteConnection<'_>,
        _: scaffold::outbox::MessageId,
        _: &Self,
    ) -> Result<(), database::Error> {
        for _ in 0..3 {
            diesel::select(slept(4.0)).load_one::<i32>(connection).await?;
        }
        Ok(())
    }
}

static QUICK_AND_STUCK: [scaffold::outbox::Handler; 2] = [
    scaffold::outbox::Handler::outside::<Quick>(),
    scaffold::outbox::Handler::in_database::<Stuck>(),
];

#[tokio::test]
async fn an_outside_message_s_delete_waits_past_its_deadline_and_it_is_not_put_back() {
    let (test_database, client) = setup().await;
    create_slept(&client).await;
    let database = database_on(test_database.url());
    let worker = Worker::start(&QUICK_AND_STUCK, database.clone(), HOUR);
    until_listening(&client, 1).await;
    let (quick, stuck) = (
        scaffold::outbox::Outgoing::new(&Quick).unwrap(),
        scaffold::outbox::Outgoing::new(&Stuck).unwrap(),
    );
    let sent = tokio::time::Instant::now();
    let quick = database
        .write(async |connection| {
            let stuck = scaffold::outbox::send(connection, &stuck).await?;
            let quick = scaffold::outbox::send(connection, &quick).await?;
            Ok((quick, stuck))
        })
        .await
        .unwrap()
        .0;

    let gone = async || rows(&client).await.iter().all(|row| row.id != quick.to_string());
    until("the quick message deleted", async || gone().await.then_some(())).await;
    let took = sent.elapsed();
    assert_eq!(QUICK_CALLS.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(took >= std::time::Duration::from_secs(10), "it didn't wait for the turn: {took:?}");
    worker.stop().await;
}
