#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use opentelemetry::trace::TracerProvider as _;
use tracing_subscriber::layer::SubscriberExt as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

const NOW: time::OffsetDateTime = time::macros::datetime!(2026-12-23 15:30 UTC);

const TODAY: time::OffsetDateTime = time::macros::datetime!(2026-12-23 00:00 UTC);

const MICROSECOND: time::Duration = time::Duration::microseconds(1);

const MINT: &str = "INSERT INTO mint_quotes (
    quote_sha256, unit, amount, created_at, expires_at, updated_at, request, payment_hash,
    amount_paid, amount_issued, paid_at, issued_at
  ) VALUES (
    sha256(convert_to('mint-' || $1::text, 'UTF8')), 'sat', $2::bigint, $3::timestamptz,
    $3::timestamptz + interval '10 minutes', $3::timestamptz, 'lnbc100n1p0testmelt',
    sha256(convert_to('hash-' || $1::text, 'UTF8')), $2::bigint, $4::bigint, $3::timestamptz,
    CASE WHEN $4::bigint = $2::bigint THEN $3::timestamptz END
  )";

const MELT: &str = "INSERT INTO melt_quotes (
    quote_sha256, unit, amount, fee_reserve, request, payment_hash, created_at, expires_at,
    pending_at, paid_at, fee_paid, preimage, state_version
  ) VALUES (
    sha256(convert_to('melt-' || $1::text, 'UTF8')), 'sat', $2::bigint, 9, 'lnbc100n1p0testmelt',
    sha256(convert_to('paid-' || $1::text, 'UTF8')), $3::timestamptz - interval '2 days',
    $3::timestamptz - interval '1 day', $3::timestamptz - interval '2 days', $3::timestamptz,
    $4::bigint, decode(repeat('aa', 32), 'hex'), 2
  )";

const UNPAID_MELT: &str = "INSERT INTO melt_quotes (
    quote_sha256, unit, amount, fee_reserve, request, payment_hash, created_at, expires_at,
    state_version, payment_unavailable_version
  ) VALUES (
    sha256(convert_to('unpaid-' || $1::text, 'UTF8')), 'sat', 700, 9, 'lnbc100n1p0testmelt',
    sha256(convert_to('owed-' || $1::text, 'UTF8')), $2::timestamptz,
    $2::timestamptz + interval '10 minutes', $3::integer, $4::integer
  )";

const RUN: &str = "INSERT INTO cron_runs (
    key, interval_ms, slot, started_at, deadline, finished_at, outcome, error
  ) VALUES (
    $3::text, 1000, date_trunc('second', $1::timestamptz), $1::timestamptz,
    $1::timestamptz + interval '1 minute', $1::timestamptz, $2::text::cron_outcome,
    CASE WHEN $2::text = 'failure' THEN 'boom' END
  )";

const MESSAGE: &str = "INSERT INTO outbox (
    address, payload, created_at, available_at, kind, concurrency, tries_max, pause_first_ms,
    pause_max_ms, attempts, revivals, dead_at, last_error
  ) VALUES (
    'test-activity', '{}'::jsonb, $1::timestamptz, $1::timestamptz, 'lasting', 'concurrent',
    1, 1000, 1000, CASE WHEN $2::boolean THEN 1 ELSE 0 END, 0,
    CASE WHEN $2::boolean THEN $1::timestamptz END,
    CASE WHEN $2::boolean THEN 'boom' END
  )";

struct Setup {
    database: database_runtime::Database,
    client: tokio_postgres::Client,
    _connection: tokio::task::JoinHandle<Result<(), tokio_postgres::Error>>,
    _test_database: database::testing::TestDatabase,
}

impl Setup {
    async fn new() -> Result<Self, tokio_postgres::Error> {
        let test_database = database::testing::test_database().await;
        let (database, _close) = database_runtime::Database::build_with_clock(
            test_database.database_url(),
            database_runtime::PoolOptions::new(
                "test",
                std::num::NonZeroU16::MIN,
                CONNECTION_WAIT_MAX,
            ),
            std::sync::Arc::new(|| NOW),
            database::Budgeting::WhenScoped,
        );
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await?;
        let connection = tokio::spawn(connection);
        client.batch_execute("SET TIME ZONE 'Pacific/Auckland'").await?;
        Ok(Self { database, client, _connection: connection, _test_database: test_database })
    }

    async fn insert(
        &self,
        sql: &str,
        values: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<u64, tokio_postgres::Error> {
        self.client.execute(sql, values).await
    }

    async fn days(&self) -> Result<Vec<database::queries::activity::Day>, database::Error> {
        self.database
            .pool()
            .read(async |connection| database::queries::activity::days(connection).await)
            .await
    }

    async fn errors(&self) -> Result<(u64, u64, u64), database::Error> {
        let errors = self
            .database
            .pool()
            .read(async |connection| database::queries::activity::errors(connection).await)
            .await?;
        Ok((errors.failed_cron_runs, errors.dead_messages, errors.unavailable_payments))
    }
}

fn wall(at: time::OffsetDateTime) -> std::time::SystemTime {
    at.into()
}

fn totals(day: &database::queries::activity::Day) -> [u64; 5] {
    [day.mints, day.minted_satoshis, day.melts, day.melted_satoshis, day.melt_fees_satoshis]
}

#[tokio::test]
async fn a_mint_with_no_activity_has_thirty_days_of_zeros_that_end_today() {
    let setup = Setup::new().await.unwrap();

    let days = setup.days().await.unwrap();

    assert_eq!(days.len(), 30);
    for (day, before_today) in days.iter().zip((0..30).rev()) {
        assert_eq!(day.start, TODAY - time::Duration::days(before_today));
        assert_eq!(totals(day), [0; 5]);
    }
    assert_eq!(setup.errors().await.unwrap(), (0, 0, 0));
}

#[tokio::test]
async fn each_mint_and_melt_counts_on_the_utc_day_it_was_issued_or_paid() {
    let setup = Setup::new().await.unwrap();
    let first_day = TODAY - time::Duration::days(29);
    let yesterday = TODAY - time::Duration::days(1);
    for (name, amount, issued, at) in [
        ("before the first day", 1_i64, 1_i64, first_day - MICROSECOND),
        ("first instant", 2, 2, first_day),
        ("last of yesterday", 4, 4, TODAY - MICROSECOND),
        ("first of today", 8, 8, TODAY),
        ("now", 16, 16, NOW),
        ("partly issued", 64, 32, NOW),
        ("paid, not issued", 128, 0, NOW),
    ] {
        assert_eq!(setup.insert(MINT, &[&name, &amount, &wall(at), &issued]).await.unwrap(), 1);
    }
    for (name, amount, at, fee) in [
        ("before the first day", 1_i64, first_day - MICROSECOND, 1_i64),
        ("first instant", 10, first_day, 1),
        ("of yesterday", 20, yesterday, 0),
        ("last of yesterday", 40, TODAY - MICROSECOND, 2),
        ("now", 80, NOW, 3),
    ] {
        assert_eq!(setup.insert(MELT, &[&name, &amount, &wall(at), &fee]).await.unwrap(), 1);
    }
    let (version, unavailable) = (0_i32, None::<i32>);
    assert_eq!(
        setup.insert(UNPAID_MELT, &[&"unpaid", &wall(NOW), &version, &unavailable]).await.unwrap(),
        1
    );

    let days = setup.days().await.unwrap();

    let active: Vec<_> = days
        .iter()
        .filter(|day| totals(day) != [0; 5])
        .map(|day| (day.start, totals(day)))
        .collect();
    assert_eq!(
        active,
        [(first_day, [1, 2, 1, 10, 1]), (yesterday, [1, 4, 2, 60, 2]), (TODAY, [2, 24, 1, 80, 3]),]
    );
}

#[tokio::test]
async fn the_errors_are_the_failed_runs_and_payments_of_a_day_and_each_dead_message() {
    let setup = Setup::new().await.unwrap();
    let day_ago = NOW - time::Duration::hours(24);
    let recent = day_ago + MICROSECOND;
    for (key, at, outcome) in [
        ("failed-now", NOW, "failure"),
        ("failed-within-a-day", recent, "failure"),
        ("failed-a-day-ago", day_ago, "failure"),
        ("succeeded", NOW, "success"),
        ("interrupted", NOW, "interrupted"),
        ("abandoned", NOW, "abandoned"),
    ] {
        assert_eq!(setup.insert(RUN, &[&wall(at), &outcome, &key]).await.unwrap(), 1);
    }
    for (at, dead) in [(NOW, true), (NOW - time::Duration::days(90), true), (NOW, false)] {
        assert_eq!(setup.insert(MESSAGE, &[&wall(at), &dead]).await.unwrap(), 1);
    }
    for (name, at, version, unavailable) in [
        ("unavailable", NOW, 2_i32, Some(2_i32)),
        ("unavailable a while ago", recent, 4, Some(4)),
        ("unavailable too long ago", day_ago, 2, Some(2)),
        ("tried again since", NOW, 3, Some(2)),
        ("never tried", NOW, 0, None),
    ] {
        assert_eq!(
            setup.insert(UNPAID_MELT, &[&name, &wall(at), &version, &unavailable]).await.unwrap(),
            1
        );
    }

    assert_eq!(setup.errors().await.unwrap(), (3, 2, 2));
}

#[tokio::test]
async fn a_report_fetches_all_days_and_errors_in_one_statement() {
    let setup = Setup::new().await.unwrap();
    let (amount, issued, fee) = (100_i64, 100_i64, 3_i64);
    assert_eq!(setup.insert(MINT, &[&"mint", &amount, &wall(NOW), &issued]).await.unwrap(), 1);
    assert_eq!(setup.insert(MELT, &[&"melt", &amount, &wall(NOW), &fee]).await.unwrap(), 1);
    assert_eq!(setup.insert(RUN, &[&wall(NOW), &"failure", &"failed"]).await.unwrap(), 1);
    assert_eq!(setup.insert(MESSAGE, &[&wall(NOW), &true]).await.unwrap(), 1);
    let (version, unavailable) = (2_i32, Some(2_i32));
    assert_eq!(
        setup.insert(UNPAID_MELT, &[&"unavail", &wall(NOW), &version, &unavailable]).await.unwrap(),
        1
    );

    let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
    let traces = opentelemetry_sdk::trace::SdkTracerProvider::builder()
        .with_simple_exporter(spans.clone())
        .build();
    let layer = tracing_opentelemetry::layer().with_tracer(traces.tracer("test"));
    let subscriber = tracing_subscriber::registry().with(layer);
    let _subscriber = tracing::subscriber::set_default(subscriber);
    tracing::callsite::rebuild_interest_cache();
    let report = setup
        .database
        .pool()
        .read(async |connection| database::queries::activity::report(connection).await)
        .await
        .unwrap();

    assert_eq!(report.days.len(), 30);
    assert_eq!(totals(report.days.last().unwrap()), [1, 100, 1, 100, 3]);
    assert_eq!(
        (
            report.errors.failed_cron_runs,
            report.errors.dead_messages,
            report.errors.unavailable_payments,
        ),
        (1, 1, 1)
    );
    let finished = spans.get_finished_spans().unwrap();
    let [span] = finished.as_slice() else { panic!("{finished:?}") };
    let statements: Vec<_> = span.events.iter().map(|event| event.name.as_ref()).collect();
    assert_eq!(span.name.as_ref(), "read transaction");
    assert_eq!(statements, ["SELECT"]);
}
