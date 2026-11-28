use database::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(30);

const QUIET: std::time::Duration = std::time::Duration::from_millis(500);

const STREAMS: std::num::NonZeroUsize = std::num::NonZeroUsize::new(64).unwrap();

diesel::table! {
    counters (id) {
        id -> Int4,
        value -> Int4,
        version -> Int8,
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = counters, check_for_backend(diesel::pg::Pg))]
struct Counter {
    id: i32,
    value: i32,
    version: i64,
}

static FAILING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Counted;

impl crate::watch::Watch for Counted {
    const TOPIC: crate::watch::Topic = crate::watch::Topic::new("counter");

    type Key = i32;

    type Value = i32;

    fn key(text: &str) -> Option<i32> {
        text.parse().ok()
    }

    async fn read(
        connection: &mut database::ReadConnection<'_>,
        ids: &[i32],
    ) -> Result<crate::watch::Values<Self>, database::Error> {
        READS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if FAILING.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(database::Error::Aborted(
                diesel::result::DatabaseErrorKind::UniqueViolation,
            ));
        }
        let count = u16::try_from(ids.len()).unwrap();
        let find = counters::table.filter(counters::id.eq_any(ids)).select(Counter::as_select());
        let found: Vec<Counter> = find.load_at_most(connection, count).await?;
        let versioned = |Counter { id, value, version }| {
            let version = crate::watch::Version::new(u64::try_from(version).unwrap());
            (id, crate::watch::Versioned { version, value })
        };
        Ok(found.into_iter().map(versioned).collect())
    }

    fn is_last(value: &i32) -> bool {
        *value < 0
    }
}

struct AlsoCounted;

impl crate::watch::Watch for AlsoCounted {
    const TOPIC: crate::watch::Topic = crate::watch::Topic::new("counter");

    type Key = i32;

    type Value = i32;

    fn key(text: &str) -> Option<i32> {
        text.parse().ok()
    }

    fn read(
        _: &mut database::ReadConnection<'_>,
        _: &[i32],
    ) -> impl Future<Output = Result<crate::watch::Values<Self>, database::Error>> + Send {
        std::future::ready(Ok(Vec::new()))
    }

    fn is_last(_: &i32) -> bool {
        false
    }
}

async fn setup(count: i32) -> (database::testing::TestDatabase, tokio_postgres::Client) {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(
            "SET default_transaction_isolation = 'read committed';
             CREATE TABLE counters (
               id INT PRIMARY KEY, value INT NOT NULL, version BIGINT NOT NULL
             );",
        )
        .await
        .unwrap();
    let insert = "INSERT INTO counters SELECT id, 0, 1 FROM generate_series(1, $1) AS id";
    client.execute(insert, &[&count]).await.unwrap();
    (test_database, client)
}

fn database_on(url: &str) -> database::Database {
    let url: database::Url = url.parse().unwrap();
    let (database, _close) = database::Database::build(
        &url,
        database::PoolOptions::new(
            "test",
            std::num::NonZeroU16::new(4).unwrap(),
            CONNECTION_WAIT_MAX,
        ),
    );
    database
}

fn sessions_on(url: &str) -> database::Sessions {
    let url: database::Url = url.parse().unwrap();
    let (sessions, _close) = database::Sessions::new(&url);
    sessions
}

async fn set(client: &tokio_postgres::Client, id: i32, value: i32) {
    let update = "WITH changed AS (
                    UPDATE counters SET value = $2, version = version + 1 WHERE id = $1
                    RETURNING id
                  )
                  SELECT pg_notify('watch', 'counter ' || id) FROM changed";
    assert_eq!(client.execute(update, &[&id, &value]).await.unwrap(), 1);
}

struct Running {
    hub: crate::watch::Hub<Counted>,
    guard: stop::Guard,
    task: tokio::task::JoinHandle<Result<(), stop::Error>>,
}

impl Running {
    async fn start(
        mut watches: crate::watch::Watches,
        url: &str,
        database: database::Database,
        client: &tokio_postgres::Client,
    ) -> Self {
        let hub = watches.hub::<Counted>();
        let before = listeners(client).await;
        let sessions = sessions_on(url);
        let (stop, guard) = stop::new();
        let task = tokio::spawn(crate::watch::run(watches, database, sessions, stop));
        until_listening(client, before + 1).await;
        Self { hub, guard, task }
    }

    async fn stop(self) {
        drop(self.guard);
        tokio::time::timeout(WAIT_MAX, self.task).await.unwrap().unwrap().unwrap();
    }
}

async fn open(
    hub: &crate::watch::Hub<Counted>,
    database: &database::Database,
    id: i32,
) -> (i32, crate::watch::Watcher<Counted>) {
    match hub.open(database, id).await.unwrap() {
        crate::watch::Opened::Watching { first, watcher } => (first, watcher),
        crate::watch::Opened::NotFound => panic!("{id}: not found"),
        crate::watch::Opened::Refused(refused) => panic!("{id}: {refused:?}"),
    }
}

async fn next(watcher: &mut crate::watch::Watcher<Counted>) -> Result<i32, crate::watch::End> {
    tokio::time::timeout(WAIT_MAX, watcher.next()).await.unwrap()
}

async fn quiet(watcher: &mut crate::watch::Watcher<Counted>) {
    let next = tokio::time::timeout(QUIET, watcher.next()).await;
    assert!(next.is_err(), "{next:?}");
}

async fn listeners(client: &tokio_postgres::Client) -> i64 {
    let row = client
        .query_one(
            "SELECT count(*) FROM pg_stat_activity
             WHERE application_name = 'watch listener' AND datname = current_database()",
            &[],
        )
        .await
        .unwrap();
    row.get(0)
}

async fn until_listening(client: &tokio_postgres::Client, count: i64) {
    let listening = tokio::time::timeout(WAIT_MAX, async {
        while listeners(client).await != count {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    listening.await.unwrap_or_else(|_| panic!("{count} listeners, still not after {WAIT_MAX:?}"));
}

#[tokio::test]
async fn a_watcher_gets_the_current_value_as_it_opens_and_each_committed_change_within_a_second() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    set(&client, 1, 7).await;
    let running = Running::start(
        crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 7);
    quiet(&mut watcher).await;

    for value in [8, 9] {
        let committed = tokio::time::Instant::now();
        set(&client, 1, value).await;
        assert_eq!(next(&mut watcher).await, Ok(value));
        assert!(
            committed.elapsed() < std::time::Duration::from_secs(1),
            "{:?}",
            committed.elapsed()
        );
    }
    quiet(&mut watcher).await;
    running.stop().await;
}

#[tokio::test]
async fn a_change_that_rolls_back_never_reaches_a_watcher() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 0);

    client
        .batch_execute(
            "BEGIN;
             UPDATE counters SET value = 99, version = version + 1 WHERE id = 1;
             SELECT pg_notify('watch', 'counter 1');
             ROLLBACK",
        )
        .await
        .unwrap();
    quiet(&mut watcher).await;
    set(&client, 1, 2).await;
    assert_eq!(next(&mut watcher).await, Ok(2));
    running.stop().await;
}

#[tokio::test]
async fn a_change_that_commits_while_the_listener_reconnects_still_reaches_its_watchers() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 0);

    let ended = client
        .query_one(
            "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity
             WHERE application_name = 'watch listener' AND datname = current_database()",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(ended.get::<_, i64>(0), 1);
    set(&client, 1, 3).await;
    assert_eq!(next(&mut watcher).await, Ok(3));
    until_listening(&client, 1).await;
    running.stop().await;
}

#[tokio::test]
async fn a_listen_marks_each_watched_key_as_changed() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let mut watches = crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX);
    let hub = watches.hub::<Counted>();
    let (_, open_one) = open(&hub, &database, 1).await;
    let sessions = sessions_on(test_database.url());
    let session = crate::watch::Session::Paused { until: tokio::time::Instant::now() };
    let mut listening = crate::watch::Listening { watches, database, sessions, session };
    assert!(!listening.watches.hubs[0].has_changed());

    let (stop, guard) = stop::new();
    listening.listen(&stop).await;
    assert!(matches!(listening.session, crate::watch::Session::Listening(_)));
    assert!(listening.watches.hubs[0].has_changed());
    assert_eq!(listeners(&client).await, 1);
    drop((open_one, guard));
}

#[tokio::test]
async fn a_listen_that_fails_is_tried_again_after_a_pause() {
    let wait = database::WaitTimeout::new(std::time::Duration::from_secs(1)).unwrap();
    let nowhere: database::Url = "postgres://scaffold@127.0.0.1:1/scaffold".parse().unwrap();
    let (database, _close_pool) = database::Database::build(
        &nowhere,
        database::PoolOptions::new("test", std::num::NonZeroU16::MIN, wait),
    );
    let (sessions, _close_sessions) = database::Sessions::new(&nowhere);
    let watches = crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX);
    let session = crate::watch::Session::Paused { until: tokio::time::Instant::now() };
    let mut listening = crate::watch::Listening { watches, database, sessions, session };

    let (stop, guard) = stop::new();
    let tried = tokio::time::Instant::now();
    listening.listen(&stop).await;
    let crate::watch::Session::Paused { until } = listening.session else {
        panic!("a listen that failed listens");
    };
    let pause = until - tried;
    assert!(pause >= std::time::Duration::from_secs(5), "{pause:?}");
    assert!(pause < std::time::Duration::from_secs(5) + crate::watch::LISTEN_WAIT_MAX, "{pause:?}");
    drop(guard);
}

#[test]
fn a_pause_ends_at_its_instant() {
    let now = tokio::time::Instant::now();
    let later = now + std::time::Duration::from_nanos(1);
    assert!(crate::watch::pause_ended(now, now));
    assert!(crate::watch::pause_ended(now, later));
    assert!(!crate::watch::pause_ended(later, now));
}

#[tokio::test]
async fn a_drain_marks_the_key_of_each_notification_that_came_already() {
    let (test_database, client) = setup(3).await;
    let database = database_on(test_database.url());
    let mut watches = crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX);
    let hub = watches.hub::<Counted>();
    let ((_, first), (_, third)) = (open(&hub, &database, 1).await, open(&hub, &database, 3).await);
    let sessions = sessions_on(test_database.url());
    let mut listener = sessions.listen(database::listen::Channel::Watch).await.unwrap();
    for id in 1..=3 {
        set(&client, id, 1).await;
    }
    tokio::time::sleep(QUIET).await;

    crate::watch::drain(&mut listener, &watches).unwrap();
    assert_eq!(hub.0.lock().take(), [1, 3]);
    assert!(listener.try_next().is_none());
    drop((first, third));
}

#[tokio::test]
async fn a_watcher_that_reads_slowly_gets_the_latest_value_and_holds_one() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let ((slow_first, mut slow), (fast_first, mut fast)) =
        (open(&running.hub, &database, 1).await, open(&running.hub, &database, 1).await);
    assert_eq!((slow_first, fast_first), (0, 0));

    for value in 1..=20 {
        set(&client, 1, value).await;
    }
    while next(&mut fast).await != Ok(20) {}
    assert_eq!(next(&mut slow).await, Ok(20));
    quiet(&mut slow).await;
    running.stop().await;
}

#[test]
fn a_value_replaces_the_one_held_only_where_it_is_newer_and_nothing_once_the_row_is_gone() {
    let versioned = |version, value| crate::watch::Versioned {
        version: crate::watch::Version::new(version),
        value,
    };
    let present = |version, value| crate::watch::Slot::Present(versioned(version, value));
    let (sender, mut receiver) = tokio::sync::watch::channel(crate::watch::Slot::Unread);
    let mut offered = |found, woken: bool, held| {
        crate::watch::offer(&sender, found);
        assert_eq!(receiver.has_changed().unwrap(), woken);
        assert_eq!(*receiver.borrow_and_update(), held);
    };
    offered(Some(versioned(2, "second")), true, present(2, "second"));
    offered(Some(versioned(1, "first")), false, present(2, "second"));
    offered(Some(versioned(2, "second again")), false, present(2, "second"));
    offered(Some(versioned(3, "third")), true, present(3, "third"));
    offered(None, true, crate::watch::Slot::Gone);
    offered(Some(versioned(4, "fourth")), false, crate::watch::Slot::Gone);
    offered(None, false, crate::watch::Slot::Gone);

    let (sender, mut receiver) = tokio::sync::watch::channel(crate::watch::Slot::<&str>::Unread);
    crate::watch::offer(&sender, None);
    assert!(receiver.has_changed().unwrap());
    assert_eq!(*receiver.borrow_and_update(), crate::watch::Slot::Gone);
}

#[tokio::test]
async fn a_key_is_marked_once_in_order_and_its_mark_goes_with_it() {
    let mut watches = crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX);
    let hub = watches.hub::<Counted>();
    let permit = || std::sync::Arc::clone(&hub.0.bounds.streams).try_acquire_owned().unwrap();
    let (one, two) = (hub.subscribe(1, permit()), hub.subscribe(2, permit()));
    for payload in ["counter 2", "counter 1", "counter 2"] {
        watches.heard(payload);
    }
    assert_eq!(hub.0.lock().take(), [2, 1]);

    for payload in ["counter 2", "counter 1"] {
        watches.heard(payload);
    }
    drop(two);
    assert_eq!(hub.0.lock().take(), [1]);
    assert!(!watches.hubs[0].has_changed());
    watches.hubs[0].all_changed();
    assert_eq!(hub.0.lock().take(), [1]);
    drop(one);
    assert_eq!(keys(&hub), 0);
}

#[tokio::test]
async fn a_change_reaches_the_watchers_of_each_pod() {
    let (test_database, client) = setup(1).await;
    let (first_database, second_database) =
        (database_on(test_database.url()), database_on(test_database.url()));
    let watches = crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX);
    let first = Running::start(watches, test_database.url(), first_database.clone(), &client).await;
    let watches = crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX);
    let second =
        Running::start(watches, test_database.url(), second_database.clone(), &client).await;
    let (first_value, mut on_first) = open(&first.hub, &first_database, 1).await;
    let (second_value, mut on_second) = open(&second.hub, &second_database, 1).await;
    assert_eq!((first_value, second_value), (0, 0));

    set(&client, 1, 5).await;
    assert_eq!(next(&mut on_first).await, Ok(5));
    assert_eq!(next(&mut on_second).await, Ok(5));
    first.stop().await;
    second.stop().await;
}

#[tokio::test]
async fn a_watch_past_the_most_is_refused_until_one_ends() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let watches = crate::watch::Watches::bounded(
        std::num::NonZeroUsize::new(2).unwrap(),
        crate::watch::IDLE_MAX,
    );
    let running = Running::start(watches, test_database.url(), database.clone(), &client).await;
    assert!(matches!(running.hub.open(&database, 3).await, Ok(crate::watch::Opened::NotFound)));
    let (_, first) = open(&running.hub, &database, 1).await;
    let (_, second) = open(&running.hub, &database, 2).await;

    assert!(matches!(
        running.hub.open(&database, 1).await,
        Ok(crate::watch::Opened::Refused(crate::watch::Refused::Full))
    ));
    assert!(matches!(
        running.hub.open(&database, 3).await,
        Ok(crate::watch::Opened::Refused(crate::watch::Refused::Full))
    ));
    drop(first);
    let (_, again) = open(&running.hub, &database, 1).await;
    drop((second, again));
    running.stop().await;
}

fn keys(hub: &crate::watch::Hub<Counted>) -> usize {
    let mut held = hub.0.lock();
    held.mark_all();
    held.take().len()
}

#[tokio::test]
async fn a_key_is_held_until_its_last_watcher_ends() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let hub = &running.hub;
    assert!(matches!(hub.open(&database, 3).await, Ok(crate::watch::Opened::NotFound)));
    assert_eq!(keys(hub), 0);

    let (_, first) = open(hub, &database, 1).await;
    let (_, second) = open(hub, &database, 1).await;
    let (_, other) = open(hub, &database, 2).await;
    assert_eq!(keys(hub), 2);
    drop(first);
    assert_eq!(keys(hub), 2);
    drop(second);
    assert_eq!(keys(hub), 1);
    drop(other);
    assert_eq!(keys(hub), 0);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn watchers_of_a_key_that_end_at_once_let_it_go_once() {
    let (test_database, _client) = setup(1).await;
    let database = database_on(test_database.url());
    let mut watches = crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX);
    let hub = watches.hub::<Counted>();
    let (tasks, rounds) = (8, 50);
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(tasks));
    let mut ending = tokio::task::JoinSet::new();
    for _ in 0..tasks {
        let (hub, database, barrier) = (hub.clone(), database.clone(), barrier.clone());
        ending.spawn(async move {
            for _ in 0..rounds {
                let (_, opened) = open(&hub, &database, 1).await;
                barrier.wait().await;
                drop(opened);
                barrier.wait().await;
            }
        });
    }
    while let Some(ended) = ending.join_next().await {
        ended.unwrap();
    }
    assert_eq!(keys(&hub), 0);
    drop(watches);
}

#[tokio::test]
async fn at_the_stop_every_watch_ends_and_the_listener_closes() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let hub = running.hub.clone();
    let (_, mut read) = open(&hub, &database, 1).await;
    let (_, mut waiting) = open(&hub, &database, 2).await;
    set(&client, 2, 1).await;
    let held = || {
        let held = hub.0.lock();
        let held = held.sender(&2).unwrap().borrow();
        matches!(
            &*held,
            crate::watch::Slot::Present(held) if held.version == crate::watch::Version::new(2)
        )
    };
    tokio::time::timeout(WAIT_MAX, async {
        while !held() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    running.stop().await;
    assert_eq!(next(&mut read).await, Err(crate::watch::End::Stopped));
    assert_eq!(next(&mut waiting).await, Err(crate::watch::End::Stopped));
    assert!(matches!(
        hub.open(&database, 1).await,
        Ok(crate::watch::Opened::Refused(crate::watch::Refused::Stopping))
    ));
    until_listening(&client, 0).await;
}

#[tokio::test]
async fn a_watch_ends_once_it_has_sent_the_last_value() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 0);

    set(&client, 1, -1).await;
    assert_eq!(next(&mut watcher).await, Ok(-1));
    assert_eq!(next(&mut watcher).await, Err(crate::watch::End::Last));
    assert_eq!(next(&mut watcher).await, Err(crate::watch::End::Last));

    let (first, mut again) = open(&running.hub, &database, 1).await;
    assert_eq!(first, -1);
    assert_eq!(next(&mut again).await, Err(crate::watch::End::Last));
    running.stop().await;
}

#[tokio::test]
async fn a_watch_ends_once_its_row_is_gone() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let ((first, mut deleted), (second, mut reconnected)) =
        (open(&running.hub, &database, 1).await, open(&running.hub, &database, 2).await);
    assert_eq!((first, second), (0, 0));

    let delete = "WITH changed AS (DELETE FROM counters WHERE id = $1 RETURNING id)
                  SELECT pg_notify('watch', 'counter ' || id) FROM changed";
    assert_eq!(client.execute(delete, &[&1]).await.unwrap(), 1);
    assert_eq!(next(&mut deleted).await, Err(crate::watch::End::Gone));
    assert_eq!(next(&mut deleted).await, Err(crate::watch::End::Gone));

    let ended = client
        .query_one(
            "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity
             WHERE application_name = 'watch listener' AND datname = current_database()",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(ended.get::<_, i64>(0), 1);
    assert_eq!(client.execute(delete, &[&2]).await.unwrap(), 1);
    assert_eq!(next(&mut reconnected).await, Err(crate::watch::End::Gone));
    running.stop().await;
}

#[tokio::test]
async fn a_watch_ends_once_it_has_gone_its_idle_limit_without_a_value() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let idle = std::time::Duration::from_secs(1);
    let running = Running::start(
        crate::watch::Watches::bounded(STREAMS, idle),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 0);

    for value in 1..=3 {
        tokio::time::sleep(idle * 6 / 10).await;
        set(&client, 1, value).await;
        assert_eq!(next(&mut watcher).await, Ok(value));
    }
    let last = tokio::time::Instant::now();
    assert_eq!(next(&mut watcher).await, Err(crate::watch::End::Idle));
    assert!(last.elapsed() >= idle * 9 / 10, "{:?}", last.elapsed());
    running.stop().await;
}

#[tokio::test]
async fn a_read_that_fails_is_made_again_after_a_pause() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 0);

    FAILING.store(true, std::sync::atomic::Ordering::SeqCst);
    let reads = READS.load(std::sync::atomic::Ordering::SeqCst);
    set(&client, 1, 4).await;
    tokio::time::timeout(WAIT_MAX, async {
        while READS.load(std::sync::atomic::Ordering::SeqCst) == reads {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    FAILING.store(false, std::sync::atomic::Ordering::SeqCst);
    let failed = tokio::time::Instant::now();
    assert_eq!(next(&mut watcher).await, Ok(4));
    assert!(failed.elapsed() >= std::time::Duration::from_secs(4), "{:?}", failed.elapsed());
    running.stop().await;
}

#[tokio::test]
async fn the_keys_that_changed_are_read_in_batches_until_none_is_left() {
    let count = i32::try_from(crate::watch::READ_KEYS_MAX * 2 + 1).unwrap();
    let (test_database, client) = setup(count).await;
    let database = database_on(test_database.url());
    let streams = std::num::NonZeroUsize::new(crate::watch::READ_KEYS_MAX * 3).unwrap();
    let running = Running::start(
        crate::watch::Watches::bounded(streams, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let mut each = Vec::new();
    for id in 1..=count {
        let (first, watcher) = open(&running.hub, &database, id).await;
        assert_eq!(first, 0);
        each.push(watcher);
    }

    let reads = READS.load(std::sync::atomic::Ordering::SeqCst);
    let update = "WITH changed AS (
                    UPDATE counters SET value = id, version = version + 1 RETURNING id
                  )
                  SELECT pg_notify('watch', 'counter ' || id) FROM changed";
    client.execute(update, &[]).await.unwrap();
    for (id, watcher) in (1..).zip(&mut each) {
        assert_eq!(next(watcher).await, Ok(id));
    }
    let read = READS.load(std::sync::atomic::Ordering::SeqCst) - reads;
    assert!((3..=count.try_into().unwrap()).contains(&read), "{read} reads");
    running.stop().await;
}

#[tokio::test]
async fn a_notification_marks_only_a_key_that_a_watcher_watches() {
    let (test_database, _client) = setup(2).await;
    let database = database_on(test_database.url());
    let mut watches = crate::watch::Watches::bounded(STREAMS, crate::watch::IDLE_MAX);
    let hub = watches.hub::<Counted>();
    let (_, open_one) = open(&hub, &database, 1).await;
    for payload in ["counter 2", "counter", "counter one", "other 1", "counter1", ""] {
        watches.heard(payload);
        assert!(!watches.hubs[0].has_changed(), "{payload:?}");
    }
    watches.heard("counter 1");
    assert!(watches.hubs[0].has_changed());
    drop(open_one);
}

#[test]
#[should_panic = "a hub already"]
fn a_second_hub_of_a_topic_is_a_bug() {
    let mut watches = crate::watch::Watches::new();
    drop(watches.hub::<Counted>());
    drop(watches.hub::<AlsoCounted>());
}

#[test]
fn a_topic_is_lowercase_words_joined_by_a_dash() {
    for topic in ["sample", "a", "sample-2", "a-b-c", &"a".repeat(64)] {
        assert!(crate::watch::is_topic(topic), "{topic:?}");
    }
    for topic in ["", "Sample", "-a", "a-", "a--b", "a b", "a_b", &"a".repeat(65)] {
        assert!(!crate::watch::is_topic(topic), "{topic:?}");
    }
    assert_eq!(crate::watch::TOPIC_SIZE_MAX, 64);
    assert_eq!(crate::watch::Topic::new("sample").get(), "sample");
}

#[test]
#[should_panic = "a watch's topic is lowercase words joined by '-'"]
fn a_topic_that_breaks_the_rule_is_refused() {
    let topic = crate::watch::Topic::new("Samples");
    unreachable!("{topic:?} was taken");
}

#[test]
fn the_bounds_are_a_thousand_and_twenty_four_watches_ten_minutes_and_a_hundred_keys() {
    assert_eq!(crate::watch::STREAMS_MAX.get(), 1024);
    assert_eq!(crate::watch::IDLE_MAX, std::time::Duration::from_mins(10));
    assert_eq!(crate::watch::READ_KEYS_MAX, 100);
}
