//! `database::testing` from where another crate's tests stand, on the real cluster that `dev test`
//! starts. nextest runs each of these in a process of its own.

use std::time::Duration;

use database::testing::test_database;
use tokio::time::{sleep, timeout};
use tokio_postgres::{Client, NoTls, error::SqlState};

/// Far more than a backend takes to notice that its client has gone.
const SWEEP_WAIT_MAX: Duration = Duration::from_secs(30);

async fn connect(url: &str) -> Result<Client, tokio_postgres::Error> {
    let (client, connection) = tokio_postgres::connect(url, NoTls).await?;
    tokio::spawn(connection);
    Ok(client)
}

/// Gone, and not only out of reach, as any other failure would read as the same thing.
async fn is_gone(url: &str) -> bool {
    let connected = connect(url).await;
    connected.is_err_and(|error| error.code() == Some(&SqlState::INVALID_CATALOG_NAME))
}

async fn table_exists(client: &Client, name: &str) -> Result<bool, tokio_postgres::Error> {
    let rows = client
        .query("SELECT 1 FROM information_schema.tables WHERE table_name = $1", &[&name])
        .await?;
    Ok(!rows.is_empty())
}

/// Commits, then reads the value through another connection, which sees only what committed. On a
/// database that two tests shared, one of them would fail, whichever order they ran in: on the
/// constraint if the other had finished, and on Postgres's own catalog if `CREATE TABLE IF NOT
/// EXISTS` overlapped. So this holds on any overlap, and the two tests below don't arrange one.
async fn commit_a_value_that_has_to_be_unique() -> Result<(), tokio_postgres::Error> {
    let test_database = test_database().await;
    let writer = connect(test_database.url()).await?;
    let reader = connect(test_database.url()).await?;

    // Here and not in a migration: a migration can't be taken back once merged, and every copy of
    // the scaffold would inherit this table.
    writer.batch_execute("CREATE TABLE IF NOT EXISTS claims (value TEXT NOT NULL UNIQUE)").await?;
    writer.execute("INSERT INTO claims (value) VALUES ('the same value')", &[]).await?;

    let count: i64 = reader.query_one("SELECT count(*) FROM claims", &[]).await?.try_get(0)?;
    assert_eq!(count, 1);
    Ok(())
}

#[tokio::test]
async fn one_test_commits_a_unique_value() {
    commit_a_value_that_has_to_be_unique().await.unwrap();
}

#[tokio::test]
async fn another_test_commits_the_same_unique_value() {
    commit_a_value_that_has_to_be_unique().await.unwrap();
}

/// `cargo test` runs tests as threads of one process, where a clone for each process would be
/// shared. So each call has one of its own, and this holds under any runner.
#[tokio::test]
async fn each_call_gets_a_database_of_its_own() {
    let first = test_database().await;
    let second = test_database().await;
    assert_ne!(first.url(), second.url());

    let first_client = connect(first.url()).await.unwrap();
    let second_client = connect(second.url()).await.unwrap();

    first_client.batch_execute("CREATE TABLE only_in_first (id INT)").await.unwrap();

    assert!(table_exists(&first_client, "only_in_first").await.unwrap());
    assert!(!table_exists(&second_client, "only_in_first").await.unwrap());
}

/// The migrations reached the clone. diesel makes this table when it runs them, and it stays the
/// way to tell for as long as the scaffold has none of its own to look for.
#[tokio::test]
async fn a_clone_holds_what_the_template_holds() {
    let test_database = test_database().await;
    let client = connect(test_database.url()).await.unwrap();

    assert!(table_exists(&client, "__diesel_schema_migrations").await.unwrap());
}

/// Seen by a client of a clone. `start` reads back each setting from one list, so taking one off
/// that list passes there, and only this has them written a second time. Why each is there is in
/// `nix/test-postgres.nix`.
#[tokio::test]
async fn a_clone_runs_with_the_settings_that_tests_need() {
    let test_database = test_database().await;
    let client = connect(test_database.url()).await.unwrap();

    for (name, expected) in [
        ("transaction_isolation", "serializable"),
        ("fsync", "off"),
        ("synchronous_commit", "off"),
        ("full_page_writes", "off"),
        ("max_connections", "2000"),
        ("dynamic_shared_memory_type", "mmap"),
    ] {
        let actual: String =
            client.query_one(&format!("SHOW {name}"), &[]).await.unwrap().try_get(0).unwrap();
        assert_eq!(actual, expected, "{name}");
    }
}

/// What the sweep has to tell apart: a clone whose handle has gone, and one whose handle is held,
/// where a sweep that took either for the other would fill the tmpfs or break a running test. A
/// killed process ends its session in the same way as a drop.
#[tokio::test]
async fn a_new_clone_removes_only_the_clones_whose_handle_has_gone() {
    let held = test_database().await;
    let gone = test_database().await;
    let gone_url = gone.url().to_owned();
    let gone_client = connect(&gone_url).await.unwrap();
    drop(gone);

    // Dropping only starts it, as the server has yet to see the session end. Each of these sweeps,
    // and so can any other test. The client that is still connected to it doesn't keep it.
    timeout(SWEEP_WAIT_MAX, async {
        loop {
            let _sweeps = test_database().await;
            if is_gone(&gone_url).await {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert!(gone_client.simple_query("SELECT 1").await.is_err());
    connect(held.url()).await.unwrap();
}
