//! The watches, on a database of each test's own, in real time, over a table of the tests' own,
//! `counters`, whose trigger is `watch_notify`, as a feature's table's is. Each change is written
//! from outside, by a client of the test's own, as a write of any pod's would be. A test runs in a
//! process of its own, so the statics that the counters' reads go by are its own.

use std::{
    num::NonZeroUsize,
    sync::Arc,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};

use database::{Database, ReadConnection, WaitTimeout, prelude::*, testing::TestDatabase};
use diesel::result::DatabaseErrorKind;
use tokio::{
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};
use tokio_postgres::{Client, NoTls};

use super::{
    End, Hub, IDLE_MAX, LISTEN_WAIT_MAX, Listening, Opened, READ_KEYS_MAX, Refused, STREAMS_MAX,
    Session, Slot, TOPIC_SIZE_MAX, Topic, Values, Version, Versioned, Watch, Watcher, Watches,
    drain, is_topic, offer, pause_ended,
};

/// Far more than any test here waits for a connection.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

/// Far more than any test here waits for a value.
const WAIT_MAX: Duration = Duration::from_secs(30);

/// What a test waits to see that something doesn't happen: many times what it takes when it does.
const QUIET: Duration = Duration::from_millis(500);

/// The most watches open at once that a test holds where it doesn't say.
const STREAMS: NonZeroUsize = NonZeroUsize::new(64).unwrap();

diesel::table! {
    counters (id) {
        id -> Int4,
        value -> Int4,
        version -> Int8,
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = counters, check_for_backend(diesel::pg::Pg))]
struct Counter {
    id: i32,
    value: i32,
    version: i64,
}

/// Whether each read of the counters fails, as a database that is down fails it.
static FAILING: AtomicBool = AtomicBool::new(false);

/// How many reads of the counters began.
static READS: AtomicUsize = AtomicUsize::new(0);

/// A counter, by its id: its value, which a test sets, and whose last is any below zero.
struct Counted;

impl Watch for Counted {
    const TOPIC: Topic = Topic::new("counter");

    type Key = i32;

    type Value = i32;

    fn key(text: &str) -> Option<i32> {
        text.parse().ok()
    }

    async fn read(
        connection: &mut ReadConnection<'_>,
        ids: &[i32],
    ) -> Result<Values<Self>, database::Error> {
        READS.fetch_add(1, Ordering::SeqCst);
        if FAILING.load(Ordering::SeqCst) {
            return Err(database::Error::Aborted(DatabaseErrorKind::UniqueViolation));
        }
        let count = u16::try_from(ids.len()).unwrap();
        let find = counters::table.filter(counters::id.eq_any(ids)).select(Counter::as_select());
        let found: Vec<Counter> = find.load_at_most(connection, count).await?;
        let versioned = |Counter { id, value, version }| {
            let version = Version::new(u64::try_from(version).unwrap());
            (id, Versioned { version, value })
        };
        Ok(found.into_iter().map(versioned).collect())
    }

    fn is_last(value: &i32) -> bool {
        *value < 0
    }
}

/// Another watch of the same topic, which no second hub may take.
struct AlsoCounted;

impl Watch for AlsoCounted {
    const TOPIC: Topic = Topic::new("counter");

    type Key = i32;

    type Value = i32;

    fn key(text: &str) -> Option<i32> {
        text.parse().ok()
    }

    fn read(
        _: &mut ReadConnection<'_>,
        _: &[i32],
    ) -> impl Future<Output = Result<Values<Self>, database::Error>> + Send {
        std::future::ready(Ok(Vec::new()))
    }

    fn is_last(_: &i32) -> bool {
        false
    }
}

/// A database of the test's own, with counters 1 to `count`, each of value 0 at version 1, and a
/// client that writes them from outside, in READ COMMITTED, as it takes no part in what the
/// watches serialize.
async fn setup(count: i32) -> (TestDatabase, Client) {
    let test_database = database::testing::test_database().await;
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(
            "SET default_transaction_isolation = 'read committed';
             CREATE TABLE counters (
               id INT PRIMARY KEY, value INT NOT NULL, version BIGINT NOT NULL
             );
             CREATE TRIGGER counters_watch_notify AFTER UPDATE OR DELETE ON counters
               FOR EACH ROW EXECUTE FUNCTION watch_notify('counter', 'id');",
        )
        .await
        .unwrap();
    let insert = "INSERT INTO counters SELECT id, 0, 1 FROM generate_series(1, $1) AS id";
    client.execute(insert, &[&count]).await.unwrap();
    (test_database, client)
}

fn database_on(url: &str) -> Database {
    Database::build(url, NonZeroUsize::new(4).unwrap(), CONNECTION_WAIT_MAX).unwrap()
}

/// Sets counter `id` to `value`, a change of its own, which grows its version.
async fn set(client: &Client, id: i32, value: i32) {
    let update = "UPDATE counters SET value = $2, version = version + 1 WHERE id = $1";
    assert_eq!(client.execute(update, &[&id, &value]).await.unwrap(), 1);
}

/// A pod's listener of its watches, until [`Running::stop`], and its hub of the counters.
struct Running {
    hub: Hub<Counted>,
    guard: stop::Guard,
    task: JoinHandle<Result<(), stop::Error>>,
}

impl Running {
    /// `watches`'s listener on `database`, once it listens, as `client` sees.
    async fn start(mut watches: Watches, database: Database, client: &Client) -> Self {
        let hub = watches.hub::<Counted>();
        let before = listeners(client).await;
        let (stop, guard) = stop::new();
        let task = tokio::spawn(super::run(watches, database, stop));
        until_listening(client, before + 1).await;
        Self { hub, guard, task }
    }

    /// Brings the stop, and waits for the listener to end, which it does well.
    async fn stop(self) {
        drop(self.guard);
        timeout(WAIT_MAX, self.task).await.unwrap().unwrap().unwrap();
    }
}

/// A watch of `id`, which opens, and its first value.
async fn open(hub: &Hub<Counted>, database: &Database, id: i32) -> (i32, Watcher<Counted>) {
    match hub.open(database, id).await.unwrap() {
        Opened::Watching { first, watcher } => (first, watcher),
        Opened::NotFound => panic!("{id}: not found"),
        Opened::Refused(refused) => panic!("{id}: {refused:?}"),
    }
}

/// `watcher`'s next value or end, within [`WAIT_MAX`].
async fn next(watcher: &mut Watcher<Counted>) -> Result<i32, End> {
    timeout(WAIT_MAX, watcher.next()).await.unwrap()
}

/// That `watcher` gives nothing for [`QUIET`].
async fn quiet(watcher: &mut Watcher<Counted>) {
    let next = timeout(QUIET, watcher.next()).await;
    assert!(next.is_err(), "{next:?}");
}

/// How many sessions listen as the watches' listener does.
async fn listeners(client: &Client) -> i64 {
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

async fn until_listening(client: &Client, count: i64) {
    let listening = timeout(WAIT_MAX, async {
        while listeners(client).await != count {
            sleep(Duration::from_millis(10)).await;
        }
    });
    listening.await.unwrap_or_else(|_| panic!("{count} listeners, still not after {WAIT_MAX:?}"));
}

/// The value as the watch opens, then each change that commits, within a second of it.
#[tokio::test]
async fn a_watcher_gets_the_current_value_as_it_opens_and_each_committed_change_within_a_second() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    set(&client, 1, 7).await;
    let running =
        Running::start(Watches::bounded(STREAMS, IDLE_MAX), database.clone(), &client).await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 7);
    quiet(&mut watcher).await;

    for value in [8, 9] {
        let committed = Instant::now();
        set(&client, 1, value).await;
        assert_eq!(next(&mut watcher).await, Ok(value));
        assert!(committed.elapsed() < Duration::from_secs(1), "{:?}", committed.elapsed());
    }
    quiet(&mut watcher).await;
    running.stop().await;
}

/// A change in a transaction that rolls back reaches no watcher, and the one after it does.
#[tokio::test]
async fn a_change_that_rolls_back_never_reaches_a_watcher() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running =
        Running::start(Watches::bounded(STREAMS, IDLE_MAX), database.clone(), &client).await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 0);

    client
        .batch_execute(
            "BEGIN; UPDATE counters SET value = 99, version = version + 1 WHERE id = 1; ROLLBACK",
        )
        .await
        .unwrap();
    quiet(&mut watcher).await;
    set(&client, 1, 2).await;
    assert_eq!(next(&mut watcher).await, Ok(2));
    running.stop().await;
}

/// The listener's session is ended, and a change commits while it listens again: the read after
/// each `LISTEN` reads it, as no notification may come.
#[tokio::test]
async fn a_change_that_commits_while_the_listener_reconnects_still_reaches_its_watchers() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running =
        Running::start(Watches::bounded(STREAMS, IDLE_MAX), database.clone(), &client).await;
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

/// Each `LISTEN` marks every key that a watcher watches as changed, so that the read after it
/// finds what changed while nothing listened.
#[tokio::test]
async fn a_listen_marks_each_watched_key_as_changed() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let mut watches = Watches::bounded(STREAMS, IDLE_MAX);
    let hub = watches.hub::<Counted>();
    let (_, open_one) = open(&hub, &database, 1).await;
    let session = Session::Paused { until: Instant::now() };
    let mut listening = Listening { watches, database, session };
    assert!(!listening.watches.hubs[0].has_changed());

    let (stop, guard) = stop::new();
    listening.listen(&stop).await;
    assert!(matches!(listening.session, Session::Listening(_)));
    assert!(listening.watches.hubs[0].has_changed());
    assert_eq!(listeners(&client).await, 1);
    drop((open_one, guard));
}

/// A `LISTEN` that fails, as on a server that is down, leaves the listener to try again once its
/// pause is past, and not before.
#[tokio::test]
async fn a_listen_that_fails_is_tried_again_after_a_pause() {
    let wait = WaitTimeout::new(Duration::from_secs(1)).unwrap();
    let nowhere = "postgres://scaffold@127.0.0.1:1/scaffold";
    let database = Database::build(nowhere, NonZeroUsize::MIN, wait).unwrap();
    let watches = Watches::bounded(STREAMS, IDLE_MAX);
    let session = Session::Paused { until: Instant::now() };
    let mut listening = Listening { watches, database, session };

    let (stop, guard) = stop::new();
    let tried = Instant::now();
    listening.listen(&stop).await;
    let Session::Paused { until } = listening.session else {
        panic!("a listen that failed listens");
    };
    let pause = until - tried;
    assert!(pause >= Duration::from_secs(5), "{pause:?}");
    assert!(pause < Duration::from_secs(5) + LISTEN_WAIT_MAX, "{pause:?}");
    drop(guard);
}

/// Not before its end, and from the instant of it.
#[test]
fn a_pause_ends_at_its_instant() {
    let now = Instant::now();
    let later = now + Duration::from_nanos(1);
    assert!(pause_ended(now, now));
    assert!(pause_ended(now, later));
    assert!(!pause_ended(later, now));
}

/// The notifications that came already are taken without a wait, and each marks its key, so that
/// none is left in the session's queue.
#[tokio::test]
async fn a_drain_marks_the_key_of_each_notification_that_came_already() {
    let (test_database, client) = setup(3).await;
    let database = database_on(test_database.url());
    let mut watches = Watches::bounded(STREAMS, IDLE_MAX);
    let hub = watches.hub::<Counted>();
    let ((_, first), (_, third)) = (open(&hub, &database, 1).await, open(&hub, &database, 3).await);
    let mut listener = database.listen(database::listen::Channel::Watch).await.unwrap();
    for id in 1..=3 {
        set(&client, id, 1).await;
    }
    // Until each has reached the session, as nothing here waits for them.
    sleep(QUIET).await;

    drain(&mut listener, &watches).unwrap();
    let changed = |id| hub.0.lock().keys.get(&id).is_some_and(|state| state.changed);
    assert!(changed(1) && changed(3));
    assert!(listener.try_next().is_none());
    drop((first, third));
}

/// A watcher that reads slowly misses the values between, and gets the latest: one value is held
/// for it, the newest, and it is sent once.
#[tokio::test]
async fn a_watcher_that_reads_slowly_gets_the_latest_value_and_holds_one() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running =
        Running::start(Watches::bounded(STREAMS, IDLE_MAX), database.clone(), &client).await;
    let ((slow_first, mut slow), (fast_first, mut fast)) =
        (open(&running.hub, &database, 1).await, open(&running.hub, &database, 1).await);
    assert_eq!((slow_first, fast_first), (0, 0));

    for value in 1..=20 {
        set(&client, 1, value).await;
    }
    // Once the last has reached the fast one, the slow one is sent it, and nothing between.
    while next(&mut fast).await != Ok(20) {}
    assert_eq!(next(&mut slow).await, Ok(20));
    quiet(&mut slow).await;
    running.stop().await;
}

/// A value replaces the one held only where its version is greater, or none is held, whichever
/// read answers first, a read that finds no row replaces any value, and nothing replaces that:
/// each wakes the watchers only where it replaces what was held.
#[test]
fn a_value_replaces_the_one_held_only_where_it_is_newer_and_nothing_once_the_row_is_gone() {
    let versioned = |version, value| Versioned { version: Version::new(version), value };
    let present = |version, value| Slot::Present(versioned(version, value));
    let (sender, mut receiver) = tokio::sync::watch::channel(Slot::Unread);
    let mut offered = |found, woken: bool, held| {
        offer(&sender, found);
        assert_eq!(receiver.has_changed().unwrap(), woken);
        assert_eq!(*receiver.borrow_and_update(), held);
    };
    offered(Some(versioned(2, "second")), true, present(2, "second"));
    offered(Some(versioned(1, "first")), false, present(2, "second"));
    offered(Some(versioned(2, "second again")), false, present(2, "second"));
    offered(Some(versioned(3, "third")), true, present(3, "third"));
    offered(None, true, Slot::Gone);
    offered(Some(versioned(4, "fourth")), false, Slot::Gone);
    offered(None, false, Slot::Gone);

    let (sender, mut receiver) = tokio::sync::watch::channel(Slot::<&str>::Unread);
    offer(&sender, None);
    assert!(receiver.has_changed().unwrap());
    assert_eq!(*receiver.borrow_and_update(), Slot::Gone);
}

/// A key is marked once however many notifications name it, the first marked is read first, and
/// a key whose last watcher ends while it is marked takes its mark with it, so that no read asks
/// for it.
#[tokio::test]
async fn a_key_is_marked_once_in_order_and_its_mark_goes_with_it() {
    let mut watches = Watches::bounded(STREAMS, IDLE_MAX);
    let hub = watches.hub::<Counted>();
    let permit = || Arc::clone(&hub.0.bounds.streams).try_acquire_owned().unwrap();
    let (one, two) = (hub.subscribe(1, permit()), hub.subscribe(2, permit()));
    for payload in ["counter 2", "counter 1", "counter 2"] {
        watches.heard(payload);
    }
    assert_eq!(hub.0.lock().changed, [2, 1]);

    drop(two);
    assert_eq!(hub.0.lock().changed, [1]);
    assert_eq!(hub.0.lock().take(), [1]);
    assert!(!watches.hubs[0].has_changed());
    watches.hubs[0].all_changed();
    assert_eq!(hub.0.lock().take(), [1]);
    drop(one);
    assert_eq!(keys(&hub), 0);
}

/// Two pods, each with a listener of its own: a change reaches the watchers of both.
#[tokio::test]
async fn a_change_reaches_the_watchers_of_each_pod() {
    let (test_database, client) = setup(1).await;
    let (first_database, second_database) =
        (database_on(test_database.url()), database_on(test_database.url()));
    let watches = Watches::bounded(STREAMS, IDLE_MAX);
    let first = Running::start(watches, first_database.clone(), &client).await;
    let watches = Watches::bounded(STREAMS, IDLE_MAX);
    let second = Running::start(watches, second_database.clone(), &client).await;
    let (first_value, mut on_first) = open(&first.hub, &first_database, 1).await;
    let (second_value, mut on_second) = open(&second.hub, &second_database, 1).await;
    assert_eq!((first_value, second_value), (0, 0));

    set(&client, 1, 5).await;
    assert_eq!(next(&mut on_first).await, Ok(5));
    assert_eq!(next(&mut on_second).await, Ok(5));
    first.stop().await;
    second.stop().await;
}

/// Past the most, a watch is refused, whatever its key, until one ends, and a key that no row has
/// is no watch, and holds no permit.
#[tokio::test]
async fn a_watch_past_the_most_is_refused_until_one_ends() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let watches = Watches::bounded(NonZeroUsize::new(2).unwrap(), IDLE_MAX);
    let running = Running::start(watches, database.clone(), &client).await;
    assert!(matches!(running.hub.open(&database, 3).await, Ok(Opened::NotFound)));
    let (_, first) = open(&running.hub, &database, 1).await;
    let (_, second) = open(&running.hub, &database, 2).await;

    assert!(matches!(running.hub.open(&database, 1).await, Ok(Opened::Refused(Refused::Full))));
    assert!(matches!(running.hub.open(&database, 3).await, Ok(Opened::Refused(Refused::Full))));
    drop(first);
    let (_, again) = open(&running.hub, &database, 1).await;
    drop((second, again));
    running.stop().await;
}

/// How many keys a watcher of `hub`'s watches.
fn keys(hub: &Hub<Counted>) -> usize {
    hub.0.lock().keys.len()
}

/// A key is held while a watcher watches it, once however many do, and goes with the last.
#[tokio::test]
async fn a_key_is_held_until_its_last_watcher_ends() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let running =
        Running::start(Watches::bounded(STREAMS, IDLE_MAX), database.clone(), &client).await;
    let hub = &running.hub;
    assert!(matches!(hub.open(&database, 3).await, Ok(Opened::NotFound)));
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

/// Watchers of one key that end at once, on threads of their own, each round: the last of them lets
/// the key go, and none finds it gone before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn watchers_of_a_key_that_end_at_once_let_it_go_once() {
    let (test_database, _client) = setup(1).await;
    let database = database_on(test_database.url());
    let mut watches = Watches::bounded(STREAMS, IDLE_MAX);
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

/// At the stop, each watch ends, a value waiting or not, the stop first, a watch that opens after
/// it is refused, and the listener's session closes.
#[tokio::test]
async fn at_the_stop_every_watch_ends_and_the_listener_closes() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let running =
        Running::start(Watches::bounded(STREAMS, IDLE_MAX), database.clone(), &client).await;
    let hub = running.hub.clone();
    let (_, mut read) = open(&hub, &database, 1).await;
    let (_, mut waiting) = open(&hub, &database, 2).await;
    set(&client, 2, 1).await;
    // Until the value waits for `waiting`, which the stop goes before.
    let held = || {
        let held = hub.0.lock();
        let held = held.keys.get(&2).unwrap().sender.borrow();
        matches!(&*held, Slot::Present(held) if held.version == Version::new(2))
    };
    timeout(WAIT_MAX, async {
        while !held() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    running.stop().await;
    assert_eq!(next(&mut read).await, Err(End::Stopped));
    assert_eq!(next(&mut waiting).await, Err(End::Stopped));
    assert!(matches!(hub.open(&database, 1).await, Ok(Opened::Refused(Refused::Stopping))));
    until_listening(&client, 0).await;
}

/// A watch ends once it has sent its key's last value, and one that opens on it ends after its
/// first.
#[tokio::test]
async fn a_watch_ends_once_it_has_sent_the_last_value() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running =
        Running::start(Watches::bounded(STREAMS, IDLE_MAX), database.clone(), &client).await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 0);

    set(&client, 1, -1).await;
    assert_eq!(next(&mut watcher).await, Ok(-1));
    assert_eq!(next(&mut watcher).await, Err(End::Last));
    assert_eq!(next(&mut watcher).await, Err(End::Last));

    let (first, mut again) = open(&running.hub, &database, 1).await;
    assert_eq!(first, -1);
    assert_eq!(next(&mut again).await, Err(End::Last));
    running.stop().await;
}

/// A watch ends once its row is deleted, as gone, and so does one whose row is deleted while the
/// listener listens again, as the read after its `LISTEN` finds no row.
#[tokio::test]
async fn a_watch_ends_once_its_row_is_gone() {
    let (test_database, client) = setup(2).await;
    let database = database_on(test_database.url());
    let running =
        Running::start(Watches::bounded(STREAMS, IDLE_MAX), database.clone(), &client).await;
    let ((first, mut deleted), (second, mut reconnected)) =
        (open(&running.hub, &database, 1).await, open(&running.hub, &database, 2).await);
    assert_eq!((first, second), (0, 0));

    let delete = "DELETE FROM counters WHERE id = $1";
    assert_eq!(client.execute(delete, &[&1]).await.unwrap(), 1);
    assert_eq!(next(&mut deleted).await, Err(End::Gone));
    assert_eq!(next(&mut deleted).await, Err(End::Gone));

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
    assert_eq!(next(&mut reconnected).await, Err(End::Gone));
    running.stop().await;
}

/// A watch ends once it has gone its idle limit without a value, which each value starts again.
#[tokio::test]
async fn a_watch_ends_once_it_has_gone_its_idle_limit_without_a_value() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let idle = Duration::from_secs(1);
    let running = Running::start(Watches::bounded(STREAMS, idle), database.clone(), &client).await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 0);

    for value in 1..=3 {
        sleep(idle * 6 / 10).await;
        set(&client, 1, value).await;
        assert_eq!(next(&mut watcher).await, Ok(value));
    }
    let last = Instant::now();
    assert_eq!(next(&mut watcher).await, Err(End::Idle));
    assert!(last.elapsed() >= idle * 9 / 10, "{:?}", last.elapsed());
    running.stop().await;
}

/// A read that fails leaves its keys marked, and the read after the pause finds them.
#[tokio::test]
async fn a_read_that_fails_is_made_again_after_a_pause() {
    let (test_database, client) = setup(1).await;
    let database = database_on(test_database.url());
    let running =
        Running::start(Watches::bounded(STREAMS, IDLE_MAX), database.clone(), &client).await;
    let (first, mut watcher) = open(&running.hub, &database, 1).await;
    assert_eq!(first, 0);

    FAILING.store(true, Ordering::SeqCst);
    let reads = READS.load(Ordering::SeqCst);
    set(&client, 1, 4).await;
    timeout(WAIT_MAX, async {
        while READS.load(Ordering::SeqCst) == reads {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    FAILING.store(false, Ordering::SeqCst);
    let failed = Instant::now();
    assert_eq!(next(&mut watcher).await, Ok(4));
    assert!(failed.elapsed() >= Duration::from_secs(4), "{:?}", failed.elapsed());
    running.stop().await;
}

/// More keys changed than one read takes: the listener reads them in batches, until none is left.
#[tokio::test]
async fn the_keys_that_changed_are_read_in_batches_until_none_is_left() {
    let count = i32::try_from(READ_KEYS_MAX * 2 + 1).unwrap();
    let (test_database, client) = setup(count).await;
    let database = database_on(test_database.url());
    let streams = NonZeroUsize::new(READ_KEYS_MAX * 3).unwrap();
    let running =
        Running::start(Watches::bounded(streams, IDLE_MAX), database.clone(), &client).await;
    let mut each = Vec::new();
    for id in 1..=count {
        let (first, watcher) = open(&running.hub, &database, id).await;
        assert_eq!(first, 0);
        each.push(watcher);
    }

    let reads = READS.load(Ordering::SeqCst);
    client.execute("UPDATE counters SET value = id, version = version + 1", &[]).await.unwrap();
    for (id, watcher) in (1..).zip(&mut each) {
        assert_eq!(next(watcher).await, Ok(id));
    }
    let read = READS.load(Ordering::SeqCst) - reads;
    assert!((3..=count.try_into().unwrap()).contains(&read), "{read} reads");
    running.stop().await;
}

/// A notification of a key that no watcher watches, of no key, of a key that isn't one, or of a
/// topic that no hub has, marks nothing.
#[tokio::test]
async fn a_notification_marks_only_a_key_that_a_watcher_watches() {
    let (test_database, _client) = setup(2).await;
    let database = database_on(test_database.url());
    let mut watches = Watches::bounded(STREAMS, IDLE_MAX);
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
    let mut watches = Watches::new();
    drop(watches.hub::<Counted>());
    drop(watches.hub::<AlsoCounted>());
}

/// Lowercase words of letters and digits, joined by `-`, of 64 bytes at most, as `watch_notify`
/// holds the trigger's topic to.
#[test]
fn a_topic_is_lowercase_words_joined_by_a_dash() {
    for topic in ["sample", "a", "sample-2", "a-b-c", &"a".repeat(64)] {
        assert!(is_topic(topic), "{topic:?}");
    }
    for topic in ["", "Sample", "-a", "a-", "a--b", "a b", "a_b", &"a".repeat(65)] {
        assert!(!is_topic(topic), "{topic:?}");
    }
    assert_eq!(TOPIC_SIZE_MAX, 64);
    assert_eq!(Topic::new("sample").get(), "sample");
}

#[test]
#[should_panic = "a watch's topic is lowercase words joined by '-'"]
fn a_topic_that_breaks_the_rule_is_refused() {
    let topic = Topic::new("Samples");
    unreachable!("{topic:?} was taken");
}

/// 1024 watches at once, ten minutes idle, and a hundred keys a read, as literals, so that the
/// constants are held.
#[test]
fn the_bounds_are_a_thousand_and_twenty_four_watches_ten_minutes_and_a_hundred_keys() {
    assert_eq!(STREAMS_MAX.get(), 1024);
    assert_eq!(IDLE_MAX, Duration::from_mins(10));
    assert_eq!(READ_KEYS_MAX, 100);
}
