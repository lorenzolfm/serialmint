//! What each statement records, on the real cluster that `dev test` starts: an event on its
//! attempt's span, named by its kind, and a point of `db.client.operation.duration`, each by the
//! line that called its method of `Run`, which here is a line of this file. The failures are the
//! server's own, as in `transactions.rs`.

use std::{
    io,
    num::{NonZeroU16, NonZeroUsize},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

use database::{Database, Error, WaitTimeout, prelude::*, testing::TestDatabase};
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use opentelemetry::{KeyValue, Value, trace::TracerProvider as _};
use opentelemetry_sdk::{
    error::OTelSdkError,
    metrics::{
        InMemoryMetricExporter, PeriodicReader, SdkMeterProvider,
        data::{AggregatedMetrics, HistogramDataPoint, MetricData, ScopeMetrics},
    },
    trace::{InMemorySpanExporter, SdkTracerProvider, SpanData},
};
use tokio_postgres::NoTls;
use tracing_subscriber::{fmt::MakeWriter, layer::SubscriberExt as _};

diesel::table! {
    items (id) {
        id -> Int4,
    }
}

#[declare_sql_function]
extern "SQL" {
    /// Fails with `sqlstate`, which the server gives as it would any other error of that kind.
    fn fail_with(sqlstate: diesel::sql_types::Text) -> diesel::sql_types::Integer;

    /// 1, after `seconds` asleep.
    fn slow_one(seconds: diesel::sql_types::Double) -> diesel::sql_types::Integer;
}

/// Where each statement's call site is, as `file!()` gives it, which is what the event carries.
const THIS_FILE: &str = file!();

/// What every statement's event carries, and no more: where it was called and how long it took.
const EVENT_KEYS: [&str; 4] =
    ["code.file.path", "code.line.number", "code.column.number", "db.client.operation.duration"];

const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

/// A database of this test's own, with `items` and the two functions, and a pool of one connection.
async fn setup() -> Result<(TestDatabase, Database), Box<dyn std::error::Error>> {
    let test_database = database::testing::test_database().await;
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await?;
    tokio::spawn(connection);
    client
        .batch_execute(
            "CREATE TABLE items (id INT PRIMARY KEY);

             CREATE FUNCTION fail_with(sqlstate TEXT) RETURNS INT LANGUAGE plpgsql AS $body$
             BEGIN
               RAISE EXCEPTION 'failed on purpose' USING ERRCODE = sqlstate;
             END $body$;

             CREATE FUNCTION slow_one(seconds DOUBLE PRECISION) RETURNS INT LANGUAGE sql
               AS 'SELECT 1 FROM pg_sleep(seconds)';",
        )
        .await?;
    let database = Database::build(test_database.url(), NonZeroUsize::MIN, CONNECTION_WAIT_MAX)?;
    Ok((test_database, database))
}

/// What the test's spans and metrics are exported to, in memory: the spans of this thread, which
/// is the test's runtime's one, and the metrics of the process, which runs this test alone.
struct Recorded {
    spans: InMemorySpanExporter,
    metrics: InMemoryMetricExporter,
    meters: SdkMeterProvider,
    _subscriber: tracing::subscriber::DefaultGuard,
}

impl Recorded {
    fn start() -> Self {
        let metrics = InMemoryMetricExporter::default();
        let meters = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(metrics.clone()).build())
            .build();
        opentelemetry::global::set_meter_provider(meters.clone());
        let spans = InMemorySpanExporter::default();
        let traces = SdkTracerProvider::builder().with_simple_exporter(spans.clone()).build();
        let layer = tracing_opentelemetry::layer().with_tracer(traces.tracer("test"));
        let subscriber = tracing_subscriber::registry().with(layer);
        Self { spans, metrics, meters, _subscriber: tracing::subscriber::set_default(subscriber) }
    }

    /// Each attempt's span, in the order they ended, as its name and its events, each as its name
    /// and its attributes.
    fn attempts(&self) -> Result<Vec<(String, Vec<Event>)>, OTelSdkError> {
        let spans = self.spans.get_finished_spans()?;
        Ok(spans.iter().map(|span: &SpanData| (span.name.to_string(), events(span))).collect())
    }

    /// The data points of `db.client.operation.duration`, in seconds, as its last export holds
    /// them, or why there are none.
    fn durations(&self) -> Result<Vec<HistogramDataPoint<f64>>, Box<dyn std::error::Error>> {
        self.meters.force_flush()?;
        let exported = self.metrics.get_finished_metrics()?;
        let last = exported.last().ok_or("no export")?;
        let mut metrics = last.scope_metrics().flat_map(ScopeMetrics::metrics);
        let metric = metrics.find(|metric| metric.name() == "db.client.operation.duration");
        let metric = metric.ok_or("no db.client.operation.duration")?;
        if metric.unit() != "s" {
            return Err(format!("in {}", metric.unit()).into());
        }
        let AggregatedMetrics::F64(MetricData::Histogram(histogram)) = metric.data() else {
            return Err(format!("{:?}", metric.data()).into());
        };
        Ok(histogram.data_points().cloned().collect())
    }
}

/// An event as its name and its attributes.
#[derive(Debug)]
struct Event {
    name: String,
    attributes: Vec<KeyValue>,
}

impl Event {
    fn get(&self, key: &str) -> Option<&Value> {
        let found = self.attributes.iter().find(|key_value| key_value.key.as_str() == key);
        found.map(|key_value| &key_value.value)
    }

    fn text(&self, key: &str) -> Option<String> {
        self.get(key).map(Value::to_string)
    }

    fn integer(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Value::I64(integer) => Some(*integer),
            _ => None,
        }
    }

    fn keys(&self) -> Vec<&str> {
        self.attributes.iter().map(|key_value| key_value.key.as_str()).collect()
    }

    fn seconds(&self) -> Option<f64> {
        match self.get("db.client.operation.duration")? {
            Value::F64(seconds) => Some(*seconds),
            _ => None,
        }
    }

    /// Its kind, and the file and the line it was called from.
    fn site(&self) -> (&str, Option<String>, Option<i64>) {
        (self.name.as_str(), self.text("code.file.path"), self.integer("code.line.number"))
    }
}

fn events(span: &SpanData) -> Vec<Event> {
    let events = span.events.iter();
    let events = events.map(|event| Event {
        name: event.name.clone().into_owned(),
        attributes: event.attributes.clone(),
    });
    events.collect()
}

/// The value of `key` of a data point, as text.
fn point_attribute(point: &HistogramDataPoint<f64>, key: &str) -> Option<String> {
    point
        .attributes()
        .find(|key_value| key_value.key.as_str() == key)
        .map(|key_value| key_value.value.to_string())
}

/// Each method of each family, each on a line of its own, which `line!()` on the same line names:
/// an insert through `execute_*`, a select through `load_*`, plain and boxed, an update through
/// `get_*`, a delete, and a read's page of a boxed select. Each is an event on its own attempt's
/// span, and nothing else is, with its kind, its call site and its duration, and no other
/// attribute.
#[tokio::test]
async fn each_statement_is_an_event_on_its_attempt_by_its_kind_and_the_line_that_called_it() {
    let recorded = Recorded::start();
    let (_test_database, database) = setup().await.unwrap();

    let lines = Arc::new(Mutex::new(Vec::new()));
    let written = Arc::clone(&lines);
    database
        .write(async move |connection| {
            let insert = diesel::insert_into(items::table).values(items::id.eq(1));
            let (inserted, insert_line) = (insert.execute_one(connection), line!());
            inserted.await?;
            let select = items::table.select(items::id).for_update();
            let (selected, select_line) = (select.load_one::<i32>(connection), line!());
            selected.await?;
            let boxed = items::table.select(items::id).into_boxed();
            let (found, boxed_line) = (boxed.load_at_most_one::<i32>(connection), line!());
            found.await?;
            let update = diesel::update(items::table).set(items::id.eq(2)).returning(items::id);
            let (updated, update_line) = (update.get_one::<i32>(connection), line!());
            updated.await?;
            let delete = diesel::delete(items::table);
            let (deleted, delete_line) = (delete.execute_any(connection), line!());
            deleted.await?;
            let sites = [("INSERT", insert_line), ("SELECT", select_line), ("SELECT", boxed_line)];
            let sites = sites.into_iter().chain([("UPDATE", update_line), ("DELETE", delete_line)]);
            written.lock().unwrap().extend(sites);
            Ok(())
        })
        .await
        .unwrap();
    let read = Arc::clone(&lines);
    database
        .read(async move |connection| {
            let page = items::table.select(items::id).order(items::id).into_boxed();
            let (paged, page_line) = (page.load_page::<i32>(connection, NonZeroU16::MIN), line!());
            paged.await?;
            read.lock().unwrap().push(("SELECT", page_line));
            Ok(())
        })
        .await
        .unwrap();

    let expected: Vec<_> = lines
        .lock()
        .unwrap()
        .iter()
        .map(|(kind, line)| (*kind, Some(THIS_FILE.to_owned()), Some(i64::from(*line))))
        .collect();
    let attempts = recorded.attempts().unwrap();
    let names: Vec<_> = attempts.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["write transaction", "read transaction"]);
    let sites: Vec<Vec<_>> =
        attempts.iter().map(|(_, events)| events.iter().map(Event::site).collect()).collect();
    assert_eq!(sites, [expected[..5].to_vec(), expected[5..].to_vec()]);
    for event in attempts.iter().flat_map(|(_, events)| events) {
        assert_eq!(event.keys(), EVENT_KEYS, "{event:?}");
        assert!(event.integer("code.column.number").is_some_and(|column| column > 0), "{event:?}");
        assert!(event.seconds().is_some_and(|seconds| seconds >= 0.0), "{event:?}");
    }
}

/// From the sending to the answer: a statement that the server holds for a while reads as long as
/// that, and one sent after the closure waited a while reads as only itself. Each point of the
/// histogram is the same time.
#[tokio::test]
async fn a_statement_lasts_from_its_sending_to_its_answer() {
    const ASLEEP: f64 = 0.3;
    let recorded = Recorded::start();
    let (_test_database, database) = setup().await.unwrap();

    database
        .read(async |connection| {
            diesel::select(slow_one(ASLEEP)).load_one::<i32>(connection).await?;
            tokio::time::sleep(Duration::from_secs_f64(ASLEEP)).await;
            diesel::select(slow_one(0.0)).load_one::<i32>(connection).await
        })
        .await
        .unwrap();

    let attempts = recorded.attempts().unwrap();
    let [(_, events)] = attempts.as_slice() else { panic!("{attempts:?}") };
    let seconds: Vec<_> = events.iter().map(|event| event.seconds().unwrap()).collect();
    let [slow, fast] = seconds.as_slice() else { panic!("{events:?}") };
    // Under the statement timeout of 5 s, which would have failed it.
    assert!((ASLEEP..5.0).contains(slow), "{seconds:?}");
    assert!(*fast < ASLEEP, "{seconds:?}");

    let points = recorded.durations().unwrap();
    let mut sums: Vec<_> = points.iter().map(HistogramDataPoint::sum).collect();
    sums.sort_by(f64::total_cmp);
    let mut expected = seconds.clone();
    expected.sort_by(f64::total_cmp);
    assert_eq!(sums, expected);
}

/// One insert's call site, to make a point for it from more than one transaction.
async fn insert(connection: &mut database::WriteConnection<'_>, id: i32) -> Result<(), Error> {
    diesel::insert_into(items::table).values(items::id.eq(id)).execute_one(connection).await
}

/// A statement that the server refuses says so by its kind, on its event and on its point: a key
/// that is taken, through `execute_*` and through `get_*`, and a read that the server can't
/// serialize, whose every attempt's statement is on that attempt's span.
#[tokio::test]
async fn a_refused_statement_says_how_on_its_event_and_its_point() {
    let recorded = Recorded::start();
    let (_test_database, database) = setup().await.unwrap();

    database.write(async |connection| insert(connection, 1).await).await.unwrap();
    let taken = database.write(async |connection| insert(connection, 1).await).await;
    assert!(matches!(taken, Err(Error::Query(_))), "{taken:?}");
    let returned = database
        .write(async |connection| {
            let insert = diesel::insert_into(items::table).values(items::id.eq(1));
            insert.returning(items::id).get_one::<i32>(connection).await
        })
        .await;
    assert!(matches!(returned, Err(Error::Query(_))), "{returned:?}");
    let attempts = AtomicU8::new(0);
    let read = database
        .read(async |connection| {
            attempts.fetch_add(1, Ordering::SeqCst);
            diesel::select(fail_with("40001")).load_one::<i32>(connection).await
        })
        .await;
    assert!(read.as_ref().is_err_and(Error::is_serialization_failure), "{read:?}");
    assert_eq!(attempts.into_inner(), database::ATTEMPTS_MAX);

    let failure = |(name, events): &(String, Vec<Event>)| {
        let failures = events.iter().map(|event| (event.name.clone(), event.text("error.type")));
        (name.clone(), failures.collect::<Vec<_>>())
    };
    let spans: Vec<_> = recorded.attempts().unwrap().iter().map(failure).collect();
    let insert = |failure: Option<&str>| {
        let events = vec![("INSERT".to_owned(), failure.map(str::to_owned))];
        ("write transaction".to_owned(), events)
    };
    let refused_read = (
        "read transaction".to_owned(),
        vec![("SELECT".to_owned(), Some("serialization_failure".to_owned()))],
    );
    let mut expected = vec![insert(None), insert(Some("unique_violation"))];
    expected.push(insert(Some("unique_violation")));
    expected.extend(std::iter::repeat_n(refused_read, usize::from(database::ATTEMPTS_MAX)));
    assert_eq!(spans, expected);

    // By kind, call site and outcome: the helper's insert, which succeeded once and was refused
    // once, the insert that returns, which is below it, and the read, three times.
    let mut points: Vec<_> = recorded
        .durations()
        .unwrap()
        .iter()
        .map(|point| {
            let failure = point_attribute(point, "error.type");
            let mut keys: Vec<_> =
                point.attributes().map(|key_value| key_value.key.as_str()).collect();
            keys.sort_unstable();
            let mut expected = vec![
                "code.column.number",
                "code.file.path",
                "code.line.number",
                "db.operation.name",
                "db.system.name",
            ];
            expected.extend(failure.is_some().then_some("error.type"));
            assert_eq!(keys, expected);
            assert_eq!(point_attribute(point, "db.system.name").as_deref(), Some("postgresql"));
            assert_eq!(point_attribute(point, "code.file.path").as_deref(), Some(THIS_FILE));
            let operation = point_attribute(point, "db.operation.name").unwrap();
            let line: u32 = point_attribute(point, "code.line.number").unwrap().parse().unwrap();
            (operation, line, failure, point.count())
        })
        .collect();
    points.sort();
    let outcomes: Vec<_> = points
        .iter()
        .map(|(operation, _, failure, count)| (operation.as_str(), failure.as_deref(), *count))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("INSERT", None, 1),
            ("INSERT", Some("unique_violation"), 1),
            ("INSERT", Some("unique_violation"), 1),
            ("SELECT", Some("serialization_failure"), 3),
        ]
    );
    let lines: Vec<_> = points.iter().map(|(_, line, ..)| *line).collect();
    assert_eq!(lines[0], lines[1], "{points:?}");
    assert!(lines[1] < lines[2], "{points:?}");
}

/// A statement that the server refused only as the transaction was aborted before it says so, and
/// not `unknown`, as diesel names its 25P02, on its event and its point, where the closure gets the
/// first refusal's kind: here a select after an insert whose key was taken, which the closure went
/// on from.
#[tokio::test]
async fn a_statement_after_a_refusal_says_the_transaction_was_aborted() {
    let recorded = Recorded::start();
    let (_test_database, database) = setup().await.unwrap();

    database.write(async |connection| insert(connection, 1).await).await.unwrap();
    let written = database
        .write(async |connection| {
            let taken = insert(connection, 1).await;
            assert!(matches!(taken, Err(Error::Query(_))), "{taken:?}");
            let read = items::table.select(items::id).load_one::<i32>(connection).await;
            let aborted = matches!(read, Err(Error::Aborted(DatabaseErrorKind::UniqueViolation)));
            assert!(aborted, "{read:?}");
            Ok(())
        })
        .await;
    let aborted = matches!(written, Err(Error::Aborted(DatabaseErrorKind::UniqueViolation)));
    assert!(aborted, "{written:?}");

    let attempts = recorded.attempts().unwrap();
    let failures: Vec<Vec<_>> = attempts
        .iter()
        .map(|(_, events)| {
            events.iter().map(|event| (event.name.as_str(), event.text("error.type"))).collect()
        })
        .collect();
    let failed = |kind: &str| Some(kind.to_owned());
    let expected = [
        vec![("INSERT", None)],
        vec![
            ("INSERT", failed("unique_violation")),
            ("SELECT", failed("in_failed_sql_transaction")),
        ],
    ];
    assert_eq!(failures, expected);

    let mut points: Vec<_> = recorded
        .durations()
        .unwrap()
        .iter()
        .map(|point| {
            let operation = point_attribute(point, "db.operation.name").unwrap();
            (operation, point_attribute(point, "error.type"), point.count())
        })
        .collect();
    points.sort();
    let expected = [
        ("INSERT".to_owned(), None, 1),
        ("INSERT".to_owned(), failed("unique_violation"), 1),
        ("SELECT".to_owned(), failed("in_failed_sql_transaction"), 1),
    ];
    assert_eq!(points, expected);
}

/// A row that doesn't decode fails its statement, which says so, through `load_*` and through
/// `get_*`, whose rows the server sent in full. Here a NULL, which an `i32` can't hold.
#[tokio::test]
async fn a_row_that_does_not_decode_fails_its_statement() {
    let recorded = Recorded::start();
    let (_test_database, database) = setup().await.unwrap();
    #[expect(clippy::disallowed_methods, reason = "a NULL typed as what can't hold one")]
    let null = || diesel::dsl::sql::<diesel::sql_types::Integer>("NULL");

    let read = database
        .read(async |connection| diesel::select(null()).load_one::<i32>(connection).await)
        .await;
    assert!(matches!(read, Err(Error::Query(DieselError::DeserializationError(_)))), "{read:?}");
    let written = database
        .write(async |connection| {
            let insert = diesel::insert_into(items::table).values(items::id.eq(1));
            insert.returning(null()).get_one::<i32>(connection).await
        })
        .await;
    let undecoded = matches!(written, Err(Error::Query(DieselError::DeserializationError(_))));
    assert!(undecoded, "{written:?}");

    let attempts = recorded.attempts().unwrap();
    let failures: Vec<Vec<_>> = attempts
        .iter()
        .map(|(_, events)| {
            events.iter().map(|event| (event.name.as_str(), event.text("error.type"))).collect()
        })
        .collect();
    let deserialization = Some("deserialization".to_owned());
    assert_eq!(failures, [[("SELECT", deserialization.clone())], [("INSERT", deserialization)]]);
}

/// A statement that came to a number of rows outside what its method takes says `row_count`, on
/// its event and on its point, as the closure gets `Error::RowCount` for it: a select that finds
/// none through `load_one`, one that finds two through `load_at_most_one`, a delete that touches
/// none through `execute_one`, and an update that gives back two through `get_one`. Each was
/// answered, so each is timed as any other.
#[tokio::test]
async fn a_statement_outside_its_count_says_row_count_on_its_event_and_its_point() {
    let recorded = Recorded::start();
    let (_test_database, database) = setup().await.unwrap();

    database
        .write(async |connection| {
            let insert = diesel::insert_into(items::table);
            insert.values(vec![items::id.eq(1), items::id.eq(2)]).execute_exact(connection, 2).await
        })
        .await
        .unwrap();
    let none = database
        .read(async |connection| {
            let find = items::table.select(items::id).filter(items::id.eq(3));
            find.load_one::<i32>(connection).await
        })
        .await;
    assert!(matches!(none, Err(Error::RowCount { .. })), "{none:?}");
    let two = database
        .read(async |connection| {
            items::table.select(items::id).load_at_most_one::<i32>(connection).await
        })
        .await;
    assert!(matches!(two, Err(Error::RowCount { .. })), "{two:?}");
    let deleted = database
        .write(async |connection| {
            diesel::delete(items::table.filter(items::id.eq(3))).execute_one(connection).await
        })
        .await;
    assert!(matches!(deleted, Err(Error::RowCount { .. })), "{deleted:?}");
    let updated = database
        .write(async |connection| {
            let update = diesel::update(items::table).set(items::id.eq(items::id + 10));
            update.returning(items::id).get_one::<i32>(connection).await
        })
        .await;
    assert!(matches!(updated, Err(Error::RowCount { .. })), "{updated:?}");

    let attempts = recorded.attempts().unwrap();
    let spans: Vec<_> = attempts
        .iter()
        .map(|(name, events)| {
            let failures =
                events.iter().map(|event| (event.name.as_str(), event.text("error.type")));
            (name.as_str(), failures.collect::<Vec<_>>())
        })
        .collect();
    let row_count = || Some("row_count".to_owned());
    let expected = [
        ("write transaction", vec![("INSERT", None)]),
        ("read transaction", vec![("SELECT", row_count())]),
        ("read transaction", vec![("SELECT", row_count())]),
        ("write transaction", vec![("DELETE", row_count())]),
        ("write transaction", vec![("UPDATE", row_count())]),
    ];
    assert_eq!(spans, expected);
    for event in attempts.iter().flat_map(|(_, events)| events) {
        assert!(event.seconds().is_some_and(|seconds| seconds >= 0.0), "{event:?}");
    }

    // A series for each call site, the two selects' apart.
    let mut points: Vec<_> = recorded
        .durations()
        .unwrap()
        .iter()
        .map(|point| {
            let operation = point_attribute(point, "db.operation.name").unwrap();
            (operation, point_attribute(point, "error.type"), point.count())
        })
        .collect();
    points.sort();
    let expected = [
        ("DELETE".to_owned(), row_count(), 1),
        ("INSERT".to_owned(), None, 1),
        ("SELECT".to_owned(), row_count(), 1),
        ("SELECT".to_owned(), row_count(), 1),
        ("UPDATE".to_owned(), row_count(), 1),
    ];
    assert_eq!(points, expected);
}

/// Lines that a subscriber wrote, to read them back.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl MakeWriter<'_> for Lines {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

/// With no OpenTelemetry layer and no meter provider, as with no endpoint, a statement records
/// nothing, and a subscriber that writes every event, at `trace`, writes none for it, a refused one
/// included.
#[tokio::test]
async fn with_no_provider_a_statement_records_nothing() {
    let lines = Lines::default();
    let writer = tracing_subscriber::fmt().with_writer(lines.clone());
    let subscriber = writer.with_max_level(tracing::Level::TRACE).finish();
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let (_test_database, database) = setup().await.unwrap();

    database.write(async |connection| insert(connection, 1).await).await.unwrap();
    let taken = database.write(async |connection| insert(connection, 1).await).await;
    assert!(matches!(taken, Err(Error::Query(_))), "{taken:?}");
    let found = database
        .read(async |connection| items::table.select(items::id).load_one::<i32>(connection).await);
    assert_eq!(found.await.unwrap(), 1);

    // The one line is the API's own, that it has no provider, which the pool's meter is made from.
    let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<_> = text.lines().collect();
    let [noop] = lines.as_slice() else { panic!("{text}") };
    assert!(
        noop.contains(" DEBUG opentelemetry: name=\"NoopMeterProvider.MeterCreation\""),
        "{noop}"
    );
}
