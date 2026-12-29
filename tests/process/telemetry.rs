use tokio::io::AsyncReadExt as _;

const DURATION_BUCKETS: [f64; 14] =
    [0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0];

const OPERATION_BUCKETS: [f64; 9] = [0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1.0, 5.0, 10.0];

const BLIND_SIGNATURES_QUERIES: &str = "database/src/queries/blind_signatures.rs";

const LIGHTNING_CURSOR_QUERIES: &str = "database/src/queries/lightning_cursor.rs";

const MELT_QUOTES_QUERIES: &str = "database/src/queries/melt_quotes.rs";

const MINT_QUOTES_QUERIES: &str = "database/src/queries/mint_quotes.rs";

const CRON_RUNS_QUERIES: &str = "database/src/queries/cron_runs.rs";

const CRONS_QUERIES: &str = "database/src/queries/crons.rs";

const OUTBOX_QUERIES: &str = "database/src/queries/outbox.rs";

const KEY_CHECKS_QUERIES: &str = "database/src/queries/key_checks.rs";

const KEYSETS_QUERIES: &str = "database/src/queries/keysets.rs";

const SOLVENCY_QUERIES: &str = "database/src/queries/solvency.rs";

const QUOTES_QUERIES: &str = "database/src/queries/quotes.rs";

const ADMIN_USER_TOTPS_QUERIES: &str = "database/src/queries/admin_user_totps.rs";

const ADMIN_PASSKEY_CHALLENGES_QUERIES: &str = "database/src/queries/admin_passkey_challenges.rs";

const OPERATIONAL_CONTROLS_QUERIES: &str = "database/src/queries/operational_controls.rs";

const QUOTE_AND_SOLVENCY_CRONS: [&str; 4] =
    ["settle-mint-invoices", "settle-pending-melts", "expire-quotes", "check-solvency"];

const DISABLED_WARNING: &str = "scheduled background crons are disabled";

const KEY_CHECK: &str = "key check";

const KEYSET_BOOT: &str = "keyset boot";

const CRON_SWITCHES: &str = "cron switches";

const LIGHTNING_NODE_CHECK: &str = "lightning node check";

const OPERATIONAL_CONTROLS: &str = "operational controls";

const CRON_SLOT: &str = "cron slot";

const OUTBOX_CLAIM: &str = "outbox claim";

const OUTBOX_MAINTENANCE: &str = "outbox maintenance";

const MINT_SETTLEMENT: &str = "mint settlement";

fn traces_of(
    spans: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::trace::v1::Span,
    )],
    name: &str,
) -> std::collections::BTreeSet<Vec<u8>> {
    let named = spans.iter().filter(|(_, span)| span.name == name);
    named.map(|(_, span)| span.trace_id.clone()).collect()
}

fn background_traces(
    spans: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::trace::v1::Span,
    )],
) -> std::collections::BTreeSet<Vec<u8>> {
    let mut background = traces_of(spans, CRON_SLOT);
    background.extend(traces_of(spans, OUTBOX_CLAIM));
    background.extend(traces_of(spans, OUTBOX_MAINTENANCE));
    background.extend(traces_of(spans, MINT_SETTLEMENT));
    background
}

fn without_background(
    spans: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::trace::v1::Span,
    )],
) -> Vec<(
    opentelemetry_proto::tonic::resource::v1::Resource,
    opentelemetry_proto::tonic::trace::v1::Span,
)> {
    let mut theirs = background_traces(spans);
    theirs.extend(traces_of(spans, KEY_CHECK));
    theirs.extend(traces_of(spans, KEYSET_BOOT));
    theirs.extend(traces_of(spans, CRON_SWITCHES));
    theirs.extend(traces_of(spans, LIGHTNING_NODE_CHECK));
    theirs.extend(traces_of(spans, OPERATIONAL_CONTROLS));
    let others = spans.iter().filter(|(_, span)| !theirs.contains(&span.trace_id));
    others.cloned().collect()
}

pub(crate) async fn disable_quote_and_solvency_crons(database_url: &str) {
    let switcher = database::testing::Switcher::new(database_url).await.unwrap();
    for key in QUOTE_AND_SOLVENCY_CRONS {
        switcher.switch(key, false).await.unwrap();
    }
}

async fn leader_elsewhere(database_url: &str) -> database_runtime::lock::Held {
    crate::hold(database_url, database_runtime::lock::Lock::Leader).await
}

async fn health_check(channel: tonic::transport::Channel, traceparent: Option<&str>) {
    let mut request =
        tonic::Request::new(tonic_health::pb::HealthCheckRequest { service: String::new() });
    if let Some(traceparent) = traceparent {
        request
            .metadata_mut()
            .insert("traceparent", tonic::metadata::MetadataValue::try_from(traceparent).unwrap());
    }
    let health = tonic_health::pb::health_client::HealthClient::new(channel)
        .check(request)
        .await
        .unwrap()
        .into_inner();
    assert_eq!(health.status(), tonic_health::pb::health_check_response::ServingStatus::Serving);
}

fn traceparent(trace: &str, parent: &str) -> String {
    format!("00-{trace}-{parent}-01")
}

fn span_named<'spans>(
    spans: &'spans [(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::trace::v1::Span,
    )],
    name: &str,
) -> &'spans opentelemetry_proto::tonic::trace::v1::Span {
    let named: Vec<_> = spans.iter().filter(|(_, span)| span.name == name).collect();
    assert_eq!(named.len(), 1, "{name}: {:?}", names(spans));
    &named[0].1
}

fn names(
    spans: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::trace::v1::Span,
    )],
) -> Vec<&str> {
    spans.iter().map(|(_, span)| span.name.as_str()).collect()
}

fn attribute(
    attributes: &[opentelemetry_proto::tonic::common::v1::KeyValue],
    key: &str,
) -> Option<String> {
    crate::collector::attribute(attributes, key)
}

fn histogram_points(
    metrics: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::metrics::v1::Metric,
    )],
    name: &str,
) -> Vec<Vec<opentelemetry_proto::tonic::common::v1::KeyValue>> {
    histogram_counts(metrics, name, &DURATION_BUCKETS).into_iter().map(|(point, _)| point).collect()
}

pub(crate) fn histogram_counts(
    metrics: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::metrics::v1::Metric,
    )],
    name: &str,
    buckets: &[f64],
) -> Vec<(Vec<opentelemetry_proto::tonic::common::v1::KeyValue>, u64)> {
    let last = metrics.iter().rev().find(|(_, metric)| metric.name == name);
    let Some((_, metric)) = last else {
        panic!("{name}: {:?}", metrics.iter().map(|(_, metric)| &metric.name).collect::<Vec<_>>());
    };
    let Some(opentelemetry_proto::tonic::metrics::v1::metric::Data::Histogram(histogram)) =
        &metric.data
    else {
        panic!("{name}: {:?}", metric.data);
    };
    assert_eq!(
        histogram.aggregation_temporality(),
        opentelemetry_proto::tonic::metrics::v1::AggregationTemporality::Cumulative,
        "{name}"
    );
    let points = histogram.data_points.iter();
    points
        .map(|point| {
            assert_eq!(point.explicit_bounds, buckets, "{name}");
            (point.attributes.clone(), point.count)
        })
        .collect()
}

fn line_after(source: &str, after: &str, call: &str) -> String {
    let lines: Vec<_> = source.lines().enumerate().collect();
    let starts: Vec<_> = lines.iter().filter(|(_, line)| line.contains(after)).collect();
    assert_eq!(starts.len(), 1, "{after}");
    let start = starts[0].0;
    let found = lines[start..].iter().find(|(_, line)| line.trim_start().starts_with(call));
    let (index, _) = found.unwrap_or_else(|| panic!("{after}: {call}"));
    (index + 1).to_string()
}

fn melt_quote_statement(
    kind: &str,
    function: &str,
    call: &str,
    failure: Option<&str>,
) -> Statement {
    let source = include_str!("../../database/src/queries/melt_quotes.rs");
    let line = line_after(source, &format!("pub async fn {function}("), call);
    statement(kind, MELT_QUOTES_QUERIES, &line, failure)
}

fn melt_quote_found_by_payment_hash() -> Statement {
    melt_quote_statement("SELECT", "find_active_by_payment_hash", ".load_at_most_one", None)
}

fn melt_quote_inserted(failure: Option<&str>) -> Statement {
    melt_quote_statement("INSERT", "create", ".get_one", failure)
}

fn melt_quote_found_by_digest() -> Statement {
    melt_quote_statement("SELECT", "find_by_digest", ".load_at_most_one", None)
}

fn operational_controls_current() -> Statement {
    let source = include_str!("../../database/src/queries/operational_controls.rs");
    let line = line_after(source, "pub async fn current(", ".load_at_most_one");
    statement("SELECT", OPERATIONAL_CONTROLS_QUERIES, &line, None)
}

fn mint_quote_issued(failure: Option<&str>) -> Statement {
    let source = include_str!("../../database/src/queries/mint_quotes.rs");
    let line = line_after(source, "pub async fn record_issuance(", ".get_one");
    statement("UPDATE", MINT_QUOTES_QUERIES, &line, failure)
}

fn line_in(source: &str, call: &str) -> String {
    let lines: Vec<_> = source.lines().enumerate().collect();
    let found: Vec<_> =
        lines.iter().filter(|(_, line)| line.trim_start().starts_with(call)).collect();
    assert_eq!(found.len(), 1, "{call}");
    (found[0].0 + 1).to_string()
}

type Statement = (String, Option<String>, Option<String>, Option<String>);

fn statements(span: &opentelemetry_proto::tonic::trace::v1::Span) -> Vec<Statement> {
    let events = span.events.iter();
    let statements = events.map(|event| {
        let attribute = |key| attribute(&event.attributes, key);
        let site = (attribute("code.file.path"), attribute("code.line.number"));
        (event.name.clone(), site.0, site.1, attribute("error.type"))
    });
    statements.collect()
}

fn statement(kind: &str, file: &str, line: &str, failure: Option<&str>) -> Statement {
    let site = (Some(file.to_owned()), Some(line.to_owned()));
    (kind.to_owned(), site.0, site.1, failure.map(str::to_owned))
}

fn sent() -> Statement {
    let source = include_str!("../../database/src/queries/outbox.rs");
    let line =
        line_in(source, "let id: MessageId = insert.returning(crate::schema::outbox::id).get_one");
    ("INSERT".to_owned(), Some(OUTBOX_QUERIES.to_owned()), Some(line), None)
}

fn woken() -> Statement {
    let source = include_str!("../../database/src/listen.rs");
    let call = "diesel::select(sql::pg_notify(channel.name(), payload)).execute_one";
    let line = line_in(source, call);
    ("SELECT".to_owned(), Some("database/src/listen.rs".to_owned()), Some(line), None)
}

fn statements_of(
    spans: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::trace::v1::Span,
    )],
    name: &str,
) -> Vec<Vec<Statement>> {
    let spans = without_background(spans);
    let named = spans.iter().filter(|(_, span)| span.name == name);
    named.map(|(_, span)| statements(span)).collect()
}

fn operation_series(
    metrics: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::metrics::v1::Metric,
    )],
) -> Vec<(Statement, u64)> {
    let points = histogram_counts(metrics, "db.client.operation.duration", &OPERATION_BUCKETS);
    let expire = line_in(
        include_str!("../../database/src/queries/admin_user_totps.rs"),
        ".execute_at_most(connection, usize::from(rows_max.get()))",
    );
    let expire_challenges = line_in(
        include_str!("../../database/src/queries/admin_passkey_challenges.rs"),
        ".execute_at_most(connection, usize::from(rows_max.get()))",
    );
    let crons = include_str!("../../database/src/queries/crons.rs");
    let claimed = line_in(crons, "let enabled = switch.load_at_most_one(connection).await?;");
    let switches = line_in(crons, ".load_at_most(connection, *count)");
    let blind_signatures = include_str!("../../database/src/queries/blind_signatures.rs");
    let compact_deltas = line_after(
        blind_signatures,
        "pub async fn compact_balance_deltas(",
        ".load_one(connection)",
    );
    let solvency =
        line_after(blind_signatures, "pub async fn outstanding_by_keyset(", ".load_at_most");
    let pending_melts = line_after(
        include_str!("../../database/src/queries/melt_quotes.rs"),
        "pub async fn list_pending_older_than(",
        "let page: crate::Page<PendingRow> = query.load_page",
    );
    let expire_melts = line_after(
        include_str!("../../database/src/queries/melt_quotes.rs"),
        "pub async fn delete_unpaid_expired_before(",
        "diesel::delete(targets).execute_at_most",
    );
    let expire_mints = line_after(
        include_str!("../../database/src/queries/mint_quotes.rs"),
        "pub async fn delete_unpaid_expired_before(",
        "diesel::delete(targets).execute_at_most",
    );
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
        .filter(|(statement, _)| {
            let (_, file, line, _) = statement;
            let runs_in_the_background = match file.as_deref() {
                Some(
                    CRON_RUNS_QUERIES
                    | KEY_CHECKS_QUERIES
                    | KEYSETS_QUERIES
                    | LIGHTNING_CURSOR_QUERIES
                    | OPERATIONAL_CONTROLS_QUERIES
                    | QUOTES_QUERIES
                    | SOLVENCY_QUERIES,
                ) => true,
                Some(CRONS_QUERIES) => {
                    line.as_deref() == Some(claimed.as_str())
                        || line.as_deref() == Some(switches.as_str())
                },
                Some(BLIND_SIGNATURES_QUERIES) => {
                    line.as_deref() == Some(compact_deltas.as_str())
                        || line.as_deref() == Some(solvency.as_str())
                },
                Some(MELT_QUOTES_QUERIES) => {
                    line.as_deref() == Some(pending_melts.as_str())
                        || line.as_deref() == Some(expire_melts.as_str())
                },
                Some(MINT_QUOTES_QUERIES) => line.as_deref() == Some(expire_mints.as_str()),
                Some(ADMIN_USER_TOTPS_QUERIES) => line.as_deref() == Some(expire.as_str()),
                Some(ADMIN_PASSKEY_CHALLENGES_QUERIES) => {
                    line.as_deref() == Some(expire_challenges.as_str())
                },
                Some(OUTBOX_QUERIES) => *statement != sent(),
                _ => false,
            };
            !runs_in_the_background
        })
        .collect();
    series.sort();
    series
}

fn counter(
    metrics: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::metrics::v1::Metric,
    )],
    name: &str,
    key: &str,
    value: &str,
) -> Option<u64> {
    let (_, metric) = metrics.iter().rev().find(|(_, metric)| metric.name == name)?;
    let Some(opentelemetry_proto::tonic::metrics::v1::metric::Data::Sum(sum)) = &metric.data else {
        panic!("{name}: {:?}", metric.data);
    };
    assert_eq!(
        sum.aggregation_temporality(),
        opentelemetry_proto::tonic::metrics::v1::AggregationTemporality::Cumulative,
        "{name}"
    );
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

fn disabled_controls(
    metrics: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::metrics::v1::Metric,
    )],
) -> Option<std::collections::BTreeMap<String, i64>> {
    let name = features::operational_controls::DISABLED_METRIC;
    let (_, metric) = metrics.iter().rev().find(|(_, metric)| metric.name == name)?;
    assert_eq!(metric.unit, "{state}");
    let Some(opentelemetry_proto::tonic::metrics::v1::metric::Data::Gauge(gauge)) = &metric.data
    else {
        panic!("{name}: {:?}", metric.data);
    };
    let points = gauge.data_points.iter().map(|point| {
        let Some(opentelemetry_proto::tonic::metrics::v1::number_data_point::Value::AsInt(value)) =
            point.value
        else {
            panic!("{name}: {:?}", point.value);
        };
        (attribute(&point.attributes, "control").unwrap(), value)
    });
    Some(points.collect())
}

fn listener_rejections(
    metrics: &[(
        opentelemetry_proto::tonic::resource::v1::Resource,
        opentelemetry_proto::tonic::metrics::v1::Metric,
    )],
) -> std::collections::BTreeMap<(String, String), i64> {
    let name = telemetry::LISTENER_CONNECTIONS_REJECTED_METRIC;
    let (_, metric) = metrics.iter().rev().find(|(_, metric)| metric.name == name).unwrap();
    let Some(opentelemetry_proto::tonic::metrics::v1::metric::Data::Sum(sum)) = &metric.data else {
        panic!("{name}: {:?}", metric.data);
    };
    let points = sum.data_points.iter().map(|point| {
        let Some(opentelemetry_proto::tonic::metrics::v1::number_data_point::Value::AsInt(value)) =
            point.value
        else {
            panic!("{name}: {:?}", point.value);
        };
        assert_eq!(point.attributes.len(), 2, "{:?}", point.attributes);
        let label = |key| attribute(&point.attributes, key).unwrap();
        ((label("listener"), label("reason")), value)
    });
    points.collect()
}

async fn connect_from_another_address(address: std::net::SocketAddr) -> tokio::net::TcpStream {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    let source = std::net::Ipv4Addr::new(127, 0, 0, 2);
    socket.bind(std::net::SocketAddr::from((source, 0))).unwrap();
    socket.connect(address).await.unwrap()
}

async fn is_closed_within(wait: std::time::Duration, stream: &mut tokio::net::TcpStream) -> bool {
    let mut buffer = [0; 1];
    let read = stream.read(&mut buffer);
    match tokio::time::timeout(wait, read).await {
        Ok(Ok(0) | Err(_)) => true,
        Ok(Ok(_)) | Err(_) => false,
    }
}

fn lines_with<'text>(text: &'text str, parts: &[&str]) -> Vec<&'text str> {
    text.lines().filter(|line| parts.iter().all(|part| line.contains(part))).collect()
}

#[tokio::test]
async fn with_no_endpoint_the_server_runs_and_exports_nothing() {
    let mut booted = crate::booted::Booted::start_on_its_own("with_no_endpoint", &[]).await;
    health_check(booted.channel().await, None).await;
    let response = crate::booted::rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");

    let ended = booted.terminate().await;
    ended.well();
    let grpc = lines_with(&ended.stdout, &[" INFO ", "gRPC request", "trace_id="]);
    assert_eq!(grpc.len(), 1, "{}", ended.stdout);
    let http =
        lines_with(&ended.stdout, &[" INFO ", "HTTP request", "route=\"/healthz\"", "trace_id="]);
    assert_eq!(http.len(), 1, "{}", ended.stdout);
}

#[tokio::test]
async fn each_request_arrives_as_a_span_a_log_record_and_metrics() {
    let collector = crate::collector::Collector::start().await;
    let test_database = database::testing::test_database().await;
    let endpoint = collector.endpoint();
    let environment = [
        ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()),
        ("OTEL_RESOURCE_ATTRIBUTES", "service.namespace=tests,deployment.environment.name=test"),
    ];
    let _leader = leader_elsewhere(test_database.url()).await;
    let mut booted =
        crate::booted::Booted::start("each_request_arrives", test_database.url(), &environment)
            .await;

    let grpc_trace = "4bf92f3577b34da6a3ce929d0e0e4736";
    let rest_trace = "0af7651916cd43dd8448eb211c80319c";
    let (grpc_parent, rest_parent) = ("00f067aa0ba902b7", "b7ad6b7169203331");
    health_check(booted.channel().await, Some(&traceparent(grpc_trace, grpc_parent))).await;
    let traceparent = traceparent(rest_trace, rest_parent);
    let check_state_body =
        r#"{"Ys":["0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"]}"#;
    let response = crate::booted::rest(
        booted.rest_address,
        "POST",
        "/v1/checkstate",
        &[("traceparent", &traceparent), ("content-type", "application/json")],
        check_state_body,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    let ended = booted.terminate().await;
    ended.well();

    let paths: std::collections::BTreeSet<_> = collector.paths().into_iter().collect();
    assert_eq!(
        paths,
        std::collections::BTreeSet::from(
            ["/v1/logs", "/v1/metrics", "/v1/traces"].map(str::to_owned)
        )
    );
    for export in collector.exports() {
        assert_eq!(export.headers["content-type"], "application/x-protobuf", "{}", export.path);
        assert_eq!(export.headers["content-encoding"], "gzip", "{}", export.path);
    }

    let spans = collector.spans();
    let grpc = span_named(&spans, "grpc.health.v1.Health/Check");
    assert_eq!(grpc.kind(), opentelemetry_proto::tonic::trace::v1::span::SpanKind::Server);
    assert_eq!(
        (crate::collector::hex(&grpc.trace_id), crate::collector::hex(&grpc.parent_span_id)),
        (grpc_trace.to_owned(), grpc_parent.to_owned())
    );
    assert_eq!(attribute(&grpc.attributes, "rpc.system.name").as_deref(), Some("grpc"));
    assert_eq!(
        attribute(&grpc.attributes, "rpc.method").as_deref(),
        Some("grpc.health.v1.Health/Check")
    );
    assert_eq!(attribute(&grpc.attributes, "rpc.response.status_code").as_deref(), Some("OK"));

    let http = span_named(&spans, "POST /v1/checkstate");
    assert_eq!(http.kind(), opentelemetry_proto::tonic::trace::v1::span::SpanKind::Server);
    assert_eq!(
        (crate::collector::hex(&http.trace_id), crate::collector::hex(&http.parent_span_id)),
        (rest_trace.to_owned(), rest_parent.to_owned())
    );
    for (key, value) in [
        ("http.request.method", "POST"),
        ("http.route", "/v1/checkstate"),
        ("http.response.status_code", "200"),
        ("url.scheme", "http"),
    ] {
        assert_eq!(attribute(&http.attributes, key).as_deref(), Some(value), "{key}");
    }
    let outside_background = without_background(&spans);
    let read = span_named(&outside_background, "read transaction");
    assert_eq!(read.trace_id, http.trace_id);
    assert_eq!(read.parent_span_id, http.span_id);
    assert_eq!(attribute(&read.attributes, "db.transaction.attempt").as_deref(), Some("1"));
    assert_eq!(attribute(&read.attributes, "db.transaction.mode").as_deref(), Some("read"));

    let logs = collector.logs();
    assert!(logs.iter().all(|(_, record)| crate::collector::body(record) != DISABLED_WARNING));
    for (message, trace, span) in
        [("gRPC request", grpc_trace, grpc), ("HTTP request", rest_trace, http)]
    {
        let records: Vec<_> =
            logs.iter().filter(|(_, record)| crate::collector::body(record) == message).collect();
        assert_eq!(records.len(), 1, "{message}");
        let (_, record) = records[0];
        assert_eq!(crate::collector::hex(&record.trace_id), trace, "{message}");
        assert_eq!(record.span_id, span.span_id, "{message}");
        assert_eq!(record.severity_text, "INFO", "{message}");
        let line = lines_with(&ended.stdout, &[message, &format!("trace_id={trace}")]);
        assert_eq!(line.len(), 1, "{message}: {}", ended.stdout);
    }

    let metrics = collector.metrics();
    let http_points = histogram_points(&metrics, "http.server.request.duration");
    assert!(
        http_points.iter().any(|point| {
            attribute(point, "http.route").as_deref() == Some("/v1/checkstate")
                && attribute(point, "http.response.status_code").as_deref() == Some("200")
                && attribute(point, "http.request.method").as_deref() == Some("POST")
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
    let metric_names: std::collections::BTreeSet<_> =
        metrics.iter().map(|(_, metric)| metric.name.as_str()).collect();
    for name in ["db.client.connection.wait_time", "db.client.connection.count"] {
        assert!(metric_names.contains(name), "{name}: {metric_names:?}");
    }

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
    let seen: std::collections::BTreeSet<Vec<_>> = resources
        .map(|resource| {
            keys.iter().map(|key| crate::collector::attribute(&resource.attributes, key)).collect()
        })
        .collect();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let resource = seen.into_iter().next().unwrap();
    assert_eq!(resource[0].as_deref(), Some("serialmint"));
    assert_eq!(resource[1].as_deref(), Some(crate::booted::VERSION));
    assert!(resource[2].as_ref().is_some_and(|id| id.len() == 36), "{resource:?}");
    assert_eq!(resource[3].as_deref(), Some("tests"));
    assert_eq!(resource[4].as_deref(), Some("test"));
}

#[tokio::test]
async fn an_unknown_path_or_method_is_a_constant() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let mut booted =
        crate::booted::Booted::start_on_its_own("an_unknown_path_or_method", &environment).await;

    let response =
        crate::booted::rest(booted.rest_address, "GET", "/probe-path-sent?q=probe-query", &[], "")
            .await;
    assert!(response.starts_with("HTTP/1.1 404 Not Found\r\n"), "{response}");
    let mut client = tonic::client::Grpc::new(booted.channel().await);
    client.ready().await.unwrap();
    let codec = tonic_prost::ProstCodec::<(), ()>::default();
    let path = tonic::codegen::http::uri::PathAndQuery::from_static(
        "/serialmint.v1.SerialmintService/ProbeMethodSent",
    );
    let status = client.unary(tonic::Request::new(()), path, codec).await.unwrap_err();
    assert_eq!(status.code(), tonic::Code::Unimplemented, "{status:?}");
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

#[tokio::test]
async fn each_signal_goes_to_its_own_endpoint_with_the_headers() {
    let (all, traces, logs, metrics) = (
        crate::collector::Collector::start().await,
        crate::collector::Collector::start().await,
        crate::collector::Collector::start().await,
        crate::collector::Collector::start().await,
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
    let booted =
        crate::booted::Booted::start_on_its_own("each_signal_goes_to_its_own", &environment).await;
    let response = crate::booted::rest(booted.rest_address, "GET", "/healthz", &[], "").await;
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

#[tokio::test]
async fn a_real_serialization_conflict_retries_and_is_counted() {
    let collector = crate::collector::Collector::start().await;
    let test_database = database::testing::test_database().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let booted = crate::booted::Booted::start(
        "a_real_serialization_conflict",
        test_database.url(),
        &environment,
    )
    .await;

    let keyset_id = crate::booted::active_keyset(booted.rest_address).await;
    let quote = crate::booted::paid_quote(test_database.url(), 8).await;

    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
    let touched = "UPDATE mint_quotes SET updated_at = updated_at";
    assert_eq!(client.execute(touched, &[]).await.unwrap(), 1);

    let rest_address = booted.rest_address;
    let json = crate::booted::mint_json(&quote, &keyset_id, 8, "conflicted");
    let minted = tokio::spawn(async move {
        crate::booted::rest(rest_address, "POST", "/v1/mint/bolt11", &[], &json).await
    });
    let waiting = "SELECT count(*) FROM pg_stat_activity \
                   WHERE wait_event_type = 'Lock' AND datname = current_database()";
    tokio::time::timeout(crate::WAIT_MAX, async {
        while client.query_one(waiting, &[]).await.unwrap().get::<_, i64>(0) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    client.batch_execute("COMMIT").await.unwrap();

    let minted = minted.await.unwrap();
    assert!(minted.starts_with("HTTP/1.1 200 OK\r\n"), "{minted}");
    booted.terminate().await.well();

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

    let request = span_named(&spans, "POST /v1/mint/bolt11");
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

    let attempts: Vec<_> = spans
        .iter()
        .map(|(_, span)| span)
        .filter(|span| span.name == "write transaction" && span.parent_span_id == request.span_id)
        .map(statements)
        .collect();
    let [failed, retried] = attempts.as_slice() else { panic!("{attempts:?}") };
    let (refused, before) = failed.split_last().unwrap();
    assert_eq!(*refused, mint_quote_issued(Some("serialization_failure")));
    let mut expected = before.to_vec();
    expected.extend([mint_quote_issued(None), woken()]);
    assert_eq!(*retried, expected);
}

const READS: u64 = 3;

#[tokio::test]
async fn each_statement_is_an_event_on_its_attempt_and_a_series_by_its_call_site() {
    let collector = crate::collector::Collector::start().await;
    let test_database = database::testing::test_database().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()), ("RUST_LOG", "trace")];
    let _leader = leader_elsewhere(test_database.url()).await;
    disable_quote_and_solvency_crons(test_database.url()).await;
    let booted = crate::booted::Booted::start(
        "each_statement_is_an_event",
        test_database.url(),
        &environment,
    )
    .await;

    let quote = crate::booted::melt_quote(booted.rest_address, 100, 0x11).await;
    let path = format!("/v1/melt/quote/bolt11/{quote}");
    for _ in 0..READS {
        let read = crate::booted::rest(booted.rest_address, "GET", &path, &[], "").await;
        assert!(read.starts_with("HTTP/1.1 200 OK\r\n"), "{read}");
    }
    let ended = booted.terminate().await;
    ended.well();

    let controls = operational_controls_current();
    let (found, inserted) = (melt_quote_found_by_payment_hash(), melt_quote_inserted(None));
    let select = melt_quote_found_by_digest();
    let spans = collector.spans();
    let written = statements_of(&spans, "write transaction");
    assert_eq!(written, [vec![controls, found.clone(), inserted.clone()]]);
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
    let mut expected = [(found, 1), (inserted, 1), (select, READS)];
    expected.sort();
    assert_eq!(series, expected);

    assert_eq!(lines_with(&ended.stdout, &[MELT_QUOTES_QUERIES]), [""; 0]);
    for export in collector.exports().iter().filter(|export| export.path == "/v1/logs") {
        let bytes = String::from_utf8_lossy(&export.bytes);
        assert!(!bytes.contains(MELT_QUOTES_QUERIES), "{bytes}");
    }
    assert!(collector.logs().iter().all(|(_, record)| {
        !["INSERT", "SELECT"].contains(&crate::collector::body(record).as_str())
    }));
}

#[tokio::test]
async fn a_quote_s_invoice_request_is_tried_after_its_write_in_a_trace_of_its_own() {
    let collector = crate::collector::Collector::start().await;
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let booted = crate::booted::Booted::start(
        "a_quote_s_invoice_request",
        test_database.url(),
        &environment,
    )
    .await;

    let rest_address = booted.rest_address;
    let quoted = tokio::spawn(async move {
        let quote = r#"{"amount":8,"unit":"sat"}"#;
        crate::booted::rest(rest_address, "POST", "/v1/mint/quote/bolt11", &[], quote).await
    });
    let tried = tokio::time::timeout(crate::WAIT_MAX, async {
        let tried = "SELECT payload->>'quote_digest' FROM outbox
                     WHERE address = 'mint-invoice-requested' AND last_error IS NOT NULL";
        loop {
            if let Some(row) = client.query_opt(tried, &[]).await.unwrap() {
                return row.get::<_, String>(0);
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    let digest = tried.await.unwrap();
    crate::booted::record_invoice(test_database.url(), &digest, 1).await;
    let quoted = quoted.await.unwrap();
    assert!(quoted.starts_with("HTTP/1.1 200 OK\r\n"), "{quoted}");
    let ended = booted.terminate().await;
    ended.well();

    let said = lines_with(&ended.stdout, &["an outbox message failed, and goes back"]);
    assert_eq!(said.len(), 1, "{}", ended.stdout);
    assert!(said[0].contains("mint-invoice-requested"), "{}", said[0]);
    let spans = collector.spans();
    let request = span_named(&spans, "POST /v1/mint/quote/bolt11");
    let message = spans.iter().find(|(_, span)| span.name == "outbox message");
    let (_, message) = message.unwrap();
    let address = attribute(&message.attributes, "message.address");
    assert_eq!(address.as_deref(), Some("mint-invoice-requested"));
    assert_eq!(attribute(&message.attributes, "message.kind").as_deref(), Some("outside"));
    assert!(background_traces(&spans).contains(&message.trace_id));
    assert_ne!(message.trace_id, request.trace_id);
    let logged = collector.logs().into_iter().find(|(_, record)| {
        crate::collector::body(record) == "an outbox message failed, and goes back"
            && record.trace_id == message.trace_id
    });
    assert!(logged.is_some());
}

#[tokio::test]
async fn a_last_try_whose_claim_lapsed_is_buried_and_said_at_error() {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(
            "INSERT INTO outbox (address, payload, created_at, attempts, available_at, claim,
               tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency)
             VALUES ('melt-pay-requested', '{}', now() - INTERVAL '1 second', 12,
               now() - INTERVAL '1 second', uuidv7(), 12, 1000, 600000, 0, 'lasting',
               'concurrent')",
        )
        .await
        .unwrap();
    let booted =
        crate::booted::Booted::start("a_last_try_whose_claim_lapsed", test_database.url(), &[])
            .await;
    tokio::time::timeout(crate::WAIT_MAX, async {
        let dead = "SELECT count(*) FROM outbox WHERE dead_at IS NOT NULL";
        while client.query_one(dead, &[]).await.unwrap().get::<_, i64>(0) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let ended = booted.terminate().await;
    ended.well();

    let said = lines_with(&ended.stdout, &[" ERROR ", "outbox messages are dead", "buried=1"]);
    assert_eq!(said.len(), 1, "{}", ended.stdout);
}

#[tokio::test]
async fn a_try_whose_claim_lapsed_is_released_and_said_at_warn() {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let payload = format!(r#"{{"quote_digest_hex": "{}", "state_version": 0}}"#, "ab".repeat(32));
    let sent = format!(
        "INSERT INTO outbox (address, payload, created_at, attempts, available_at, claim,
           tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency)
         VALUES ('melt-pay-requested', '{payload}', now() - INTERVAL '1 second', 1,
           now() - INTERVAL '1 second', uuidv7(), 12, 1000, 600000, 0, 'lasting', 'concurrent')"
    );
    client.batch_execute(&sent).await.unwrap();
    let booted =
        crate::booted::Booted::start("a_try_whose_claim_lapsed", test_database.url(), &[]).await;
    tokio::time::timeout(crate::WAIT_MAX, async {
        let count = "SELECT count(*) FROM outbox";
        while client.query_one(count, &[]).await.unwrap().get::<_, i64>(0) > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let ended = booted.terminate().await;
    ended.well();

    let said = lines_with(
        &ended.stdout,
        &[" WARN ", "outbox messages had lapsed claims released", "released=1"],
    );
    assert_eq!(said.len(), 1, "{}", ended.stdout);
}

#[tokio::test]
async fn a_message_past_its_expiry_is_left_expired_and_said_at_warn() {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let sent =
        "INSERT INTO outbox (address, payload, created_at, attempts, available_at, expires_at,
           tries_max, pause_first_ms, pause_max_ms, revivals, kind, concurrency)
                VALUES ('mint-invoice-requested', '{}', now() - INTERVAL '1 minute', 0,
                  now() - INTERVAL '1 minute', now() - INTERVAL '1 second', 12, 1000, 600000, 0,
                  'expiring', 'concurrent')
                RETURNING id";
    let id: i64 = client.query_one(sent, &[]).await.unwrap().get(0);
    let booted =
        crate::booted::Booted::start("a_message_past_its_expiry", test_database.url(), &[]).await;
    tokio::time::timeout(crate::WAIT_MAX, async {
        let expired = "SELECT count(*) FROM outbox WHERE expired_at IS NOT NULL";
        while client.query_one(expired, &[]).await.unwrap().get::<_, i64>(0) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let ended = booted.terminate().await;
    ended.well();

    let id = format!("message.id={id}");
    let said = lines_with(&ended.stdout, &[" WARN ", "an outbox message expired", &id]);
    assert_eq!(said.len(), 1, "{}", ended.stdout);
    assert!(said[0].contains("mint-invoice-requested"), "{}", said[0]);
}

#[tokio::test]
async fn a_statement_that_a_unique_key_refuses_says_so_on_its_event_and_its_point() {
    let collector = crate::collector::Collector::start().await;
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute("CREATE UNIQUE INDEX melt_quotes_amount ON melt_quotes (amount)")
        .await
        .unwrap();
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let _leader = leader_elsewhere(test_database.url()).await;
    disable_quote_and_solvency_crons(test_database.url()).await;
    let booted = crate::booted::Booted::start(
        "a_statement_a_unique_key_refuses",
        test_database.url(),
        &environment,
    )
    .await;

    crate::booted::melt_quote(booted.rest_address, 100, 0x11).await;
    let json = crate::booted::melt_quote_json(100, 0x22);
    let taken =
        crate::booted::rest(booted.rest_address, "POST", "/v1/melt/quote/bolt11", &[], &json).await;
    assert!(taken.starts_with("HTTP/1.1 500 Internal Server Error\r\n"), "{taken}");
    booted.terminate().await.well();

    let controls = operational_controls_current();
    let found = melt_quote_found_by_payment_hash();
    let inserted = melt_quote_inserted(None);
    let refused = melt_quote_inserted(Some("unique_violation"));
    let mut writes = statements_of(&collector.spans(), "write transaction");
    writes.sort();
    assert_eq!(
        writes,
        [
            vec![controls.clone(), found.clone(), inserted.clone()],
            vec![controls, found.clone(), refused.clone()],
        ]
    );
    let series = operation_series(&collector.metrics());
    let mut expected = [(found, 2), (inserted, 1), (refused, 1)];
    expected.sort();
    assert_eq!(series, expected);
}

const PROOF_SECRET: &str = "the-secret-of-a-proof";
const PASSWORD: &str = "the-password-of-the-database-url";
const HEADER: &str = "the-value-of-the-exporters-header";

const SECRETS: [&str; 10] = [
    PROOF_SECRET,
    PASSWORD,
    HEADER,
    crate::SENSITIVE.1,
    crate::REGULAR.1,
    crate::TOTP.1,
    crate::ADMIN_LOG.1,
    crate::BLIND_INDEX.1,
    crate::MINT_SEED.1,
    crate::LND_MACAROON.1,
];

#[tokio::test]
async fn no_secret_is_exported_or_written() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let headers = format!("authorization=Bearer%20{HEADER}");
    let environment = [
        ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()),
        ("OTEL_EXPORTER_OTLP_HEADERS", headers.as_str()),
        ("RUST_LOG", "trace"),
    ];
    let test_database = database::testing::test_database().await;
    let url = test_database.url();
    let separator = if url.contains('?') { '&' } else { '?' };
    let reached = format!("{url}{separator}password={PASSWORD}");
    let mut booted =
        crate::booted::Booted::start("no_secret_reached", &reached, &environment).await;
    let address = booted.rest_address;
    let keyset_id = crate::booted::active_keyset(address).await;
    let keys = crate::booted::rest(address, "GET", &format!("/v1/keys/{keyset_id}"), &[], "").await;
    let keys = crate::booted::body(&keys);
    let public_key = cashu::Point::from_hex(keys["keysets"][0]["keys"]["8"].as_str().unwrap());
    let quote = crate::booted::paid_quote(test_database.url(), 8).await;
    let json = crate::booted::mint_json(&quote, &keyset_id, 8, PROOF_SECRET);
    let minted = crate::booted::rest(address, "POST", "/v1/mint/bolt11", &[], &json).await;
    assert!(minted.starts_with("HTTP/1.1 200 OK\r\n"), "{minted}");
    let signed = crate::booted::body(&minted)["signatures"][0]["C_"].as_str().unwrap().to_owned();
    let (blinding, _) = crate::booted::blinded(PROOF_SECRET);
    let signed = cashu::Point::from_hex(&signed).unwrap();
    let proof = cashu::unblind(&signed, &blinding, &public_key.unwrap()).unwrap();
    let swap = |label: &str| {
        let (_, output) = crate::booted::blinded(label);
        let input = serde_json::json!({
            "amount": 8, "id": keyset_id, "secret": PROOF_SECRET, "C": proof.to_hex(),
        });
        let output = serde_json::json!({ "amount": 8, "id": keyset_id, "B_": output.to_hex() });
        serde_json::json!({ "inputs": [input], "outputs": [output] }).to_string()
    };
    let swapped = crate::booted::rest(address, "POST", "/v1/swap", &[], &swap("swapped")).await;
    assert!(swapped.starts_with("HTTP/1.1 200 OK\r\n"), "{swapped}");
    let spent = crate::booted::rest(address, "POST", "/v1/swap", &[], &swap("spent")).await;
    assert!(spent.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{spent}");
    health_check(booted.channel().await, None).await;
    let reached = booted.terminate().await;

    let unreached = format!("postgres://serialmint:{PASSWORD}@127.0.0.1:1/serialmint");
    let unreached =
        crate::booted::Booted::refused("no_secret_unreached", &unreached, &environment).await;

    reached.well();
    assert_eq!(unreached.stderr, "");
    for ended in [&reached, &unreached] {
        for secret in SECRETS {
            assert!(!ended.stdout.contains(secret), "{secret} on stdout");
        }
    }
    let failed = [" ERROR ", "the migrations' lock: connecting: error connecting to server"];
    assert_eq!(lines_with(&unreached.stdout, &failed).len(), 1);

    let spans = collector.spans();
    let swaps = spans.iter().filter(|(_, span)| span.name == "POST /v1/swap");
    assert_eq!(swaps.count(), 2, "{:?}", names(&spans));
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

#[tokio::test]
async fn a_log_just_before_sigterm_reaches_the_collector() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let booted =
        crate::booted::Booted::start_on_its_own("a_log_just_before_sigterm", &environment).await;
    let response = crate::booted::rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
    booted.terminate().await.well();

    let logs = collector.logs();
    let requests: Vec<_> = logs
        .iter()
        .filter(|(_, record)| crate::collector::body(record) == "HTTP request")
        .collect();
    assert_eq!(requests.len(), 1, "{logs:?}");
}

#[tokio::test]
async fn with_the_collector_down_the_server_serves_and_exits() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    serves_and_exits_well("with_the_collector_down", &endpoint).await;
}

#[tokio::test]
async fn with_the_collector_hung_the_server_serves_and_exits() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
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
    let mut booted = crate::booted::Booted::start_on_its_own(name, &environment).await;
    health_check(booted.channel().await, None).await;
    let response = crate::booted::rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
    booted.terminate().await.well();
}

#[tokio::test]
async fn an_idle_server_exports_no_spans_or_logs() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()), ("RUST_LOG", "trace")];
    let test_database = database::testing::test_database().await;
    let keys = [
        "expire-passkey-challenges",
        "expire-totp-enrolments",
        "prune-cron-runs",
        "prune-expired-outbox",
    ];
    disable_quote_and_solvency_crons(test_database.url()).await;
    let booted =
        crate::booted::Booted::start("an_idle_server", test_database.url(), &environment).await;
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    booted.terminate().await.well();

    let spans = collector.spans();
    assert_eq!(names(&without_background(&spans)), ["read transaction"; 2]);
    assert_eq!(traces_of(&spans, KEY_CHECK).len(), 1);
    assert_eq!(traces_of(&spans, KEYSET_BOOT).len(), 1);
    assert_eq!(traces_of(&spans, CRON_SWITCHES).len(), 1);
    assert_eq!(traces_of(&spans, LIGHTNING_NODE_CHECK).len(), 1);
    let passes = spans.iter().filter(|(_, span)| span.name == OUTBOX_CLAIM);
    let claimed: Vec<_> =
        passes.map(|(_, span)| attribute(&span.attributes, "outbox.claimed")).collect();
    assert_eq!(claimed, [Some("0".to_owned())]);
    assert_eq!(traces_of(&spans, OUTBOX_MAINTENANCE).len(), 1);
    let slots = spans.iter().filter(|(_, span)| span.name == CRON_SLOT);
    let claimed: std::collections::BTreeSet<_> = slots
        .filter(|(_, span)| attribute(&span.attributes, "cron.run").as_deref() == Some("claimed"))
        .filter_map(|(_, span)| attribute(&span.attributes, "cron.key"))
        .collect();
    assert_eq!(claimed, std::collections::BTreeSet::from(keys.map(str::to_owned)));
    let runs_on: std::collections::BTreeSet<_> = spans
        .iter()
        .filter(|(_, span)| {
            span.name == CRON_SLOT
                && !attribute(&span.attributes, "cron.key")
                    .as_deref()
                    .is_some_and(|key| QUOTE_AND_SOLVENCY_CRONS.contains(&key))
        })
        .map(|(_, span)| attribute(&span.attributes, "cron.run"))
        .collect();
    let on = std::collections::BTreeSet::from(["claimed", "taken"].map(|run| Some(run.to_owned())));
    assert!(runs_on.is_subset(&on), "{runs_on:?}");
    let runs_off: std::collections::BTreeSet<_> = spans
        .iter()
        .filter(|(_, span)| {
            span.name == CRON_SLOT
                && attribute(&span.attributes, "cron.key")
                    .as_deref()
                    .is_some_and(|key| QUOTE_AND_SOLVENCY_CRONS.contains(&key))
        })
        .map(|(_, span)| attribute(&span.attributes, "cron.run"))
        .collect();
    assert_eq!(runs_off, std::collections::BTreeSet::from([Some("switched-off".to_owned())]));

    let background = background_traces(&spans);
    let (of_background, others): (Vec<_>, Vec<_>) =
        collector.logs().into_iter().partition(|(_, record)| background.contains(&record.trace_id));
    let passes: std::collections::BTreeSet<_> = spans
        .iter()
        .filter(|(_, span)| [OUTBOX_CLAIM, OUTBOX_MAINTENANCE].contains(&span.name.as_str()))
        .map(|(_, span)| span.trace_id.clone())
        .collect();
    let (of_passes, of_crons): (Vec<_>, Vec<_>) =
        of_background.into_iter().partition(|(_, record)| passes.contains(&record.trace_id));
    assert_eq!(of_passes.len(), 0, "{of_passes:?}");
    let of_crons: std::collections::BTreeSet<_> =
        of_crons.iter().map(|(_, record)| crate::collector::body(record)).collect();
    for ran in ["cron run started", "cron run ended"] {
        assert!(of_crons.contains(ran), "{ran}: {of_crons:?}");
    }
    let logs: std::collections::BTreeSet<_> =
        others.iter().map(|(_, record)| crate::collector::body(record)).collect();
    let boot_and_stop = [
        "migrated",
        "the keys are the database's",
        "the keysets are ready",
        "LND is reachable",
        "MINT_LIABILITIES_MAX is unset, so outstanding ecash has no cap",
        DISABLED_WARNING,
        "gRPC listening",
        "REST listening",
        "admin gRPC listening",
        "leading",
        "draining",
        "the leader's tasks stopped, so its lock goes",
    ];
    assert_eq!(logs, std::collections::BTreeSet::from(boot_and_stop.map(str::to_owned)));
    let mut warnings =
        others.iter().filter(|(_, record)| crate::collector::body(record) == DISABLED_WARNING);
    let (_, warning) = warnings.next().expect("startup warning for disabled crons");
    assert!(warnings.next().is_none());
    assert_eq!(warning.severity_text, "WARN");
    assert_eq!(attribute(&warning.attributes, "count").as_deref(), Some("4"));
    assert_eq!(
        attribute(&warning.attributes, "crons").as_deref(),
        Some("settle-mint-invoices, settle-pending-melts, expire-quotes, check-solvency")
    );
}

#[tokio::test]
async fn otlp_logs_off_leaves_the_rest() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment =
        [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()), ("OTEL_LOGS_EXPORTER", "none")];
    let booted = crate::booted::Booted::start_on_its_own("otlp_logs_off", &environment).await;
    let response = crate::booted::rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
    let ended = booted.terminate().await;
    ended.well();

    let paths: std::collections::BTreeSet<_> = collector.paths().into_iter().collect();
    assert_eq!(
        paths,
        std::collections::BTreeSet::from(["/v1/metrics", "/v1/traces"].map(str::to_owned))
    );
    span_named(&collector.spans(), "GET /healthz");
    assert_eq!(lines_with(&ended.stdout, &["HTTP request", "route=\"/healthz\""]).len(), 1);
}

const ADMIN_EMAIL: &str = "the-admin@example.com";
const WRONG_PASSWORD: &str = "the-wrong-password-of-the-admin";
const NEW_PASSWORD: &str = "the-new-password-of-the-admin";

pub(crate) type AdminClient =
    crate::admin_proto::admin_service_client::AdminServiceClient<tonic::transport::Channel>;

pub(crate) fn with_token<T>(message: T, token: &str) -> tonic::Request<T> {
    let mut request = tonic::Request::new(message);
    request.metadata_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
}

pub(crate) async fn sign_in(
    client: &mut AdminClient,
    email: &str,
    password: &str,
) -> Result<crate::admin_proto::SignInResponse, tonic::Status> {
    let request = crate::admin_proto::SignInRequest {
        email: email.to_owned(),
        password: password.to_owned(),
        second_factor: Some(crate::admin_proto::sign_in_request::SecondFactor::None(())),
    };
    client.sign_in(request).await.map(tonic::Response::into_inner)
}

fn contains_totp_code(text: &str, code: &str) -> bool {
    let embedded = |c: char| c.is_ascii_alphanumeric() || c == char::REPLACEMENT_CHARACTER;
    text.match_indices(code).any(|(index, _)| {
        let before = &text[..index];
        let after = &text[index + code.len()..];
        if before.ends_with(embedded) || before.ends_with('.') || after.starts_with(embedded) {
            return false;
        }
        let window_fields = [" max_buffer_size=", " size_increment: ", " inc=", " sz="];
        !text.contains(" h2::") || !window_fields.iter().any(|field| before.ends_with(field))
    })
}

#[test]
fn totp_codes_match_whole_values_in_telemetry() {
    let code = "012345";
    let line = "2026-12-17T19:08:07.012345Z INFO gRPC request";
    assert!(!contains_totp_code(line, code), "timestamp on stdout");
    assert!(!contains_totp_code("trace_id=fa012345b2f37190", code));
    assert!(contains_totp_code("totp_code=\"012345\"", code));
    assert!(contains_totp_code("code=012345", code));
    assert!(contains_totp_code("code 012345.", code));
    assert!(contains_totp_code(&format!("\x06{code}"), code));
    assert!(!contains_totp_code("duration=0.012345", code));
    assert!(!contains_totp_code("size=1012345", code));
    assert!(!contains_totp_code("trace_id=012345abc", code));
    let flow = "TRACE h2::proto::streams::flow_control: inc_window; sz=123456";
    assert!(!contains_totp_code(flow, "123456"));
    assert!(contains_totp_code(&format!("{flow} code=123456"), "123456"));
    let bucket = 0.3_f64.to_le_bytes();
    assert!(!contains_totp_code(&String::from_utf8_lossy(&bucket), "333333"));
}

#[tokio::test]
async fn no_admin_password_token_or_email_is_exported_or_written() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()), ("RUST_LOG", "trace")];
    let test_database = database::testing::test_database().await;
    let name = "no_admin_secret";
    let made = crate::admin::run(
        name,
        test_database.url(),
        crate::admin::KEYS,
        &format!("{ADMIN_EMAIL}\n"),
    )
    .await;
    assert!(made.status.success(), "{made:?}");
    let stdout = String::from_utf8(made.stdout).unwrap();
    let password = stdout.lines().find_map(|line| line.strip_prefix("password: ")).unwrap();
    let booted = crate::booted::Booted::start(name, test_database.url(), &environment).await;
    let mut client =
        AdminClient::connect(format!("http://{}", booted.admin_address)).await.unwrap();

    for (email, password) in [(ADMIN_EMAIL, WRONG_PASSWORD), ("someone-else@example.com", password)]
    {
        let refused = sign_in(&mut client, email, password).await.err().unwrap();
        assert_eq!(refused.code(), tonic::Code::Unauthenticated);
    }
    let token = sign_in(&mut client, ADMIN_EMAIL, password).await.unwrap().session_token;
    let early = client
        .who_am_i(with_token(crate::admin_proto::WhoAmIRequest {}, &token))
        .await
        .unwrap()
        .into_inner();
    assert!(early.password_must_change);
    let refused =
        client.enrol_totp(with_token(crate::admin_proto::EnrolTotpRequest {}, &token)).await;
    assert_eq!(refused.err().unwrap().code(), tonic::Code::PermissionDenied);
    let change = crate::admin_proto::ChangePasswordRequest {
        current_password: password.to_owned(),
        new_password: NEW_PASSWORD.to_owned(),
        second_factor: Some(crate::admin_proto::change_password_request::SecondFactor::None(())),
    };
    client.change_password(with_token(change, &token)).await.unwrap();
    let after = client
        .who_am_i(with_token(crate::admin_proto::WhoAmIRequest {}, &token))
        .await
        .unwrap()
        .into_inner();
    assert!(!after.password_must_change);
    let synced = crate::admin::run_command_args(
        "no_admin_secret_sync",
        &["sync-permissions", "--yes"],
        test_database.url(),
        crate::admin::KEYS,
        &format!("{ADMIN_EMAIL}\n"),
    )
    .await;
    assert!(synced.status.success());
    let listed = client
        .list_admins(with_token(
            crate::admin_proto::ListAdminsRequest {
                after: None,
                active_only: None,
                redact_personal_data: None,
            },
            &token,
        ))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(listed.admins.len(), 1);
    assert_eq!(listed.admins[0].email, ADMIN_EMAIL);
    let enrol = with_token(crate::admin_proto::EnrolTotpRequest {}, &token);
    let uri = client.enrol_totp(enrol).await.unwrap().into_inner().otpauth_uri;
    let secret = totp::testing::secret_of_uri(&uri);
    let (_, base32) = uri.split_once("secret=").unwrap();
    let base32 = base32.split('&').next().unwrap().to_owned();
    #[expect(clippy::disallowed_methods, reason = "the server's wall clock, as an app reads it")]
    let now = time::OffsetDateTime::now_utc();
    let step = totp::Step::at(now.unix_timestamp()).unwrap();
    let confirming = totp::testing::code_text(&secret, step);
    let confirm = crate::admin_proto::ConfirmTotpRequest {
        password: NEW_PASSWORD.to_owned(),
        totp_code: confirming.clone(),
    };
    let codes = client.confirm_totp(with_token(confirm, &token)).await.unwrap().into_inner();
    let signing_in = totp::testing::code_text(&secret, totp::Step::new(step.get() + 1));
    let request = crate::admin_proto::SignInRequest {
        email: ADMIN_EMAIL.to_owned(),
        password: NEW_PASSWORD.to_owned(),
        second_factor: Some(crate::admin_proto::sign_in_request::SecondFactor::TotpCode(
            signing_in.clone(),
        )),
    };
    let totp_token = client.sign_in(request).await.unwrap().into_inner().session_token;
    let proven = crate::admin_proto::PasswordProof {
        password: NEW_PASSWORD.to_owned(),
        second_factor: Some(crate::admin_proto::password_proof::SecondFactor::RecoveryCode(
            codes.recovery_codes[0].clone(),
        )),
    };
    let remove = crate::admin_proto::RemoveTotpRequest {
        proof: Some(crate::admin_proto::StepUpProof {
            by: Some(crate::admin_proto::step_up_proof::By::Password(proven)),
        }),
    };
    client.remove_totp(with_token(remove, &totp_token)).await.unwrap();
    let sign_out = with_token(crate::admin_proto::SignOutRequest {}, &totp_token);
    client.sign_out(sign_out).await.unwrap();
    let ended = booted.terminate().await;

    ended.well();
    let mut secrets =
        vec![ADMIN_EMAIL, "someone-else", password, WRONG_PASSWORD, NEW_PASSWORD, &token];
    secrets.extend([uri.as_str(), &base32, &totp_token]);
    secrets.extend(codes.recovery_codes.iter().map(String::as_str));
    for secret in &secrets {
        assert!(!ended.stdout.contains(secret), "{secret} on stdout");
    }
    let totp_codes = [confirming.as_str(), signing_in.as_str()];
    for line in ended.stdout.lines() {
        for code in totp_codes {
            assert!(!contains_totp_code(line, code), "TOTP code on stdout");
        }
    }
    let requests = collector.spans();
    let methods: std::collections::BTreeSet<_> = requests
        .iter()
        .filter(|(_, span)| span.name.starts_with("serialmint.admin.v1.AdminService/"))
        .map(|(_, span)| span.name.clone())
        .collect();
    assert_eq!(methods.len(), 8, "{methods:?}");
    for export in collector.exports() {
        let bytes = String::from_utf8_lossy(&export.bytes);
        for code in totp_codes {
            assert!(!contains_totp_code(&bytes, code), "TOTP code in {}", export.path);
        }
        for secret in &secrets {
            assert!(!bytes.contains(secret), "{secret} in {}", export.path);
        }
    }
}

#[tokio::test]
async fn each_served_pool_and_the_lightning_client_export_their_metrics() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [
        crate::MCP_SOCKET,
        ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()),
        ("LND_PAY_MACAROON", "0f0e0d0c0b0a0908"),
    ];
    let test_database = database::testing::test_database().await;
    let booted = crate::booted::Booted::start(
        "each_served_pool_and_the_lightning_client_export_their_metrics",
        test_database.url(),
        &environment,
    )
    .await;

    crate::booted::melt_quote(booted.rest_address, 100, 0x11).await;
    let mut admin = AdminClient::connect(format!("http://{}", booted.admin_address)).await.unwrap();
    let refused =
        sign_in(&mut admin, "missing@example.com", "wrong-password-1").await.err().unwrap();
    assert_eq!(refused.code(), tonic::Code::Unauthenticated);
    let unknown = format!("Bearer serialmint_mcp_{}", "A".repeat(43));
    let headers = [("Authorization", unknown.as_str())];
    let mcp_address = booted.mcp_address().await;
    let refused = crate::booted::rest(mcp_address, "POST", "/mcp", &headers, "{}").await;
    assert!(refused.starts_with("HTTP/1.1 401 Unauthorized\r\n"), "{refused}");
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let active_pools = "SELECT count(DISTINCT application_name) FROM pg_stat_activity
                        WHERE datname = current_database()
                          AND application_name IN ('admin', 'crons', 'mcp', 'outbox', 'public')";
    tokio::time::timeout(crate::WAIT_MAX, async {
        while client.query_one(active_pools, &[]).await.unwrap().get::<_, i64>(0) < 5 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let solvency_finished = "SELECT count(*) FROM cron_runs
                             WHERE key = 'check-solvency' AND finished_at IS NOT NULL";
    tokio::time::timeout(crate::WAIT_MAX, async {
        while client.query_one(solvency_finished, &[]).await.unwrap().get::<_, i64>(0) < 1 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    booted.subscribed().await;
    booted.terminate().await.well();

    let metrics = collector.metrics();
    let wait_pools: std::collections::BTreeSet<String> =
        histogram_points(&metrics, "db.client.connection.wait_time")
            .into_iter()
            .filter_map(|point| attribute(&point, "db.client.connection.pool.name"))
            .collect();
    let expected = std::collections::BTreeSet::from(
        ["admin", "crons", "mcp", "outbox", "public"].map(str::to_owned),
    );
    assert_eq!(wait_pools, expected);

    let count_pools: std::collections::BTreeSet<String> = metrics
        .iter()
        .filter(|(_, metric)| metric.name == "db.client.connection.count")
        .filter_map(|(_, metric)| match &metric.data {
            Some(opentelemetry_proto::tonic::metrics::v1::metric::Data::Sum(sum)) => Some(sum),
            _ => None,
        })
        .flat_map(|sum| &sum.data_points)
        .filter_map(|point| attribute(&point.attributes, "db.client.connection.pool.name"))
        .collect();
    assert_eq!(count_pools, expected);

    let lightning =
        histogram_counts(&metrics, "serialmint.lightning.call.duration", &DURATION_BUCKETS);
    let subscribed = lightning.iter().any(|(point, _)| {
        attribute(point, "lightning.operation").as_deref() == Some("subscribe_settled")
    });
    assert!(subscribed, "{lightning:?}");
    let paying_account = lightning.iter().any(|(point, _)| {
        attribute(point, "lightning.operation").as_deref() == Some("paying_account_balance")
            && attribute(point, "error.type").as_deref() == Some("unavailable")
    });
    assert!(paying_account, "{lightning:?}");
}

#[tokio::test]
async fn a_remote_database_that_declines_tls_is_served_warned_of_and_counted() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let test_database = database::testing::test_database().await;
    let tls = crate::postgres::Tls::Declined;
    let remote = crate::postgres::RemotePostgres::start(test_database.url(), tls).await;
    let name = "a_remote_database_that_declines_tls";
    let booted = crate::booted::Booted::start(name, &remote.url("prefer"), &environment).await;
    let ended = booted.terminate().await;
    ended.well();
    let warnings = lines_with(&ended.stdout, &["WARN", "DATABASE_URL has sslmode=prefer"]);
    assert_eq!(warnings.len(), 1, "{}", ended.stdout);

    let metrics = collector.metrics();
    let metric = "serialmint.database.connections_opened";
    for (key, value) in [
        ("connection.transport", "plaintext"),
        ("connection.target", "remote"),
        ("connection.sslmode", "prefer"),
    ] {
        let opened = counter(&metrics, metric, key, value);
        assert!(opened.is_some_and(|opened| opened > 0), "{key}={value}: {opened:?}");
    }
    assert_eq!(counter(&metrics, metric, "connection.transport", "tls"), None);
}

const CONNECTIONS_PER_IP_MAX: usize = 64;

const CLIENT_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

const CLOSED_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

const OPEN_FOR: std::time::Duration = std::time::Duration::from_secs(1);

const _: () = assert!(CLOSED_WITHIN.as_nanos() < CLIENT_WAIT_MAX.as_nanos());

#[tokio::test]
async fn each_listener_counts_and_warns_of_the_connections_past_its_per_ip_cap() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [crate::MCP_SOCKET, ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let name = "each_listener_counts_past_its_per_ip_cap";
    let booted = crate::booted::Booted::start_on_its_own(name, &environment).await;

    let excess = [
        ("rest", booted.rest_address, 1),
        ("grpc", booted.grpc_address, 2),
        ("admin_grpc", booted.admin_address, 3),
        ("mcp", booted.mcp_address().await, 4),
    ];
    for (listener, address, excess) in excess {
        let mut held = Vec::with_capacity(CONNECTIONS_PER_IP_MAX);
        for _ in 0..CONNECTIONS_PER_IP_MAX {
            held.push(connect_from_another_address(address).await);
        }
        for _ in 0..excess {
            let mut past_the_cap = connect_from_another_address(address).await;
            assert!(is_closed_within(CLOSED_WITHIN, &mut past_the_cap).await, "{listener}");
        }
        assert!(!is_closed_within(OPEN_FOR, held.last_mut().unwrap()).await, "{listener}");
    }
    let ended = booted.terminate().await;
    ended.well();

    let rejected = listener_rejections(&collector.metrics());
    let expected = excess.iter().flat_map(|(listener, _, excess)| {
        [("per_ip_cap", *excess), ("peer_addr_unavailable", 0)]
            .map(|(reason, count)| (((*listener).to_owned(), reason.to_owned()), count))
    });
    assert_eq!(rejected, expected.collect());
    let warnings = lines_with(&ended.stdout, &[" WARN ", "TRUSTED_PROXIES", "peer=127.0.0.2 "]);
    assert_eq!(warnings.len(), excess.len(), "{}", ended.stdout);
    for (listener, _, _) in excess {
        let named = format!("listener=\"{listener}\" ");
        assert!(warnings.iter().any(|line| line.contains(&named)), "{warnings:?}");
    }
}

#[tokio::test]
async fn no_listener_caps_the_connections_of_a_trusted_proxy_by_address() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [
        crate::MCP_SOCKET,
        ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()),
        ("TRUSTED_PROXIES", "127.0.0.2/32"),
    ];
    let name = "no_listener_caps_a_trusted_proxy";
    let booted = crate::booted::Booted::start_on_its_own(name, &environment).await;

    let mcp_address = booted.mcp_address().await;
    for address in [booted.rest_address, booted.grpc_address, booted.admin_address, mcp_address] {
        let mut held = Vec::with_capacity(CONNECTIONS_PER_IP_MAX + 1);
        for _ in 0..=CONNECTIONS_PER_IP_MAX {
            held.push(connect_from_another_address(address).await);
        }
        assert!(!is_closed_within(OPEN_FOR, held.last_mut().unwrap()).await, "{address}");
    }
    let ended = booted.terminate().await;
    ended.well();

    let rejected = listener_rejections(&collector.metrics());
    assert_eq!(rejected.len(), 8, "{rejected:?}");
    assert!(rejected.values().all(|count| *count == 0), "{rejected:?}");
    assert_eq!(lines_with(&ended.stdout, &["TRUSTED_PROXIES"]), Vec::<&str>::new());
}

#[tokio::test]
async fn active_circuit_breakers_are_said_at_boot_and_exported_until_cleared() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let test_database = database::testing::test_database().await;
    let name = "active_circuit_breakers";
    let stdin = format!("{ADMIN_EMAIL}\n");
    let made = crate::admin::run(name, test_database.url(), crate::admin::KEYS, &stdin).await;
    assert!(made.status.success(), "{made:?}");
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let pause_minting = "INSERT INTO operational_controls
                           (id, mint_disabled, melt_disabled, state_version, changed_at,
                            changed_by_admin_user_id)
                         SELECT TRUE, TRUE, FALSE, 1, now(), id FROM admin_users";
    assert_eq!(client.execute(pause_minting, &[]).await.unwrap(), 1);

    let states = |mint, melt| {
        std::collections::BTreeMap::from([("mint".to_owned(), mint), ("melt".to_owned(), melt)])
    };
    let booted = crate::booted::Booted::start(name, test_database.url(), &environment).await;
    booted.terminate().await.well();
    assert_eq!(disabled_controls(&collector.metrics()), Some(states(1, 0)));

    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let booted = crate::booted::Booted::start(name, test_database.url(), &environment).await;

    let pause_melting_instead = "UPDATE operational_controls
                                 SET mint_disabled = FALSE, melt_disabled = TRUE,
                                     state_version = 2";
    assert_eq!(client.execute(pause_melting_instead, &[]).await.unwrap(), 1);
    let channel = database::listen::Channel::Watch.name();
    let payload = features::operational_controls::NOTIFY_PAYLOAD;
    client.execute("SELECT pg_notify($1, $2)", &[&channel, &payload]).await.unwrap();
    booted.line("circuit breaker activated").await;
    booted.terminate().await.well();
    assert_eq!(disabled_controls(&collector.metrics()), Some(states(0, 1)));

    let mut logs = collector.logs();
    logs.sort_by_key(|(_, record)| (record.time_unix_nano, record.observed_time_unix_nano));
    let said: Vec<_> = logs
        .iter()
        .map(|(_, record)| {
            let attributes = ["count", "controls", "control"];
            let attributes = attributes.map(|key| attribute(&record.attributes, key));
            (record.severity_text.as_str(), crate::collector::body(record), attributes)
        })
        .filter(|(_, body, _)| body.contains("circuit breaker"))
        .collect();
    let text = |value: &str| Some(value.to_owned());
    assert_eq!(
        said,
        [
            ("WARN", "circuit breakers are active".to_owned(), [text("1"), text("mint"), None]),
            ("INFO", "circuit breaker cleared".to_owned(), [None, None, text("mint")]),
            ("WARN", "circuit breaker activated".to_owned(), [None, None, text("melt")]),
        ]
    );
}
