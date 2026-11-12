//! An OTLP/HTTP receiver of the test's own, which the binary exports to: it takes what each
//! signal's path is sent, as the spec has a receiver take it, gunzips it, decodes it with the
//! protobuf types of `opentelemetry-proto`, and keeps it, with the request's headers, for the test
//! to read. So no collector need run where the tests do.

use std::{
    io::Read as _,
    net::SocketAddr,
    sync::{Arc, Mutex, PoisonError},
};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    routing::post,
};
use flate2::read::GzDecoder;
use opentelemetry_proto::tonic::{
    collector::{
        logs::v1::ExportLogsServiceRequest, metrics::v1::ExportMetricsServiceRequest,
        trace::v1::ExportTraceServiceRequest,
    },
    common::v1::{AnyValue, KeyValue, any_value::Value},
    logs::v1::LogRecord,
    metrics::v1::Metric,
    resource::v1::Resource,
    trace::v1::Span,
};
use tokio::net::TcpListener;

/// One request that the receiver took.
#[derive(Clone)]
pub struct Export {
    pub path: String,
    pub headers: HeaderMap,
    /// The body, gunzipped, which a secret would be in as it is, as protobuf writes text as UTF-8.
    pub bytes: Vec<u8>,
}

/// What the receiver has taken, in order.
#[derive(Clone, Default)]
struct Taken(Arc<Mutex<Vec<Export>>>);

impl Taken {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Export>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A receiver on loopback, which serves until the test ends.
pub struct Collector {
    pub address: SocketAddr,
    taken: Taken,
}

impl Collector {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let taken = Taken::default();
        let router = Router::new()
            .route("/v1/traces", post(take))
            .route("/v1/logs", post(take))
            .route("/v1/metrics", post(take))
            .with_state(taken.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { address, taken }
    }

    /// The endpoint of every signal, under which each has its path.
    pub fn endpoint(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Every request taken so far.
    pub fn exports(&self) -> Vec<Export> {
        self.taken.lock().clone()
    }

    /// The paths of the requests taken so far, each once, in order.
    pub fn paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = Vec::new();
        for export in self.exports() {
            if !paths.contains(&export.path) {
                paths.push(export.path);
            }
        }
        paths
    }

    fn decoded<T: prost::Message + Default>(&self, path: &str) -> Vec<T> {
        let exports = self.exports().into_iter().filter(|export| export.path == path);
        exports.map(|export| T::decode(export.bytes.as_slice()).unwrap()).collect()
    }

    /// Each span, with the resource that it came under.
    pub fn spans(&self) -> Vec<(Resource, Span)> {
        let requests = self.decoded::<ExportTraceServiceRequest>("/v1/traces");
        let mut spans = Vec::new();
        for resource_spans in requests.into_iter().flat_map(|request| request.resource_spans) {
            let resource = resource_spans.resource.unwrap_or_default();
            for scope_spans in resource_spans.scope_spans {
                spans.extend(scope_spans.spans.into_iter().map(|span| (resource.clone(), span)));
            }
        }
        spans
    }

    /// Each log record, with the resource that it came under.
    pub fn logs(&self) -> Vec<(Resource, LogRecord)> {
        let requests = self.decoded::<ExportLogsServiceRequest>("/v1/logs");
        let mut records = Vec::new();
        for resource_logs in requests.into_iter().flat_map(|request| request.resource_logs) {
            let resource = resource_logs.resource.unwrap_or_default();
            for scope_logs in resource_logs.scope_logs {
                let these = scope_logs.log_records.into_iter();
                records.extend(these.map(|record| (resource.clone(), record)));
            }
        }
        records
    }

    /// Each metric of each export, with the resource that it came under. Cumulative, so the last
    /// export of a metric holds all that it counted.
    pub fn metrics(&self) -> Vec<(Resource, Metric)> {
        let requests = self.decoded::<ExportMetricsServiceRequest>("/v1/metrics");
        let mut metrics = Vec::new();
        for resource_metrics in requests.into_iter().flat_map(|request| request.resource_metrics) {
            let resource = resource_metrics.resource.unwrap_or_default();
            for scope_metrics in resource_metrics.scope_metrics {
                let these = scope_metrics.metrics.into_iter();
                metrics.extend(these.map(|metric| (resource.clone(), metric)));
            }
        }
        metrics
    }
}

/// Takes one export, as a receiver does: protobuf, gzipped, or it is refused.
async fn take(
    State(taken): State<Taken>,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, [(header::HeaderName, &'static str); 1]) {
    let protobuf = [(header::CONTENT_TYPE, "application/x-protobuf")];
    if headers.get(header::CONTENT_TYPE).is_none_or(|kind| kind != "application/x-protobuf")
        || headers.get(header::CONTENT_ENCODING).is_none_or(|encoding| encoding != "gzip")
    {
        return (StatusCode::UNSUPPORTED_MEDIA_TYPE, protobuf);
    }
    let mut bytes = Vec::new();
    if GzDecoder::new(body.as_ref()).read_to_end(&mut bytes).is_err() {
        return (StatusCode::BAD_REQUEST, protobuf);
    }
    taken.lock().push(Export { path: uri.path().to_owned(), headers, bytes });
    // Each response message is empty when the whole export was taken, as here.
    (StatusCode::OK, protobuf)
}

/// The value of `key` among `attributes`, as text, whatever its type.
pub fn attribute(attributes: &[KeyValue], key: &str) -> Option<String> {
    let found = attributes.iter().find(|attribute| attribute.key == key)?;
    found.value.as_ref().map(text)
}

/// A value as text: a string as it is, and anything else as Rust writes it.
pub fn text(value: &AnyValue) -> String {
    match &value.value {
        Some(Value::StringValue(text)) => text.clone(),
        Some(Value::IntValue(integer)) => integer.to_string(),
        Some(Value::BoolValue(bool)) => bool.to_string(),
        Some(Value::DoubleValue(double)) => double.to_string(),
        other => format!("{other:?}"),
    }
}

/// The text of each of `keys` in `resource`, which every signal's resource must agree on.
pub fn resource_attributes(resource: &Resource, keys: &[&str]) -> Vec<Option<String>> {
    keys.iter().map(|key| attribute(&resource.attributes, key)).collect()
}

/// The id as the W3C's `traceparent` writes it, lower case hex.
pub fn hex(id: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let digits = id.iter().flat_map(|byte| [byte >> 4, byte & 0xf]);
    digits.map(|digit| char::from(DIGITS[usize::from(digit)])).collect()
}

/// A log record's body, as text.
pub fn body(record: &LogRecord) -> String {
    record.body.as_ref().map_or_else(String::new, text)
}
