//! `database::lock` on the tests' cluster: who holds a lock, and who waits for it, as the server
//! says, read from a session of the test's own, outside any transaction, as `pg_locks` is a
//! snapshot per transaction.

use std::{num::NonZeroUsize, time::Duration};

use database::{
    BuildError, Database, WaitTimeout,
    lock::{self, Lock},
    testing::{empty_test_database, test_database},
};
use tokio::time::{sleep, timeout};
use tokio_postgres::{Client, NoTls};

/// Far more than taking a free lock takes, and than a backend takes to see its client gone, which
/// `client_connection_check_interval` sets to a second on a lock's session.
const WAIT_MAX: Duration = Duration::from_secs(10);

/// What a wait for a lock that another holds is given, to show that it waits.
const PENDING_FOR: Duration = Duration::from_millis(500);

/// What a deferrable read is given to start. It waits for each serializable transaction that may
/// write and is open on the server, whatever its database, so other tests' hold it up too.
const DEFERRABLE_WAIT_MAX: Duration = Duration::from_secs(30);

/// What the pool of [`locks`] waits for a connection, which no test here takes.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(WAIT_MAX).unwrap();

/// A `Database` on `url`, for its locks, which each take a connection of their own outside the
/// pool.
fn locks(url: &str) -> Result<Database, BuildError> {
    Database::build(url, NonZeroUsize::MIN, CONNECTION_WAIT_MAX)
}

async fn connect(url: &str) -> Result<Client, tokio_postgres::Error> {
    let (client, connection) = tokio_postgres::connect(url, NoTls).await?;
    tokio::spawn(connection);
    Ok(client)
}

/// How many sessions of this database hold an advisory lock, and how many wait for one.
async fn advisory(client: &Client) -> Result<(i64, i64), tokio_postgres::Error> {
    let row = client
        .query_one(
            "SELECT count(*) FILTER (WHERE granted), count(*) FILTER (WHERE NOT granted)
             FROM pg_locks
             WHERE locktype = 'advisory' AND database = (
               SELECT oid FROM pg_database WHERE datname = current_database()
             )",
            &[],
        )
        .await?;
    Ok((row.try_get(0)?, row.try_get(1)?))
}

/// Until the server's locks are `expected`, or [`WAIT_MAX`].
async fn until_advisory(
    client: &Client,
    expected: (i64, i64),
) -> Result<(), tokio_postgres::Error> {
    let waited = timeout(WAIT_MAX, async {
        while advisory(client).await? != expected {
            sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    });
    match waited.await {
        Ok(waited) => waited,
        Err(_elapsed) => {
            let found = advisory(client).await?;
            assert_eq!(found, expected, "after {WAIT_MAX:?}");
            Ok(())
        },
    }
}

/// A session lock, as `pg_advisory_lock` takes it: one holder, and a queue behind it.
#[tokio::test]
async fn a_lock_waits_while_another_session_holds_it_and_is_taken_once_that_goes() {
    let test_database = test_database().await;
    let database = locks(test_database.url()).unwrap();
    let observer = connect(test_database.url()).await.unwrap();
    let held = database.acquire(Lock::Leader).await.unwrap();
    assert_eq!(advisory(&observer).await.unwrap(), (1, 0));

    let waiter = database.clone();
    let mut waiting = tokio::spawn(async move { waiter.acquire(Lock::Leader).await });
    assert!(timeout(PENDING_FOR, &mut waiting).await.is_err());
    assert_eq!(advisory(&observer).await.unwrap(), (1, 1));

    drop(held);
    let _next = timeout(WAIT_MAX, waiting).await.unwrap().unwrap().unwrap();
    assert_eq!(advisory(&observer).await.unwrap(), (1, 0));
}

/// A wait for a lock is no serializable transaction, as one that the server kept open for as long
/// as a standby waits would have SSI keep every commit on the server behind it. A deferrable read
/// waits for each that is open, so it starts while the wait goes on only if the wait isn't one.
#[tokio::test]
async fn a_wait_for_a_lock_holds_no_serializable_transaction_open() {
    let test_database = test_database().await;
    let database = locks(test_database.url()).unwrap();
    let observer = connect(test_database.url()).await.unwrap();
    let _held = database.acquire(Lock::Leader).await.unwrap();
    let waiter = database.clone();
    let _waiting = tokio::spawn(async move { waiter.acquire(Lock::Leader).await });
    until_advisory(&observer, (1, 1)).await.unwrap();

    let deferrable = observer
        .batch_execute("BEGIN ISOLATION LEVEL SERIALIZABLE READ ONLY DEFERRABLE; SELECT 1; COMMIT");
    let started = timeout(DEFERRABLE_WAIT_MAX, deferrable).await;
    started.expect("a serializable transaction stayed open, as a wait's would").unwrap();
    assert_eq!(advisory(&observer).await.unwrap(), (1, 1), "the wait went on");
}

/// So no lock's key is another's: each is taken while the other is held.
#[tokio::test]
async fn each_lock_is_its_own() {
    let test_database = test_database().await;
    let database = locks(test_database.url()).unwrap();
    let observer = connect(test_database.url()).await.unwrap();

    let migrate = database.acquire(Lock::Migrations).await.unwrap();
    let leader = timeout(WAIT_MAX, database.acquire(Lock::Leader)).await;
    let leader = leader.unwrap().unwrap();
    let claims = timeout(WAIT_MAX, database.acquire(Lock::OutboxClaim)).await;
    let claims = claims.unwrap().unwrap();
    assert_eq!(advisory(&observer).await.unwrap(), (3, 0));

    drop((migrate, leader, claims));
    until_advisory(&observer, (0, 0)).await.unwrap();
}

/// The backend that holds this database's one granted advisory lock.
async fn holder(client: &Client) -> Result<i32, tokio_postgres::Error> {
    let row = client
        .query_one(
            "SELECT pid FROM pg_locks
             WHERE locktype = 'advisory' AND granted AND database = (
               SELECT oid FROM pg_database WHERE datname = current_database()
             )",
            &[],
        )
        .await?;
    row.try_get(0)
}

/// A turn is the lock: another waits for it while it is held, and takes it once it is released.
/// The session stays between turns, so the next turn is taken on it, and no new one is made.
#[tokio::test]
async fn a_turn_holds_the_lock_until_its_release_and_its_session_takes_the_next() {
    let test_database = test_database().await;
    let database = locks(test_database.url()).unwrap();
    let observer = connect(test_database.url()).await.unwrap();
    let (mut first, mut second) =
        (database.turns(Lock::OutboxClaim), database.turns(Lock::OutboxClaim));

    let turn = first.take().await.unwrap();
    let session = holder(&observer).await.unwrap();
    let waiting = timeout(PENDING_FOR, second.take()).await;
    assert!(waiting.is_err(), "a turn is taken while another holds the lock");
    turn.release().await.unwrap();
    until_advisory(&observer, (0, 0)).await.unwrap();

    let turn = timeout(WAIT_MAX, second.take()).await.unwrap().unwrap();
    assert_ne!(holder(&observer).await.unwrap(), session);
    turn.release().await.unwrap();
    let again = first.take().await.unwrap();
    assert_eq!(holder(&observer).await.unwrap(), session);
    again.release().await.unwrap();
}

/// A turn dropped unreleased, as one whose holder is cancelled is, closes its session, which lets
/// the lock go, and the next turn is taken on a new one.
#[tokio::test]
async fn a_turn_dropped_unreleased_lets_the_lock_go_with_its_session() {
    let test_database = test_database().await;
    let database = locks(test_database.url()).unwrap();
    let observer = connect(test_database.url()).await.unwrap();
    let mut turns = database.turns(Lock::OutboxClaim);

    let turn = turns.take().await.unwrap();
    let session = holder(&observer).await.unwrap();
    drop(turn);
    until_advisory(&observer, (0, 0)).await.unwrap();
    let mut other = database.turns(Lock::OutboxClaim);
    timeout(WAIT_MAX, other.take()).await.unwrap().unwrap().release().await.unwrap();

    let next = timeout(WAIT_MAX, turns.take()).await.unwrap().unwrap();
    assert_ne!(holder(&observer).await.unwrap(), session);
    next.release().await.unwrap();
}

/// A wait that the caller gave up on, as a standby that is asked to stop does, ends on the server
/// too, and the next session takes the lock as soon as it is free.
#[tokio::test]
async fn a_dropped_wait_leaves_no_session_waiting() {
    let test_database = test_database().await;
    let database = locks(test_database.url()).unwrap();
    let observer = connect(test_database.url()).await.unwrap();
    let held = database.acquire(Lock::Leader).await.unwrap();

    let given_up = timeout(PENDING_FOR, database.acquire(Lock::Leader)).await;
    assert!(given_up.is_err());
    until_advisory(&observer, (1, 0)).await.unwrap();

    drop(held);
    until_advisory(&observer, (0, 0)).await.unwrap();
    let _next = timeout(WAIT_MAX, database.acquire(Lock::Leader)).await.unwrap().unwrap();
    assert_eq!(advisory(&observer).await.unwrap(), (1, 0));
}

/// A database that limits its sessions, as a role can too, limits none of a lock's: a wait lasts
/// for as long as the lock is held, and so does a `Held` that sits idle.
#[tokio::test]
async fn no_limit_that_the_database_sets_ends_a_wait_or_a_held_lock() {
    let test_database = test_database().await;
    let admin = connect(test_database.url()).await.unwrap();
    admin
        .batch_execute(
            "DO $$
             DECLARE setting text;
             BEGIN
               FOREACH setting IN ARRAY ARRAY[
                 'statement_timeout', 'lock_timeout', 'transaction_timeout', 'idle_session_timeout'
               ] LOOP
                 EXECUTE format(
                   'ALTER DATABASE %I SET %I = %L', current_database(), setting, '100ms'
                 );
               END LOOP;
             END $$",
        )
        .await
        .unwrap();
    let database = locks(test_database.url()).unwrap();
    let mut held = database.acquire(Lock::Leader).await.unwrap();

    let waiter = database.clone();
    let mut waiting = tokio::spawn(async move { waiter.acquire(Lock::Leader).await });
    assert!(timeout(PENDING_FOR, held.lost()).await.is_err());
    assert!(timeout(PENDING_FOR, &mut waiting).await.is_err());

    drop(held);
    let _next = timeout(WAIT_MAX, waiting).await.unwrap().unwrap().unwrap();
}

/// The session ended under it, as a restart of the server does, and another session may now hold
/// the lock.
#[tokio::test]
async fn a_held_lock_sees_its_session_end() {
    let test_database = test_database().await;
    let database = locks(test_database.url()).unwrap();
    let observer = connect(test_database.url()).await.unwrap();
    let mut held = database.acquire(Lock::Leader).await.unwrap();
    assert!(timeout(PENDING_FOR, held.lost()).await.is_err());

    let ended = observer
        .query_one(
            "SELECT pg_terminate_backend(pid) FROM pg_locks
             WHERE locktype = 'advisory' AND granted AND database = (
               SELECT oid FROM pg_database WHERE datname = current_database()
             )",
            &[],
        )
        .await
        .unwrap();
    assert!(ended.get::<_, bool>(0));

    let lost = timeout(WAIT_MAX, held.lost()).await.unwrap();
    assert!(lost.to_string().starts_with("the session that held the lock ended"), "{lost}");
    let _next = timeout(WAIT_MAX, database.acquire(Lock::Leader)).await.unwrap().unwrap();
}

/// Each migration once, on a database that has none, and then nothing, as on the database of a
/// pod that waited while another ran them.
#[tokio::test]
async fn the_migrations_run_once_under_their_lock_which_goes_with_them() {
    let test_database = empty_test_database().await;
    let database = locks(test_database.url()).unwrap();
    let observer = connect(test_database.url()).await.unwrap();

    let migrate = database.acquire(Lock::Migrations).await.unwrap();
    let ran = migrate.migrate().await.unwrap();
    assert_ne!(ran.len(), 0);
    let recorded: Vec<String> = observer
        .query("SELECT version FROM __diesel_schema_migrations ORDER BY version", &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    assert_eq!(recorded, ran);
    until_advisory(&observer, (0, 0)).await.unwrap();

    let again = database.acquire(Lock::Migrations).await.unwrap();
    assert_eq!(again.migrate().await.unwrap(), Vec::<String>::new());
}

/// Each migration runs SERIALIZABLE, though the session that waited for their lock is READ
/// COMMITTED. An event trigger runs in the transaction of each statement that changes the schema,
/// and keeps the isolation of each, the statements outside a migration's transaction too.
#[tokio::test]
async fn each_migration_runs_serializable_on_the_session_that_waited_read_committed() {
    let test_database = empty_test_database().await;
    let database = locks(test_database.url()).unwrap();
    let observer = connect(test_database.url()).await.unwrap();
    observer
        .batch_execute(
            "CREATE TABLE isolations (isolation text NOT NULL);
             CREATE FUNCTION keep_isolation() RETURNS event_trigger LANGUAGE plpgsql AS $$
               BEGIN
                 INSERT INTO isolations VALUES (current_setting('transaction_isolation'));
               END $$;
             CREATE EVENT TRIGGER keep_isolation ON ddl_command_end
               EXECUTE FUNCTION keep_isolation();",
        )
        .await
        .unwrap();

    let migrate = database.acquire(Lock::Migrations).await.unwrap();
    assert_ne!(migrate.migrate().await.unwrap().len(), 0);
    let isolations: Vec<String> = observer
        .query("SELECT DISTINCT isolation FROM isolations", &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    assert_eq!(isolations, ["serializable"]);
}

/// A database cloned from the template holds every migration already.
#[tokio::test]
async fn the_template_leaves_no_migration_to_run() {
    let test_database = test_database().await;
    let database = locks(test_database.url()).unwrap();
    let migrate = database.acquire(Lock::Migrations).await.unwrap();
    assert_eq!(migrate.migrate().await.unwrap(), Vec::<String>::new());
}

/// The leader's lock is no order for the migrations, so running them under it is a bug.
#[tokio::test]
#[should_panic = "the migrations run under their own lock"]
async fn the_migrations_run_only_under_their_lock() {
    let test_database = test_database().await;
    let database = locks(test_database.url()).unwrap();
    let leader = database.acquire(Lock::Leader).await.unwrap();
    let _unreached = leader.migrate().await;
}

/// A server that isn't there fails the wait, and doesn't leave it pending, so a caller can say so
/// and try again.
#[tokio::test]
async fn a_lock_on_no_server_fails_to_connect() {
    let database = locks("postgres://scaffold@127.0.0.1:1/scaffold").unwrap();
    let failed = database.acquire(Lock::Leader).await;
    let Err(error) = failed else { panic!("a lock on no server") };
    assert!(matches!(error, lock::Error::Connect(_)), "{error:?}");
}
