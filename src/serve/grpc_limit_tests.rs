use tokio::io::AsyncReadExt as _;
use tokio::io::AsyncWriteExt as _;
use tokio_stream::StreamExt as _;

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

const WAIT_BLOCKED: std::time::Duration = std::time::Duration::from_millis(250);

const HANDSHAKE_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

const KEEPALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

const KEEPALIVE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(300);

const HTTP2_CLIENT_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

const HTTP2_EMPTY_SETTINGS: &[u8] = &[0, 0, 0, 4, 0, 0, 0, 0, 0];

fn test_limits(
    connections_max: usize,
    handshake_timeout: std::time::Duration,
    streams_per_connection_max: u32,
) -> crate::serve::GrpcLimits {
    crate::serve::GrpcLimits::new(
        std::num::NonZeroUsize::new(connections_max).unwrap(),
        handshake_timeout,
        KEEPALIVE_INTERVAL,
        KEEPALIVE_TIMEOUT,
        std::time::Duration::from_secs(60),
        std::num::NonZeroU32::new(streams_per_connection_max).unwrap(),
    )
}

fn assert_disconnected(read: std::io::Result<usize>) {
    match read {
        Ok(_) => {},
        Err(error) => assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::UnexpectedEof
            ),
            "{error}"
        ),
    }
}

struct GatedState {
    in_flight: std::sync::atomic::AtomicUsize,
    max_in_flight: std::sync::atomic::AtomicUsize,
    peer_matched: std::sync::atomic::AtomicUsize,
    released: std::sync::atomic::AtomicBool,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl GatedState {
    fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            in_flight: std::sync::atomic::AtomicUsize::new(0),
            max_in_flight: std::sync::atomic::AtomicUsize::new(0),
            peer_matched: std::sync::atomic::AtomicUsize::new(0),
            released: std::sync::atomic::AtomicBool::new(false),
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        })
    }
}

#[derive(Clone)]
struct GatedService {
    state: std::sync::Arc<GatedState>,
}

impl tonic::server::NamedService for GatedService {
    const NAME: &'static str = "test.Gated";
}

struct HoldUnary {
    state: std::sync::Arc<GatedState>,
}

impl tonic::server::UnaryService<()> for HoldUnary {
    type Response = ();
    type Future = std::pin::Pin<
        Box<dyn Future<Output = Result<tonic::Response<Self::Response>, tonic::Status>> + Send>,
    >;

    fn call(&mut self, request: tonic::Request<()>) -> Self::Future {
        let state = std::sync::Arc::clone(&self.state);
        let peer_is_loopback = request
            .extensions()
            .get::<handlers::grpc::admin::PeerAddress>()
            .is_some_and(|peer| peer.0.is_loopback());
        Box::pin(async move {
            if peer_is_loopback {
                state.peer_matched.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            let current = state.in_flight.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            state.max_in_flight.fetch_max(current, std::sync::atomic::Ordering::SeqCst);
            state.entered.notify_waiters();

            loop {
                let notified = state.release.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if state.released.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                notified.await;
            }

            state.in_flight.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            Ok(tonic::Response::new(()))
        })
    }
}

impl tower::Service<axum::http::Request<tonic::body::Body>> for GatedService {
    type Response = axum::http::Response<tonic::body::Body>;
    type Error = std::convert::Infallible;
    type Future =
        std::pin::Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(
        &mut self,
        _context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: axum::http::Request<tonic::body::Body>) -> Self::Future {
        let state = std::sync::Arc::clone(&self.state);
        Box::pin(async move {
            let codec = tonic_prost::ProstCodec::<(), ()>::default();
            let mut grpc = tonic::server::Grpc::new(codec);
            Ok(grpc.unary(HoldUnary { state }, request).await)
        })
    }
}

async fn health_client(
    address: std::net::SocketAddr,
) -> tonic_health::pb::health_client::HealthClient<tonic::transport::Channel> {
    let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{address}")).unwrap();
    let channel = endpoint.connect().await.unwrap();
    tonic_health::pb::health_client::HealthClient::new(channel)
}

async fn send_gated(channel: tonic::transport::Channel) {
    let mut grpc = tonic::client::Grpc::new(channel);
    grpc.ready().await.unwrap();
    let request = tonic::Request::new(());
    let path = axum::http::uri::PathAndQuery::from_static("/test.Gated/Hold");
    let codec = tonic_prost::ProstCodec::<(), ()>::default();
    drop(grpc.unary(request, path, codec).await.unwrap());
}

async fn start_server(
    routes: tonic::service::Routes,
    limits: crate::serve::GrpcLimits,
) -> (std::net::SocketAddr, stop::Drain, stop::Tasks) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let tasks = stop::Tasks::new();
    let (draining, drain) = stop::Draining::within(&tasks);
    tokio::spawn(crate::serve::serve_routes(
        listener,
        handlers::proto::FILE_DESCRIPTOR_SET,
        routes,
        limits,
        draining,
        std::future::pending(),
    ));
    (address, drain, tasks)
}

#[tokio::test]
async fn opening_more_than_the_connection_cap_blocks_until_an_existing_connection_closes() {
    let limits = test_limits(2, std::time::Duration::from_secs(5), 8);
    let (address, _drain, _tasks) = start_server(tonic::service::Routes::default(), limits).await;

    let mut first = health_client(address).await;
    first.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
    let mut second = health_client(address).await;
    second.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();

    let blocked = tokio::time::timeout(WAIT_BLOCKED, async {
        let mut third = health_client(address).await;
        third.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
    });
    assert!(blocked.await.is_err(), "a third connection was accepted past the cap of 2");

    drop(first);

    let unblocked = tokio::time::timeout(WAIT_MAX, async {
        let mut third = health_client(address).await;
        third.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
    });
    unblocked.await.unwrap();
    drop(second);
}

#[tokio::test]
async fn stalled_pre_preface_client_is_disconnected_and_releases_its_permit() {
    let limits = test_limits(1, HANDSHAKE_WAIT, 8);
    let (address, _drain, _tasks) = start_server(tonic::service::Routes::default(), limits).await;

    let started = tokio::time::Instant::now();
    let mut stalled = tokio::net::TcpStream::connect(address).await.unwrap();
    let mut buffer = Vec::new();
    let read = tokio::time::timeout(WAIT_MAX, stalled.read_to_end(&mut buffer)).await.unwrap();
    assert_disconnected(read);
    assert!(started.elapsed() >= HANDSHAKE_WAIT, "{:?}", started.elapsed());

    let mut client = tokio::time::timeout(WAIT_MAX, health_client(address)).await.unwrap();
    client.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
}

#[tokio::test]
async fn stalled_post_preface_client_is_disconnected_by_keepalive_and_releases_its_permit() {
    let limits = test_limits(1, std::time::Duration::from_secs(5), 8);
    let (address, _drain, _tasks) = start_server(tonic::service::Routes::default(), limits).await;

    let started = tokio::time::Instant::now();
    let mut stalled = tokio::net::TcpStream::connect(address).await.unwrap();
    stalled.write_all(HTTP2_CLIENT_PREFACE).await.unwrap();
    stalled.write_all(HTTP2_EMPTY_SETTINGS).await.unwrap();
    let mut buffer = Vec::new();
    let read = tokio::time::timeout(WAIT_MAX, stalled.read_to_end(&mut buffer)).await.unwrap();
    assert_disconnected(read);
    let elapsed = started.elapsed();
    assert!(elapsed >= KEEPALIVE_INTERVAL + KEEPALIVE_TIMEOUT, "{elapsed:?}");
    assert!(elapsed < limits.handshake_timeout, "{elapsed:?}");

    let mut client = tokio::time::timeout(WAIT_MAX, health_client(address)).await.unwrap();
    client.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
}

#[tokio::test]
async fn single_client_cannot_exceed_max_concurrent_streams_and_peer_address_is_preserved() {
    let state = GatedState::new();
    let routes = tonic::service::Routes::new(GatedService { state: std::sync::Arc::clone(&state) });
    let limits = test_limits(4, std::time::Duration::from_secs(5), 2);
    let (address, _drain, _tasks) = start_server(routes, limits).await;

    let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{address}")).unwrap();
    let channel = endpoint.connect().await.unwrap();
    tonic_health::pb::health_client::HealthClient::new(channel.clone())
        .check(tonic_health::pb::HealthCheckRequest { service: String::new() })
        .await
        .unwrap();

    let mut calls = tokio::task::JoinSet::new();
    for _ in 0..3 {
        let channel = channel.clone();
        calls.spawn(async move {
            send_gated(channel).await;
        });
    }

    tokio::time::timeout(WAIT_MAX, async {
        loop {
            let notified = state.entered.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if state.in_flight.load(std::sync::atomic::Ordering::SeqCst) >= 2 {
                break;
            }
            notified.await;
        }
    })
    .await
    .unwrap();

    tokio::time::sleep(WAIT_BLOCKED).await;
    assert_eq!(state.in_flight.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(state.max_in_flight.load(std::sync::atomic::Ordering::SeqCst), 2);

    state.released.store(true, std::sync::atomic::Ordering::SeqCst);
    state.release.notify_waiters();
    tokio::time::timeout(WAIT_MAX, calls.join_all()).await.unwrap();
    assert_eq!(state.in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);

    assert_eq!(state.max_in_flight.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(state.peer_matched.load(std::sync::atomic::Ordering::SeqCst), 3);
}

#[tokio::test]
async fn active_streaming_rpc_stays_open_past_handshake_and_keepalive_waits() {
    let limits = test_limits(4, HANDSHAKE_WAIT, 8);
    let (address, drain, _tasks) = start_server(tonic::service::Routes::default(), limits).await;

    let mut client = health_client(address).await;
    let mut stream = client
        .watch(tonic_health::pb::HealthCheckRequest { service: String::new() })
        .await
        .unwrap()
        .into_inner();

    let first = tokio::time::timeout(WAIT_MAX, stream.next()).await.unwrap().unwrap().unwrap();
    assert_eq!(
        first.status,
        i32::from(tonic_health::pb::health_check_response::ServingStatus::Serving)
    );

    tokio::time::sleep(HANDSHAKE_WAIT * 3).await;

    drop(drain);

    let next = tokio::time::timeout(WAIT_MAX, stream.next()).await.unwrap().unwrap().unwrap();
    assert_eq!(
        next.status,
        i32::from(tonic_health::pb::health_check_response::ServingStatus::NotServing)
    );
}

const MESSAGE_BYTES_MAX: usize = 64 * 1024;

#[tokio::test]
async fn health_takes_a_message_up_to_the_limit_and_refuses_one_past_it() {
    let limits = test_limits(4, std::time::Duration::from_secs(5), 8);
    let (address, _drain, _tasks) = start_server(tonic::service::Routes::default(), limits).await;
    let mut client = health_client(address).await;
    let tag_and_length_bytes = 1 + 3;
    let service = "a".repeat(MESSAGE_BYTES_MAX - tag_and_length_bytes);
    let at_limit = tonic_health::pb::HealthCheckRequest { service: service.clone() };
    assert_eq!(prost::Message::encoded_len(&at_limit), MESSAGE_BYTES_MAX);
    let past = tonic_health::pb::HealthCheckRequest { service: format!("{service}a") };
    assert_eq!(prost::Message::encoded_len(&past), MESSAGE_BYTES_MAX + 1);

    let status = client.check(past).await.unwrap_err();
    assert_eq!(status.code(), tonic::Code::OutOfRange, "{status:?}");

    let status = client.check(at_limit).await.unwrap_err();
    assert_eq!(status.code(), tonic::Code::NotFound, "{status:?}");
}
