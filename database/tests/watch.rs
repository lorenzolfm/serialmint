//! What a watch rests on in `database`: the channel `watch`, which `watch_notify` notifies with a
//! topic and a key, as each change of a watched row commits, and the listener that gives each
//! payload, as it comes or as it came already. The changes are a sample's archive, the one that its
//! trigger names, and its delete before it, written from outside by a client of the test's own.

use std::{num::NonZeroUsize, time::Duration};

use database::{Database, WaitTimeout, listen::Channel, testing::TestDatabase};
use tokio::time::{sleep, timeout};
use tokio_postgres::{Client, NoTls, error::SqlState};

/// Far more than any test here waits for a connection.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

/// Far more than any test here waits for a notification.
const WAIT_MAX: Duration = Duration::from_secs(30);

/// What a test waits to see that something doesn't come: many times what it takes when it does.
const QUIET: Duration = Duration::from_millis(500);

/// A database of the test's own, a client that writes it from outside, in READ COMMITTED, as it
/// takes no part in what the pool serializes, and a pool.
async fn setup() -> Result<(TestDatabase, Client, Database), Box<dyn std::error::Error>> {
    let test_database = database::testing::test_database().await;
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await?;
    tokio::spawn(connection);
    client.batch_execute("SET default_transaction_isolation = 'read committed'").await?;
    let database = Database::build(test_database.url(), NonZeroUsize::MIN, CONNECTION_WAIT_MAX)?;
    Ok((test_database, client, database))
}

/// The public id of a sample that `client` stores, as Postgres prints it, its secret in the shape
/// of a ciphertext of class Sensitive, and its tag 32 bytes of `tag`, so that each is its own.
async fn sample(client: &Client, tag: u8) -> Result<String, tokio_postgres::Error> {
    let insert = "INSERT INTO samples (
                    public_id, created_at, non_empty_text, non_empty_bytea, positive_smallint,
                    positive_integer, positive_bigint, non_negative_smallint, non_negative_integer,
                    non_negative_bigint, tautology, uuidv7, secret, secret_blind_index
                  )
                  SELECT id, uuid_extract_timestamp(id), 'a', '\\x00', 1, 1, 1, 0, 0, 0, TRUE, id,
                    decode(rpad('0001', 62, '0'), 'hex'),
                    decode(repeat(lpad(to_hex($1::int), 2, '0'), 32), 'hex')
                  FROM (SELECT uuidv7() AS id) AS made
                  RETURNING public_id::text";
    let row = client.query_one(insert, &[&i32::from(tag)]).await?;
    row.try_get(0)
}

/// The archive of `public_id`, as a write of the feature's makes it.
const ARCHIVE: &str = "UPDATE samples SET archived_at = now() WHERE public_id = $1::text::uuid";

/// An archive that commits notifies `watch` with the topic and the public id, which the listener
/// gives, and one that rolls back notifies nothing. Two archives in one transaction are two keys,
/// and both come.
#[tokio::test]
async fn a_change_that_commits_notifies_its_topic_and_key_and_one_rolled_back_nothing() {
    let (_database, client, database) = setup().await.unwrap();
    let (first, second, rolled_back) = (
        sample(&client, 1).await.unwrap(),
        sample(&client, 2).await.unwrap(),
        sample(&client, 3).await.unwrap(),
    );
    let mut listener = database.listen(Channel::Watch).await.unwrap();

    client.execute(ARCHIVE, &[&first]).await.unwrap();
    let heard = timeout(WAIT_MAX, listener.next()).await.unwrap().unwrap();
    assert_eq!(heard, format!("sample {first}"));

    let rollback = format!(
        "BEGIN; UPDATE samples SET archived_at = now() WHERE public_id = '{rolled_back}'; ROLLBACK"
    );
    client.batch_execute(&rollback).await.unwrap();
    assert!(timeout(QUIET, listener.next()).await.is_err());

    let both = format!(
        "BEGIN;
         UPDATE samples SET archived_at = now() WHERE public_id = '{second}';
         UPDATE samples SET archived_at = now() WHERE public_id = '{rolled_back}';
         COMMIT"
    );
    client.batch_execute(&both).await.unwrap();
    let mut heard = Vec::new();
    for _ in 0..2 {
        heard.push(timeout(WAIT_MAX, listener.next()).await.unwrap().unwrap());
    }
    heard.sort();
    let mut expected = [format!("sample {second}"), format!("sample {rolled_back}")];
    expected.sort();
    assert_eq!(heard, expected);
}

/// The delete of a sample that isn't archived, as an operator's, notifies its topic and public id,
/// and that of an archived one, as the purge's, notifies nothing.
#[tokio::test]
async fn a_delete_notifies_only_of_a_sample_that_is_not_archived() {
    let (_database, client, database) = setup().await.unwrap();
    let (active, archived) = (sample(&client, 1).await.unwrap(), sample(&client, 2).await.unwrap());
    client.execute(ARCHIVE, &[&archived]).await.unwrap();
    let mut listener = database.listen(Channel::Watch).await.unwrap();
    let delete = "DELETE FROM samples WHERE public_id = $1::text::uuid";

    assert_eq!(client.execute(delete, &[&archived]).await.unwrap(), 1);
    assert!(timeout(QUIET, listener.next()).await.is_err());
    assert_eq!(client.execute(delete, &[&active]).await.unwrap(), 1);
    let heard = timeout(WAIT_MAX, listener.next()).await.unwrap().unwrap();
    assert_eq!(heard, format!("sample {active}"));
}

/// What came already is given without a wait, each payload once, and then nothing, and a drain
/// counts what it takes.
#[tokio::test]
async fn a_notification_that_came_already_is_given_without_a_wait() {
    let (_database, client, database) = setup().await.unwrap();
    let (first, second) = (sample(&client, 1).await.unwrap(), sample(&client, 2).await.unwrap());
    let mut listener = database.listen(Channel::Watch).await.unwrap();
    assert!(listener.try_next().is_none());

    client.execute(ARCHIVE, &[&first]).await.unwrap();
    client.execute(ARCHIVE, &[&second]).await.unwrap();
    // Until both have reached the session, as nothing here waits for them.
    timeout(WAIT_MAX, listener.notified()).await.unwrap().unwrap();
    sleep(QUIET).await;
    let given = listener.try_next().unwrap().unwrap();
    assert_eq!(given, format!("sample {second}"));
    assert!(listener.try_next().is_none());

    for public_id in [sample(&client, 3).await.unwrap(), sample(&client, 4).await.unwrap()] {
        client.execute(ARCHIVE, &[&public_id]).await.unwrap();
    }
    sleep(QUIET).await;
    assert_eq!(listener.drain().unwrap(), 2);
    assert_eq!(listener.drain().unwrap(), 0);
}

/// A session of the watch's channel is named as its own in `pg_stat_activity`, and its end is
/// given as the end it is.
#[tokio::test]
async fn a_watch_listener_is_named_and_its_end_is_given() {
    let (_database, client, database) = setup().await.unwrap();
    let mut listener = database.listen(Channel::Watch).await.unwrap();
    let ended = client
        .query_one(
            "SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity
             WHERE application_name = 'watch listener' AND datname = current_database()",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(ended.get::<_, i64>(0), 1);
    let next = timeout(WAIT_MAX, listener.next()).await.unwrap();
    let ended = next.unwrap_err().to_string();
    assert!(ended.starts_with("the session that listened ended"), "{ended}");
    assert_eq!(Channel::Watch.name(), "watch");
}

/// A trigger that names no topic, a topic that breaks the rule or is past 64 bytes, or a column
/// that isn't there, fails the write that it would notify nobody of. A topic of 64 bytes is taken,
/// as `Topic` takes it.
#[tokio::test]
async fn a_trigger_of_no_topic_or_no_key_fails_the_write() {
    let (_database, client, _db) = setup().await.unwrap();
    let public_id = sample(&client, 1).await.unwrap();
    client.batch_execute("DROP TRIGGER samples_watch_notify ON samples").await.unwrap();
    let trigger = |arguments: &str| {
        format!(
            "CREATE TRIGGER samples_watch_notify AFTER UPDATE ON samples
               FOR EACH ROW EXECUTE FUNCTION watch_notify({arguments})"
        )
    };
    let too_long = format!("'{}', 'public_id'", "a".repeat(65));
    let arguments =
        ["", "'sample'", "'Sample', 'public_id'", "'sample', 'no_such_column'", &too_long];
    for arguments in arguments {
        client.batch_execute(&trigger(arguments)).await.unwrap();
        let refused = client.execute(ARCHIVE, &[&public_id]).await.unwrap_err();
        assert_eq!(refused.code(), Some(&SqlState::RAISE_EXCEPTION), "{arguments}: {refused}");
        client.batch_execute("DROP TRIGGER samples_watch_notify ON samples").await.unwrap();
    }

    let longest = format!("'{}', 'public_id'", "a".repeat(64));
    client.batch_execute(&trigger(&longest)).await.unwrap();
    assert_eq!(client.execute(ARCHIVE, &[&public_id]).await.unwrap(), 1);
}
