use std::{
    borrow::Cow,
    collections::BTreeSet,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::{Duration, Instant},
};

use http::{Extensions, HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use http_body::{Body, Frame, SizeHint};
use opentelemetry::{
    KeyValue,
    metrics::{Histogram, Meter},
    propagation::TextMapPropagator as _,
    trace::{TraceContextExt as _, TraceId},
};
use opentelemetry_http::HeaderExtractor;
use opentelemetry_sdk::propagation::TraceContextPropagator;
use pin_project_lite::pin_project;
use tower::{Layer, Service};
use tracing::{Span, field::Empty};
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

const GRPC_STATUS: &str = "grpc-status";

const GRPC_CODES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

#[derive(Clone, Copy, Debug, PartialEq)]
struct GrpcCode(u8);

impl GrpcCode {
    const UNKNOWN: Self = Self(2);

    fn of(value: &HeaderValue) -> Self {
        let digits = value.as_bytes();
        let canonical = digits.iter().all(u8::is_ascii_digit)
            && (digits.len() == 1 || digits.first() != Some(&b'0'));
        let code = value.to_str().ok().filter(|_| canonical).and_then(|text| text.parse().ok());
        code.filter(|&code| usize::from(code) < GRPC_CODES.len()).map_or(Self::UNKNOWN, Self)
    }

    fn name(self) -> &'static str {
        #[expect(clippy::expect_used, reason = "made by `of` and `UNKNOWN`, each in the table")]
        let name = GRPC_CODES.get(usize::from(self.0)).expect("a code that gRPC names");
        name
    }

    const fn is_server_error(self) -> bool {
        matches!(self.0, 2 | 4 | 12 | 13 | 14 | 15)
    }
}

const HTTP_METHODS: [Method; 9] = [
    Method::CONNECT,
    Method::DELETE,
    Method::GET,
    Method::HEAD,
    Method::OPTIONS,
    Method::PATCH,
    Method::POST,
    Method::PUT,
    Method::TRACE,
];

const OTHER: &str = "_OTHER";

const DURATION_BUCKETS: [f64; 14] =
    [0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0];

pub type RouteOf = for<'a> fn(&'a Extensions) -> Option<&'a str>;

#[derive(Clone)]
pub struct Requests {
    protocol: Protocol,
    duration: Histogram<f64>,
}

impl Requests {
    pub fn grpc(meter: &Meter, methods: impl IntoIterator<Item = String>) -> Self {
        let duration = meter
            .f64_histogram("rpc.server.call.duration")
            .with_description("How long each call to the server took")
            .with_unit("s")
            .with_boundaries(DURATION_BUCKETS.to_vec())
            .build();
        let methods = Arc::new(methods.into_iter().collect());
        Self { protocol: Protocol::Grpc { methods }, duration }
    }

    pub fn http(meter: &Meter, route_of: RouteOf) -> Self {
        let duration = meter
            .f64_histogram("http.server.request.duration")
            .with_description("How long each request to the server took")
            .with_unit("s")
            .with_boundaries(DURATION_BUCKETS.to_vec())
            .build();
        Self { protocol: Protocol::Http { route_of }, duration }
    }
}

#[derive(Clone)]
enum Protocol {
    Grpc { methods: Arc<BTreeSet<String>> },
    Http { route_of: RouteOf },
}

impl<S> Layer<S> for Requests {
    type Service = Traced<S>;

    fn layer(&self, inner: S) -> Traced<S> {
        Traced { inner, requests: self.clone() }
    }
}

#[derive(Clone)]
pub struct Traced<S> {
    inner: S,
    requests: Requests,
}

impl<S, RequestBody, ResponseBody> Service<Request<RequestBody>> for Traced<S>
where
    S: Service<Request<RequestBody>, Response = Response<ResponseBody>>,
{
    type Response = Response<TracedBody<ResponseBody>>;
    type Error = S::Error;
    type Future = TracedFuture<S::Future>;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, request: Request<RequestBody>) -> Self::Future {
        let record = Record::new(&self.requests, &request);
        let span = record.span.clone();
        let inner = span.in_scope(|| self.inner.call(request));
        TracedFuture { inner, span, record: Some(record) }
    }
}

pin_project! {
    pub struct TracedFuture<F> {
        #[pin]
        inner: F,
        span: Span,
        record: Option<Record>,
    }
}

impl<F, B, E> Future for TracedFuture<F>
where
    F: Future<Output = Result<Response<B>, E>>,
{
    type Output = Result<Response<TracedBody<B>>, E>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        let entered = this.span.enter();
        let response = ready!(this.inner.poll(context));
        drop(entered);
        #[expect(clippy::expect_used, reason = "a future is polled no more once it is ready")]
        let mut record = this.record.take().expect("a request's response is made once");
        let response = response?;
        record.head(response.status(), response.headers());
        let span = this.span.clone();
        Poll::Ready(Ok(response.map(|inner| TracedBody { inner, span, record: Some(record) })))
    }
}

pin_project! {
    pub struct TracedBody<B> {
        #[pin]
        inner: B,
        span: Span,
        record: Option<Record>,
    }
}

impl<B: Body> Body for TracedBody<B> {
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.project();
        let polled = this.span.in_scope(|| this.inner.poll_frame(context));
        match &polled {
            Poll::Ready(Some(Ok(frame))) => {
                if let (Some(record), Some(trailers)) = (this.record.as_mut(), frame.trailers_ref())
                {
                    record.trailers(trailers);
                }
            },
            Poll::Ready(None | Some(Err(_))) => drop(this.record.take()),
            Poll::Pending => {},
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

struct Record {
    span: Span,
    started: Instant,
    trace_id: Option<TraceId>,
    duration: Histogram<f64>,
    seen: Seen,
}

enum Seen {
    Grpc { method: Cow<'static, str>, status: Option<GrpcCode> },
    Http { method: &'static str, route: Option<String>, status: Option<StatusCode> },
}

impl Record {
    fn new<B>(requests: &Requests, request: &Request<B>) -> Self {
        let (span, seen) = match &requests.protocol {
            Protocol::Grpc { methods } => {
                let path = request.uri().path().strip_prefix('/');
                let method = match path.and_then(|path| methods.get(path)) {
                    Some(method) => Cow::Owned(method.clone()),
                    None => Cow::Borrowed(OTHER),
                };
                let span = tracing::info_span!(
                    "gRPC request",
                    otel.name = %method,
                    otel.kind = "server",
                    otel.status_code = Empty,
                    rpc.system.name = "grpc",
                    rpc.method = %method,
                    rpc.response.status_code = Empty,
                    error.type = Empty,
                );
                (span, Seen::Grpc { method, status: None })
            },
            Protocol::Http { route_of } => {
                let method = HTTP_METHODS
                    .iter()
                    .find(|known| *known == request.method())
                    .map_or(OTHER, Method::as_str);
                let route = route_of(request.extensions()).map(str::to_owned);
                let named = if method == OTHER { "HTTP" } else { method };
                let name = route
                    .as_ref()
                    .map_or(Cow::Borrowed(named), |route| Cow::Owned(format!("{named} {route}")));
                let span = tracing::info_span!(
                    "HTTP request",
                    otel.name = %name,
                    otel.kind = "server",
                    otel.status_code = Empty,
                    http.request.method = method,
                    http.route = route.as_deref(),
                    http.response.status_code = Empty,
                    url.scheme = "http",
                    error.type = Empty,
                );
                (span, Seen::Http { method, route, status: None })
            },
        };

        let parent = TraceContextPropagator::new().extract(&HeaderExtractor(request.headers()));
        drop(span.set_parent(parent));
        let context = span.context();
        let span_context = context.span().span_context().clone();
        let trace_id = span_context.is_valid().then(|| span_context.trace_id());

        Self { span, started: Instant::now(), trace_id, duration: requests.duration.clone(), seen }
    }

    fn head(&mut self, code: StatusCode, headers: &HeaderMap) {
        match &mut self.seen {
            Seen::Grpc { status, .. } => {
                assert!(status.is_none(), "a response's head is seen once, and first");
                if let Some(header) = headers.get(GRPC_STATUS) {
                    *status = Some(GrpcCode::of(header));
                }
            },
            Seen::Http { status, .. } => {
                assert!(status.is_none(), "a response's head is seen once, and first");
                *status = Some(code);
            },
        }
    }

    fn trailers(&mut self, trailers: &HeaderMap) {
        if let (Seen::Grpc { status, .. }, Some(trailer)) =
            (&mut self.seen, trailers.get(GRPC_STATUS))
        {
            assert!(status.is_none(), "grpc-status in a response's head and in its trailers");
            *status = Some(GrpcCode::of(trailer));
        }
    }

    fn finish(&self, took: Duration) {
        let span = &self.span;
        let trace_id = self.trace_id.map(tracing::field::display);
        match &self.seen {
            Seen::Grpc { method, status } => {
                let code = status.map(GrpcCode::name);
                let error = status.filter(|code| code.is_server_error()).map(GrpcCode::name);
                if let Some(code) = code {
                    span.record("rpc.response.status_code", code);
                }
                if let Some(error) = error {
                    span.record("error.type", error);
                    span.record("otel.status_code", "error");
                }

                let mut attributes = vec![
                    KeyValue::new("rpc.system.name", "grpc"),
                    KeyValue::new("rpc.method", method.clone()),
                ];
                attributes.extend(code.map(|code| KeyValue::new("rpc.response.status_code", code)));
                attributes.extend(error.map(|error| KeyValue::new("error.type", error)));
                self.duration.record(took.as_secs_f64(), &attributes);

                tracing::info!(%method, status = code, ?took, trace_id, "gRPC request");
            },
            Seen::Http { method, route, status } => {
                let code = status.map(|status| status.as_u16());
                let error =
                    status.filter(StatusCode::is_server_error).map(|status| status.as_u16());
                if let Some(code) = code {
                    span.record("http.response.status_code", i64::from(code));
                }
                if let Some(error) = error {
                    span.record("error.type", error.to_string());
                    span.record("otel.status_code", "error");
                }

                let mut attributes = vec![
                    KeyValue::new("http.request.method", *method),
                    KeyValue::new("url.scheme", "http"),
                ];
                attributes
                    .extend(route.iter().map(|route| KeyValue::new("http.route", route.clone())));
                attributes.extend(
                    code.map(|code| KeyValue::new("http.response.status_code", i64::from(code))),
                );
                attributes
                    .extend(error.map(|error| KeyValue::new("error.type", error.to_string())));
                self.duration.record(took.as_secs_f64(), &attributes);

                let route = route.as_deref();
                tracing::info!(method, route, status = code, ?took, trace_id, "HTTP request");
            },
        }
    }
}

impl Drop for Record {
    fn drop(&mut self) {
        let took = self.started.elapsed();
        self.span.in_scope(|| self.finish(took));
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        convert::Infallible,
        future, io,
        pin::Pin,
        sync::{Arc, Mutex},
        task::{Context, Poll},
    };

    use http::{Extensions, HeaderMap, HeaderValue, Request, Response, StatusCode};
    use http_body::{Body, Frame, SizeHint};
    use opentelemetry::{
        Value,
        metrics::MeterProvider as _,
        trace::{SpanKind, Status, TracerProvider as _},
    };
    use opentelemetry_sdk::{
        metrics::{
            InMemoryMetricExporter, PeriodicReader, SdkMeterProvider,
            data::{AggregatedMetrics, MetricData},
        },
        trace::{InMemorySpanExporter, SdkTracerProvider, SpanData},
    };
    use tower::{Layer as _, Service as _, ServiceExt as _, service_fn};
    use tracing_subscriber::{
        Layer as _,
        filter::{LevelFilter, Targets},
        fmt::MakeWriter,
        layer::SubscriberExt as _,
    };

    use super::{DURATION_BUCKETS, GRPC_CODES, GRPC_STATUS, GrpcCode, Requests, RouteOf};

    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl Lines {
        fn read(&self) -> Vec<String> {
            let bytes = self.0.lock().unwrap().clone();
            let text = String::from_utf8(bytes).unwrap();
            let cut = |line: &str| {
                let (line, rest) = line.split_once(" took=").expect(line);
                let (took, trace) = rest.split_once(' ').unwrap_or((rest, ""));
                assert!(took.ends_with('s'), "{took}");
                format!("{line} {trace}").trim_end().to_owned()
            };
            text.lines().map(cut).collect()
        }
    }

    impl io::Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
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

    struct Recorded {
        lines: Lines,
        _traces: SdkTracerProvider,
        spans: InMemorySpanExporter,
        metrics: InMemoryMetricExporter,
        meters: SdkMeterProvider,
    }

    impl Recorded {
        fn spans(&self) -> Vec<SpanData> {
            self.spans.get_finished_spans().unwrap()
        }

        fn points(&self) -> Vec<(Vec<String>, u64)> {
            self.meters.force_flush().unwrap();
            let exported = self.metrics.get_finished_metrics().unwrap();
            let last = exported.last().unwrap();
            let mut points = Vec::new();
            for scope in last.scope_metrics() {
                for metric in scope.metrics() {
                    let AggregatedMetrics::F64(MetricData::Histogram(histogram)) = metric.data()
                    else {
                        panic!("{}", metric.name());
                    };
                    for point in histogram.data_points() {
                        assert_eq!(point.bounds().collect::<Vec<_>>(), DURATION_BUCKETS);
                        let mut attributes: Vec<_> = point
                            .attributes()
                            .map(|key_value| format!("{}={}", key_value.key, key_value.value))
                            .collect();
                        attributes.sort();
                        points.push((attributes, point.count()));
                    }
                }
            }
            points
        }
    }

    fn recording(
        with_opentelemetry: bool,
        test: impl AsyncFnOnce(&opentelemetry::metrics::Meter),
    ) -> Recorded {
        let lines = Lines::default();
        let spans = InMemorySpanExporter::default();
        let traces = SdkTracerProvider::builder().with_simple_exporter(spans.clone()).build();
        let metrics = InMemoryMetricExporter::default();
        let meters = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(metrics.clone()).build())
            .build();
        let meter = meters.meter("test");

        let events_layer = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .without_time()
            .with_target(false)
            .with_writer(lines.clone())
            .with_filter(Targets::new().with_target("telemetry", LevelFilter::INFO));
        let opentelemetry_layer = with_opentelemetry
            .then(|| tracing_opentelemetry::layer().with_tracer(traces.tracer("test")));
        let subscriber =
            tracing_subscriber::registry().with(events_layer).with(opentelemetry_layer);
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        tracing::subscriber::with_default(subscriber, || runtime.block_on(test(&meter)));
        Recorded { lines, _traces: traces, spans, metrics, meters }
    }

    struct Frames(VecDeque<Frame<&'static [u8]>>);

    impl Frames {
        fn new(trailers: Option<HeaderMap>) -> Self {
            let data = Frame::data(&b"body"[..]);
            Self(VecDeque::from_iter(
                [Some(data), trailers.map(Frame::trailers)].into_iter().flatten(),
            ))
        }
    }

    impl Body for Frames {
        type Data = &'static [u8];
        type Error = Infallible;

        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Infallible>>> {
            Poll::Ready(self.get_mut().0.pop_front().map(Ok))
        }

        fn is_end_stream(&self) -> bool {
            self.0.is_empty()
        }

        fn size_hint(&self) -> SizeHint {
            SizeHint::with_exact(u64::try_from(self.0.len()).unwrap())
        }
    }

    async fn drain(body: &mut (impl Body<Error = Infallible> + Unpin)) {
        while let Some(frame) =
            future::poll_fn(|context| Pin::new(&mut *body).poll_frame(context)).await
        {
            let Ok(_) = frame;
        }
    }

    fn grpc_status(code: &'static str) -> HeaderMap {
        HeaderMap::from_iter([(GRPC_STATUS.parse().unwrap(), HeaderValue::from_static(code))])
    }

    #[derive(Clone)]
    struct Matched(&'static str);

    fn matched(extensions: &Extensions) -> Option<&str> {
        extensions.get::<Matched>().map(|matched| matched.0)
    }

    const ROUTE_OF: RouteOf = matched;

    fn attribute(span: &SpanData, key: &str) -> Option<Value> {
        span.attributes
            .iter()
            .find(|key_value| key_value.key.as_str() == key)
            .map(|key_value| key_value.value.clone())
    }

    fn texts(pairs: &[&str]) -> Vec<String> {
        let mut texts: Vec<_> = pairs.iter().map(|pair| (*pair).to_owned()).collect();
        texts.sort();
        texts
    }

    const TRACE: &str = "4bf92f3577b34da6a3ce929d0e0e4736";
    const PARENT: &str = "00f067aa0ba902b7";

    #[test]
    fn an_http_request_is_a_span_a_line_and_a_point_once_its_body_ends() {
        let recorded = recording(true, async |meter| {
            let answer = async |_: Request<()>| {
                let response = Response::builder().status(StatusCode::CREATED);
                Ok::<_, Infallible>(
                    response.header("secret", "hunter2").body(Frames::new(None)).unwrap(),
                )
            };
            let traced = Requests::http(meter, ROUTE_OF).layer(service_fn(answer));
            let mut request = Request::post("/samples/hunter2?after=hunter2")
                .header("secret", "hunter2")
                .header("traceparent", format!("00-{TRACE}-{PARENT}-01"))
                .body(())
                .unwrap();
            request.extensions_mut().insert(Matched("/samples/{id}"));

            let response = traced.oneshot(request).await.unwrap();
            let mut body = response.into_body();
            drain(&mut body).await;
            drop(body);
        });

        let line = format!(
            " INFO HTTP request{{otel.name=POST /samples/{{id}} otel.kind=\"server\" \
             http.request.method=\"POST\" http.route=\"/samples/{{id}}\" url.scheme=\"http\" \
             http.response.status_code=201}}: HTTP request method=\"POST\" \
             route=\"/samples/{{id}}\" \
             status=201 trace_id={TRACE}"
        );
        assert_eq!(recorded.lines.read(), [line]);

        let spans = recorded.spans();
        assert_eq!(spans.len(), 1);
        let span = &spans[0];
        assert_eq!(span.name, "POST /samples/{id}");
        assert_eq!(span.span_kind, SpanKind::Server);
        assert_eq!(span.span_context.trace_id().to_string(), TRACE);
        assert_eq!(span.parent_span_id.to_string(), PARENT);
        assert_eq!(span.status, Status::Unset);
        assert_eq!(attribute(span, "http.route"), Some("/samples/{id}".into()));
        assert_eq!(attribute(span, "http.response.status_code"), Some(201_i64.into()));
        assert_eq!(attribute(span, "error.type"), None);
        assert!(!format!("{span:?}").contains("hunter2"), "{span:?}");

        let point = texts(&[
            "http.request.method=POST",
            "http.response.status_code=201",
            "http.route=/samples/{id}",
            "url.scheme=http",
        ]);
        assert_eq!(recorded.points(), [(point, 1)]);
    }

    #[test]
    fn an_http_error_an_unknown_method_and_no_route_are_their_constants() {
        let recorded = recording(true, async |meter| {
            for (method, status) in [("GET", 500), ("BREW", 404), ("PATCH", 499)] {
                let answer = move |_: Request<()>| {
                    let response = Response::builder().status(status);
                    future::ready(Ok::<_, Infallible>(response.body(Frames::new(None)).unwrap()))
                };
                let traced = Requests::http(meter, ROUTE_OF).layer(service_fn(answer));
                let request = Request::builder().method(method).uri("/probe").body(()).unwrap();
                drain(&mut traced.oneshot(request).await.unwrap().into_body()).await;
            }
        });

        let spans = recorded.spans();
        let named: Vec<_> = spans.iter().map(|span| span.name.as_ref()).collect();
        assert_eq!(named, ["GET", "HTTP", "PATCH"]);
        assert_eq!(attribute(&spans[0], "error.type"), Some("500".into()));
        assert!(matches!(spans[0].status, Status::Error { .. }), "{:?}", spans[0].status);
        assert_eq!(attribute(&spans[1], "http.request.method"), Some("_OTHER".into()));
        for span in &spans[1..] {
            assert_eq!(attribute(span, "error.type"), None, "{}", span.name);
            assert_eq!(span.status, Status::Unset, "{}", span.name);
        }
        for span in &spans {
            assert_eq!(attribute(span, "http.route"), None, "{}", span.name);
        }

        let mut points = recorded.points();
        points.sort();
        let expected = [
            texts(&[
                "error.type=500",
                "http.request.method=GET",
                "http.response.status_code=500",
                "url.scheme=http",
            ]),
            texts(&[
                "http.request.method=PATCH",
                "http.response.status_code=499",
                "url.scheme=http",
            ]),
            texts(&[
                "http.request.method=_OTHER",
                "http.response.status_code=404",
                "url.scheme=http",
            ]),
        ];
        let mut expected: Vec<_> = expected.into_iter().map(|point| (point, 1)).collect();
        expected.sort();
        assert_eq!(points, expected);
    }

    #[test]
    fn a_grpc_request_is_recorded_by_its_method_and_the_status_that_ends_it() {
        const METHOD: &str = "scaffold.v1.SamplesService/GetSample";
        let known = format!("/{METHOD}");
        let known = known.as_str();
        let cases = [
            (known, HeaderMap::new(), Some(grpc_status("0")), "OK", None),
            (known, grpc_status("5"), None, "NOT_FOUND", None),
            (known, HeaderMap::new(), Some(grpc_status("14")), "UNAVAILABLE", Some("UNAVAILABLE")),
            (known, HeaderMap::new(), Some(grpc_status("42")), "UNKNOWN", Some("UNKNOWN")),
            (known, grpc_status("ok"), None, "UNKNOWN", Some("UNKNOWN")),
            (
                "/scaffold.v1.SamplesService/Nope",
                grpc_status("12"),
                None,
                "UNIMPLEMENTED",
                Some("UNIMPLEMENTED"),
            ),
        ];
        let recorded = recording(true, async |meter| {
            for (path, headers, trailers, _, _) in cases.clone() {
                let answer = service_fn(move |_: Request<()>| {
                    let mut response = Response::new(Frames::new(trailers.clone()));
                    response.headers_mut().clone_from(&headers);
                    future::ready(Ok::<_, Infallible>(response))
                });
                let methods = [METHOD.to_owned()];
                let traced = Requests::grpc(meter, methods).layer(answer);
                let request = Request::post(path).body(()).unwrap();
                drain(&mut traced.oneshot(request).await.unwrap().into_body()).await;
            }
        });

        let spans = recorded.spans();
        assert_eq!(spans.len(), cases.len());
        for ((path, _, _, status, error), span) in cases.iter().zip(&spans) {
            let method = if path.ends_with("Nope") { "_OTHER" } else { METHOD };
            assert_eq!(span.name, method, "{path}");
            assert_eq!(span.span_kind, SpanKind::Server);
            assert_eq!(attribute(span, "rpc.system.name"), Some("grpc".into()));
            assert_eq!(attribute(span, "rpc.method"), Some((*method).into()));
            assert_eq!(attribute(span, "rpc.response.status_code"), Some((*status).into()));
            assert_eq!(attribute(span, "error.type"), error.map(Value::from), "{status}");
            assert_eq!(matches!(span.status, Status::Error { .. }), error.is_some(), "{status}");
        }
        assert!(!format!("{spans:?}").contains("Nope"));

        let lines = recorded.lines.read();
        assert_eq!(lines.len(), cases.len());
        for (line, (_, _, _, status, _)) in lines.iter().zip(&cases) {
            assert!(line.contains(": gRPC request method="), "{line}");
            assert!(line.contains(&format!(" status=\"{status}\"")), "{line}");
            assert!(line.contains(" trace_id="), "{line}");
        }

        let mut points = recorded.points();
        points.sort();
        let named = |method: &str, status: &str, error: Option<&str>| {
            let mut point = vec![
                format!("rpc.method={method}"),
                format!("rpc.response.status_code={status}"),
                "rpc.system.name=grpc".to_owned(),
            ];
            point.extend(error.map(|error| format!("error.type={error}")));
            point.sort();
            (point, 1)
        };
        let mut expected = vec![
            named(METHOD, "OK", None),
            named(METHOD, "NOT_FOUND", None),
            named(METHOD, "UNAVAILABLE", Some("UNAVAILABLE")),
            (named(METHOD, "UNKNOWN", Some("UNKNOWN")).0, 2),
            named("_OTHER", "UNIMPLEMENTED", Some("UNIMPLEMENTED")),
        ];
        expected.sort();
        assert_eq!(points, expected);
    }

    #[test]
    fn a_grpc_code_is_one_that_grpc_names() {
        let server_errors = [
            "UNKNOWN",
            "DEADLINE_EXCEEDED",
            "UNIMPLEMENTED",
            "INTERNAL",
            "UNAVAILABLE",
            "DATA_LOSS",
        ];
        for (number, name) in GRPC_CODES.iter().enumerate() {
            let code = GrpcCode::of(&HeaderValue::from_str(&number.to_string()).unwrap());
            assert_eq!(code.name(), *name);
            assert_eq!(code.is_server_error(), server_errors.contains(name), "{name}");
        }
        for unnamed in ["17", "255", "256", "-1", "", "OK", "5 ", "+5", "05", "00"] {
            let code = GrpcCode::of(&HeaderValue::from_str(unnamed).unwrap());
            assert_eq!(code, GrpcCode::UNKNOWN, "{unnamed:?}");
        }
    }

    #[test]
    fn a_request_that_ends_before_its_answer_has_no_status() {
        let recorded = recording(true, async |meter| {
            let never = |_: Request<()>| future::pending::<Result<Response<Frames>, Infallible>>();
            let mut traced = Requests::http(meter, ROUTE_OF).layer(service_fn(never));
            let pending =
                traced.ready().await.unwrap().call(Request::get("/healthz").body(()).unwrap());
            drop(pending);

            let answer = async |_: Request<()>| {
                Ok::<_, Infallible>(Response::new(Frames::new(Some(grpc_status("0")))))
            };
            let methods = ["scaffold.v1.ScaffoldService/Ping".to_owned()];
            let traced = Requests::grpc(meter, methods).layer(service_fn(answer));
            let request = Request::post("/scaffold.v1.ScaffoldService/Ping").body(()).unwrap();
            drop(traced.oneshot(request).await.unwrap());
        });

        let lines = recorded.lines.read();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains(": HTTP request method=\"GET\" trace_id="), "{lines:?}");
        assert!(!lines[0].contains("status="), "{lines:?}");
        assert!(
            lines[1].contains("gRPC request method=scaffold.v1.ScaffoldService/Ping trace_id"),
            "{lines:?}"
        );
        assert!(!lines[1].contains("status="), "{lines:?}");

        let spans = recorded.spans();
        assert_eq!(spans.len(), 2);
        for span in &spans {
            for key in ["http.response.status_code", "rpc.response.status_code", "error.type"] {
                assert_eq!(attribute(span, key), None, "{} {key}", span.name);
            }
        }
        let mut points = recorded.points();
        points.sort();
        let mut expected = vec![
            (texts(&["http.request.method=GET", "url.scheme=http"]), 1),
            (texts(&["rpc.method=scaffold.v1.ScaffoldService/Ping", "rpc.system.name=grpc"]), 1),
        ];
        expected.sort();
        assert_eq!(points, expected);
    }

    #[test]
    fn with_no_opentelemetry_layer_a_line_has_no_trace_id() {
        let recorded = recording(false, async |meter| {
            let answer =
                async |_: Request<()>| Ok::<_, Infallible>(Response::new(Frames::new(None)));
            let traced = Requests::http(meter, ROUTE_OF).layer(service_fn(answer));
            let request = Request::get("/healthz").body(()).unwrap();
            drain(&mut traced.oneshot(request).await.unwrap().into_body()).await;
        });
        let lines = recorded.lines.read();
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].contains("trace_id"), "{lines:?}");
        assert_eq!(recorded.spans().len(), 0);
    }

    struct Busy;

    impl tower::Service<Request<()>> for Busy {
        type Response = Response<Frames>;
        type Error = Infallible;
        type Future = future::Pending<Result<Response<Frames>, Infallible>>;

        fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
            Poll::Pending
        }

        fn call(&mut self, _: Request<()>) -> Self::Future {
            future::pending()
        }
    }

    #[test]
    fn the_layer_is_ready_when_the_service_is() {
        recording(true, async |meter| {
            let mut busy = Requests::http(meter, ROUTE_OF).layer(Busy);
            let polled = future::poll_fn(|context| Poll::Ready(busy.poll_ready(context))).await;
            assert!(polled.is_pending());
        });
    }

    #[test]
    fn the_body_is_the_servers_as_to_its_end_and_size() {
        recording(true, async |meter| {
            let answer =
                async |_: Request<()>| Ok::<_, Infallible>(Response::new(Frames::new(None)));
            let traced = Requests::http(meter, ROUTE_OF).layer(service_fn(answer));
            let request = Request::get("/healthz").body(()).unwrap();
            let mut body = traced.oneshot(request).await.unwrap().into_body();

            assert!(!body.is_end_stream());
            assert_eq!(body.size_hint().exact(), Some(1));
            drain(&mut body).await;
            assert!(body.is_end_stream());
            assert_eq!(body.size_hint().exact(), Some(0));
        });
    }
}
