use crate::connection::sealed::Session as _;
use diesel_async::RunQueryDsl as _;
use diesel_async::SimpleAsyncConnection as _;
use opentelemetry::trace::TracerProvider as _;
use tracing_subscriber::layer::SubscriberExt as _;

use crate::Run as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

#[derive(diesel::deserialize::QueryableByName)]
struct Shown {
    #[diesel(sql_type = diesel::sql_types::Text)]
    name: String,
    #[diesel(sql_type = diesel::sql_types::Text)]
    setting: String,
}

async fn show(
    session: &mut impl crate::connection::sealed::Session,
    names: &[&str],
) -> Result<Vec<String>, crate::Error> {
    #[expect(
        clippy::disallowed_methods,
        reason = "`SHOW ALL` is no statement `Run` takes, and its every row is wanted"
    )]
    let shown: Vec<Shown> = match diesel::sql_query("SHOW ALL").load(session.raw()).await {
        Ok(rows) => rows,
        Err(error) => {
            let failure = session.pooled().resolve_error(error).await;
            return Err(session.record_failure(failure).into());
        },
    };

    let settings = names.iter().map(|name| {
        let row = shown.iter().find(|row| row.name == *name);
        row.map_or_else(|| format!("{name} isn't in SHOW ALL"), |row| row.setting.clone())
    });
    Ok(settings.collect())
}

const SESSION_DEFAULT: &str = "read committed";

async fn read_committed_database() -> (crate::testing::TestDatabase, crate::Database) {
    let test_database = crate::testing::test_database().await;

    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(&format!(
            "DO $$ BEGIN
               EXECUTE format('ALTER DATABASE %I SET default_transaction_isolation = %L',
                              current_database(), '{SESSION_DEFAULT}');
             END $$"
        ))
        .await
        .unwrap();

    let wait = crate::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
    let (database, _close) = crate::Database::build_with_budgeting(
        test_database.database_url(),
        crate::PoolOptions::new("test", std::num::NonZeroU16::MIN, wait),
        crate::budget::Budgeting::WhenScoped,
    );
    (test_database, database)
}

const TRANSACTION: [&str; 4] = [
    "transaction_isolation",
    "transaction_read_only",
    "transaction_deferrable",
    "default_transaction_isolation",
];

#[tokio::test]
async fn a_read_is_serializable_and_read_only_whatever_the_default() {
    let (_test_database, database) = read_committed_database().await;

    let shown = database
        .read(async |connection: &mut crate::ReadConnection<'_>| {
            show(connection, &TRANSACTION).await
        })
        .await;

    assert_eq!(shown.unwrap(), ["serializable", "on", "off", SESSION_DEFAULT]);
}

#[tokio::test]
async fn a_write_is_serializable_and_may_write_whatever_the_default() {
    let (_test_database, database) = read_committed_database().await;

    let shown = database
        .write(async |connection: &mut crate::WriteConnection<'_>| {
            show(connection, &TRANSACTION).await
        })
        .await;

    assert_eq!(shown.unwrap(), ["serializable", "off", "off", SESSION_DEFAULT]);
}

#[tokio::test]
async fn every_connection_limits_its_statements_lock_waits_idling_and_transactions() {
    let (_test_database, database) = read_committed_database().await;
    let names = [
        "statement_timeout",
        "lock_timeout",
        "idle_in_transaction_session_timeout",
        "transaction_timeout",
    ];

    let read = database
        .read(async |connection: &mut crate::ReadConnection<'_>| show(connection, &names).await)
        .await;
    let write = database
        .write(async |connection: &mut crate::WriteConnection<'_>| show(connection, &names).await)
        .await;

    assert_eq!(read.unwrap(), ["5s", "2s", "5s", "10s"]);
    assert_eq!(write.unwrap(), ["5s", "2s", "5s", "10s"]);
    assert_eq!(format!("{}s", crate::TRANSACTION_TIMEOUT.as_secs()), "10s");
}

diesel::table! {
    marks (id) {
        id -> Int4,
    }
}

#[tokio::test]
async fn rows_back_read_to_their_end_settle_the_write_and_rows_left_unread_miscount_it() {
    let (test_database, database) = read_committed_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("CREATE TABLE marks (id INT PRIMARY KEY)").await.unwrap();

    let standings = std::cell::Cell::new(None);
    let written = database
        .write(async |connection: &mut crate::WriteConnection<'_>| {
            let made = diesel::insert_into(marks::table)
                .values(vec![marks::id.eq(1), marks::id.eq(2)])
                .returning(marks::id);
            made.get_exact::<i32>(connection, 2).await?;
            let all = connection.standing();
            let gone = diesel::delete(marks::table.filter(marks::id.eq(3))).returning(marks::id);
            assert_eq!(gone.get_at_most_one::<i32>(connection).await?, None);
            let none = connection.standing();
            let touched = diesel::update(marks::table).set(marks::id.eq(marks::id + 10));
            let past = touched.returning(marks::id).get_one::<i32>(connection).await;
            assert!(matches!(past, Err(crate::Error::RowCount { .. })), "{past:?}");
            standings.set(Some([all, none, connection.standing()]));
            Ok(())
        })
        .await;

    let past = crate::connection::sealed::Standing::Miscounted {
        least: 1,
        most: 1,
        found: crate::Found::PastMax,
    };
    assert_eq!(
        standings.into_inner(),
        Some([
            crate::connection::sealed::Standing::Alive,
            crate::connection::sealed::Standing::Alive,
            past
        ])
    );
    assert!(
        matches!(written, Err(crate::Error::RowCount { found: crate::Found::PastMax, .. })),
        "{written:?}"
    );
}

#[tokio::test]
async fn postgres_probe_reports_capacity_recovery_pred_locks_and_privileges() {
    let test_database = crate::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);

    let (sessions, _close) = crate::Sessions::new(test_database.database_url());
    let probe = sessions.probe_postgres().await.unwrap();
    assert!(!probe.in_recovery);
    assert!(probe.usable_connections > 0);
    assert!(probe.max_pred_locks_per_transaction >= 64);
    assert!(probe.missing_write_privileges.is_empty(), "{:?}", probe.missing_write_privileges);
    assert!(probe.missing_write_tables.is_empty(), "{:?}", probe.missing_write_tables);
    assert!(probe.can_create_in_schema);
    assert_eq!(probe.transport, crate::tls::Transport::Unix);

    let db_name: String = client.query_one("SELECT current_database()", &[]).await.unwrap().get(0);
    let role = format!("{db_name}_ro");
    client
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN; \
             GRANT USAGE ON SCHEMA public TO {role}; \
             GRANT SELECT ON ALL TABLES IN SCHEMA public TO {role};"
        ))
        .await
        .unwrap();
    let rest = test_database.url().strip_prefix("postgres://").unwrap();
    let ro_url: crate::Url = match rest.split_once('@') {
        Some((_, after)) => format!("postgres://{role}@{after}"),
        None => format!("postgres://{role}@{rest}"),
    }
    .parse()
    .unwrap();
    let (ro_sessions, _ro_close) = crate::Sessions::new(&ro_url);
    let ro_probe = ro_sessions.probe_postgres().await.unwrap();
    assert!(ro_probe.missing_write_tables.is_empty(), "{:?}", ro_probe.missing_write_tables);
    assert!(!ro_probe.can_create_in_schema);
    let mut missing = ro_probe.missing_write_privileges;
    missing.sort_unstable();
    let mut required: Vec<String> = crate::lock::core_write_pairs()
        .map(|(table, privilege)| format!("{table} ({privilege})"))
        .collect();
    required.sort_unstable();
    assert_eq!(missing, required);

    for (table, privilege) in crate::lock::core_write_pairs() {
        client.batch_execute(&format!("GRANT {privilege} ON {table} TO {role}")).await.unwrap();
    }
    let granted = ro_sessions.probe_postgres().await.unwrap();
    assert_eq!(granted.missing_write_privileges, Vec::<String>::new());
    assert!(granted.missing_write_tables.is_empty(), "{:?}", granted.missing_write_tables);
    assert!(!granted.can_create_in_schema);

    client
        .batch_execute(&format!(
            "REVOKE ALL PRIVILEGES ON ALL TABLES IN SCHEMA public FROM {role}; \
             REVOKE USAGE ON SCHEMA public FROM {role}; \
             DROP ROLE {role};"
        ))
        .await
        .unwrap();
}

#[tokio::test]
async fn postgres_probe_reports_missing_tables_and_schema_create_on_unmigrated_database() {
    let test_database = crate::testing::empty_test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);

    let expected_tables: Vec<String> =
        crate::lock::CORE_WRITES.iter().map(|entry| entry.table.to_owned()).collect();

    let (sessions, _close) = crate::Sessions::new(test_database.database_url());
    let probe = sessions.probe_postgres().await.unwrap();
    assert!(probe.missing_write_privileges.is_empty(), "{:?}", probe.missing_write_privileges);
    assert_eq!(probe.missing_write_tables, expected_tables);
    assert!(probe.can_create_in_schema);

    let db_name: String = client.query_one("SELECT current_database()", &[]).await.unwrap().get(0);
    let role = format!("{db_name}_ro");
    client
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN; \
             GRANT USAGE ON SCHEMA public TO {role};"
        ))
        .await
        .unwrap();
    let rest = test_database.url().strip_prefix("postgres://").unwrap();
    let ro_url: crate::Url = match rest.split_once('@') {
        Some((_, after)) => format!("postgres://{role}@{after}"),
        None => format!("postgres://{role}@{rest}"),
    }
    .parse()
    .unwrap();
    let (ro_sessions, _ro_close) = crate::Sessions::new(&ro_url);
    let ro_probe = ro_sessions.probe_postgres().await.unwrap();
    assert!(
        ro_probe.missing_write_privileges.is_empty(),
        "{:?}",
        ro_probe.missing_write_privileges,
    );
    assert_eq!(ro_probe.missing_write_tables, expected_tables);
    assert!(!ro_probe.can_create_in_schema);

    client
        .batch_execute(&format!(
            "REVOKE USAGE ON SCHEMA public FROM {role}; \
             DROP ROLE {role};"
        ))
        .await
        .unwrap();
}

#[tokio::test]
async fn core_writes_covers_every_migrated_table() {
    let test_database = crate::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);

    let rows = client
        .query(
            "SELECT tablename \
             FROM pg_tables \
             WHERE schemaname = current_schema() \
             ORDER BY tablename",
            &[],
        )
        .await
        .unwrap();
    let row_count = rows.len();
    let mut migrated: std::collections::BTreeSet<String> =
        rows.into_iter().map(|row| row.get::<_, String>(0)).collect();
    assert_eq!(migrated.len(), row_count);
    assert!(
        migrated.remove(crate::lock::MIGRATIONS_TABLE),
        "expected migrations table {} in current_schema()",
        crate::lock::MIGRATIONS_TABLE,
    );
    assert_ne!(migrated.len(), 0);

    for pair in crate::lock::CORE_WRITES.windows(2) {
        assert!(
            pair[0].table < pair[1].table,
            "CORE_WRITES must be strictly sorted without duplicates: {} >= {}",
            pair[0].table,
            pair[1].table,
        );
    }
    let covered: std::collections::BTreeSet<String> =
        crate::lock::CORE_WRITES.iter().map(|entry| entry.table.to_owned()).collect();
    assert_eq!(covered.len(), crate::lock::CORE_WRITES.len());

    let missing: Vec<&str> = migrated.difference(&covered).map(String::as_str).collect();
    let unexpected: Vec<&str> = covered.difference(&migrated).map(String::as_str).collect();
    assert_eq!(
        migrated, covered,
        "schema drift detected: missing={missing:?}, unexpected={unexpected:?}",
    );
}

#[diesel::expression::functions::declare_sql_function]
extern "SQL" {
    fn pg_backend_pid() -> diesel::sql_types::Integer;

    fn parse_int(value: diesel::sql_types::Text) -> diesel::sql_types::Integer;
}

#[tokio::test]
async fn idle_in_transaction_timeout_at_commit_is_query_not_commit_unknown() {
    let (test_database, database) = read_committed_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("CREATE TABLE marks (id INT PRIMARY KEY)").await.unwrap();

    let attempts = std::sync::atomic::AtomicU8::new(0);
    let killed_pid = std::sync::atomic::AtomicI32::new(0);
    let written = database
        .write(async |connection: &mut crate::WriteConnection<'_>| {
            attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let pid: i32 = diesel::select(pg_backend_pid()).load_one(connection).await?;
            killed_pid.store(pid, std::sync::atomic::Ordering::SeqCst);
            diesel::insert_into(marks::table)
                .values(marks::id.eq(1))
                .execute_one(connection)
                .await?;
            connection
                .raw()
                .batch_execute("SET LOCAL idle_in_transaction_session_timeout = '50ms'")
                .await
                .map_err(crate::Error::Query)?;
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            Ok(())
        })
        .await;

    let Err(crate::Error::Query(diesel::result::Error::DatabaseError(
        diesel::result::DatabaseErrorKind::Unknown,
        info,
    ))) = written
    else {
        panic!("expected Error::Query(DatabaseError(Unknown, ..)), got {written:?}");
    };
    assert_eq!(info.message(), crate::error::IDLE_IN_TRANSACTION_TIMEOUT_MESSAGE);
    assert_eq!(attempts.into_inner(), 1);

    let count: i64 = client.query_one("SELECT COUNT(*) FROM marks", &[]).await.unwrap().get(0);
    assert_eq!(count, 0);

    let next_pid: i32 = database
        .read(async |connection: &mut crate::ReadConnection<'_>| {
            diesel::select(pg_backend_pid()).load_one(connection).await
        })
        .await
        .unwrap();
    assert_ne!(next_pid, killed_pid.into_inner());
}

#[tokio::test]
async fn idle_in_transaction_timeout_before_statement_is_classified_and_spoofing_stays_unknown() {
    let metrics = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
    let meters = opentelemetry_sdk::metrics::SdkMeterProvider::builder()
        .with_reader(opentelemetry_sdk::metrics::PeriodicReader::builder(metrics.clone()).build())
        .build();
    opentelemetry::global::set_meter_provider(meters.clone());
    let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
    let traces = opentelemetry_sdk::trace::SdkTracerProvider::builder()
        .with_simple_exporter(spans.clone())
        .build();
    let layer = tracing_opentelemetry::layer().with_tracer(traces.tracer("test"));
    let subscriber = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));

    let (test_database, database) = read_committed_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(
            "CREATE TABLE marks (id INT PRIMARY KEY); \
             CREATE FUNCTION parse_int(value TEXT) RETURNS INT LANGUAGE sql \
               AS 'SELECT value::int';",
        )
        .await
        .unwrap();

    let timed_out = database
        .read(async |connection: &mut crate::ReadConnection<'_>| {
            connection
                .raw()
                .batch_execute("SET LOCAL idle_in_transaction_session_timeout = '50ms'")
                .await
                .map_err(crate::Error::Query)?;
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            marks::table.select(marks::id).load_at_most_one::<i32>(connection).await
        })
        .await;
    let Err(crate::Error::Query(diesel::result::Error::DatabaseError(
        diesel::result::DatabaseErrorKind::Unknown,
        info,
    ))) = timed_out
    else {
        panic!("expected idle-in-transaction Query error, got {timed_out:?}");
    };
    assert_eq!(info.message(), crate::error::IDLE_IN_TRANSACTION_TIMEOUT_MESSAGE);

    let spoofed = database
        .read(async |connection: &mut crate::ReadConnection<'_>| {
            diesel::select(parse_int("idle-in-transaction timeout"))
                .load_one::<i32>(connection)
                .await
        })
        .await;
    let Err(crate::Error::Query(diesel::result::Error::DatabaseError(
        diesel::result::DatabaseErrorKind::Unknown,
        info,
    ))) = spoofed
    else {
        panic!("expected 22P02 Query error, got {spoofed:?}");
    };
    assert!(info.message().contains("idle-in-transaction timeout"), "{}", info.message());

    let event_errors: Vec<Option<String>> = spans
        .get_finished_spans()
        .unwrap()
        .iter()
        .flat_map(|span| span.events.iter())
        .map(|event| {
            event
                .attributes
                .iter()
                .find(|attribute| attribute.key.as_str() == "error.type")
                .map(|attribute| attribute.value.to_string())
        })
        .collect();
    assert_eq!(
        event_errors,
        vec![Some("idle_in_transaction_timeout".to_owned()), Some("unknown".to_owned())]
    );

    meters.force_flush().unwrap();
    let exported = metrics.get_finished_metrics().unwrap();
    let last = exported.last().unwrap();
    let mut point_errors: Vec<Option<String>> = last
        .scope_metrics()
        .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
        .filter(|metric| metric.name() == "db.client.operation.duration")
        .flat_map(|metric| match metric.data() {
            opentelemetry_sdk::metrics::data::AggregatedMetrics::F64(
                opentelemetry_sdk::metrics::data::MetricData::Histogram(histogram),
            ) => histogram
                .data_points()
                .map(|point| {
                    point
                        .attributes()
                        .find(|attribute| attribute.key.as_str() == "error.type")
                        .map(|attribute| attribute.value.to_string())
                })
                .collect::<Vec<_>>(),
            other => panic!("unexpected metric data: {other:?}"),
        })
        .collect();
    point_errors.sort();
    assert_eq!(
        point_errors,
        vec![Some("idle_in_transaction_timeout".to_owned()), Some("unknown".to_owned())]
    );
    drop(subscriber);
}

#[tokio::test]
async fn admin_termination_while_idle_still_returns_commit_unknown() {
    let (test_database, database) = read_committed_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);

    let written = database
        .write(async |connection: &mut crate::WriteConnection<'_>| {
            let pid: i32 = diesel::select(pg_backend_pid()).load_one(connection).await?;
            let ended =
                client.query_one("SELECT pg_terminate_backend($1, 10000)", &[&pid]).await.unwrap();
            assert!(ended.get::<_, bool>(0), "{pid} didn't end");
            Ok(())
        })
        .await;

    assert!(matches!(written, Err(crate::Error::CommitUnknown(_))), "{written:?}");
}
