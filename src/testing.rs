use opentelemetry::metrics::MeterProvider as _;
use tower::ServiceExt as _;

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

pub(crate) const STREAMS_PER_HUB_MAX: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(4).unwrap();

pub(crate) const IDLE_MAX: std::time::Duration = std::time::Duration::from_secs(2);

pub(crate) const RELYING_PARTY_ID: &str = "example.com";

pub(crate) const ORIGIN: &str = "https://admin.example.com";

pub(crate) fn relying_party() -> webauthn::RelyingParty {
    webauthn::RelyingParty::new(RELYING_PARTY_ID, ORIGIN).unwrap()
}

#[derive(Clone, Default)]
struct Lines(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) struct Observed {
    exporter: opentelemetry_sdk::metrics::InMemoryMetricExporter,
    provider: opentelemetry_sdk::metrics::SdkMeterProvider,
    lines: Lines,
    _subscriber: tracing::subscriber::DefaultGuard,
}

impl Observed {
    pub(crate) fn start() -> Self {
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let provider =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        let lines = Lines::default();
        let writer = lines.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_max_level(tracing::Level::WARN)
            .with_writer(move || writer.clone())
            .finish();
        let subscriber = tracing::subscriber::set_default(subscriber);
        Self { exporter, provider, lines, _subscriber: subscriber }
    }

    pub(crate) fn meter(&self) -> opentelemetry::metrics::Meter {
        self.provider.meter("test")
    }

    pub(crate) fn warnings(&self) -> Vec<String> {
        let text = String::from_utf8(self.lines.0.lock().unwrap().clone()).unwrap();
        text.lines().map(str::to_owned).collect()
    }

    pub(crate) fn rejected(&self, listener: &str, reason: &str) -> u64 {
        self.provider.force_flush().unwrap();
        let exported = self.exporter.get_finished_metrics().unwrap();
        let metric = exported
            .last()
            .unwrap()
            .scope_metrics()
            .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
            .find(|metric| metric.name() == telemetry::LISTENER_CONNECTIONS_REJECTED_METRIC)
            .unwrap();
        let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
            opentelemetry_sdk::metrics::data::MetricData::Sum(sum),
        ) = metric.data()
        else {
            panic!("{} is a u64 counter", metric.name());
        };
        let expected = [("listener", listener), ("reason", reason)];
        let point = sum.data_points().find(|point| {
            point.attributes().count() == expected.len()
                && point.attributes().all(|label| {
                    expected.contains(&(label.key.as_str(), label.value.as_str().as_ref()))
                })
        });
        point.unwrap_or_else(|| panic!("no point for {listener} and {reason}")).value()
    }
}

pub(crate) struct Served {
    pub(crate) test_database: database::testing::TestDatabase,
    pub(crate) grpc_url: String,
    pub(crate) admin_url: String,
    pub(crate) ws_url: String,
    pub(crate) mcp_address: std::net::SocketAddr,
    pub(crate) lightning: std::sync::Arc<serialmint::lightning::FakeLightning>,
    pub(crate) mint_quote_watch: features::watch::Hub<features::mint::MintQuoteWatch>,
    mint_keys: std::sync::Arc<features::keysets::MintKeys>,
    database: database_runtime::Database,
    router: axum::Router,
    state: handlers::state::AppState,
    draining: stop::Draining,
    _drain: stop::Drain,
    _tasks: stop::Tasks,
}

impl Served {
    pub(crate) async fn start() -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_behind(features::forwarded::TrustedProxies::none()).await
    }

    pub(crate) async fn start_behind(
        trusted_proxies: features::forwarded::TrustedProxies,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_with(
            trusted_proxies,
            "1".parse()?,
            std::sync::Arc::new(serialmint::lightning::FakeLightning::new()),
            false,
            false,
            STREAMS_PER_HUB_MAX,
        )
        .await
    }

    pub(crate) async fn start_held(
        error_floor: handlers::grpc::admin::floor::ErrorFloor,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_with(
            features::forwarded::TrustedProxies::none(),
            error_floor,
            std::sync::Arc::new(serialmint::lightning::FakeLightning::new()),
            false,
            false,
            STREAMS_PER_HUB_MAX,
        )
        .await
    }

    pub(crate) async fn start_with_streams(
        streams_per_hub_max: std::num::NonZeroUsize,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_with(
            features::forwarded::TrustedProxies::none(),
            "1".parse()?,
            std::sync::Arc::new(serialmint::lightning::FakeLightning::new()),
            false,
            false,
            streams_per_hub_max,
        )
        .await
    }

    pub(crate) async fn start_with_lightning(
        lightning: std::sync::Arc<serialmint::lightning::FakeLightning>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_with(
            features::forwarded::TrustedProxies::none(),
            "1".parse()?,
            lightning,
            true,
            false,
            STREAMS_PER_HUB_MAX,
        )
        .await
    }

    pub(crate) async fn start_with_settlement(
        lightning: std::sync::Arc<serialmint::lightning::FakeLightning>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_with(
            features::forwarded::TrustedProxies::none(),
            "1".parse()?,
            lightning,
            true,
            true,
            STREAMS_PER_HUB_MAX,
        )
        .await
    }

    async fn start_with(
        trusted_proxies: features::forwarded::TrustedProxies,
        error_floor: handlers::grpc::admin::floor::ErrorFloor,
        lightning: std::sync::Arc<serialmint::lightning::FakeLightning>,
        run_outbox: bool,
        run_settlement: bool,
        streams_per_hub_max: std::num::NonZeroUsize,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(WAIT_MAX).ok_or("a wait of zero")?;
        let pool_size = if run_outbox {
            std::num::NonZeroU16::new(4).unwrap()
        } else {
            std::num::NonZeroU16::MIN
        };
        let (database, _close_pool) = database_runtime::Database::build(
            test_database.database_url(),
            database_runtime::PoolOptions::new("test", pool_size, wait),
        );
        let pool = database.pool();
        let (sessions, _close_sessions) =
            database_runtime::Sessions::new(test_database.database_url());
        let cipher = std::sync::Arc::new(seal::testing::cipher());
        let subscriber_streams_max = std::num::NonZeroUsize::new(
            (streams_per_hub_max.get() / 2)
                .clamp(1, serialmint::watch::SUBSCRIBER_STREAMS_PER_HUB_MAX.get()),
        )
        .unwrap();
        let mut watches = serialmint::watch::Builder::partitioned(
            streams_per_hub_max,
            subscriber_streams_max,
            IDLE_MAX,
        );
        let mint_quote_watch = watches.hub();
        let melt_quote_watch = watches.hub();
        let proof_state_watch = watches.hub();
        let watches = watches.build();
        let indexes = std::sync::Arc::new(blind_index::testing::indexes());
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed())?);
        let booted =
            database::within(database::Budget::of(2), features::keysets::boot(&pool, &mint_keys))
                .await?;
        assert!(matches!(
            booted,
            features::keysets::BootOutcome::CreatedInitial(_)
                | features::keysets::BootOutcome::Verified { .. }
        ));
        let schedule =
            std::sync::Arc::new(serialmint::cron::Schedule::new(serialmint::crons::CRONS)?);
        let reserves = std::sync::Arc::clone(&lightning);
        let reserves: std::sync::Arc<dyn features::solvency::ReserveBalance> = reserves;
        let paying_account = std::sync::Arc::clone(&lightning);
        let paying_account: std::sync::Arc<dyn features::solvency::PayingAccount> = paying_account;
        let initial_controls =
            database::within(database::Budget::of(1), features::operational_controls::load(&pool))
                .await?;
        let operational_controls =
            features::operational_controls::ControlsCache::new(initial_controls);
        let trusted_proxies = std::sync::Arc::new(trusted_proxies);
        let grpc_trusted_proxies = std::sync::Arc::clone(&trusted_proxies);
        let operator_info: std::sync::Arc<features::info::OperatorInfo> = std::sync::Arc::default();
        let shared_schedule = std::sync::Arc::clone(&schedule);
        let shared_schedule: std::sync::Arc<dyn features::cron::Schedule> = shared_schedule;
        let mcp = handlers::mcp::McpState {
            commit: None,
            database: pool.clone(),
            cipher: std::sync::Arc::clone(&cipher),
            crons: handlers::mcp::Crons(shared_schedule),
            outbox_addresses: serialmint::messages::ADDRESSES,
            reserves: std::sync::Arc::clone(&reserves),
            paying_account: Some(std::sync::Arc::clone(&paying_account)),
            operator_info: std::sync::Arc::clone(&operator_info),
            mint_limits: features::mint::MintLimits::default(),
            melt_limits: features::melt::MeltLimits::default(),
            solvency_runs: handlers::mcp::SolvencyRuns::default(),
        };
        let mcp_trusted_proxies = std::sync::Arc::clone(&trusted_proxies);
        let admin = handlers::grpc::admin::AdminState {
            commit: None,
            database: pool.clone(),
            cipher,
            indexes,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            hasher: std::sync::Arc::new(password::Hasher::new(std::num::NonZeroU8::MIN)),
            error_floor,
            trusted_proxies: std::sync::Arc::clone(&trusted_proxies),
            relying_party: std::sync::Arc::new(crate::testing::relying_party()),
            schedule,
            outbox_addresses: serialmint::messages::ADDRESSES,
            reserves,
            paying_account: Some(paying_account),
            operator_info: std::sync::Arc::clone(&operator_info),
            operational_controls: operational_controls.clone(),
            mint_limits: features::mint::MintLimits::default(),
            melt_limits: features::melt::MeltLimits::default(),
        };
        let state = handlers::state::AppState {
            database: pool,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info,
            operational_controls: operational_controls.clone(),
            mint_limits: features::mint::MintLimits::default(),
            melt_limits: features::melt::MeltLimits::default(),
            unix_seconds_now: serialmint::clock::unix_seconds,
            mint_quote_watch: mint_quote_watch.clone(),
            melt_quote_watch,
            proof_state_watch,
            lightning_node_info: lightning.node_info_snapshot(),
            trusted_proxies,
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address: std::net::SocketAddr = listener.local_addr()?;
        let mut tasks = stop::Tasks::new();
        let watch_database = database.clone();
        let watch_sessions = sessions.clone();
        tasks.spawn("watch", |stop| {
            serialmint::watch::run(
                watches,
                operational_controls,
                watch_database,
                watch_sessions,
                stop,
            )
        });
        if run_outbox {
            let outbox = serialmint::outbox::Outbox::new(serialmint::messages::HANDLERS)?
                .polling_every(std::time::Duration::from_millis(50));
            let cloned_lightning = std::sync::Arc::clone(&lightning);
            let lightning_client: std::sync::Arc<dyn serialmint::lightning::Lightning> =
                cloned_lightning;
            let outbox_context = serialmint::outbox::Context {
                database: database.clone(),
                lightning: lightning_client,
                mint_keys: std::sync::Arc::clone(&mint_keys),
            };
            tasks.spawn("outbox", |stop| {
                serialmint::outbox::run(outbox, outbox_context, sessions, stop)
            });
        }
        if run_settlement {
            let settlement_database = database.clone();
            let cloned_lightning = std::sync::Arc::clone(&lightning);
            let settlement_lightning: std::sync::Arc<dyn serialmint::lightning::Lightning> =
                cloned_lightning;
            tasks.spawn("mint settlement", |stop| {
                serialmint::settlement::run(
                    serialmint::settlement::Subscriber::new(),
                    settlement_database,
                    settlement_lightning,
                    stop,
                )
            });
        }
        let (draining, drain) = stop::Draining::within(&tasks);
        let serve = crate::serve::grpc(
            listener,
            grpc_trusted_proxies,
            draining.clone(),
            std::future::pending(),
        );
        tokio::spawn(serve);
        let admin_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let admin_address: std::net::SocketAddr = admin_listener.local_addr()?;
        let serve_admin = crate::serve::admin_grpc(
            admin_listener,
            admin,
            draining.clone(),
            std::future::pending(),
        );
        tokio::spawn(serve_admin);

        let mcp_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let mcp_address: std::net::SocketAddr = mcp_listener.local_addr()?;
        let serve_mcp =
            crate::serve::mcp(mcp_listener, mcp, mcp_trusted_proxies, std::future::pending());
        tokio::spawn(serve_mcp);

        let rest_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let rest_address: std::net::SocketAddr = rest_listener.local_addr()?;
        let serve_rest = crate::serve::rest(
            rest_listener,
            state.clone(),
            handlers::rest::QuoteLimits::DEFAULT,
            draining.clone(),
            std::future::pending(),
        );
        tokio::spawn(serve_rest);

        let router = handlers::rest::router(state.clone(), draining.clone());
        let grpc_url = format!("http://{address}");
        let admin_url = format!("http://{admin_address}");
        let ws_url = format!("ws://{rest_address}/v1/ws");
        Ok(Self {
            test_database,
            grpc_url,
            admin_url,
            ws_url,
            mcp_address,
            lightning,
            mint_quote_watch,
            mint_keys,
            database,
            router,
            state,
            draining,
            _drain: drain,
            _tasks: tasks,
        })
    }

    pub(crate) async fn watch_mint_quote(
        &self,
        quote_id: features::mint::QuoteId,
    ) -> Result<serialmint::watch::Opened<features::mint::MintQuoteWatch>, database::Error> {
        let pool = self.database.pool();
        database::within(
            database::Budget::of(1),
            self.mint_quote_watch.open(&pool, quote_id.digest()),
        )
        .await
    }

    pub(crate) async fn settle_mint_invoices(
        &self,
    ) -> Result<features::mint::PaidOutcome, serialmint::cron::Error> {
        let cloned_lightning = std::sync::Arc::clone(&self.lightning);
        let lightning_client: std::sync::Arc<dyn serialmint::lightning::Lightning> =
            cloned_lightning;
        let context = serialmint::cron::Context {
            database: self.database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&self.mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        database::within(
            database::Budget::of(2),
            serialmint::crons::reconcile_mint_invoices_once(&context),
        )
        .await
    }

    pub(crate) async fn settle_pending_melts(
        &self,
        minimum_age: std::time::Duration,
    ) -> Result<serialmint::crons::PendingMeltsChecked, serialmint::cron::Error> {
        let cloned_lightning = std::sync::Arc::clone(&self.lightning);
        let lightning_client: std::sync::Arc<dyn serialmint::lightning::Lightning> =
            cloned_lightning;
        let context = serialmint::cron::Context {
            database: self.database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&self.mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();
        database::within(
            database::Budget::of(1 + 2 * features::melt::PENDING_SETTLE_BATCH_MAX.get()),
            serialmint::crons::settle_pending_melts_once(
                &context,
                &stop,
                minimum_age,
                &serialmint::crons::PendingMeltsCursor::starting_after(None),
            ),
        )
        .await
    }

    pub(crate) async fn expire_quotes(
        &self,
    ) -> Result<serialmint::crons::ExpiredQuotesDeleted, serialmint::cron::Error> {
        let cloned_lightning = std::sync::Arc::clone(&self.lightning);
        let lightning_client: std::sync::Arc<dyn serialmint::lightning::Lightning> =
            cloned_lightning;
        let context = serialmint::cron::Context {
            database: self.database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&self.mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();
        database::within(
            database::Budget::of(serialmint::crons::EXPIRE_QUOTES_BATCHES_MAX.get() * 2),
            serialmint::crons::expire_quotes_once(&context, &stop),
        )
        .await
    }

    pub(crate) async fn check_solvency(
        &self,
    ) -> Result<serialmint::crons::SolvencyChecked, serialmint::cron::Error> {
        let cloned_lightning = std::sync::Arc::clone(&self.lightning);
        let lightning_client: std::sync::Arc<dyn serialmint::lightning::Lightning> =
            cloned_lightning;
        let context = serialmint::cron::Context {
            database: self.database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&self.mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        database::within(database::Budget::of(1), serialmint::crons::check_solvency_once(&context))
            .await
    }

    pub(crate) async fn run_check_solvency_cron(&self) -> database::queries::cron_runs::Ended {
        let cloned_lightning = std::sync::Arc::clone(&self.lightning);
        let lightning_client: std::sync::Arc<dyn serialmint::lightning::Lightning> =
            cloned_lightning;
        let context = serialmint::cron::Context {
            database: self.database.clone(),
            lightning: lightning_client,
            mint_keys: std::sync::Arc::clone(&self.mint_keys),
            paying_account: None,
            mint_limits: features::mint::MintLimits::DEFAULT,
        };
        let (stop, _guard) = stop::new();
        let claimed = database::within(
            database::Budget::of(1),
            self.database.write(async |connection| {
                database::queries::cron_runs::claim(
                    connection,
                    serialmint::crons::CHECK_SOLVENCY.key(),
                    serialmint::crons::CHECK_SOLVENCY.interval(),
                    serialmint::crons::CHECK_SOLVENCY.timeout(),
                    serialmint::crons::CHECK_SOLVENCY.default_enabled(),
                )
                .await
            }),
        )
        .await
        .unwrap();
        let database::queries::cron_runs::SlotRun::Claimed(claimed_run) = claimed.run else {
            panic!("expected claimed check-solvency run");
        };
        let ended = serialmint::crons::CHECK_SOLVENCY.run_caught(context, stop).await;
        let ended_to_finish = ended.clone();
        let finished = database::within(
            database::Budget::of(1),
            self.database.write(async move |connection| {
                database::queries::cron_runs::finish(connection, &claimed_run, &ended_to_finish)
                    .await
            }),
        )
        .await
        .unwrap();
        assert!(finished);
        ended
    }

    pub(crate) async fn rest(
        &self,
        request: axum::http::Request<axum::body::Body>,
    ) -> axum::response::Response {
        let response = self.router.clone().oneshot(request).await;
        match response {
            Ok(response) => response,
            Err(infallible) => match infallible {},
        }
    }

    pub(crate) fn state(&self) -> (handlers::state::AppState, stop::Draining) {
        (self.state.clone(), self.draining.clone())
    }

    pub(crate) fn peer_router(
        &self,
        operational_controls: features::operational_controls::ControlsCache,
    ) -> axum::Router {
        let state = handlers::state::AppState { operational_controls, ..self.state.clone() };
        handlers::rest::router(state, self.draining.clone())
    }

    pub(crate) fn database_pool(&self) -> database::Pool {
        self.database.pool()
    }

    pub(crate) async fn look(&self) -> Result<tokio_postgres::Client, tokio_postgres::Error> {
        let (client, connection) =
            tokio_postgres::connect(self.test_database.url(), tokio_postgres::NoTls).await?;
        tokio::spawn(connection);
        client.batch_execute("SET default_transaction_isolation = 'read committed'").await?;
        Ok(client)
    }
}
