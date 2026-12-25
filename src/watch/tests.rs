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

    fn format_key(key: &i32) -> String {
        key.to_string()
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

fn database_on(url: &str) -> database_runtime::Database {
    let url: database_runtime::Url = url.parse().unwrap();
    let (database, _close) = database_runtime::Database::build_with_budgeting(
        &url,
        database_runtime::PoolOptions::new(
            "test",
            std::num::NonZeroU16::new(4).unwrap(),
            CONNECTION_WAIT_MAX,
        ),
        database::Budgeting::WhenScoped,
    );
    database
}

fn sessions_on(url: &str) -> database_runtime::Sessions {
    let url: database_runtime::Url = url.parse().unwrap();
    let (sessions, _close) = database_runtime::Sessions::new(&url);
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
        mut watches: crate::watch::Builder,
        url: &str,
        database: database_runtime::Database,
        client: &tokio_postgres::Client,
    ) -> Self {
        let hub = watches.hub::<Counted>();
        let watches = watches.build();
        let before = listeners(client).await;
        let sessions = sessions_on(url);
        let (stop, guard) = stop::new();
        let task = tokio::spawn(crate::watch::run(
            watches,
            features::operational_controls::ControlsCache::default(),
            database,
            sessions,
            stop,
        ));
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
    database: &database_runtime::Database,
    id: i32,
) -> (i32, crate::watch::Watcher<Counted>) {
    match hub.open(&database.pool(), id).await.unwrap() {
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
        crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX),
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
        crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX),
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
        crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX),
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
    let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
    let hub = builder.hub::<Counted>();
    let watches = builder.build();
    let (_, open_one) = open(&hub, &database, 1).await;
    let sessions = sessions_on(test_database.url());
    let session = crate::listen::ListenSession::new(database::listen::Channel::Watch);
    let mut listening = crate::watch::Listening {
        watches,
        controls: features::operational_controls::ControlsCache::default(),
        database,
        sessions,
        session,
    };
    assert!(!listening.watches.has_changed());

    let (stop, guard) = stop::new();
    listening.listen(&stop).await;
    assert!(listening.session.listener_mut().is_some());
    assert!(listening.session.paused_until().is_none());
    assert!(listening.watches.has_changed());
    assert_eq!(listeners(&client).await, 1);
    drop((open_one, guard));
}

#[tokio::test]
async fn a_listen_that_fails_is_tried_again_after_a_pause() {
    let wait = database::WaitTimeout::new(std::time::Duration::from_secs(1)).unwrap();
    let nowhere: database_runtime::Url =
        "postgres://serialmint@127.0.0.1:1/serialmint".parse().unwrap();
    let (database, _close_pool) = database_runtime::Database::build(
        &nowhere,
        database_runtime::PoolOptions::new("test", std::num::NonZeroU16::MIN, wait),
    );
    let (sessions, _close_sessions) = database_runtime::Sessions::new(&nowhere);
    let watches = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX).build();
    let session = crate::listen::ListenSession::new(database::listen::Channel::Watch);
    let mut listening = crate::watch::Listening {
        watches,
        controls: features::operational_controls::ControlsCache::default(),
        database,
        sessions,
        session,
    };

    let (stop, guard) = stop::new();
    let tried = tokio::time::Instant::now();
    listening.listen(&stop).await;
    let Some(until) = listening.session.paused_until() else {
        panic!("a listen that failed listens");
    };
    let pause = until - tried;
    assert!(pause >= std::time::Duration::from_secs(5), "{pause:?}");
    assert!(pause < std::time::Duration::from_secs(5) + crate::listen::WAIT_MAX, "{pause:?}");
    drop(guard);
}

#[tokio::test]
async fn a_drain_marks_the_key_of_each_notification_that_came_already() {
    let (test_database, client) = setup(3).await;
    let database = database_on(test_database.url());
    let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
    let hub = builder.hub::<Counted>();
    let watches = builder.build();
    let ((_, mut first), (_, mut third)) =
        (open(&hub, &database, 1).await, open(&hub, &database, 3).await);
    let sessions = sessions_on(test_database.url());
    let mut listener = sessions.listen(database::listen::Channel::Watch).await.unwrap();
    for id in 1..=3 {
        set(&client, id, id).await;
    }
    tokio::time::sleep(QUIET).await;

    let mut controls_dirty = false;
    crate::watch::drain(&mut listener, &watches, &mut controls_dirty).unwrap();
    assert!(!controls_dirty);
    assert!(watches.has_changed());
    assert!(listener.try_next().is_none());
    assert_eq!(watches.read_changed(&database.pool()).await, crate::watch::ReadOutcome::Succeeded);
    assert_eq!(next(&mut first).await, Ok(1));
    assert_eq!(next(&mut third).await, Ok(3));
    assert!(!watches.has_changed());
    drop((first, third));
}

#[tokio::test]
async fn a_read_hears_the_notifications_that_come_during_it() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
    let hub = builder.hub::<Counted>();
    let watches = builder.build();
    let (_, open_one) = open(&hub, &database, 1).await;
    let sessions = sessions_on(test_database.url());
    let mut session = crate::listen::ListenSession::new(database::listen::Channel::Watch);
    let (stop, guard) = stop::new();
    assert!(session.ensure_listening(&sessions, &stop).await);
    assert!(!watches.has_changed());

    let read = async {
        let notify = "SELECT pg_notify('watch', $1)";
        let payload = features::operational_controls::NOTIFY_PAYLOAD;
        client.execute(notify, &[&payload]).await.unwrap();
        set(&client, 1, 1).await;
        while !watches.has_changed() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        crate::watch::ReadOutcome::Succeeded
    };
    let reading = crate::watch::read_while_listening(&watches, &mut session, &stop, read);
    let read = tokio::time::timeout(WAIT_MAX, reading).await.unwrap();
    assert_eq!(read, (crate::watch::Read::Succeeded, true));
    assert!(session.listener_mut().is_some());
    drop((open_one, guard));
}

#[tokio::test]
async fn a_listener_that_ends_during_a_read_is_given_up_even_if_the_stop_ends_the_read() {
    let (test_database, client) = setup(1).await;
    let watches = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX).build();
    let sessions = sessions_on(test_database.url());
    let mut session = crate::listen::ListenSession::new(database::listen::Channel::Watch);
    let (stop, guard) = stop::new();
    assert!(session.ensure_listening(&sessions, &stop).await);

    let read = async {
        let terminate = "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
                         WHERE application_name = 'watch listener'
                           AND datname = current_database()";
        assert_eq!(client.execute(terminate, &[]).await.unwrap(), 1);
        until_listening(&client, 0).await;
        tokio::time::sleep(QUIET).await;
        drop(guard);
        std::future::pending().await
    };
    let reading = crate::watch::read_while_listening(&watches, &mut session, &stop, read);
    let read = tokio::time::timeout(WAIT_MAX, reading).await.unwrap();
    assert_eq!(read, (crate::watch::Read::Stopped, false));
    assert!(session.paused_until().is_some());
}

#[tokio::test]
async fn a_watcher_that_reads_slowly_gets_the_latest_value_and_holds_one() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX),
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

#[tokio::test]
async fn a_change_reaches_the_watchers_of_each_pod() {
    let (test_database, client) = setup(1).await;
    let (first_database, second_database) =
        (database_on(test_database.url()), database_on(test_database.url()));
    let watches = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
    let first = Running::start(watches, test_database.url(), first_database.clone(), &client).await;
    let watches = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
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
    let pool = database.pool();
    let watches = crate::watch::Builder::bounded(
        std::num::NonZeroUsize::new(2).unwrap(),
        crate::watch::IDLE_MAX,
    );
    let running = Running::start(watches, test_database.url(), database.clone(), &client).await;
    assert!(matches!(running.hub.open(&pool, 3).await, Ok(crate::watch::Opened::NotFound)));
    let (_, first) = open(&running.hub, &database, 1).await;
    let (_, second) = open(&running.hub, &database, 2).await;

    assert!(matches!(
        running.hub.open(&pool, 1).await,
        Ok(crate::watch::Opened::Refused(crate::watch::Refused::Full))
    ));
    assert!(matches!(
        running.hub.open(&pool, 3).await,
        Ok(crate::watch::Opened::Refused(crate::watch::Refused::Full))
    ));
    drop(first);
    let (_, again) = open(&running.hub, &database, 1).await;
    drop((second, again));
    running.stop().await;
}

#[tokio::test]
async fn at_the_stop_every_watch_ends_and_the_listener_closes() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let hub = running.hub.clone();
    let (_, mut read) = open(&hub, &database, 1).await;
    let (_, mut waiting) = open(&hub, &database, 2).await;
    let (_, mut seen) = open(&hub, &database, 2).await;
    set(&client, 2, 1).await;
    assert_eq!(next(&mut seen).await, Ok(1));
    drop(seen);

    running.stop().await;
    assert_eq!(next(&mut read).await, Err(crate::watch::End::Stopped));
    assert_eq!(next(&mut waiting).await, Err(crate::watch::End::Stopped));
    assert!(matches!(
        hub.open(&database.pool(), 1).await,
        Ok(crate::watch::Opened::Refused(crate::watch::Refused::Stopping))
    ));
    until_listening(&client, 0).await;
}

#[tokio::test]
async fn a_watch_ends_once_it_has_sent_the_last_value() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX),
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
        crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX),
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
    let idle = std::time::Duration::from_secs(3);
    let running = Running::start(
        crate::watch::Builder::bounded(STREAMS, idle),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 0);

    for value in 1..=3 {
        tokio::time::sleep(idle * 4 / 10).await;
        set(&client, 1, value).await;
        assert_eq!(next(&mut watcher).await, Ok(value));
    }
    let last = tokio::time::Instant::now();
    assert_eq!(next(&mut watcher).await, Err(crate::watch::End::Idle));
    assert!(last.elapsed() >= idle * 9 / 10, "{:?}", last.elapsed());
    running.stop().await;
}

#[tokio::test]
async fn a_watch_without_idle_stays_open_past_the_idle_limit() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let idle = std::time::Duration::from_millis(200);
    let running = Running::start(
        crate::watch::Builder::bounded(STREAMS, idle),
        test_database.url(),
        database.clone(),
        &client,
    )
    .await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    let (_, mut stopped_watcher) = open(&running.hub, &database, 2).await;
    assert_eq!(first, 0);
    assert!(!watcher.is_last());

    tokio::time::sleep(idle * 2).await;
    set(&client, 1, 9).await;
    assert_eq!(tokio::time::timeout(WAIT_MAX, watcher.next_without_idle()).await.unwrap(), Ok(9));
    assert!(!watcher.is_last());

    set(&client, 1, -1).await;
    assert_eq!(tokio::time::timeout(WAIT_MAX, watcher.next_without_idle()).await.unwrap(), Ok(-1));
    assert!(watcher.is_last());
    assert_eq!(
        tokio::time::timeout(WAIT_MAX, watcher.next_without_idle()).await.unwrap(),
        Err(crate::watch::EndWithoutIdle::Last)
    );
    running.stop().await;
    assert_eq!(
        tokio::time::timeout(WAIT_MAX, stopped_watcher.next_without_idle()).await.unwrap(),
        Err(crate::watch::EndWithoutIdle::Stopped)
    );
}

#[tokio::test]
async fn a_read_that_fails_is_made_again_after_a_pause() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running = Running::start(
        crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX),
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
        crate::watch::Builder::bounded(streams, crate::watch::IDLE_MAX),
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
async fn operational_controls_refresh_periodically_and_back_off_after_failure() {
    use seal::Seal as _;

    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let pool = database.pool();

    let sealed = seal::testing::cipher().seal("watch-controls@example.com").unwrap();
    let hasher = password::Hasher::new(std::num::NonZeroU8::MIN);
    let hash = hasher.slot().unwrap().hash(&password::Password::generate().unwrap()).unwrap();
    let tag = database::queries::admin_users::EmailBlindIndex::generate(
        &blind_index::testing::indexes(),
        "watch-controls@example.com",
    );
    let host = database::queries::admin_users::Host::try_from("test-host".to_owned()).unwrap();
    let admin = pool
        .write(async move |connection| {
            database::queries::admin_users::create(connection, &sealed, &tag, &hash, &host).await
        })
        .await
        .unwrap();

    let watches = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX).build();
    let controls = features::operational_controls::ControlsCache::default();
    let opening_state = database::queries::operational_controls::State {
        mint_disabled: false,
        melt_disabled: false,
        motd: Some("First refresh".parse().unwrap()),
    };
    let written = pool
        .write(async move |connection| {
            database::queries::operational_controls::set(connection, &opening_state, admin.id).await
        })
        .await
        .unwrap();
    assert!(written.is_changed());
    let sessions = sessions_on(test_database.url());
    let (stop, guard) = stop::new();
    let refresh_interval = std::time::Duration::from_secs(2);
    let retry_after = std::time::Duration::from_secs(3);
    let task = tokio::spawn(crate::watch::run_with_intervals(
        watches,
        controls.clone(),
        database.clone(),
        sessions,
        stop,
        refresh_interval,
        retry_after,
    ));
    tokio::time::timeout(WAIT_MAX, async {
        while controls.snapshot().motd.is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();

    let periodic_state = database::queries::operational_controls::State {
        mint_disabled: true,
        melt_disabled: false,
        motd: Some("Periodic refresh".parse().unwrap()),
    };
    let written = pool
        .write(async move |connection| {
            database::queries::operational_controls::set(connection, &periodic_state, admin.id)
                .await
        })
        .await
        .unwrap();
    assert!(written.is_changed());
    let wrote_at = tokio::time::Instant::now();
    tokio::time::timeout(WAIT_MAX, async {
        while !controls.snapshot().mint_disabled {
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        wrote_at.elapsed() >= std::time::Duration::from_millis(150),
        "{:?}",
        wrote_at.elapsed()
    );

    client
        .batch_execute("ALTER TABLE operational_controls RENAME TO operational_controls_hidden")
        .await
        .unwrap();
    tokio::time::sleep(refresh_interval + retry_after / 3).await;

    let restored_at = tokio::time::Instant::now();
    client
        .batch_execute(
            "BEGIN;
             ALTER TABLE operational_controls_hidden RENAME TO operational_controls;
             UPDATE operational_controls
             SET mint_disabled = false, melt_disabled = true, motd = NULL,
                 state_version = state_version + 1;
             COMMIT",
        )
        .await
        .unwrap();
    tokio::time::timeout(WAIT_MAX, async {
        while !controls.snapshot().melt_disabled {
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        restored_at.elapsed() >= std::time::Duration::from_millis(200),
        "{:?}",
        restored_at.elapsed(),
    );

    drop(guard);
    tokio::time::timeout(WAIT_MAX, task).await.unwrap().unwrap().unwrap();
}
