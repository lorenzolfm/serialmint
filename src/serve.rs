use prost::Message as _;

mod grpc_limit;
mod idle;
mod limit;
mod peers;
mod rejections;

const CLIENT_CONNECTIONS_MAX: usize = 512;

const CLIENT_CONNECTIONS_PER_IP_MAX: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(64).unwrap();

const CLIENT_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

const CLIENT_CONNECTION_LIFETIME_MAX: std::time::Duration = std::time::Duration::from_mins(5);

const HTTP2_KEEPALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

const HTTP2_KEEPALIVE_TIMEOUT: std::time::Duration = CLIENT_WAIT_MAX;

const TCP_KEEPALIVE: std::time::Duration = std::time::Duration::from_mins(1);

const RPC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

const PUBLIC_STREAMS_PER_CONNECTION_MAX: std::num::NonZeroU32 =
    std::num::NonZeroU32::new(128).unwrap();

const _: () = assert!(CLIENT_CONNECTIONS_PER_IP_MAX.get() < CLIENT_CONNECTIONS_MAX);
const _: () = assert!(CLIENT_WAIT_MAX.as_nanos() < crate::shutdown::WAIT_MIN.as_nanos());
const _: () = assert!(RPC_TIMEOUT.as_nanos() > database::TRANSACTION_TIMEOUT.as_nanos());
const _: () = assert!(CLIENT_CONNECTION_LIFETIME_MAX.as_nanos() >= CLIENT_WAIT_MAX.as_nanos());

const _: () = assert!(handlers::rest::WS_CONNECTIONS_MAX.get() <= CLIENT_CONNECTIONS_MAX / 2);

#[derive(Clone, Copy)]
struct GrpcLimits {
    connections_max: std::num::NonZeroUsize,
    connections_per_ip_max: std::num::NonZeroUsize,
    handshake_timeout: std::time::Duration,
    idle_timeout: std::time::Duration,
    rpc_timeout: std::time::Duration,
    connection_lifetime_max: std::time::Duration,
    http2_keepalive_interval: std::time::Duration,
    http2_keepalive_timeout: std::time::Duration,
    tcp_keepalive: std::time::Duration,
    streams_per_connection_max: std::num::NonZeroU32,
}

impl GrpcLimits {
    const fn new(
        connections_max: std::num::NonZeroUsize,
        connections_per_ip_max: std::num::NonZeroUsize,
        handshake_timeout: std::time::Duration,
        idle_timeout: std::time::Duration,
        rpc_timeout: std::time::Duration,
        connection_lifetime_max: std::time::Duration,
        http2_keepalive_interval: std::time::Duration,
        http2_keepalive_timeout: std::time::Duration,
        tcp_keepalive: std::time::Duration,
        streams_per_connection_max: std::num::NonZeroU32,
    ) -> Self {
        assert!(connections_max.get() <= tokio::sync::Semaphore::MAX_PERMITS);
        assert!(connections_per_ip_max.get() <= connections_max.get());
        assert!(!handshake_timeout.is_zero());
        assert!(!idle_timeout.is_zero());
        assert!(!rpc_timeout.is_zero());
        assert!(connection_lifetime_max.as_nanos() >= handshake_timeout.as_nanos());
        assert!(connection_lifetime_max.as_nanos() >= idle_timeout.as_nanos());
        assert!(connection_lifetime_max.as_nanos() >= rpc_timeout.as_nanos());
        assert!(!http2_keepalive_interval.is_zero());
        assert!(!http2_keepalive_timeout.is_zero());
        assert!(!tcp_keepalive.is_zero());
        Self {
            connections_max,
            connections_per_ip_max,
            handshake_timeout,
            idle_timeout,
            rpc_timeout,
            connection_lifetime_max,
            http2_keepalive_interval,
            http2_keepalive_timeout,
            tcp_keepalive,
            streams_per_connection_max,
        }
    }

    fn connection_open_max(&self) -> std::time::Duration {
        self.connection_lifetime_max + self.rpc_timeout + self.idle_timeout
    }

    const PUBLIC: Self = Self::new(
        std::num::NonZeroUsize::new(CLIENT_CONNECTIONS_MAX).unwrap(),
        CLIENT_CONNECTIONS_PER_IP_MAX,
        CLIENT_WAIT_MAX,
        CLIENT_WAIT_MAX,
        RPC_TIMEOUT,
        CLIENT_CONNECTION_LIFETIME_MAX,
        HTTP2_KEEPALIVE_INTERVAL,
        HTTP2_KEEPALIVE_TIMEOUT,
        TCP_KEEPALIVE,
        PUBLIC_STREAMS_PER_CONNECTION_MAX,
    );

    const ADMIN: Self = Self::new(
        std::num::NonZeroUsize::new(CLIENT_CONNECTIONS_MAX).unwrap(),
        CLIENT_CONNECTIONS_PER_IP_MAX,
        CLIENT_WAIT_MAX,
        CLIENT_WAIT_MAX,
        RPC_TIMEOUT,
        CLIENT_CONNECTION_LIFETIME_MAX,
        HTTP2_KEEPALIVE_INTERVAL,
        HTTP2_KEEPALIVE_TIMEOUT,
        TCP_KEEPALIVE,
        handlers::grpc::admin::STREAMS_PER_CONNECTION_MAX,
    );
}

#[derive(Clone, Copy)]
enum Clients {
    Grpc,
    GrpcAndGrpcWeb,
}

struct UnaryHealth {
    inner: tonic_health::server::HealthService,
}

#[tonic::async_trait]
impl tonic_health::pb::health_server::Health for UnaryHealth {
    type WatchStream = tonic_health::server::WatchStream;

    async fn check(
        &self,
        request: tonic::Request<tonic_health::pb::HealthCheckRequest>,
    ) -> Result<tonic::Response<tonic_health::pb::HealthCheckResponse>, tonic::Status> {
        self.inner.check(request).await
    }

    async fn watch(
        &self,
        _request: tonic::Request<tonic_health::pb::HealthCheckRequest>,
    ) -> Result<tonic::Response<Self::WatchStream>, tonic::Status> {
        Err(tonic::Status::unimplemented("health watch is disabled"))
    }
}

fn methods(descriptor_sets: &[&'static [u8]]) -> Vec<String> {
    let mut methods = Vec::new();
    for descriptors in descriptor_sets {
        for (service_name, service) in services(descriptors) {
            let named =
                service.method.iter().map(|method| format!("{service_name}/{}", method.name()));
            methods.extend(named);
        }
    }
    methods
}

fn services(descriptors: &'static [u8]) -> Vec<(String, prost_types::ServiceDescriptorProto)> {
    #[expect(clippy::expect_used, reason = "the descriptors that the build embeds decode")]
    let set = prost_types::FileDescriptorSet::decode(descriptors)
        .expect("the descriptors that the build embeds decode");
    let mut services = Vec::new();
    for file in set.file {
        let package = file.package().to_owned();
        services.extend(file.service.into_iter().map(|service| {
            let name = format!("{package}.{}", service.name());
            (name, service)
        }));
    }
    services
}

fn names(services: &[String]) -> impl Iterator<Item = &str> {
    [""].into_iter().chain(services.iter().map(String::as_str))
}

pub(crate) async fn grpc(
    listener: tokio::net::TcpListener,
    trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
    draining: stop::Draining,
    shutdown: impl Future<Output = ()>,
) -> Result<(), stop::Error> {
    let routes = handlers::grpc::routes();
    serve_routes(
        listener,
        telemetry::Listener::Grpc,
        handlers::proto::FILE_DESCRIPTOR_SET,
        routes,
        GrpcLimits::PUBLIC,
        Clients::Grpc,
        trusted_proxies,
        draining,
        shutdown,
    )
    .await
}

pub(crate) async fn admin_grpc(
    listener: tokio::net::TcpListener,
    state: handlers::grpc::admin::AdminState<serialmint::cron::Schedule>,
    draining: stop::Draining,
    shutdown: impl Future<Output = ()>,
) -> Result<(), stop::Error> {
    let descriptors = handlers::proto::admin::FILE_DESCRIPTOR_SET;
    let trusted_proxies = std::sync::Arc::clone(&state.trusted_proxies);
    handlers::grpc::admin::routes(state)
        .serve_with(|routes| {
            serve_routes(
                listener,
                telemetry::Listener::AdminGrpc,
                descriptors,
                routes,
                GrpcLimits::ADMIN,
                Clients::GrpcAndGrpcWeb,
                trusted_proxies,
                draining,
                shutdown,
            )
        })
        .await
}

async fn serve_routes(
    listener: tokio::net::TcpListener,
    listener_name: telemetry::Listener,
    descriptors: &'static [u8],
    routes: tonic::service::Routes,
    limits: GrpcLimits,
    clients: Clients,
    trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
    draining: stop::Draining,
    shutdown: impl Future<Output = ()>,
) -> Result<(), stop::Error> {
    let served = [descriptors, tonic_health::pb::FILE_DESCRIPTOR_SET];
    let service_names: Vec<_> = services(descriptors).into_iter().map(|(name, _)| name).collect();
    assert!(!service_names.is_empty(), "the protos define this project's services");
    let mut reporter = tonic_health::server::HealthReporter::new();
    for name in &service_names {
        reporter.set_service_status(name, tonic_health::ServingStatus::Serving).await;
    }
    let health_service = tonic_health::pb::health_server::HealthServer::new(UnaryHealth {
        inner: tonic_health::server::HealthService::from_health_reporter(reporter.clone()),
    })
    .max_decoding_message_size(handlers::grpc::MESSAGE_BYTES_MAX.get());
    let shutdown = async move {
        draining.begun().await;
        for name in names(&service_names) {
            reporter.set_service_status(name, tonic_health::ServingStatus::NotServing).await;
        }
        shutdown.await;
        for name in names(&service_names) {
            reporter.clear_service_status(name).await;
        }
    };

    let routes = routes.add_service(health_service);

    assert!(!limits.http2_keepalive_interval.is_zero());
    assert!(!limits.http2_keepalive_timeout.is_zero());
    let meter = telemetry::meter();
    let incoming = crate::serve::grpc_limit::LimitedIncoming::new(
        listener,
        limits,
        trusted_proxies,
        crate::serve::rejections::Rejections::new(listener_name, &meter),
    );

    let requests = telemetry::Requests::grpc(&meter, methods(&served));
    let builder = tonic::transport::Server::builder()
        .timeout(limits.rpc_timeout)
        .max_connection_age(limits.connection_lifetime_max)
        .http2_keepalive_interval(Some(limits.http2_keepalive_interval))
        .http2_keepalive_timeout(Some(limits.http2_keepalive_timeout))
        .max_concurrent_streams(Some(limits.streams_per_connection_max.get()));
    match clients {
        Clients::Grpc => {
            builder
                .layer(crate::serve::grpc_limit::TrackInService)
                .layer(requests)
                .layer(AttachPeerAddress)
                .add_routes(routes)
                .serve_with_incoming_shutdown(incoming, shutdown)
                .await?;
        },
        Clients::GrpcAndGrpcWeb => {
            builder
                .accept_http1(true)
                .layer(crate::serve::grpc_limit::TrackInService)
                .layer(tonic_web::GrpcWebLayer::new())
                .layer(requests)
                .layer(AttachPeerAddress)
                .add_routes(routes)
                .serve_with_incoming_shutdown(incoming, shutdown)
                .await?;
        },
    }

    Ok(())
}

#[derive(Clone, Copy)]
struct AttachPeerAddress;

impl<S> tower::Layer<S> for AttachPeerAddress {
    type Service = WithPeerAddress<S>;

    fn layer(&self, inner: S) -> Self::Service {
        WithPeerAddress { inner }
    }
}

#[derive(Clone)]
struct WithPeerAddress<S> {
    inner: S,
}

impl<S, B> tower::Service<axum::http::Request<B>> for WithPeerAddress<S>
where
    S: tower::Service<axum::http::Request<B>>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = S::Future;

    fn poll_ready(
        &mut self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, mut request: axum::http::Request<B>) -> Self::Future {
        if let Some(peer) = request
            .extensions()
            .get::<crate::serve::grpc_limit::GrpcConnectInfo>()
            .and_then(crate::serve::grpc_limit::GrpcConnectInfo::remote_addr)
        {
            request.extensions_mut().insert(handlers::grpc::admin::PeerAddress(peer.ip()));
        }
        self.inner.call(request)
    }
}

pub(crate) async fn rest(
    listener: tokio::net::TcpListener,
    state: handlers::state::AppState,
    quote_limits: handlers::rest::QuoteLimits,
    draining: stop::Draining,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), stop::Error> {
    let trusted_proxies = std::sync::Arc::clone(&state.trusted_proxies);
    let listener = crate::serve::limit::Limited::new(
        listener,
        telemetry::Listener::Rest,
        CLIENT_CONNECTIONS_MAX,
        CLIENT_CONNECTIONS_PER_IP_MAX,
        CLIENT_WAIT_MAX,
        CLIENT_CONNECTION_LIFETIME_MAX,
        trusted_proxies,
        &telemetry::meter(),
    );
    let router =
        handlers::rest::router_with::<crate::serve::idle::Serving>(state, draining, quote_limits);
    serve_on(listener, router, shutdown).await
}

pub(crate) async fn mcp(
    listener: tokio::net::TcpListener,
    state: handlers::mcp::McpState,
    trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), stop::Error> {
    let listener = crate::serve::limit::Limited::new(
        listener,
        telemetry::Listener::Mcp,
        CLIENT_CONNECTIONS_MAX,
        CLIENT_CONNECTIONS_PER_IP_MAX,
        CLIENT_WAIT_MAX,
        CLIENT_CONNECTION_LIFETIME_MAX,
        trusted_proxies,
        &telemetry::meter(),
    );
    handlers::mcp::routes::<crate::serve::idle::Serving>(state)
        .serve_with(|served| serve_on(listener, served, shutdown))
        .await
}

struct PerConnection {
    router: handlers::rest::Served<crate::serve::idle::Serving>,
}

impl tower::Service<axum::serve::IncomingStream<'_, crate::serve::limit::Limited>>
    for PerConnection
{
    type Response = handlers::rest::Connection<crate::serve::idle::Serving>;
    type Error = std::convert::Infallible;
    type Future = std::future::Ready<Result<Self::Response, Self::Error>>;

    fn poll_ready(
        &mut self,
        _context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(
        &mut self,
        stream: axum::serve::IncomingStream<'_, crate::serve::limit::Limited>,
    ) -> Self::Future {
        std::future::ready(Ok(self
            .router
            .for_connection(stream.io().serving(), stream.remote_addr().ip())))
    }
}

async fn serve_on(
    listener: crate::serve::limit::Limited,
    router: handlers::rest::Served<crate::serve::idle::Serving>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), stop::Error> {
    axum::serve(listener, PerConnection { router }).with_graceful_shutdown(shutdown).await?;
    Ok(())
}

#[cfg(test)]
mod admin_tests;
#[cfg(test)]
mod grpc_limit_tests;
#[cfg(test)]
mod grpc_web_tests;
#[cfg(test)]
mod mcp_tests;
#[cfg(test)]
mod rest_abuse_tests;
#[cfg(test)]
mod rest_followups_tests;
#[cfg(test)]
mod rest_keysets_tests;
#[cfg(test)]
mod rest_melt_tests;
#[cfg(test)]
mod rest_mint_tests;
#[cfg(test)]
mod rest_swap_tests;
#[cfg(test)]
mod rest_tests;
