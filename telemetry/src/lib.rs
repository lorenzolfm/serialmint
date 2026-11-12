//! What the process records and where it goes: every `tracing` event as a readable line on stdout,
//! those that `RUST_LOG` lets through, and, once an OTLP endpoint is named, its spans, its events
//! as log records and its metrics, over OTLP/HTTP with protobuf, gzipped. And [`Requests`], the one
//! layer over a server's requests, gRPC's and REST's alike.
//!
//! [`init`] takes every setting as an argument and reads no environment, so the process's settings
//! stay the one reader of it, and returns the [`Telemetry`] to flush at shutdown. Nothing here
//! names the project, and it depends on no crate of the workspace.
//!
//! What a collector that is down, slow or refusing can do to the process is bounded: each signal is
//! batched in a queue of its own, which drops what doesn't fit, and is exported from a thread of
//! the SDK's, so no request waits on an export. Each export gives up after [`EXPORT_TIMEOUT`].

mod client;
mod filter;
mod requests;
mod settings;

use std::{
    backtrace::{Backtrace, BacktraceStatus},
    error::Error,
    fmt::{self, Display},
    io,
    panic::{self, PanicHookInfo},
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use opentelemetry::{KeyValue, global, metrics::Meter, trace::TracerProvider as _};
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_http::HttpClient;
use opentelemetry_otlp::{
    Compression, ExporterBuildError, LogExporter, MetricExporter, SpanExporter, WithExportConfig,
    WithHttpConfig,
};
use opentelemetry_sdk::{
    Resource,
    error::OTelSdkError,
    logs::{BatchLogProcessor, SdkLoggerProvider},
    metrics::{PeriodicReader, SdkMeterProvider, Temporality},
    trace::{BatchSpanProcessor, Sampler, SdkTracerProvider},
};
use tokio::runtime::Handle;
use tracing::Level;
use tracing_subscriber::{
    Layer as _,
    filter::{LevelFilter, Targets},
    fmt::MakeWriter,
    layer::SubscriberExt as _,
    util::{SubscriberInitExt as _, TryInitError},
};

pub use crate::{
    filter::{Filter, FilterError},
    requests::{Requests, RouteOf, Traced, TracedBody, TracedFuture},
    settings::{
        Endpoint, Endpoints, Headers, Logs, LogsExporter, Protocol, ResourceAttributes,
        SettingError,
    },
};

/// How long one export may take, its retries included, before it gives up and its batch is
/// dropped. Under what a shutdown leaves to flush, so that a slow collector can't hold the exit.
pub const EXPORT_TIMEOUT: Duration = Duration::from_secs(4);

/// How long spans and log records wait to be exported with others: the spec's defaults.
const SPAN_DELAY: Duration = Duration::from_secs(5);
const LOG_DELAY: Duration = Duration::from_secs(1);

/// How often the metrics are exported. Under the minute that is the spec's default, so a graph
/// over the last minutes has points to draw. Public for a gauge that is recorded as often, so that
/// each export carries a value of its own.
pub const METRICS_INTERVAL: Duration = Duration::from_secs(10);

/// What each signal's queue holds at most, and what one export sends at most: the spec's
/// defaults. Past the queue's bound a span or a record is dropped, and never waited on.
const QUEUE_MAX: usize = 2048;
const BATCH_MAX: usize = 512;

/// The target of an event that goes to stdout alone, such as one that says that the export has
/// failed, which comes after the exporter has shut down and so has nowhere to go.
pub const STDOUT_ALONE: &str = "telemetry::stdout";

/// The target of a panic's event, which [`log_panic`] asks the subscriber about. The traces layer
/// leaves it out: it takes every event whether or not its spans go anywhere, so it would say that
/// a panic is heard when no line is written and nothing is exported.
const PANIC: &str = "telemetry::panic";

/// The targets of the SDK's own events, and of the crates that its exports run on, which are
/// never exported, so that an export can't make telemetry to export, and [`STDOUT_ALONE`]. Each is
/// a prefix, so `opentelemetry` holds `opentelemetry_sdk` and `opentelemetry-otlp`.
const EXPORTER_TARGETS: [&str; 4] = ["opentelemetry", "hyper", "hyper_util", STDOUT_ALONE];

/// Everything that [`init`] takes.
#[derive(Debug)]
pub struct Settings {
    /// `service.name`, which Loki indexes by and Mimir makes a part of `job`.
    pub service_name: String,
    /// `service.version`.
    pub service_version: String,
    /// What reaches stdout. It doesn't gate what is exported.
    pub stdout: Filter,
    pub protocol: Protocol,
    /// Logs that are off have none.
    pub endpoints: Endpoints,
    pub headers: Headers,
    pub resource: ResourceAttributes,
}

/// The providers of what is exported, which [`Telemetry::shutdown`] flushes. Spans always have a
/// provider, so that a request has a trace id on stdout whether its spans are exported or not.
#[must_use = "dropping it drops what has yet to be exported"]
pub struct Telemetry {
    traces: SdkTracerProvider,
    logs: Option<SdkLoggerProvider>,
    metrics: Option<SdkMeterProvider>,
}

/// Sets the process's subscriber and, for each signal that has an endpoint, its exporter, then the
/// meter that [`meter`] gives and a panic hook that logs a panic as an error, as [`log_panic`]
/// says, those two only once nothing is left that can fail. Inside a tokio runtime, which the
/// exports run on. Fails if there is no runtime, if the process has a subscriber already, or if an
/// exporter can't be built.
pub fn init(settings: Settings) -> Result<Telemetry, InitError> {
    let Settings { service_name, service_version, stdout, protocol, endpoints, headers, resource } =
        settings;
    let Protocol::HttpProtobuf = protocol;
    let runtime = Handle::try_current().map_err(|_| InitError::NoRuntime)?;
    let client: Arc<dyn HttpClient> =
        Arc::new(client::OnRuntime::new(runtime, EXPORT_TIMEOUT, headers));

    let resource = Resource::builder_empty()
        .with_attributes([
            KeyValue::new("service.name", service_name.clone()),
            KeyValue::new("service.version", service_version),
            KeyValue::new("service.instance.id", uuid::Uuid::new_v4().to_string()),
        ])
        .with_attributes(
            resource.pairs().map(|(key, value)| KeyValue::new(key.to_owned(), value.to_owned())),
        )
        .build();
    let exporter = Exporter { client };

    let mut traces = SdkTracerProvider::builder()
        .with_resource(resource.clone())
        .with_sampler(Sampler::ParentBased(Box::new(Sampler::AlwaysOn)));
    if let Some(endpoint) = &endpoints.traces {
        let spans = exporter.spans(endpoint)?;
        let config = opentelemetry_sdk::trace::BatchConfigBuilder::default()
            .with_max_queue_size(QUEUE_MAX)
            .with_max_export_batch_size(BATCH_MAX)
            .with_scheduled_delay(SPAN_DELAY)
            .build();
        let processor = BatchSpanProcessor::builder(spans).with_batch_config(config).build();
        traces = traces.with_span_processor(processor);
    }
    let traces = traces.build();

    let logs = match &endpoints.logs {
        Some(endpoint) => {
            let records = exporter.logs(endpoint)?;
            let config = opentelemetry_sdk::logs::BatchConfigBuilder::default()
                .with_max_queue_size(QUEUE_MAX)
                .with_max_export_batch_size(BATCH_MAX)
                .with_scheduled_delay(LOG_DELAY)
                .build();
            let processor = BatchLogProcessor::builder(records).with_batch_config(config).build();
            let provider = SdkLoggerProvider::builder()
                .with_resource(resource.clone())
                .with_log_processor(processor)
                .build();
            Some(provider)
        },
        None => None,
    };

    let metrics = match &endpoints.metrics {
        Some(endpoint) => {
            let reader = PeriodicReader::builder(exporter.metrics(endpoint)?)
                .with_interval(METRICS_INTERVAL)
                .build();
            let provider =
                SdkMeterProvider::builder().with_resource(resource).with_reader(reader).build();
            Some(provider)
        },
        None => None,
    };

    subscriber(stdout, io::stdout, &traces, service_name, logs.as_ref()).try_init()?;

    // What is the process's, once nothing is left that can fail, so that an `init` that fails
    // leaves none of it behind, such as a meter that exports for good and that nothing shuts down.
    if let Some(provider) = &metrics {
        global::set_meter_provider(provider.clone());
    }
    let unheard = panic::take_hook();
    panic::set_hook(Box::new(move |info| log_panic(info, Backtrace::capture, &*unheard)));
    Ok(Telemetry { traces, logs, metrics })
}

/// The meter that a layer such as [`Requests`] records to: the process's, once [`init`] has set
/// one up for an endpoint, and one that records nothing before then or without one.
#[must_use]
pub fn meter() -> Meter {
    global::meter("telemetry")
}

/// The process's subscriber: lines that `stdout` lets through, written to `writer`, spans in a
/// trace of `traces`, which exports them where it has an exporter, and log records where `logs`
/// is some.
fn subscriber<W>(
    stdout: Filter,
    writer: W,
    traces: &SdkTracerProvider,
    service_name: String,
    logs: Option<&SdkLoggerProvider>,
) -> impl tracing::Subscriber + Send + Sync + 'static
where
    W: for<'writer> MakeWriter<'writer> + Send + Sync + 'static,
{
    let stdout = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(writer)
        .with_filter(stdout.into_inner());
    let spans = tracing_opentelemetry::layer()
        .with_tracer(traces.tracer(service_name))
        .with_filter(exported().with_target(PANIC, LevelFilter::OFF));
    // A layer that is `None` says that it takes every event, so where there are no logs, the
    // layer takes none through its filter, and a panic isn't heard by a layer that isn't there.
    let records = logs.map(OpenTelemetryTracingBridge::new);
    let kept = if records.is_some() { exported() } else { Targets::new() };
    tracing_subscriber::registry().with(stdout).with(spans).with(records.with_filter(kept))
}

/// What is exported, whatever `RUST_LOG` says, so that an error whose target it leaves out still
/// is: `info` and above, and nothing of the exporter's own.
fn exported() -> Targets {
    let off = EXPORTER_TARGETS.map(|target| (target, LevelFilter::OFF));
    Targets::new().with_default(LevelFilter::INFO).with_targets(off)
}

/// A panic as an error, with where it was, and the backtrace that `backtrace` takes where
/// `RUST_BACKTRACE` asks for one, through the subscriber, so it reaches stdout and the log, where
/// Rust's own hook would write it to stderr.
///
/// Where no line is written and no record exported, `unheard`, such as Rust's own hook, has it,
/// so that no panic goes unsaid: in the subscriber itself, whose events `tracing` gives to none
/// while one is in it, or where `RUST_LOG` leaves it out of stdout and logs aren't exported. Not
/// as a span's event, which the traces layer leaves out, as [`PANIC`] says. `unheard` takes its
/// own backtrace.
fn log_panic(
    info: &PanicHookInfo<'_>,
    backtrace: fn() -> Backtrace,
    unheard: &dyn Fn(&PanicHookInfo<'_>),
) {
    if tracing::enabled!(target: PANIC, Level::ERROR) {
        let backtrace = backtrace();
        let captured = backtrace.status() == BacktraceStatus::Captured;
        let location = info.location();
        tracing::event!(
            target: PANIC,
            Level::ERROR,
            code.file.path = location.map(panic::Location::file),
            code.line.number = location.map(panic::Location::line),
            code.column.number = location.map(panic::Location::column),
            exception.stacktrace = captured.then(|| tracing::field::display(&backtrace)),
            "panic: {}",
            panic_message(info),
        );
    } else {
        unheard(info);
    }
}

/// The text of a panic: that of `panic!` with no arguments, the `String` of one with some, or a
/// stand-in for a payload that isn't text.
fn panic_message<'info>(info: &'info PanicHookInfo<'_>) -> &'info str {
    let payload = info.payload();
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("a panic with no message")
}

/// What each signal's exporter is built with: the one client, which puts the headers on each
/// request.
struct Exporter {
    client: Arc<dyn HttpClient>,
}

impl Exporter {
    fn spans(&self, endpoint: &Endpoint) -> Result<SpanExporter, InitError> {
        let builder = SpanExporter::builder().with_http();
        let built = self.configure(builder, endpoint).build();
        built.map_err(|error| InitError::Exporter("traces", error))
    }

    fn logs(&self, endpoint: &Endpoint) -> Result<LogExporter, InitError> {
        let builder = LogExporter::builder().with_http();
        let built = self.configure(builder, endpoint).build();
        built.map_err(|error| InitError::Exporter("logs", error))
    }

    /// Cumulative, as Mimir takes it.
    fn metrics(&self, endpoint: &Endpoint) -> Result<MetricExporter, InitError> {
        let builder =
            MetricExporter::builder().with_http().with_temporality(Temporality::Cumulative);
        let built = self.configure(builder, endpoint).build();
        built.map_err(|error| InitError::Exporter("metrics", error))
    }

    /// Every part of the exporter's config written out, as the builder reads the process
    /// environment for each that isn't: the protocol, the URL as it is, the timeout, gzip, and the
    /// client. Not the headers: the builder lays those of the process environment over any that it
    /// is given, so the client puts them on each request, after anything that the builder added.
    fn configure<B: WithExportConfig + WithHttpConfig>(
        &self,
        builder: B,
        endpoint: &Endpoint,
    ) -> B {
        builder
            .with_protocol(opentelemetry_otlp::Protocol::HttpBinary)
            .with_endpoint(endpoint.to_string())
            .with_timeout(EXPORT_TIMEOUT)
            .with_compression(Compression::Gzip)
            .with_shared_http_client(Arc::clone(&self.client))
    }
}

/// Why [`init`] failed.
#[derive(Debug)]
pub enum InitError {
    /// It was called outside a tokio runtime, which the exports need.
    NoRuntime,
    /// The process has a subscriber already.
    Subscriber(TryInitError),
    /// The exporter of a signal couldn't be built.
    Exporter(&'static str, ExporterBuildError),
}

impl Display for InitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRuntime => formatter.write_str("telemetry starts inside a tokio runtime"),
            Self::Subscriber(error) => write!(formatter, "telemetry: {error}"),
            Self::Exporter(signal, error) => write!(formatter, "the {signal} exporter: {error}"),
        }
    }
}

impl Error for InitError {}

impl From<TryInitError> for InitError {
    fn from(error: TryInitError) -> Self {
        Self::Subscriber(error)
    }
}

impl Telemetry {
    /// Exports what is left of each signal and shuts its exporter down, all at once, and gives up
    /// on those that haven't finished `within` of the call. Blocks, as the SDK's shutdown does, so
    /// a caller on a runtime runs it off the async workers, which the exports run on. Spans and log
    /// records made after it are dropped.
    pub fn shutdown(self, within: Duration) -> Result<(), ShutdownError> {
        let deadline = Instant::now() + within;
        let (done, finished) = mpsc::channel();
        let mut pending = Vec::new();
        let mut failures = Vec::new();
        let mut started = 0_usize;

        let Self { traces, logs, metrics } = self;
        // A signal whose thread can't start is a failure of its own, and the others still go.
        let mut start =
            |signal: &'static str, shutdown: Box<dyn FnOnce() -> OTelSdkResult + Send>| {
                started += 1;
                let done = done.clone();
                let spawned = thread::Builder::new()
                    .name(format!("telemetry-shutdown-{signal}"))
                    .spawn(move || {
                        // The receiver may have given up already.
                        // ast-grep-ignore: no-discarded-results
                        let _late = done.send((signal, shutdown()));
                    });
                match spawned {
                    Ok(_detached) => pending.push(signal),
                    Err(error) => failures.push((signal, error.to_string())),
                }
            };
        start("traces", Box::new(move || traces.shutdown_with_timeout(within)));
        if let Some(logs) = logs {
            start("logs", Box::new(move || logs.shutdown_with_timeout(within)));
        }
        if let Some(metrics) = metrics {
            start("metrics", Box::new(move || metrics.shutdown_with_timeout(within)));
        }
        drop(done);
        // The traces always, then the logs and the metrics where each has a provider.
        assert!((1..=3).contains(&started), "{started} signals");

        // Each turn takes one signal off, or every one that is left, so it turns 3 times at most.
        while !pending.is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            match finished.recv_timeout(left) {
                Ok((signal, result)) => {
                    let count = pending.len();
                    pending.retain(|pending| *pending != signal);
                    assert_eq!(pending.len() + 1, count, "{signal} ends once");
                    if let Err(error) = result {
                        failures.push((signal, error.to_string()));
                    }
                },
                // Every thread that is left has ended and sent nothing, as one that panics does.
                Err(RecvTimeoutError::Disconnected) => {
                    let ended = pending.drain(..).map(|signal| (signal, "ended with no result"));
                    failures.extend(ended.map(|(signal, why)| (signal, why.to_owned())));
                },
                Err(RecvTimeoutError::Timeout) => {
                    failures
                        .extend(pending.drain(..).map(|signal| (signal, "timed out".to_owned())));
                },
            }
        }
        assert!(failures.len() <= started, "{failures:?}");
        if failures.is_empty() { Ok(()) } else { Err(ShutdownError(failures)) }
    }
}

type OTelSdkResult = Result<(), OTelSdkError>;

/// The signals whose shutdown failed, and why.
#[derive(Debug)]
pub struct ShutdownError(Vec<(&'static str, String)>);

impl Display for ShutdownError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut separator = "";
        for (signal, why) in &self.0 {
            write!(formatter, "{separator}{signal}: {why}")?;
            separator = "; ";
        }
        Ok(())
    }
}

impl Error for ShutdownError {}

#[cfg(test)]
mod tests {
    use std::{
        backtrace::Backtrace,
        future::Future,
        io,
        panic::{self, AssertUnwindSafe, PanicHookInfo},
        sync::{Arc, Mutex, PoisonError},
        thread,
        time::{Duration, Instant},
    };

    use opentelemetry::trace::{Tracer as _, TracerProvider as _};
    use opentelemetry_sdk::{
        error::{OTelSdkError, OTelSdkResult},
        logs::{InMemoryLogExporter, SdkLoggerProvider},
        metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider},
        trace::{
            BatchSpanProcessor, InMemorySpanExporter, SdkTracerProvider, SpanData, SpanExporter,
        },
    };
    use tracing::{Level, subscriber::NoSubscriber};
    use tracing_subscriber::{
        Layer as _,
        filter::{LevelFilter, Targets},
        fmt::MakeWriter,
        layer::SubscriberExt as _,
    };

    use super::{
        Endpoint, Endpoints, InitError, Logs, Settings, Telemetry, exported, init, log_panic,
        panic_message, subscriber,
    };

    #[test]
    fn what_is_exported_is_info_and_up_and_nothing_of_the_exporters() {
        let exported = exported();
        assert!(exported.would_enable("scaffold::rest", &Level::INFO));
        assert!(exported.would_enable("database", &Level::ERROR));
        assert!(!exported.would_enable("scaffold", &Level::DEBUG));
        for target in [
            "opentelemetry",
            "opentelemetry_sdk",
            "opentelemetry-otlp",
            "opentelemetry-http",
            "hyper",
            "hyper_util::client::legacy",
            super::STDOUT_ALONE,
        ] {
            assert!(!exported.would_enable(target, &Level::ERROR), "{target}");
        }
    }

    /// What the events of a test come to, as the lines that the process would write.
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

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

    /// Runs `body` with [`log_panic`] as the hook, which takes each backtrace from `backtrace`,
    /// and gives the message of each panic of this thread that reached Rust's own hook instead.
    /// The hook is the process's, so one test at a time sets it, and a panic of another thread,
    /// such as another test's, is left out.
    fn with_hook(backtrace: fn() -> Backtrace, body: impl FnOnce()) -> Vec<String> {
        static HOOK: Mutex<()> = Mutex::new(());
        let _one_at_a_time = HOOK.lock().unwrap_or_else(PoisonError::into_inner);

        let unheard = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&unheard);
        let this = thread::current().id();
        panic::set_hook(Box::new(move |info| {
            let tell = |info: &PanicHookInfo<'_>| {
                if thread::current().id() == this {
                    told.lock().unwrap().push(panic_message(info).to_owned());
                }
            };
            log_panic(info, backtrace, &tell);
        }));
        body();
        drop(panic::take_hook());

        unheard.lock().unwrap().clone()
    }

    /// A subscriber that writes what it is given to `lines`, at `info` and up.
    fn writing_to(lines: &Lines) -> impl tracing::Subscriber + Send + Sync {
        tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_writer(lines.clone())
            .finish()
    }

    /// Each kind of payload: the text of `panic!` with no arguments, the `String` of one with
    /// some, and a value that isn't text, which has no message to give. Then the backtrace, where
    /// one is captured.
    #[test]
    fn a_panic_is_an_error_with_its_location() {
        let lines = Lines::default();
        let unheard = with_hook(Backtrace::disabled, || {
            tracing::subscriber::with_default(writing_to(&lines), || {
                let text = "formatted";
                let caught = [
                    panic::catch_unwind(|| panic!("plain")),
                    panic::catch_unwind(AssertUnwindSafe(|| panic!("{text}"))),
                    panic::catch_unwind(|| panic::panic_any(5_u8)),
                ];
                assert!(caught.iter().all(Result::is_err));
            });
        });
        assert!(unheard.is_empty(), "{unheard:?}");

        let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        for (line, message) in lines.iter().zip(["plain", "formatted", "a panic with no message"]) {
            let start = format!(
                "ERROR telemetry::panic: panic: {message} code.file.path=\"telemetry/src/lib.rs\" \
                 code.line.number="
            );
            assert!(line.trim_start().starts_with(&start), "{line}");
            assert!(line.contains(" code.column.number="), "{line}");
            assert!(!line.contains("exception.stacktrace"), "{line}");
        }

        let traced = Lines::default();
        let unheard = with_hook(Backtrace::force_capture, || {
            tracing::subscriber::with_default(writing_to(&traced), || {
                assert!(panic::catch_unwind(|| panic!("traced")).is_err());
            });
        });
        assert!(unheard.is_empty(), "{unheard:?}");
        let text = String::from_utf8(traced.0.lock().unwrap().clone()).unwrap();
        assert!(text.contains("panic: traced "), "{text}");
        assert!(text.contains(" exception.stacktrace="), "{text}");
    }

    /// A writer that panics, as a subscriber's own code can.
    struct Panicking;

    impl io::Write for Panicking {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            panic!("in the writer");
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A panic that no layer would take goes to Rust's own hook, so that it is said somewhere:
    /// with no subscriber, with one that leaves the panic's target out, and in the subscriber
    /// itself, here in its writer, while `tracing` gives what the hook logs to none.
    #[test]
    fn a_panic_that_no_layer_takes_goes_to_rusts_own_hook() {
        let lines = Lines::default();
        let unheard = with_hook(Backtrace::disabled, || {
            tracing::subscriber::with_default(NoSubscriber::default(), || {
                assert!(panic::catch_unwind(|| panic!("with no subscriber")).is_err());
            });

            let left_out = Targets::new()
                .with_default(LevelFilter::INFO)
                .with_target("telemetry", LevelFilter::OFF);
            let layer = tracing_subscriber::fmt::layer().with_writer(lines.clone());
            let subscriber = tracing_subscriber::registry().with(layer.with_filter(left_out));
            tracing::subscriber::with_default(subscriber, || {
                assert!(panic::catch_unwind(|| panic!("left out")).is_err());
            });

            let subscriber = tracing_subscriber::fmt().with_writer(|| Panicking).finish();
            tracing::subscriber::with_default(subscriber, || {
                let logged = panic::catch_unwind(|| tracing::info!("to a writer that panics"));
                assert!(logged.is_err());
            });
        });

        assert_eq!(unheard, ["with no subscriber", "left out", "in the writer"]);
        assert!(lines.0.lock().unwrap().is_empty());
    }

    /// The process's subscriber, whose traces layer takes every event whatever becomes of its
    /// spans, and whose logs' layer is there with no logs: a panic that `RUST_LOG` leaves out of
    /// stdout, with no logs exported, goes to Rust's own hook, inside a span or not. One that
    /// stdout lets through is a line there.
    #[test]
    fn a_panic_that_the_process_neither_writes_nor_exports_goes_to_rusts_own_hook() {
        let traces = SdkTracerProvider::builder().build();
        let panics = |stdout: &str, lines: &Lines| {
            let subscriber = subscriber(
                stdout.parse().unwrap(),
                lines.clone(),
                &traces,
                "test".to_owned(),
                None,
            );
            with_hook(Backtrace::disabled, || {
                tracing::subscriber::with_default(subscriber, || {
                    assert!(panic::catch_unwind(|| panic!("outside a span")).is_err());
                    let span = tracing::info_span!("request");
                    let inside = span.in_scope(|| panic::catch_unwind(|| panic!("in a span")));
                    assert!(inside.is_err());
                });
            })
        };

        let hidden = Lines::default();
        assert_eq!(panics("scaffold=debug", &hidden), ["outside a span", "in a span"]);
        assert!(hidden.0.lock().unwrap().is_empty());

        let written = Lines::default();
        assert_eq!(panics("info", &written), Vec::<String>::new());
        let text = String::from_utf8(written.0.lock().unwrap().clone()).unwrap();
        assert_eq!(text.matches(" ERROR ").count(), 2, "{text}");
        assert!(text.contains("panic: outside a span"), "{text}");
        assert!(text.contains("panic: in a span"), "{text}");
    }

    fn settings(endpoints: Endpoints) -> Settings {
        Settings {
            service_name: "test".to_owned(),
            service_version: "1".to_owned(),
            stdout: "info".parse().unwrap(),
            protocol: super::Protocol::HttpProtobuf,
            endpoints,
            headers: "a=b".parse().unwrap(),
            resource: "service.namespace=tests".parse().unwrap(),
        }
    }

    /// Inside a runtime, which the exports run on, and once, as the process has one subscriber. Its
    /// exporters are built whether a receiver is there or not, as none is reached before an export.
    #[test]
    fn init_takes_a_runtime_and_happens_once() {
        let nowhere: Endpoint = "http://127.0.0.1:1".parse().unwrap();
        let endpoints = || Endpoints::new(Some(&nowhere), None, Logs::Otlp(None), None);
        assert!(matches!(init(settings(endpoints())).err(), Some(InitError::NoRuntime)));

        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let entered = runtime.enter();
        let telemetry = init(settings(endpoints())).unwrap();
        let again = init(settings(Endpoints::default())).err();
        assert!(matches!(again, Some(InitError::Subscriber(_))), "{again:?}");
        drop(entered);

        let started = Instant::now();
        let flushed = thread::spawn(move || telemetry.shutdown(Duration::from_secs(1)));
        drop(flushed.join().unwrap());
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    }

    /// An exporter of spans that does what it is told with each batch.
    #[derive(Debug)]
    enum Exporter {
        /// Takes longer than any test waits, as a collector that never answers would.
        Stuck,
        /// Fails, as a collector that refuses the export would.
        Refusing,
    }

    impl SpanExporter for Exporter {
        fn export(&self, _: Vec<SpanData>) -> impl Future<Output = OTelSdkResult> + Send {
            let stuck = matches!(self, Self::Stuck);
            async move {
                if stuck {
                    thread::sleep(Duration::from_secs(30));
                    return Ok(());
                }
                Err(OTelSdkError::InternalFailure("refused".to_owned()))
            }
        }
    }

    /// Spans exported by `exporter`, in batches, with one waiting.
    fn traces_with_one_span(exporter: Exporter) -> SdkTracerProvider {
        let provider = SdkTracerProvider::builder()
            .with_span_processor(BatchSpanProcessor::builder(exporter).build())
            .build();
        provider.tracer("test").in_span("waiting", |_| {});
        provider
    }

    /// Each signal shuts down well, at once, as do the spans alone, which every process has.
    #[test]
    fn a_shutdown_that_goes_well_is_ok() {
        let traces = SdkTracerProvider::builder()
            .with_simple_exporter(InMemorySpanExporter::default())
            .build();
        Telemetry { traces, logs: None, metrics: None }.shutdown(Duration::from_secs(10)).unwrap();

        let traces = SdkTracerProvider::builder()
            .with_simple_exporter(InMemorySpanExporter::default())
            .build();
        let logs = SdkLoggerProvider::builder()
            .with_simple_exporter(InMemoryLogExporter::default())
            .build();
        let metrics = SdkMeterProvider::builder()
            .with_reader(PeriodicReader::builder(InMemoryMetricExporter::default()).build())
            .build();
        let telemetry = Telemetry { traces, logs: Some(logs), metrics: Some(metrics) };

        let started = Instant::now();
        telemetry.shutdown(Duration::from_secs(10)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    }

    /// A signal whose export hangs is given up on at the deadline, and one that can't shut down
    /// says why, each by its signal.
    #[test]
    fn a_shutdown_gives_up_at_its_deadline_and_names_what_failed() {
        let telemetry =
            Telemetry { traces: traces_with_one_span(Exporter::Stuck), logs: None, metrics: None };
        let started = Instant::now();
        let error = telemetry.shutdown(Duration::from_millis(200)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        assert!(error.to_string().starts_with("traces: "), "{error}");

        // The SDK's shutdown is `Ok` where the export failed, which it logs, and an error where
        // it can't shut down, as a provider that has shut down already can't.
        let logs = SdkLoggerProvider::builder()
            .with_simple_exporter(InMemoryLogExporter::default())
            .build();
        logs.shutdown().unwrap();
        let telemetry = Telemetry {
            traces: traces_with_one_span(Exporter::Refusing),
            logs: Some(logs),
            metrics: None,
        };
        let error = telemetry.shutdown(Duration::from_secs(10)).unwrap_err();
        assert!(error.to_string().starts_with("logs: "), "{error}");
        assert!(!error.to_string().contains("traces"), "{error}");
    }
}
