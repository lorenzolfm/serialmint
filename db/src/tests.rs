//! What only this crate can reach: the session under a [`ReadConn`] or a [`WriteConn`], where
//! `SHOW` runs, as neither of them takes it. The rest is in `tests/transactions.rs`, from where
//! another crate stands.

use std::{num::NonZeroUsize, time::Duration};

use diesel::{QueryableByName, sql_types::Text};
use diesel_async::RunQueryDsl as _;
use tokio_postgres::NoTls;

use crate::{
    Db, Error, Found, ReadConn, TRANSACTION_TIMEOUT, WaitTimeout, WriteConn,
    conn::sealed::{Session, Standing},
    prelude::*,
    testing,
};

/// A row of `SHOW ALL`, as `SHOW` of one setting names its column after the setting.
#[derive(QueryableByName)]
struct Shown {
    #[diesel(sql_type = Text)]
    name: String,
    #[diesel(sql_type = Text)]
    setting: String,
}

/// What `SHOW` says of each setting in `names`, in that order, inside the session's transaction.
async fn show(session: &mut impl Session, names: &[&str]) -> Result<Vec<String>, Error> {
    #[expect(
        clippy::disallowed_methods,
        reason = "`SHOW ALL` is no statement `Run` takes, and its every row is wanted"
    )]
    let shown: Vec<Shown> = diesel::sql_query("SHOW ALL")
        .load(session.raw())
        .await
        .map_err(|error| session.record_failure(error))?;

    let settings = names.iter().map(|name| {
        let row = shown.iter().find(|row| row.name == *name);
        row.map_or_else(|| format!("{name} isn't in SHOW ALL"), |row| row.setting.clone())
    });
    Ok(settings.collect())
}

/// What the isolation of a new session is, where `Db` makes none of its own.
const SESSION_DEFAULT: &str = "read committed";

/// A database of this test's own, whose sessions default to [`SESSION_DEFAULT`]. The tests'
/// cluster defaults to `serializable` as a dev or production server does, which would hide a
/// `BEGIN` that names no level.
async fn read_committed_db() -> (testing::Database, Db) {
    let database = testing::database().await;

    let (client, connection) = tokio_postgres::connect(database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    // A database's setting outranks the server's command line, for each session that starts after
    // it. `ALTER DATABASE` takes a name and not an expression, hence the `EXECUTE`.
    client
        .batch_execute(&format!(
            "DO $$ BEGIN
               EXECUTE format('ALTER DATABASE %I SET default_transaction_isolation = %L',
                              current_database(), '{SESSION_DEFAULT}');
             END $$"
        ))
        .await
        .unwrap();

    let wait = WaitTimeout::new(Duration::from_secs(10)).unwrap();
    let db = Db::build(database.url(), NonZeroUsize::MIN, wait).unwrap();
    (database, db)
}

/// The names of what a transaction is, as `SHOW` gives them, which `tx::READ` and `tx::WRITE` set.
/// Then the session's default, so that the first can't pass for it.
const TRANSACTION: [&str; 4] = [
    "transaction_isolation",
    "transaction_read_only",
    "transaction_deferrable",
    "default_transaction_isolation",
];

#[tokio::test]
async fn a_read_is_serializable_and_read_only_whatever_the_default() {
    let (_database, db) = read_committed_db().await;

    let shown = db.read(async |conn: &mut ReadConn<'_>| show(conn, &TRANSACTION).await).await;

    assert_eq!(shown.unwrap(), ["serializable", "on", "off", SESSION_DEFAULT]);
}

#[tokio::test]
async fn a_write_is_serializable_and_may_write_whatever_the_default() {
    let (_database, db) = read_committed_db().await;

    let shown = db.write(async |conn: &mut WriteConn<'_>| show(conn, &TRANSACTION).await).await;

    assert_eq!(shown.unwrap(), ["serializable", "off", "off", SESSION_DEFAULT]);
}

/// Set once, when the pool makes the connection, so a transaction on it starts with them. The
/// defaults are all `0`, which is no limit.
#[tokio::test]
async fn every_connection_limits_its_statements_lock_waits_idling_and_transactions() {
    let (_database, db) = read_committed_db().await;
    let names = [
        "statement_timeout",
        "lock_timeout",
        "idle_in_transaction_session_timeout",
        "transaction_timeout",
    ];

    let read = db.read(async |conn: &mut ReadConn<'_>| show(conn, &names).await).await;
    let write = db.write(async |conn: &mut WriteConn<'_>| show(conn, &names).await).await;

    assert_eq!(read.unwrap(), ["5s", "2s", "1s", "10s"]);
    assert_eq!(write.unwrap(), ["5s", "2s", "1s", "10s"]);
    assert_eq!(format!("{}s", TRANSACTION_TIMEOUT.as_secs()), "10s");
}

diesel::table! {
    marks (id) {
        id -> Int4,
    }
}

/// A write's rows read to their end settle its statement, and a `get_*` that stops one row past its
/// count leaves the rest unread, and the transaction miscounted, which rolls it back.
#[tokio::test]
async fn rows_back_read_to_their_end_settle_the_write_and_rows_left_unread_miscount_it() {
    let (database, db) = read_committed_db().await;
    let (client, connection) = tokio_postgres::connect(database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("CREATE TABLE marks (id INT PRIMARY KEY)").await.unwrap();

    let standings = std::cell::Cell::new(None);
    let written = db
        .write(async |conn: &mut WriteConn<'_>| {
            let made = diesel::insert_into(marks::table)
                .values(vec![marks::id.eq(1), marks::id.eq(2)])
                .returning(marks::id);
            made.get_exact::<i32>(conn, 2).await?;
            let all = conn.standing();
            let gone = diesel::delete(marks::table.filter(marks::id.eq(3))).returning(marks::id);
            assert_eq!(gone.get_at_most_one::<i32>(conn).await?, None);
            let none = conn.standing();
            let touched = diesel::update(marks::table).set(marks::id.eq(marks::id + 10));
            let past = touched.returning(marks::id).get_one::<i32>(conn).await;
            assert!(matches!(past, Err(Error::RowCount { .. })), "{past:?}");
            standings.set(Some([all, none, conn.standing()]));
            Ok(())
        })
        .await;

    let past = Standing::Miscounted { least: 1, most: 1, found: Found::PastMax };
    assert_eq!(standings.into_inner(), Some([Standing::Alive, Standing::Alive, past]));
    assert!(matches!(written, Err(Error::RowCount { found: Found::PastMax, .. })), "{written:?}");
}

/// The pool is named by the database, then by the user, whose name the server takes for the
/// database, then by the first host or address, and by no part of the URL that is empty.
#[test]
fn a_pool_is_named_by_the_database_the_user_or_the_host() {
    for (url, name) in [
        ("postgres://scaffold@db.internal/samples", "samples"),
        ("postgres://scaffold@db.internal", "scaffold"),
        ("postgres://@db.internal", "db.internal"),
        ("postgres://db.internal,replica.internal", "db.internal"),
        ("host=/run/postgresql", "/run/postgresql"),
        ("hostaddr=127.0.0.1", "127.0.0.1"),
    ] {
        let config = url.parse::<tokio_postgres::Config>().unwrap();
        assert_eq!(crate::pool_name(&config).as_deref(), Some(name), "{url}");
    }
}
