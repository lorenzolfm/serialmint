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

pub const EXPORT_TIMEOUT: Duration = Duration::from_secs(4);

const SPAN_DELAY: Duration = Duration::from_secs(5);
const LOG_DELAY: Duration = Duration::from_secs(1);

pub const METRICS_INTERVAL: Duration = Duration::from_secs(10);

const QUEUE_MAX: usize = 2048;
const BATCH_MAX: usize = 512;

pub const STDOUT_ALONE: &str = "telemetry::stdout";

const PANIC: &str = "telemetry::panic";

const EXPORTER_TARGETS: [&str; 4] = ["opentelemetry", "hyper", "hyper_util", STDOUT_ALONE];

#[derive(Debug)]
pub struct Settings {
    pub service_name: String,
    pub service_version: String,
    pub stdout: Filter,
    pub protocol: Protocol,
    pub endpoints: Endpoints,
    pub headers: Headers,
    pub resource: ResourceAttributes,
}

#[must_use = "dropping it drops what has yet to be exported"]
pub struct Telemetry {
    traces: SdkTracerProvider,
    logs: Option<SdkLoggerProvider>,
    metrics: Option<SdkMeterProvider>,
}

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

    if let Some(provider) = &metrics {
        global::set_meter_provider(provider.clone());
    }
    let unheard = panic::take_hook();
    panic::set_hook(Box::new(move |info| log_panic(info, Backtrace::capture, &*unheard)));
    Ok(Telemetry { traces, logs, metrics })
}

#[must_use]
pub fn meter() -> Meter {
    global::meter("telemetry")
}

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
    let records = logs.map(OpenTelemetryTracingBridge::new);
    let kept = if records.is_some() { exported() } else { Targets::new() };
    tracing_subscriber::registry().with(stdout).with(spans).with(records.with_filter(kept))
}

fn exported() -> Targets {
    let off = EXPORTER_TARGETS.map(|target| (target, LevelFilter::OFF));
    Targets::new().with_default(LevelFilter::INFO).with_targets(off)
}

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

fn panic_message<'info>(info: &'info PanicHookInfo<'_>) -> &'info str {
    let payload = info.payload();
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("a panic with no message")
}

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

    fn metrics(&self, endpoint: &Endpoint) -> Result<MetricExporter, InitError> {
        let builder =
            MetricExporter::builder().with_http().with_temporality(Temporality::Cumulative);
        let built = self.configure(builder, endpoint).build();
        built.map_err(|error| InitError::Exporter("metrics", error))
    }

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

#[derive(Debug)]
pub enum InitError {
    NoRuntime,
    Subscriber(TryInitError),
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
    pub fn shutdown(self, within: Duration) -> Result<(), ShutdownError> {
        let deadline = Instant::now() + within;
        let (done, finished) = mpsc::channel();
        let mut pending = Vec::new();
        let mut failures = Vec::new();
        let mut started = 0_usize;

        let Self { traces, logs, metrics } = self;
        let mut start =
            |signal: &'static str, shutdown: Box<dyn FnOnce() -> OTelSdkResult + Send>| {
                started += 1;
                let done = done.clone();
                let spawned = thread::Builder::new()
                    .name(format!("telemetry-shutdown-{signal}"))
                    .spawn(move || {
                        drop(done.send((signal, shutdown())));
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
        assert!((1..=3).contains(&started), "{started} signals");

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

    fn writing_to(lines: &Lines) -> impl tracing::Subscriber + Send + Sync {
        tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_writer(lines.clone())
            .finish()
    }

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

    struct Panicking;

    impl io::Write for Panicking {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            panic!("in the writer");
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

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

    #[derive(Debug)]
    enum Exporter {
        Stuck,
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

    fn traces_with_one_span(exporter: Exporter) -> SdkTracerProvider {
        let provider = SdkTracerProvider::builder()
            .with_span_processor(BatchSpanProcessor::builder(exporter).build())
            .build();
        provider.tracer("test").in_span("waiting", |_| {});
        provider
    }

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

    #[test]
    fn a_shutdown_gives_up_at_its_deadline_and_names_what_failed() {
        let telemetry =
            Telemetry { traces: traces_with_one_span(Exporter::Stuck), logs: None, metrics: None };
        let started = Instant::now();
        let error = telemetry.shutdown(Duration::from_millis(200)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        assert!(error.to_string().starts_with("traces: "), "{error}");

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
