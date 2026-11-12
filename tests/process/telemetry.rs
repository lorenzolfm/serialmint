//! What the binary exports over OTLP, to a [`Collector`] of each test's own, and what it writes to
//! stdout, from its boot to its exit at SIGTERM.

use std::{collections::BTreeSet, time::Duration};

use database::lock::{self, Lock};
use opentelemetry_proto::tonic::{
    common::v1::KeyValue,
    metrics::v1::{AggregationTemporality, Metric, metric::Data},
    resource::v1::Resource,
    trace::v1::{Span, span::SpanKind},
};
use tokio::{
    net::TcpListener,
    time::{sleep, timeout},
};
use tokio_postgres::NoTls;
use tonic::{Code, metadata::MetadataValue, transport::Channel};
use tonic_health::pb::{
    HealthCheckRequest, health_check_response::ServingStatus, health_client::HealthClient,
};

use super::{
    BLIND_INDEX, REGULAR, SENSITIVE, WAIT_MAX,
    booted::{Booted, SAMPLE_NOTE, SAMPLE_SECRET, VERSION, rest, sample_json},
    collector::{self, Collector},
    hold,
    proto::{CreateSampleRequest, GetSampleRequest, samples_service_client::SamplesServiceClient},
};

/// The buckets that both request durations have, as the conventions advise.
const DURATION_BUCKETS: [f64; 14] =
    [0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0];

/// The buckets of a statement's duration, as the conventions advise.
const OPERATION_BUCKETS: [f64; 9] = [0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1.0, 5.0, 10.0];

/// Where the samples' queries are, as each statement's call site names the file.
const SAMPLES_QUERIES: &str = "database/src/queries/samples.rs";

/// Where the queries of the crons' runs are.
const CRON_RUNS_QUERIES: &str = "database/src/queries/cron_runs.rs";

/// Where the outbox's queries are.
const OUTBOX_QUERIES: &str = "database/src/queries/outbox.rs";

/// Where the queries of the key checks are, which the boot alone runs.
const KEY_CHECKS_QUERIES: &str = "database/src/queries/key_checks.rs";

/// The span of the boot's check of its keys against the database's, a trace of its own, which
/// holds its transaction.
const KEY_CHECK: &str = "key check";

/// The span of each slot that a cron claims, or tries to, a trace of its own, which holds the
/// claim, and the run's job and end. Each cron claims a slot as the process boots, and the next as
/// its interval comes, beside what a test does.
const CRON_SLOT: &str = "cron slot";

/// The span of each claim of the outbox's worker, a trace of its own, which holds the claim, and
/// each message's handler and end. The worker claims as the process boots, at each message that a
/// test's request sends, and at each poll.
const OUTBOX_PASS: &str = "outbox pass";

/// The trace of each span named `name`.
fn traces_of(spans: &[(Resource, Span)], name: &str) -> BTreeSet<Vec<u8>> {
    let named = spans.iter().filter(|(_, span)| span.name == name);
    named.map(|(_, span)| span.trace_id.clone()).collect()
}

/// The trace of each of the crons' slots and the outbox's claims in `spans`: what the process does
/// in the background, beside what a test asks of it.
fn background_traces(spans: &[(Resource, Span)]) -> BTreeSet<Vec<u8>> {
    let mut background = traces_of(spans, CRON_SLOT);
    background.extend(traces_of(spans, OUTBOX_PASS));
    background
}

/// `spans`, less those of the background's traces and of the boot's key check, each of which runs
/// beside what a test does.
fn without_background(spans: &[(Resource, Span)]) -> Vec<(Resource, Span)> {
    let mut theirs = background_traces(spans);
    theirs.extend(traces_of(spans, KEY_CHECK));
    let others = spans.iter().filter(|(_, span)| !theirs.contains(&span.trace_id));
    others.cloned().collect()
}

/// Whether `statement` is called where the background's statements are, or the boot's key
/// check's: any query of the runs' or of the key checks', the samples' purge, and the outbox's
/// queries but the send, which a request's write runs. A statement's series carries its call site
/// and no trace.
fn of_the_background(statement: &Statement) -> bool {
    let (_, file, line, _) = statement;
    let purge = line_of_call("diesel::delete(archived).execute_at_most");
    match file.as_deref() {
        Some(CRON_RUNS_QUERIES | KEY_CHECKS_QUERIES) => true,
        Some(SAMPLES_QUERIES) => line.as_deref() == Some(purge.as_str()),
        Some(OUTBOX_QUERIES) => *statement != sent(),
        _ => false,
    }
}

/// The leader's lock, held by the test, so that the binary stands by, and the gauges' counts, which
/// only the leader makes, stay out of what a test counts.
async fn leader_elsewhere(database_url: &str) -> lock::Held {
    hold(database_url, Lock::Leader).await
}

/// A gRPC health check, with `traceparent` if there is one.
async fn health_check(channel: Channel, traceparent: Option<&str>) {
    let mut request = tonic::Request::new(HealthCheckRequest { service: String::new() });
    if let Some(traceparent) = traceparent {
        request.metadata_mut().insert("traceparent", MetadataValue::try_from(traceparent).unwrap());
    }
    let health = HealthClient::new(channel).check(request).await.unwrap().into_inner();
    assert_eq!(health.status(), ServingStatus::Serving);
}

/// A call to `path`, a method that no service has, which the server answers as unimplemented.
async fn call_unknown(channel: Channel, path: &'static str) {
    let mut client = tonic::client::Grpc::new(channel);
    client.ready().await.unwrap();
    let codec = tonic_prost::ProstCodec::<(), ()>::default();
    let path = tonic::codegen::http::uri::PathAndQuery::from_static(path);
    let status = client.unary(tonic::Request::new(()), path, codec).await.unwrap_err();
    assert_eq!(status.code(), Code::Unimplemented, "{status:?}");
}

/// A `traceparent` of the W3C's, with `trace` and `parent` as hex, sampled.
fn traceparent(trace: &str, parent: &str) -> String {
    format!("00-{trace}-{parent}-01")
}

/// The one span named `name`.
fn span_named<'spans>(spans: &'spans [(Resource, Span)], name: &str) -> &'spans Span {
    let named: Vec<_> = spans.iter().filter(|(_, span)| span.name == name).collect();
    assert_eq!(named.len(), 1, "{name}: {:?}", names(spans));
    &named[0].1
}

fn names(spans: &[(Resource, Span)]) -> Vec<&str> {
    spans.iter().map(|(_, span)| span.name.as_str()).collect()
}

fn attribute(attributes: &[KeyValue], key: &str) -> Option<String> {
    collector::attribute(attributes, key)
}

/// The data points of the histogram `name`, as its last export holds them, each by its attributes,
/// checked to be cumulative and to have the buckets that the conventions advise.
fn histogram_points(metrics: &[(Resource, Metric)], name: &str) -> Vec<Vec<KeyValue>> {
    histogram_counts(metrics, name, &DURATION_BUCKETS).into_iter().map(|(point, _)| point).collect()
}

/// The data points of the histogram `name`, as its last export holds them, each by its attributes
/// and with its count, checked to be cumulative and to have `buckets`.
fn histogram_counts(
    metrics: &[(Resource, Metric)],
    name: &str,
    buckets: &[f64],
) -> Vec<(Vec<KeyValue>, u64)> {
    let last = metrics.iter().rev().find(|(_, metric)| metric.name == name);
    let Some((_, metric)) = last else {
        panic!("{name}: {:?}", metrics.iter().map(|(_, metric)| &metric.name).collect::<Vec<_>>());
    };
    let Some(Data::Histogram(histogram)) = &metric.data else {
        panic!("{name}: {:?}", metric.data);
    };
    assert_eq!(histogram.aggregation_temporality(), AggregationTemporality::Cumulative, "{name}");
    let points = histogram.data_points.iter();
    points
        .map(|point| {
            assert_eq!(point.explicit_bounds, buckets, "{name}");
            (point.attributes.clone(), point.count)
        })
        .collect()
}

/// The number of the one line of the samples' queries that starts with `call`, past its indent,
/// which is where a statement's method of `database::Run` is called.
fn line_of_call(call: &str) -> String {
    line_in(include_str!("../../database/src/queries/samples.rs"), call)
}

/// The line of `source` that starts with `call`, which is the one that does, as a string.
fn line_in(source: &str, call: &str) -> String {
    let lines: Vec<_> = source.lines().enumerate().collect();
    let found: Vec<_> =
        lines.iter().filter(|(_, line)| line.trim_start().starts_with(call)).collect();
    assert_eq!(found.len(), 1, "{call}");
    (found[0].0 + 1).to_string()
}

/// A statement, as its event on a span or its point gives it: its kind, the file and the line of
/// its call, and how it failed.
type Statement = (String, Option<String>, Option<String>, Option<String>);

/// Each event of `span`, as the statement it is.
fn statements(span: &Span) -> Vec<Statement> {
    let events = span.events.iter();
    let statements = events.map(|event| {
        let attribute = |key| attribute(&event.attributes, key);
        let site = (attribute("code.file.path"), attribute("code.line.number"));
        (event.name.clone(), site.0, site.1, attribute("error.type"))
    });
    statements.collect()
}

/// A statement of the samples' queries, called at `line`, which failed with `failure` or didn't.
fn statement(kind: &str, line: &str, failure: Option<&str>) -> Statement {
    let site = (Some(SAMPLES_QUERIES.to_owned()), Some(line.to_owned()));
    (kind.to_owned(), site.0, site.1, failure.map(str::to_owned))
}

/// The insert of the message that `create` sends, [`scaffold::features::samples::Created`], in the
/// same attempt as the sample's.
fn sent() -> Statement {
    let source = include_str!("../../database/src/queries/outbox.rs");
    let line = line_in(source, "insert.returning(outbox::id).get_one");
    ("INSERT".to_owned(), Some(OUTBOX_QUERIES.to_owned()), Some(line), None)
}

/// The read that `create` refuses a taken secret by, before its `INSERT`, in the same attempt.
fn secret_gate() -> Statement {
    let line = line_of_call("diesel::select(diesel::dsl::exists(find)).load_one");
    statement("SELECT", &line, None)
}

/// The statements of each span named `name`, a list for each, in the order they were exported,
/// outside the background's traces.
fn statements_of(spans: &[(Resource, Span)], name: &str) -> Vec<Vec<Statement>> {
    let spans = without_background(spans);
    let named = spans.iter().filter(|(_, span)| span.name == name);
    named.map(|(_, span)| statements(span)).collect()
}

/// Each series of `db.client.operation.duration`, as the statement it is by and its count, sorted,
/// but the background's. Each is checked to be of Postgres, and to carry what it is by and nothing
/// else.
fn operation_series(metrics: &[(Resource, Metric)]) -> Vec<(Statement, u64)> {
    let points = histogram_counts(metrics, "db.client.operation.duration", &OPERATION_BUCKETS);
    let mut series: Vec<_> = points
        .into_iter()
        .map(|(attributes, count)| {
            let mut keys: Vec<_> =
                attributes.iter().map(|key_value| key_value.key.as_str()).collect();
            keys.sort_unstable();
            let failure = attribute(&attributes, "error.type");
            let mut expected = vec![
                "code.column.number",
                "code.file.path",
                "code.line.number",
                "db.operation.name",
                "db.system.name",
            ];
            expected.extend(failure.is_some().then_some("error.type"));
            assert_eq!(keys, expected);
            assert_eq!(attribute(&attributes, "db.system.name").as_deref(), Some("postgresql"));
            let kind = attribute(&attributes, "db.operation.name").unwrap_or_default();
            let site = (
                attribute(&attributes, "code.file.path"),
                attribute(&attributes, "code.line.number"),
            );
            ((kind, site.0, site.1, failure), count)
        })
        .filter(|(statement, _)| !of_the_background(statement))
        .collect();
    series.sort();
    series
}

/// The value of the counter `name` with the attribute `key=value`, as its last export holds it,
/// checked to be cumulative.
fn counter(metrics: &[(Resource, Metric)], name: &str, key: &str, value: &str) -> Option<u64> {
    let (_, metric) = metrics.iter().rev().find(|(_, metric)| metric.name == name)?;
    let Some(Data::Sum(sum)) = &metric.data else {
        panic!("{name}: {:?}", metric.data);
    };
    assert_eq!(sum.aggregation_temporality(), AggregationTemporality::Cumulative, "{name}");
    assert!(sum.is_monotonic, "{name}");
    let point = sum
        .data_points
        .iter()
        .find(|point| attribute(&point.attributes, key).as_deref() == Some(value))?;
    let Some(opentelemetry_proto::tonic::metrics::v1::number_data_point::Value::AsInt(count)) =
        point.value
    else {
        panic!("{name}: {:?}", point.value);
    };
    Some(u64::try_from(count).unwrap())
}

/// Each line of `text` that holds every one of `parts`.
fn lines_with<'text>(text: &'text str, parts: &[&str]) -> Vec<&'text str> {
    text.lines().filter(|line| parts.iter().all(|part| line.contains(part))).collect()
}

/// With no endpoint, as `dev run`, the tests and the sandbox have, the server serves, writes each
/// request to stdout with its trace, and exits well: there is nothing to export to, and nothing
/// waits on an export.
#[tokio::test]
async fn with_no_endpoint_the_server_runs_and_exports_nothing() {
    let mut booted = Booted::start_on_its_own("with_no_endpoint", &[]).await;
    health_check(booted.channel().await, None).await;
    let response = rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");

    let ended = booted.terminate().await;
    ended.well();
    let grpc = lines_with(&ended.stdout, &[" INFO ", "gRPC request", "trace_id="]);
    assert_eq!(grpc.len(), 1, "{}", ended.stdout);
    let http =
        lines_with(&ended.stdout, &[" INFO ", "HTTP request", "route=\"/healthz\"", "trace_id="]);
    assert_eq!(http.len(), 1, "{}", ended.stdout);
}

/// A gRPC and a REST request, each in a trace that its `traceparent` names, the REST one to the
/// database. Each arrives as a server span in that trace, a log record in it, and a data point of
/// its duration, over each signal's path, as protobuf and gzipped. Every signal carries the one
/// resource, and the metrics are cumulative, with explicit buckets. The SIGTERM comes as the last
/// response is read, so what is exported came by the flush at shutdown, the log records too.
#[tokio::test]
async fn each_request_arrives_as_a_span_a_log_record_and_metrics() {
    let collector = Collector::start().await;
    let test_database = database::testing::test_database().await;
    let endpoint = collector.endpoint();
    let environment = [
        ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()),
        ("OTEL_RESOURCE_ATTRIBUTES", "service.namespace=tests,deployment.environment.name=test"),
    ];
    let _leader = leader_elsewhere(test_database.url()).await;
    let mut booted = Booted::start("each_request_arrives", test_database.url(), &environment).await;

    let grpc_trace = "4bf92f3577b34da6a3ce929d0e0e4736";
    let rest_trace = "0af7651916cd43dd8448eb211c80319c";
    let (grpc_parent, rest_parent) = ("00f067aa0ba902b7", "b7ad6b7169203331");
    health_check(booted.channel().await, Some(&traceparent(grpc_trace, grpc_parent))).await;
    let traceparent = traceparent(rest_trace, rest_parent);
    let response =
        rest(booted.rest_address, "GET", "/samples", &[("traceparent", &traceparent)], "").await;
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    let ended = booted.terminate().await;
    ended.well();

    let paths: BTreeSet<_> = collector.paths().into_iter().collect();
    assert_eq!(paths, BTreeSet::from(["/v1/logs", "/v1/metrics", "/v1/traces"].map(str::to_owned)));
    for export in collector.exports() {
        assert_eq!(export.headers["content-type"], "application/x-protobuf", "{}", export.path);
        assert_eq!(export.headers["content-encoding"], "gzip", "{}", export.path);
    }

    let spans = collector.spans();
    let grpc = span_named(&spans, "grpc.health.v1.Health/Check");
    assert_eq!(grpc.kind(), SpanKind::Server);
    assert_eq!(
        (collector::hex(&grpc.trace_id), collector::hex(&grpc.parent_span_id)),
        (grpc_trace.to_owned(), grpc_parent.to_owned())
    );
    assert_eq!(attribute(&grpc.attributes, "rpc.system.name").as_deref(), Some("grpc"));
    assert_eq!(
        attribute(&grpc.attributes, "rpc.method").as_deref(),
        Some("grpc.health.v1.Health/Check")
    );
    assert_eq!(attribute(&grpc.attributes, "rpc.response.status_code").as_deref(), Some("OK"));

    let http = span_named(&spans, "GET /samples");
    assert_eq!(http.kind(), SpanKind::Server);
    assert_eq!(
        (collector::hex(&http.trace_id), collector::hex(&http.parent_span_id)),
        (rest_trace.to_owned(), rest_parent.to_owned())
    );
    for (key, value) in [
        ("http.request.method", "GET"),
        ("http.route", "/samples"),
        ("http.response.status_code", "200"),
        ("url.scheme", "http"),
    ] {
        assert_eq!(attribute(&http.attributes, key).as_deref(), Some(value), "{key}");
    }
    // The read under it, a span of the same trace.
    let read = span_named(&spans, "read transaction");
    assert_eq!(read.trace_id, http.trace_id);
    assert_eq!(read.parent_span_id, http.span_id);
    assert_eq!(attribute(&read.attributes, "db.transaction.attempt").as_deref(), Some("1"));
    assert_eq!(attribute(&read.attributes, "db.transaction.mode").as_deref(), Some("read"));

    // Each request's line, in its span, so in its trace, with its trace id on stdout too.
    let logs = collector.logs();
    for (message, trace, span) in
        [("gRPC request", grpc_trace, grpc), ("HTTP request", rest_trace, http)]
    {
        let records: Vec<_> =
            logs.iter().filter(|(_, record)| collector::body(record) == message).collect();
        assert_eq!(records.len(), 1, "{message}");
        let (_, record) = records[0];
        assert_eq!(collector::hex(&record.trace_id), trace, "{message}");
        assert_eq!(record.span_id, span.span_id, "{message}");
        assert_eq!(record.severity_text, "INFO", "{message}");
        let line = lines_with(&ended.stdout, &[message, &format!("trace_id={trace}")]);
        assert_eq!(line.len(), 1, "{message}: {}", ended.stdout);
    }

    let metrics = collector.metrics();
    let http_points = histogram_points(&metrics, "http.server.request.duration");
    assert!(
        http_points.iter().any(|point| {
            attribute(point, "http.route").as_deref() == Some("/samples")
                && attribute(point, "http.response.status_code").as_deref() == Some("200")
                && attribute(point, "http.request.method").as_deref() == Some("GET")
        }),
        "{http_points:?}"
    );
    let grpc_points = histogram_points(&metrics, "rpc.server.call.duration");
    assert!(
        grpc_points.iter().any(|point| {
            attribute(point, "rpc.method").as_deref() == Some("grpc.health.v1.Health/Check")
                && attribute(point, "rpc.response.status_code").as_deref() == Some("OK")
        }),
        "{grpc_points:?}"
    );
    let metric_names: BTreeSet<_> =
        metrics.iter().map(|(_, metric)| metric.name.as_str()).collect();
    for name in ["db.client.connection.wait_time", "db.client.connection.count"] {
        assert!(metric_names.contains(name), "{name}: {metric_names:?}");
    }

    // One resource for every signal, and so one instance.
    let keys = [
        "service.name",
        "service.version",
        "service.instance.id",
        "service.namespace",
        "deployment.environment.name",
    ];
    let resources = spans
        .iter()
        .map(|(resource, _)| resource)
        .chain(logs.iter().map(|(resource, _)| resource))
        .chain(metrics.iter().map(|(resource, _)| resource));
    let seen: BTreeSet<_> =
        resources.map(|resource| collector::resource_attributes(resource, &keys)).collect();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let resource = seen.into_iter().next().unwrap();
    assert_eq!(resource[0].as_deref(), Some("scaffold"));
    assert_eq!(resource[1].as_deref(), Some(VERSION));
    assert!(resource[2].as_ref().is_some_and(|id| id.len() == 36), "{resource:?}");
    assert_eq!(resource[3].as_deref(), Some("tests"));
    assert_eq!(resource[4].as_deref(), Some("test"));
}

/// A REST path that no route has, and a gRPC method that no service has, are recorded by a
/// constant, and what the client sent is in nothing exported.
#[tokio::test]
async fn an_unknown_path_or_method_is_a_constant() {
    let collector = Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let mut booted = Booted::start_on_its_own("an_unknown_path_or_method", &environment).await;

    let response =
        rest(booted.rest_address, "GET", "/probe-path-sent?q=probe-query", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 404 Not Found\r\n"), "{response}");
    call_unknown(booted.channel().await, "/scaffold.v1.ScaffoldService/ProbeMethodSent").await;
    booted.terminate().await.well();

    for export in collector.exports() {
        let bytes = String::from_utf8_lossy(&export.bytes);
        for sent in ["probe-path-sent", "probe-query", "ProbeMethodSent"] {
            assert!(!bytes.contains(sent), "{sent} in {}", export.path);
        }
    }

    let metrics = collector.metrics();
    let http = histogram_points(&metrics, "http.server.request.duration");
    let not_found: Vec<_> = http
        .iter()
        .filter(|point| attribute(point, "http.response.status_code").as_deref() == Some("404"))
        .collect();
    assert_eq!(not_found.len(), 1, "{http:?}");
    assert_eq!(attribute(not_found[0], "http.route"), None);
    let grpc = histogram_points(&metrics, "rpc.server.call.duration");
    let unknown: Vec<_> = grpc
        .iter()
        .filter(|point| {
            attribute(point, "rpc.response.status_code").as_deref() == Some("UNIMPLEMENTED")
        })
        .collect();
    assert_eq!(unknown.len(), 1, "{grpc:?}");
    assert_eq!(attribute(unknown[0], "rpc.method").as_deref(), Some("_OTHER"));

    let spans = collector.spans();
    let http = span_named(&spans, "GET");
    assert_eq!(attribute(&http.attributes, "http.route"), None);
    let grpc = span_named(&spans, "_OTHER");
    assert_eq!(attribute(&grpc.attributes, "error.type").as_deref(), Some("UNIMPLEMENTED"));
}

/// A signal's own endpoint takes it there, past the endpoint of all signals, and each request to
/// each carries the headers.
#[tokio::test]
async fn each_signal_goes_to_its_own_endpoint_with_the_headers() {
    let (all, traces, logs, metrics) = (
        Collector::start().await,
        Collector::start().await,
        Collector::start().await,
        Collector::start().await,
    );
    let all_endpoint = all.endpoint();
    let traces_endpoint = format!("{}/v1/traces", traces.endpoint());
    let logs_endpoint = format!("{}/v1/logs", logs.endpoint());
    let metrics_endpoint = format!("{}/v1/metrics", metrics.endpoint());
    let environment = [
        ("OTEL_EXPORTER_OTLP_ENDPOINT", all_endpoint.as_str()),
        ("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", traces_endpoint.as_str()),
        ("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT", logs_endpoint.as_str()),
        ("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT", metrics_endpoint.as_str()),
        ("OTEL_EXPORTER_OTLP_HEADERS", "authorization=Bearer%20a-token,x-scope-orgid=tenant"),
    ];
    let booted = Booted::start_on_its_own("each_signal_goes_to_its_own", &environment).await;
    let response = rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
    booted.terminate().await.well();

    assert_eq!(all.paths(), [""; 0]);
    for (collector, path) in
        [(&traces, "/v1/traces"), (&logs, "/v1/logs"), (&metrics, "/v1/metrics")]
    {
        assert_eq!(collector.paths(), [path]);
        for export in collector.exports() {
            assert_eq!(export.headers["authorization"], "Bearer a-token", "{path}");
            assert_eq!(export.headers["x-scope-orgid"], "tenant", "{path}");
        }
    }
    assert_ne!(traces.spans().len(), 0);
    assert_ne!(logs.logs().len(), 0);
    assert_ne!(metrics.metrics().len(), 0);
}

/// A real conflict: the test's own transaction holds the row that an archive is about to update,
/// and commits once the server's attempt waits on it. The server can't serialize that attempt, so
/// it counts the failure and tries again, and the second attempt, which sees the sample archived,
/// commits that refusal. Its span says attempt 2, and the first's says why it failed. Each
/// attempt's statements are events on that attempt's span, the update that failed with how.
#[tokio::test]
async fn a_real_serialization_conflict_retries_and_is_counted() {
    let collector = Collector::start().await;
    let test_database = database::testing::test_database().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let booted =
        Booted::start("a_real_serialization_conflict", test_database.url(), &environment).await;

    let created = rest(booted.rest_address, "POST", "/samples", &[], &sample_json("a")).await;
    assert!(created.starts_with("HTTP/1.1 201 Created\r\n"), "{created}");
    let location = created.lines().find_map(|line| line.strip_prefix("location: ")).unwrap();
    let public_id = location.strip_prefix("/samples/").unwrap().to_owned();

    // READ COMMITTED, as it takes no part in what the server serializes.
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
    let archive =
        format!("UPDATE samples SET archived_at = now() WHERE public_id = '{public_id}'::uuid");
    assert_eq!(client.execute(archive.as_str(), &[]).await.unwrap(), 1);

    let rest_address = booted.rest_address;
    let path = format!("{location}/archive");
    let archived = tokio::spawn(async move { rest(rest_address, "POST", &path, &[], "").await });
    // Until the server's attempt waits on the row that the test holds.
    let waiting = "SELECT count(*) FROM pg_stat_activity \
                   WHERE wait_event_type = 'Lock' AND datname = current_database()";
    timeout(WAIT_MAX, async {
        while client.query_one(waiting, &[]).await.unwrap().get::<_, i64>(0) == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    client.batch_execute("COMMIT").await.unwrap();

    let archived = archived.await.unwrap();
    assert!(archived.starts_with("HTTP/1.1 409 Conflict\r\n"), "{archived}");
    booted.terminate().await.well();

    // Each attempt that failed is counted: the request's one, and any of the background's, as what
    // the crons and the outbox write as the process boots can fail to serialize too.
    let spans = collector.spans();
    let failed = spans.iter().filter(|(_, span)| {
        span.name == "write transaction"
            && attribute(&span.attributes, "error.type").as_deref() == Some("serialization_failure")
    });
    let background = background_traces(&spans);
    let (of_background, of_requests): (Vec<_>, Vec<_>) =
        failed.partition(|(_, span)| background.contains(&span.trace_id));
    assert_eq!(of_requests.len(), 1);
    let metrics = collector.metrics();
    let failures = "db.transaction.serialization_failures";
    let counted = counter(&metrics, failures, "db.transaction.mode", "write");
    assert_eq!(counted, Some(u64::try_from(1 + of_background.len()).unwrap()));
    assert_eq!(counter(&metrics, "db.transaction.exhausted", "db.transaction.mode", "write"), None);

    let request = span_named(&spans, "POST /samples/{public_id}/archive");
    let attempts: Vec<_> = spans
        .iter()
        .map(|(_, span)| span)
        .filter(|span| span.name == "write transaction" && span.parent_span_id == request.span_id)
        .map(|span| {
            let attempt = attribute(&span.attributes, "db.transaction.attempt").unwrap();
            let status = attribute(&span.attributes, "db.response.status_code");
            (attempt, attribute(&span.attributes, "error.type"), status)
        })
        .collect();
    let failed =
        ("1".to_owned(), Some("serialization_failure".to_owned()), Some("40001".to_owned()));
    assert_eq!(attempts, [failed, ("2".to_owned(), None, None)]);

    // Each attempt's statements on its own span: the first's read and its update, which the server
    // couldn't serialize, and the second's read, which found the sample archived.
    let attempts: Vec<_> = spans
        .iter()
        .map(|(_, span)| span)
        .filter(|span| span.name == "write transaction" && span.parent_span_id == request.span_id)
        .map(statements)
        .collect();
    let read = statement("SELECT", &line_of_call("find.load_at_most_one(connection)"), None);
    let update = line_of_call("let sample: Sample = update.returning");
    let refused = statement("UPDATE", &update, Some("serialization_failure"));
    assert_eq!(attempts, [vec![read.clone(), refused], vec![read]]);
}

/// How many times [`each_statement_is_an_event_on_its_attempt_and_a_series_by_its_call_site`]
/// reads its sample.
const READS: u64 = 3;

/// A sample made over gRPC, then read [`READS`] times. Its [`secret_gate`] and its `INSERT` are
/// events on its attempt's span, and each `SELECT` of a read on its own, each by the line of the
/// samples' queries that called it. The histogram has one series for each of the three call sites,
/// which counts each statement, and no other. At `trace`, the most that is written, no statement is
/// a line on stdout or a log record.
#[tokio::test]
async fn each_statement_is_an_event_on_its_attempt_and_a_series_by_its_call_site() {
    let collector = Collector::start().await;
    let test_database = database::testing::test_database().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()), ("RUST_LOG", "trace")];
    let _leader = leader_elsewhere(test_database.url()).await;
    let mut booted =
        Booted::start("each_statement_is_an_event", test_database.url(), &environment).await;

    let mut samples = SamplesServiceClient::new(booted.channel().await);
    let request = CreateSampleRequest {
        non_empty_text: "a".to_owned(),
        non_empty_bytea: vec![0],
        positive_smallint: 1,
        positive_integer: 1,
        positive_bigint: 1,
        non_negative_smallint: 0,
        non_negative_integer: 0,
        non_negative_bigint: 0,
        tautology: true,
        uuidv7: "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b".to_owned(),
        secret: "a".to_owned(),
        note: Some("a".to_owned()),
    };
    let created = samples.create_sample(request).await.unwrap().into_inner().sample.unwrap();
    for _ in 0..READS {
        let request = GetSampleRequest { public_id: created.public_id.clone() };
        samples.get_sample(request).await.unwrap();
    }
    let ended = booted.terminate().await;
    ended.well();

    let insert = statement("INSERT", &line_of_call("let stored: Sample = insert.returning"), None);
    let select = line_of_call("let found: Option<Sample> = find.load_at_most_one");
    let select = statement("SELECT", &select, None);
    let spans = collector.spans();
    let written = statements_of(&spans, "write transaction");
    assert_eq!(written, [vec![secret_gate(), insert.clone(), sent()]]);
    let reads = statements_of(&spans, "read transaction");
    assert_eq!(reads, vec![vec![select.clone()]; usize::try_from(READS).unwrap()]);
    let outside_background = without_background(&spans);
    let attempts = outside_background
        .iter()
        .map(|(_, span)| span)
        .filter(|span| span.name.ends_with(" transaction"));
    for event in attempts.flat_map(|span| &span.events) {
        let keys: Vec<_> =
            event.attributes.iter().map(|key_value| key_value.key.as_str()).collect();
        let expected = [
            "code.file.path",
            "code.line.number",
            "code.column.number",
            "db.client.operation.duration",
        ];
        assert_eq!(keys, expected, "{}", event.name);
    }

    let series = operation_series(&collector.metrics());
    assert_eq!(series, [(sent(), 1), (insert, 1), (select, READS), (secret_gate(), 1)]);

    assert_eq!(lines_with(&ended.stdout, &[SAMPLES_QUERIES]), [""; 0]);
    for export in collector.exports().iter().filter(|export| export.path == "/v1/logs") {
        let bytes = String::from_utf8_lossy(&export.bytes);
        assert!(!bytes.contains(SAMPLES_QUERIES), "{bytes}");
    }
    assert!(
        collector
            .logs()
            .iter()
            .all(|(_, record)| !["INSERT", "SELECT"].contains(&collector::body(record).as_str()))
    );
}

/// The worked example of the outbox: a sample made over REST sends its message in the write that
/// stores it, and the server's worker hands it to its handler once that has committed, which says
/// so on stdout, by the sample's public id, in an `outbox message` span of the claim's own trace,
/// and then deletes it.
#[tokio::test]
async fn a_sample_s_message_is_handled_after_its_write_in_a_trace_of_its_own() {
    let collector = Collector::start().await;
    let test_database = database::testing::test_database().await;
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let booted = Booted::start("a_sample_s_message", test_database.url(), &environment).await;

    let created = rest(booted.rest_address, "POST", "/samples", &[], &sample_json("a")).await;
    assert!(created.starts_with("HTTP/1.1 201 Created\r\n"), "{created}");
    let location = created.lines().find_map(|line| line.strip_prefix("location: ")).unwrap();
    let public_id = location.strip_prefix("/samples/").unwrap().to_owned();
    timeout(WAIT_MAX, async {
        let count = "SELECT count(*) FROM outbox";
        while client.query_one(count, &[]).await.unwrap().get::<_, i64>(0) > 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let ended = booted.terminate().await;
    ended.well();

    let said = lines_with(&ended.stdout, &["a sample was created", &public_id]);
    assert_eq!(said.len(), 1, "{}", ended.stdout);
    let spans = collector.spans();
    let message = spans.iter().find(|(_, span)| span.name == "outbox message");
    let (_, message) = message.unwrap();
    let address = attribute(&message.attributes, "message.address");
    assert_eq!(address.as_deref(), Some("sample-created"));
    assert_eq!(attribute(&message.attributes, "message.kind").as_deref(), Some("outside"));
    assert!(background_traces(&spans).contains(&message.trace_id));
    let logged = collector.logs().into_iter().find(|(_, record)| {
        collector::body(record) == "a sample was created" && record.trace_id == message.trace_id
    });
    assert!(logged.is_some());
}

/// A message whose last try's claim expired, as a pod that died on it leaves one, is left dead by
/// the claim as the server boots, which says so at `error`, as what it held is lost.
#[tokio::test]
async fn a_last_try_whose_claim_expired_is_buried_and_said_at_error() {
    let test_database = database::testing::test_database().await;
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(
            "INSERT INTO outbox (address, payload, created_at, attempts, available_at, claim)
             VALUES ('sample-created', '{}', now(), 12, now() - INTERVAL '1 second', uuidv7())",
        )
        .await
        .unwrap();
    let booted = Booted::start("a_last_try_whose_claim_expired", test_database.url(), &[]).await;
    timeout(WAIT_MAX, async {
        let dead = "SELECT count(*) FROM outbox WHERE dead_at IS NOT NULL";
        while client.query_one(dead, &[]).await.unwrap().get::<_, i64>(0) == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let ended = booted.terminate().await;
    ended.well();

    let said = lines_with(&ended.stdout, &[" ERROR ", "outbox messages are dead", "buried=1"]);
    assert_eq!(said.len(), 1, "{}", ended.stdout);
}

/// A key that is taken: a unique index of the test's own on the samples' bytes, which every
/// [`sample_json`] shares, and which the server's second insert breaks. Not the secret's own index,
/// as `create` refuses a taken secret before it inserts, at its [`secret_gate`]. That insert's
/// event says `unique_violation`, and so does its point, a series of its own beside that of the
/// first insert, from the same line.
#[tokio::test]
async fn a_statement_that_a_unique_key_refuses_says_so_on_its_event_and_its_point() {
    let collector = Collector::start().await;
    let test_database = database::testing::test_database().await;
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute("CREATE UNIQUE INDEX samples_bytea ON samples (non_empty_bytea)")
        .await
        .unwrap();
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let _leader = leader_elsewhere(test_database.url()).await;
    let booted =
        Booted::start("a_statement_a_unique_key_refuses", test_database.url(), &environment).await;

    let created = rest(booted.rest_address, "POST", "/samples", &[], &sample_json("a")).await;
    assert!(created.starts_with("HTTP/1.1 201 Created\r\n"), "{created}");
    let taken = rest(booted.rest_address, "POST", "/samples", &[], &sample_json("b")).await;
    assert!(taken.starts_with("HTTP/1.1 500 Internal Server Error\r\n"), "{taken}");
    booted.terminate().await.well();

    let create = line_of_call("let stored: Sample = insert.returning");
    let inserted = statement("INSERT", &create, None);
    let refused = statement("INSERT", &create, Some("unique_violation"));
    let mut writes = statements_of(&collector.spans(), "write transaction");
    writes.sort();
    // The second refused, its message isn't sent.
    assert_eq!(
        writes,
        [vec![secret_gate(), inserted.clone(), sent()], vec![secret_gate(), refused.clone()]]
    );
    let series = operation_series(&collector.metrics());
    assert_eq!(series, [(sent(), 1), (inserted, 1), (refused, 1), (secret_gate(), 2)]);
}

/// What a test may not find anywhere: a sample's text, the database's password, and the value of
/// the exporter's headers, with a sample's secret, which is in `booted`, and each key of the
/// cipher's and the indexes' key, which are in `super`.
const TEXT: &str = "the-text-of-a-sample";
const PASSWORD: &str = "the-password-of-the-database-url";
const HEADER: &str = "the-value-of-the-exporters-header";

/// `url` with [`PASSWORD`] in it, as a parameter, which tokio-postgres takes as the password. The
/// tests' URL names its server in whichever form `dev test` gives, so a parameter is the one place
/// that is sure to be free. The tests' cluster asks for none, so it never reads it.
fn with_password(url: &str) -> String {
    let separator = if url.contains('?') { '&' } else { '?' };
    format!("{url}{separator}password={PASSWORD}")
}

/// What no test may find in what is exported or written: a sample's text, its secret and its note,
/// the database's password, the exporter's header, and each key.
const SECRETS: [&str; 8] =
    [TEXT, SAMPLE_SECRET, SAMPLE_NOTE, PASSWORD, HEADER, SENSITIVE.1, REGULAR.1, BLIND_INDEX.1];

/// At `trace`, the most that is written: a sample made and read over REST, its secret and its note
/// too, a gRPC health check, then a boot whose database isn't there, with the password as a URL's
/// user info, which fails with an error as it connects to migrate. None of the secrets is in
/// anything exported, nor on any line of stdout or stderr, though the insert that wrote the text
/// is.
#[tokio::test]
async fn no_secret_is_exported_or_written() {
    let collector = Collector::start().await;
    let endpoint = collector.endpoint();
    let headers = format!("authorization=Bearer%20{HEADER}");
    let environment = [
        ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()),
        ("OTEL_EXPORTER_OTLP_HEADERS", headers.as_str()),
        ("RUST_LOG", "trace"),
    ];
    let test_database = database::testing::test_database().await;
    let reached = with_password(test_database.url());
    let mut booted = Booted::start("no_secret_reached", &reached, &environment).await;
    let created = rest(booted.rest_address, "POST", "/samples", &[], &sample_json(TEXT)).await;
    assert!(created.starts_with("HTTP/1.1 201 Created\r\n"), "{created}");
    let location = created.lines().find_map(|line| line.strip_prefix("location: ")).unwrap();
    let read = rest(booted.rest_address, "GET", location, &[], "").await;
    assert!(read.starts_with("HTTP/1.1 200 OK\r\n") && read.contains(TEXT), "{read}");
    assert!(read.contains(SAMPLE_SECRET) && read.contains(SAMPLE_NOTE), "{read}");
    health_check(booted.channel().await, None).await;
    let reached = booted.terminate().await;

    let unreached = format!("postgres://scaffold:{PASSWORD}@127.0.0.1:1/scaffold");
    let unreached = Booted::refused("no_secret_unreached", &unreached, &environment).await;

    reached.well();
    assert_eq!(unreached.stderr, "");
    for ended in [&reached, &unreached] {
        for secret in SECRETS {
            assert!(!ended.stdout.contains(secret), "{secret} on stdout");
        }
    }
    let failed = [" ERROR ", "the migrations' lock: connecting: error connecting to server"];
    assert_eq!(lines_with(&unreached.stdout, &failed).len(), 1);

    // The statement that wrote the text is exported, and its text isn't.
    let create = line_of_call("let stored: Sample = insert.returning");
    let written = statements_of(&collector.spans(), "write transaction");
    assert_eq!(written, [vec![secret_gate(), statement("INSERT", &create, None), sent()]]);
    let exports = collector.exports();
    assert!(exports.iter().any(|export| export.path == "/v1/logs"));
    for export in exports {
        assert_eq!(export.headers["authorization"], format!("Bearer {HEADER}").as_str());
        let bytes = String::from_utf8_lossy(&export.bytes);
        for secret in SECRETS {
            assert!(!bytes.contains(secret), "{secret} in {}", export.path);
        }
    }
}

/// The log record of a request answered just before the SIGTERM, which the batch would have sent a
/// second later, reaches the collector before the process exits.
#[tokio::test]
async fn a_log_just_before_sigterm_reaches_the_collector() {
    let collector = Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let booted = Booted::start_on_its_own("a_log_just_before_sigterm", &environment).await;
    let response = rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
    booted.terminate().await.well();

    let logs = collector.logs();
    let requests: Vec<_> =
        logs.iter().filter(|(_, record)| collector::body(record) == "HTTP request").collect();
    assert_eq!(requests.len(), 1, "{logs:?}");
}

/// A collector that refuses every connection: the server boots, serves, and exits well within its
/// time.
#[tokio::test]
async fn with_the_collector_down_the_server_serves_and_exits() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    serves_and_exits_well("with_the_collector_down", &endpoint).await;
}

/// A collector that takes each connection and never answers: each export gives up at its
/// timeout, and the flush with it, so the exit isn't held.
#[tokio::test]
async fn with_the_collector_hung_the_server_serves_and_exits() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            held.push(stream);
        }
    });
    serves_and_exits_well("with_the_collector_hung", &endpoint).await;
}

async fn serves_and_exits_well(name: &str, endpoint: &str) {
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint)];
    let mut booted = Booted::start_on_its_own(name, &environment).await;
    health_check(booted.channel().await, None).await;
    let response = rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
    booted.terminate().await.well();
}

/// Left alone past the time that its logs from the boot take to be exported, and past that of the
/// exports they cause, the server exports no span and no log record but those of its boot, its
/// stop, its leading, the counts of its two gauges, the samples' and the outbox's, which each makes
/// at once, its key check, in a trace of its own, its crons, each of which runs as it boots, in a
/// trace of each slot, and the outbox's claim as it boots, in a trace of its own, which claims
/// nothing and logs nothing. So what an export does doesn't make telemetry of its own.
#[tokio::test]
async fn an_idle_server_exports_no_spans_or_logs() {
    let collector = Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()), ("RUST_LOG", "trace")];
    let booted = Booted::start_on_its_own("an_idle_server", &environment).await;
    sleep(Duration::from_secs(3)).await;
    booted.terminate().await.well();

    let spans = collector.spans();
    assert_eq!(names(&without_background(&spans)), ["read transaction", "read transaction"]);
    assert_eq!(traces_of(&spans, KEY_CHECK).len(), 1);
    let passes = spans.iter().filter(|(_, span)| span.name == OUTBOX_PASS);
    let claimed: Vec<_> =
        passes.map(|(_, span)| attribute(&span.attributes, "outbox.claimed")).collect();
    assert_eq!(claimed, [Some("0".to_owned())]);
    let slots = spans.iter().filter(|(_, span)| span.name == CRON_SLOT);
    let claimed: BTreeSet<_> = slots
        .filter(|(_, span)| attribute(&span.attributes, "cron.claimed").as_deref() == Some("true"))
        .filter_map(|(_, span)| attribute(&span.attributes, "cron.key"))
        .collect();
    let keys = ["prune-cron-runs", "purge-archived-samples"].map(str::to_owned);
    assert_eq!(claimed, BTreeSet::from(keys));

    let background = background_traces(&spans);
    let (of_background, others): (Vec<_>, Vec<_>) =
        collector.logs().into_iter().partition(|(_, record)| background.contains(&record.trace_id));
    // The outbox's claim, which found nothing, logged nothing.
    let passes: BTreeSet<_> = spans
        .iter()
        .filter(|(_, span)| span.name == OUTBOX_PASS)
        .map(|(_, span)| span.trace_id.clone())
        .collect();
    let (of_passes, of_crons): (Vec<_>, Vec<_>) =
        of_background.into_iter().partition(|(_, record)| passes.contains(&record.trace_id));
    assert_eq!(of_passes.len(), 0, "{of_passes:?}");
    let of_crons: BTreeSet<_> =
        of_crons.iter().map(|(_, record)| collector::body(record)).collect();
    for ran in ["cron run started", "cron run ended"] {
        assert!(of_crons.contains(ran), "{ran}: {of_crons:?}");
    }
    let logs: BTreeSet<_> = others.iter().map(|(_, record)| collector::body(record)).collect();
    let boot_and_stop = [
        "migrated",
        "the keys are the database's",
        "gRPC listening",
        "REST listening",
        "leading",
        "draining",
        "the leader's tasks stopped, so its lock goes",
    ];
    assert_eq!(logs, BTreeSet::from(boot_and_stop.map(str::to_owned)));
}

/// `OTEL_LOGS_EXPORTER=none` stops the log records, and leaves the spans, the metrics and stdout as
/// they were.
#[tokio::test]
async fn otlp_logs_off_leaves_the_rest() {
    let collector = Collector::start().await;
    let endpoint = collector.endpoint();
    let environment =
        [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()), ("OTEL_LOGS_EXPORTER", "none")];
    let booted = Booted::start_on_its_own("otlp_logs_off", &environment).await;
    let response = rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
    let ended = booted.terminate().await;
    ended.well();

    let paths: BTreeSet<_> = collector.paths().into_iter().collect();
    assert_eq!(paths, BTreeSet::from(["/v1/metrics", "/v1/traces"].map(str::to_owned)));
    span_named(&collector.spans(), "GET /healthz");
    assert_eq!(lines_with(&ended.stdout, &["HTTP request", "route=\"/healthz\""]).len(), 1);
}
