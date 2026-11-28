use tower::ServiceExt as _;
const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

pub(crate) const STREAMS_MAX: std::num::NonZeroUsize = std::num::NonZeroUsize::new(4).unwrap();

pub(crate) const IDLE_MAX: std::time::Duration = std::time::Duration::from_secs(2);

pub(crate) const RELYING_PARTY_ID: &str = "example.com";

pub(crate) const ORIGIN: &str = "https://admin.example.com";

pub(crate) fn relying_party() -> webauthn::RelyingParty {
    webauthn::RelyingParty::new(RELYING_PARTY_ID, ORIGIN).unwrap()
}

pub(crate) struct Served {
    pub(crate) test_database: database::testing::TestDatabase,
    pub(crate) grpc_url: String,
    pub(crate) admin_url: String,
    router: axum::Router,
    _drain: stop::Drain,
    _tasks: stop::Tasks,
}

impl Served {
    pub(crate) async fn start() -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_behind(scaffold::forwarded::TrustedProxies::none()).await
    }

    pub(crate) async fn start_behind(
        trusted_proxies: scaffold::forwarded::TrustedProxies,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_with(trusted_proxies, "1".parse()?).await
    }

    pub(crate) async fn start_held(
        error_floor: crate::grpc::admin::floor::ErrorFloor,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::start_with(scaffold::forwarded::TrustedProxies::none(), error_floor).await
    }

    async fn start_with(
        trusted_proxies: scaffold::forwarded::TrustedProxies,
        error_floor: crate::grpc::admin::floor::ErrorFloor,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(WAIT_MAX).ok_or("a wait of zero")?;
        let (database, _close_pool) = database::Database::build(
            test_database.database_url(),
            database::PoolOptions::new("test", std::num::NonZeroU16::MIN, wait),
        );
        let (sessions, _close_sessions) = database::Sessions::new(test_database.database_url());
        let cipher = std::sync::Arc::new(seal::testing::cipher());
        let mut watches = scaffold::watch::Watches::bounded(STREAMS_MAX, IDLE_MAX);
        let sample_watch = watches.hub();
        let indexes = std::sync::Arc::new(blind_index::testing::indexes());
        let admin = crate::grpc::admin::AdminState {
            database: database.clone(),
            cipher: std::sync::Arc::clone(&cipher),
            indexes: std::sync::Arc::clone(&indexes),
            hasher: std::sync::Arc::new(password::Hasher::new(std::num::NonZeroU8::MIN)),
            error_floor,
            trusted_proxies: std::sync::Arc::new(trusted_proxies),
            relying_party: std::sync::Arc::new(crate::testing::relying_party()),
            schedule: std::sync::Arc::new(scaffold::cron::Schedule::new(scaffold::crons::CRONS)?),
        };
        let state =
            crate::state::AppState { database: database.clone(), cipher, indexes, sample_watch };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address: std::net::SocketAddr = listener.local_addr()?;
        let mut tasks = stop::Tasks::new();
        tasks.spawn("watch", |stop| scaffold::watch::run(watches, database, sessions, stop));
        let (draining, drain) = stop::Draining::within(&tasks);
        let serve =
            crate::grpc::serve(listener, state.clone(), draining.clone(), std::future::pending());
        tokio::spawn(serve);
        let admin_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let admin_address: std::net::SocketAddr = admin_listener.local_addr()?;
        let serve_admin = crate::grpc::admin::serve(
            admin_listener,
            admin,
            draining.clone(),
            std::future::pending(),
        );
        tokio::spawn(serve_admin);

        let router = crate::rest::router(state, draining);
        let grpc_url = format!("http://{address}");
        let admin_url = format!("http://{admin_address}");
        Ok(Self { test_database, grpc_url, admin_url, router, _drain: drain, _tasks: tasks })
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

    pub(crate) async fn look(&self) -> Result<tokio_postgres::Client, tokio_postgres::Error> {
        let (client, connection) =
            tokio_postgres::connect(self.test_database.url(), tokio_postgres::NoTls).await?;
        tokio::spawn(connection);
        client.batch_execute("SET default_transaction_isolation = 'read committed'").await?;
        Ok(client)
    }
}
