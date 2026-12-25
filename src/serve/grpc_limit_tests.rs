use tokio::io::AsyncReadExt as _;
use tokio::io::AsyncWriteExt as _;
use tokio_stream::StreamExt as _;

pub(super) const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

const WAIT_BLOCKED: std::time::Duration = std::time::Duration::from_millis(250);

const HANDSHAKE_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

const KEEPALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

const KEEPALIVE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(300);

const HTTP2_CLIENT_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

const HTTP2_EMPTY_SETTINGS: &[u8] = &[0, 0, 0, 4, 0, 0, 0, 0, 0];

const HTTP2_SETTINGS_ACK: &[u8] = &[0, 0, 0, 4, 1, 0, 0, 0, 0];

const HTTP2_PING_ACK: &[u8] = &[0, 0, 8, 6, 1, 0, 0, 0, 0];

const IDLE_WAIT_DEFAULT: std::time::Duration = std::time::Duration::from_secs(5);

pub(super) fn test_limits_with(
    connections_max: usize,
    connections_per_ip_max: usize,
    handshake_timeout: std::time::Duration,
    idle_timeout: std::time::Duration,
    streams_per_connection_max: u32,
) -> crate::serve::GrpcLimits {
    crate::serve::GrpcLimits::new(
        std::num::NonZeroUsize::new(connections_max).unwrap(),
        std::num::NonZeroUsize::new(connections_per_ip_max).unwrap(),
        handshake_timeout,
        idle_timeout,
        std::time::Duration::from_secs(30),
        std::time::Duration::from_mins(5),
        KEEPALIVE_INTERVAL,
        KEEPALIVE_TIMEOUT,
        std::time::Duration::from_mins(1),
        std::num::NonZeroU32::new(streams_per_connection_max).unwrap(),
    )
}

fn test_limits(
    connections_max: usize,
    handshake_timeout: std::time::Duration,
    streams_per_connection_max: u32,
) -> crate::serve::GrpcLimits {
    test_limits_with(
        connections_max,
        connections_max,
        handshake_timeout,
        IDLE_WAIT_DEFAULT,
        streams_per_connection_max,
    )
}

pub(super) fn assert_disconnected(read: std::io::Result<usize>) {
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

pub(super) struct GatedState {
    in_flight: std::sync::atomic::AtomicUsize,
    max_in_flight: std::sync::atomic::AtomicUsize,
    pub(super) peer_matched: std::sync::atomic::AtomicUsize,
    pub(super) released: std::sync::atomic::AtomicBool,
    entered: tokio::sync::Notify,
    pub(super) release: tokio::sync::Notify,
}

impl GatedState {
    pub(super) fn new() -> std::sync::Arc<Self> {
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
pub(super) struct GatedService {
    pub(super) state: std::sync::Arc<GatedState>,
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
    start_server_for(crate::serve::Clients::Grpc, routes, limits).await
}

pub(super) async fn start_server_for(
    clients: crate::serve::Clients,
    routes: tonic::service::Routes,
    limits: crate::serve::GrpcLimits,
) -> (std::net::SocketAddr, stop::Drain, stop::Tasks) {
    let trusted_proxies = features::forwarded::TrustedProxies::none();
    start_server_behind(trusted_proxies, clients, routes, limits).await
}

async fn start_server_behind(
    trusted_proxies: features::forwarded::TrustedProxies,
    clients: crate::serve::Clients,
    routes: tonic::service::Routes,
    limits: crate::serve::GrpcLimits,
) -> (std::net::SocketAddr, stop::Drain, stop::Tasks) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let tasks = stop::Tasks::new();
    let (draining, drain) = stop::Draining::within(&tasks);
    tokio::spawn(crate::serve::serve_routes(
        listener,
        telemetry::Listener::Grpc,
        handlers::proto::FILE_DESCRIPTOR_SET,
        routes,
        limits,
        clients,
        std::sync::Arc::new(trusted_proxies),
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

type StreamItem = Result<u32, tonic::Status>;
type StreamReceiver =
    std::sync::Arc<std::sync::Mutex<Option<tokio::sync::mpsc::Receiver<StreamItem>>>>;

const STREAM_ITEMS_MAX: usize = 1;

#[derive(Clone)]
struct StreamService {
    receiver: StreamReceiver,
}

impl StreamService {
    fn new() -> (Self, tokio::sync::mpsc::Sender<StreamItem>) {
        let (sender, receiver) = tokio::sync::mpsc::channel(STREAM_ITEMS_MAX);
        (Self { receiver: std::sync::Arc::new(std::sync::Mutex::new(Some(receiver))) }, sender)
    }
}

impl tonic::server::NamedService for StreamService {
    const NAME: &'static str = "test.Stream";
}

struct WatchStream {
    receiver: StreamReceiver,
}

impl tonic::server::ServerStreamingService<()> for WatchStream {
    type Response = u32;
    type ResponseStream = tokio_stream::wrappers::ReceiverStream<StreamItem>;
    type Future = std::future::Ready<Result<tonic::Response<Self::ResponseStream>, tonic::Status>>;

    fn call(&mut self, _request: tonic::Request<()>) -> Self::Future {
        let receiver = self.receiver.lock().unwrap().take().unwrap();
        let stream = tokio_stream::wrappers::ReceiverStream::new(receiver);
        std::future::ready(Ok(tonic::Response::new(stream)))
    }
}

impl tower::Service<axum::http::Request<tonic::body::Body>> for StreamService {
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
        let receiver = std::sync::Arc::clone(&self.receiver);
        Box::pin(async move {
            let codec = tonic_prost::ProstCodec::<u32, ()>::default();
            let mut grpc = tonic::server::Grpc::new(codec);
            Ok(grpc.server_streaming(WatchStream { receiver }, request).await)
        })
    }
}

async fn open_test_stream(
    address: std::net::SocketAddr,
) -> (tonic::transport::Channel, tonic::Streaming<u32>) {
    let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{address}")).unwrap();
    let channel = endpoint.connect().await.unwrap();
    let mut grpc = tonic::client::Grpc::new(channel.clone());
    grpc.ready().await.unwrap();
    let path = axum::http::uri::PathAndQuery::from_static("/test.Stream/Watch");
    let codec = tonic_prost::ProstCodec::<(), u32>::default();
    let stream = grpc.server_streaming(tonic::Request::new(()), path, codec).await.unwrap();
    (channel, stream.into_inner())
}

#[tokio::test]
async fn active_streaming_rpc_stays_open_past_handshake_and_keepalive_waits() {
    let (service, sender) = StreamService::new();
    let routes = tonic::service::Routes::new(service);
    let limits = test_limits(4, HANDSHAKE_WAIT, 8);
    let (address, _drain, _tasks) = start_server(routes, limits).await;

    sender.try_send(Ok(1)).unwrap();
    let (_channel, mut stream) = open_test_stream(address).await;

    let first = tokio::time::timeout(WAIT_MAX, stream.next()).await.unwrap().unwrap().unwrap();
    assert_eq!(first, 1);

    tokio::time::sleep(HANDSHAKE_WAIT * 3).await;

    sender.try_send(Ok(2)).unwrap();

    let next = tokio::time::timeout(WAIT_MAX, stream.next()).await.unwrap().unwrap().unwrap();
    assert_eq!(next, 2);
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

async fn health_client_from(
    source: std::net::IpAddr,
    address: std::net::SocketAddr,
) -> tonic_health::pb::health_client::HealthClient<tonic::transport::Channel> {
    let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{address}"))
        .unwrap()
        .local_address(Some(source));
    let channel = endpoint.connect().await.unwrap();
    tonic_health::pb::health_client::HealthClient::new(channel)
}

const HTTP2_ZERO_WINDOW_SETTINGS: &[u8] = &[0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0];

const HTTP2_DATA: u8 = 0;

const HTTP2_HEADERS: u8 = 1;

const HTTP2_SETTINGS: u8 = 4;

const HTTP2_PING: u8 = 6;

const HTTP2_ACK: u8 = 1;

const HTTP2_END_STREAM: u8 = 1;

const HTTP2_END_HEADERS: u8 = 4;

const GRPC_EMPTY_MESSAGE: &[u8] = &[0; 5];

fn http2_frame(kind: u8, flags: u8, payload: &[u8]) -> Vec<u8> {
    let length = u8::try_from(payload.len()).unwrap();
    let mut frame = vec![0, 0, length, kind, flags, 0, 0, 0, 1];
    frame.extend_from_slice(payload);
    frame
}

fn health_check_headers() -> Vec<u8> {
    const METHOD_POST: u8 = 0x83;
    const SCHEME_HTTP: u8 = 0x86;
    const AUTHORITY: &[u8] = &[0x01];
    const PATH: &[u8] = &[0x04];
    const CONTENT_TYPE: &[u8] = &[0x0f, 0x10];

    let mut block = vec![METHOD_POST, SCHEME_HTTP];
    for (name, value) in [
        (AUTHORITY, "localhost"),
        (PATH, "/grpc.health.v1.Health/Check"),
        (CONTENT_TYPE, "application/grpc"),
    ] {
        block.extend_from_slice(name);
        block.push(u8::try_from(value.len()).unwrap());
        block.extend_from_slice(value.as_bytes());
    }
    http2_frame(HTTP2_HEADERS, HTTP2_END_HEADERS, &block)
}

#[derive(Default)]
struct Seen {
    pings: usize,
    headers: usize,
    data: usize,
}

async fn ack_pings(stream: &mut tokio::net::TcpStream, seen: &mut Seen) -> std::io::Result<()> {
    let mut header = [0_u8; 9];
    loop {
        stream.read_exact(&mut header).await?;
        let length =
            (usize::from(header[0]) << 16) | (usize::from(header[1]) << 8) | usize::from(header[2]);
        let mut payload = vec![0_u8; length];
        stream.read_exact(&mut payload).await?;
        let acked = header[4] & HTTP2_ACK != 0;
        match header[3] {
            HTTP2_DATA => seen.data += 1,
            HTTP2_HEADERS => seen.headers += 1,
            HTTP2_SETTINGS if !acked => stream.write_all(HTTP2_SETTINGS_ACK).await?,
            HTTP2_PING if !acked => {
                assert_eq!(payload.len(), 8);
                stream.write_all(&[HTTP2_PING_ACK, &payload].concat()).await?;
                seen.pings += 1;
            },
            _ => {},
        }
    }
}

async fn ack_pings_until_disconnected(stream: &mut tokio::net::TcpStream) -> Seen {
    let mut seen = Seen::default();
    let ended = tokio::time::timeout(WAIT_MAX, ack_pings(stream, &mut seen)).await.unwrap();
    assert_disconnected(ended.map(|()| 0));
    seen
}

pub(super) async fn assert_permit_is_released(address: std::net::SocketAddr) {
    let checked = tokio::time::timeout(WAIT_MAX, async {
        let mut next = health_client(address).await;
        next.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
    });
    checked.await.unwrap();
}

const STALL_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(800);

const STALL_DISCONNECTED_WITHIN: std::time::Duration = std::time::Duration::from_millis(1600);

async fn start_stall_server() -> (std::net::SocketAddr, stop::Drain, stop::Tasks) {
    let handshake_timeout = std::time::Duration::from_secs(5);
    let limits = test_limits_with(1, 1, handshake_timeout, STALL_IDLE_TIMEOUT, 8);
    start_server(tonic::service::Routes::default(), limits).await
}

fn assert_cut_off_as_idle(elapsed: std::time::Duration) {
    assert!(elapsed >= STALL_IDLE_TIMEOUT, "{elapsed:?}");
    assert!(elapsed < STALL_DISCONNECTED_WITHIN, "{elapsed:?}");
}

#[tokio::test]
async fn a_client_that_never_ends_its_request_body_is_disconnected_and_releases_its_permit() {
    let (address, _drain, _tasks) = start_stall_server().await;

    let started = tokio::time::Instant::now();
    let mut stalled = tokio::net::TcpStream::connect(address).await.unwrap();
    let opening = [HTTP2_CLIENT_PREFACE, HTTP2_EMPTY_SETTINGS, &health_check_headers()].concat();
    stalled.write_all(&opening).await.unwrap();

    let seen = ack_pings_until_disconnected(&mut stalled).await;
    assert_cut_off_as_idle(started.elapsed());
    assert!(seen.pings >= 1, "the client acknowledged no PING");
    assert_eq!(seen.headers, 0, "the server answered an unfinished request");

    assert_permit_is_released(address).await;
}

#[tokio::test]
async fn a_client_that_trickles_its_request_body_is_disconnected_and_releases_its_permit() {
    let (address, _drain, _tasks) = start_stall_server().await;

    let started = tokio::time::Instant::now();
    let mut trickling = tokio::net::TcpStream::connect(address).await.unwrap();
    let opening = [HTTP2_CLIENT_PREFACE, HTTP2_EMPTY_SETTINGS, &health_check_headers()].concat();
    trickling.write_all(&opening).await.unwrap();
    let (mut read, mut write) = trickling.into_split();
    let trickle = tokio::spawn(async move {
        while write.write_all(&http2_frame(HTTP2_DATA, 0, &[0])).await.is_ok() {
            tokio::time::sleep(STALL_IDLE_TIMEOUT / 8).await;
        }
    });
    let mut received = Vec::new();
    let ended = tokio::time::timeout(WAIT_MAX, read.read_to_end(&mut received)).await.unwrap();
    assert_disconnected(ended);
    assert_cut_off_as_idle(started.elapsed());
    tokio::time::timeout(WAIT_MAX, trickle).await.unwrap().unwrap();

    assert_permit_is_released(address).await;
}

#[tokio::test]
async fn a_client_with_a_zero_window_is_disconnected_and_releases_its_permit() {
    let (address, _drain, _tasks) = start_stall_server().await;

    let started = tokio::time::Instant::now();
    let mut stalled = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = http2_frame(HTTP2_DATA, HTTP2_END_STREAM, GRPC_EMPTY_MESSAGE);
    let opening =
        [HTTP2_CLIENT_PREFACE, HTTP2_ZERO_WINDOW_SETTINGS, &health_check_headers(), &request]
            .concat();
    stalled.write_all(&opening).await.unwrap();

    let seen = ack_pings_until_disconnected(&mut stalled).await;
    assert_cut_off_as_idle(started.elapsed());
    assert!(seen.pings >= 1, "the client acknowledged no PING");
    assert_eq!(seen.headers, 1, "the server did not answer the request");
    assert_eq!(seen.data, 0, "the server sent data past the window");

    assert_permit_is_released(address).await;
}

pub(super) async fn wait_until_held(state: &GatedState) {
    tokio::time::timeout(WAIT_MAX, async {
        while state.in_flight.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn an_rpc_past_the_rpc_timeout_fails_and_its_connection_serves_the_next() {
    let rpc_timeout = std::time::Duration::from_millis(400);
    let state = GatedState::new();
    let routes = tonic::service::Routes::new(GatedService { state: std::sync::Arc::clone(&state) });
    let limits = crate::serve::GrpcLimits {
        rpc_timeout,
        ..test_limits(1, std::time::Duration::from_secs(5), 8)
    };
    let (address, _drain, _tasks) = start_server(routes, limits).await;
    let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{address}")).unwrap();
    let channel = endpoint.connect().await.unwrap();

    let mut grpc = tonic::client::Grpc::new(channel.clone());
    grpc.ready().await.unwrap();
    let started = tokio::time::Instant::now();
    let path = axum::http::uri::PathAndQuery::from_static("/test.Gated/Hold");
    let codec = tonic_prost::ProstCodec::<(), ()>::default();
    let call = grpc.unary(tonic::Request::new(()), path, codec);
    let status = tokio::time::timeout(WAIT_MAX, call).await.unwrap().unwrap_err();
    assert!(started.elapsed() >= rpc_timeout, "{:?}", started.elapsed());
    assert_eq!(status.message(), "Timeout expired", "{status:?}");
    assert_eq!(state.in_flight.load(std::sync::atomic::Ordering::SeqCst), 1);

    tonic_health::pb::health_client::HealthClient::new(channel)
        .check(tonic_health::pb::HealthCheckRequest { service: String::new() })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_connection_past_its_lifetime_answers_its_rpc_then_closes_without_waiting_idle() {
    let lifetime = std::time::Duration::from_secs(1);
    let state = GatedState::new();
    let routes = tonic::service::Routes::new(GatedService { state: std::sync::Arc::clone(&state) });
    let limits = crate::serve::GrpcLimits {
        connection_lifetime_max: lifetime,
        ..test_limits_with(1, 1, lifetime, lifetime, 8)
    };
    let (address, _drain, _tasks) = start_server(routes, limits).await;
    let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{address}")).unwrap();
    let channel = endpoint.connect().await.unwrap();

    let call = tokio::spawn(send_gated(channel.clone()));
    wait_until_held(&state).await;
    tokio::time::sleep(lifetime * 3 / 2).await;
    assert!(!call.is_finished());

    let released = tokio::time::Instant::now();
    state.released.store(true, std::sync::atomic::Ordering::SeqCst);
    state.release.notify_waiters();
    tokio::time::timeout(WAIT_MAX, call).await.unwrap().unwrap();

    assert_permit_is_released(address).await;
    assert!(released.elapsed() < lifetime, "{:?}", released.elapsed());
    drop(channel);
}

#[tokio::test]
async fn idle_post_preface_client_that_acks_pings_is_disconnected_and_releases_its_permit() {
    let idle_timeout = std::time::Duration::from_millis(800);
    let limits = test_limits_with(1, 1, std::time::Duration::from_secs(5), idle_timeout, 8);
    let (address, drain, tasks) = start_server(tonic::service::Routes::default(), limits).await;

    let started = tokio::time::Instant::now();
    let mut idle = tokio::net::TcpStream::connect(address).await.unwrap();
    idle.write_all(HTTP2_CLIENT_PREFACE).await.unwrap();
    idle.write_all(HTTP2_EMPTY_SETTINGS).await.unwrap();

    let seen = ack_pings_until_disconnected(&mut idle).await;

    let elapsed = started.elapsed();
    assert!(seen.pings >= 1, "expected at least one PING ACK before idle disconnect");
    assert!(elapsed >= idle_timeout, "{elapsed:?}");
    assert!(elapsed < limits.handshake_timeout, "{elapsed:?}");

    let mut client = tokio::time::timeout(WAIT_MAX, health_client(address)).await.unwrap();
    client.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
    drop(drain);
    drop(tasks);
}

#[tokio::test]
async fn per_ip_cap_rejects_excess_connections_without_blocking_a_second_ip() {
    let limits = test_limits_with(4, 2, std::time::Duration::from_secs(5), IDLE_WAIT_DEFAULT, 8);
    let (address, drain, tasks) = start_server(tonic::service::Routes::default(), limits).await;

    let mut first =
        health_client_from(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), address).await;
    first.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
    let mut second =
        health_client_from(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), address).await;
    second.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();

    let excess_socket = tokio::net::TcpSocket::new_v4().unwrap();
    excess_socket.bind(std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0))).unwrap();
    let mut excess = excess_socket.connect(address).await.unwrap();
    let mut drained = Vec::new();
    let excess_read =
        tokio::time::timeout(WAIT_MAX, excess.read_to_end(&mut drained)).await.unwrap();
    assert_disconnected(excess_read);

    let second_ip = std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 2));
    let mut other =
        tokio::time::timeout(WAIT_MAX, health_client_from(second_ip, address)).await.unwrap();
    other.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();

    drop(first);
    let mut replacement = tokio::time::timeout(
        WAIT_MAX,
        health_client_from(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), address),
    )
    .await
    .unwrap();
    replacement
        .check(tonic_health::pb::HealthCheckRequest { service: String::new() })
        .await
        .unwrap();

    drop(second);
    drop(other);
    drop(replacement);
    drop(drain);
    drop(tasks);
}

#[tokio::test]
async fn a_trusted_proxy_is_served_past_the_per_ip_cap_up_to_connections_max() {
    let limits = test_limits_with(3, 1, std::time::Duration::from_secs(5), IDLE_WAIT_DEFAULT, 8);
    let (address, _drain, _tasks) = start_server_behind(
        "127.0.0.1/32".parse().unwrap(),
        crate::serve::Clients::Grpc,
        tonic::service::Routes::default(),
        limits,
    )
    .await;

    let mut proxied = Vec::new();
    for _ in 0..3 {
        let mut client = health_client(address).await;
        client
            .check(tonic_health::pb::HealthCheckRequest { service: String::new() })
            .await
            .unwrap();
        proxied.push(client);
    }

    let blocked = tokio::time::timeout(WAIT_BLOCKED, assert_permit_is_released(address));
    assert!(blocked.await.is_err(), "a fourth connection was accepted past the cap of 3");

    drop(proxied.pop());
    assert_permit_is_released(address).await;
}

#[tokio::test]
async fn active_streaming_rpc_stays_open_past_idle_timeout_then_closes_after_stream_ends() {
    let idle_timeout = std::time::Duration::from_millis(400);
    let (service, sender) = StreamService::new();
    let routes = tonic::service::Routes::new(service);
    let limits = test_limits_with(1, 1, HANDSHAKE_WAIT, idle_timeout, 8);
    let (address, drain, tasks) = start_server(routes, limits).await;

    sender.try_send(Ok(1)).unwrap();
    let (_channel, mut stream) = open_test_stream(address).await;

    let first = tokio::time::timeout(WAIT_MAX, stream.next()).await.unwrap().unwrap().unwrap();
    assert_eq!(first, 1);

    tokio::time::sleep(idle_timeout * 3).await;
    assert!(tokio::time::timeout(WAIT_BLOCKED, stream.next()).await.is_err());

    let ended = tokio::time::Instant::now();
    drop(stream);
    drop(sender);

    let mut next_client = tokio::time::timeout(WAIT_MAX, async {
        let mut next = health_client(address).await;
        next.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
        next
    })
    .await
    .unwrap();
    assert!(ended.elapsed() >= idle_timeout, "{:?}", ended.elapsed());
    next_client
        .check(tonic_health::pb::HealthCheckRequest { service: String::new() })
        .await
        .unwrap();

    drop(drain);
    drop(tasks);
}

#[tokio::test]
async fn unary_health_check_transitions_to_not_serving_on_drain() {
    let limits = test_limits(4, std::time::Duration::from_secs(5), 8);
    let (address, drain, tasks) = start_server(tonic::service::Routes::default(), limits).await;
    let mut client = health_client(address).await;

    for service in ["", "serialmint.v1.SerialmintService"] {
        let response = client
            .check(tonic_health::pb::HealthCheckRequest { service: service.to_owned() })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(
            response.status(),
            tonic_health::pb::health_check_response::ServingStatus::Serving
        );
    }

    drop(drain);

    tokio::time::timeout(WAIT_MAX, async {
        loop {
            let response = client
                .check(tonic_health::pb::HealthCheckRequest { service: String::new() })
                .await
                .unwrap()
                .into_inner();
            if response.status()
                == tonic_health::pb::health_check_response::ServingStatus::NotServing
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    for service in ["", "serialmint.v1.SerialmintService"] {
        let response = client
            .check(tonic_health::pb::HealthCheckRequest { service: service.to_owned() })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(
            response.status(),
            tonic_health::pb::health_check_response::ServingStatus::NotServing
        );
    }

    drop(tasks);
}

#[tokio::test]
async fn health_watch_and_reflection_cannot_pin_permits_past_idle_timeout() {
    let idle_timeout = std::time::Duration::from_millis(400);
    let limits = test_limits_with(1, 1, HANDSHAKE_WAIT, idle_timeout, 8);
    let (address, drain, tasks) = start_server(tonic::service::Routes::default(), limits).await;

    let mut watch_client = health_client(address).await;
    let watch_status = watch_client
        .watch(tonic_health::pb::HealthCheckRequest { service: String::new() })
        .await
        .unwrap_err();
    assert_eq!(watch_status.code(), tonic::Code::Unimplemented, "{watch_status:?}");

    let next_after_watch = tokio::time::timeout(WAIT_MAX, async {
        let mut next = health_client(address).await;
        next.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
        next
    })
    .await
    .unwrap();
    drop(watch_client);
    drop(next_after_watch);

    let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{address}")).unwrap();
    let reflection_channel = endpoint.connect().await.unwrap();
    let mut reflection_client =
        tonic_reflection::pb::v1::server_reflection_client::ServerReflectionClient::new(
            reflection_channel,
        );
    let reflection_status =
        reflection_client.server_reflection_info(tokio_stream::pending()).await.unwrap_err();
    assert_eq!(reflection_status.code(), tonic::Code::Unimplemented, "{reflection_status:?}");

    let mut next_after_reflection = tokio::time::timeout(WAIT_MAX, async {
        let mut next = health_client(address).await;
        next.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
        next
    })
    .await
    .unwrap();
    next_after_reflection
        .check(tonic_health::pb::HealthCheckRequest { service: String::new() })
        .await
        .unwrap();

    drop(reflection_client);
    drop(next_after_reflection);
    drop(drain);
    drop(tasks);
}

const LONG_RESPONSE_BYTES: usize = 512 << 10;

struct OneChunk(Option<axum::body::Bytes>);

impl http_body::Body for OneChunk {
    type Data = axum::body::Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        _context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        std::task::Poll::Ready(self.0.take().map(|chunk| Ok(http_body::Frame::data(chunk))))
    }
}

#[derive(Clone)]
struct LongResponse;

impl tonic::server::NamedService for LongResponse {
    const NAME: &'static str = "test.Long";
}

impl tower::Service<axum::http::Request<tonic::body::Body>> for LongResponse {
    type Response = axum::http::Response<tonic::body::Body>;
    type Error = std::convert::Infallible;
    type Future = std::future::Ready<Result<Self::Response, Self::Error>>;

    fn poll_ready(
        &mut self,
        _context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, _request: axum::http::Request<tonic::body::Body>) -> Self::Future {
        let chunk = OneChunk(Some(vec![0; LONG_RESPONSE_BYTES].into()));
        std::future::ready(Ok(axum::http::Response::new(tonic::body::Body::new(chunk))))
    }
}

#[tokio::test]
async fn a_client_that_reads_a_long_response_as_it_comes_isnt_cut_off_as_idle() {
    let idle_timeout = std::time::Duration::from_millis(400);
    let limits = test_limits_with(1, 1, std::time::Duration::from_secs(5), idle_timeout, 8);
    let routes = tonic::service::Routes::new(LongResponse);
    let (address, _drain, _tasks) = start_server(routes, limits).await;
    let mut channel = tonic::transport::Endpoint::from_shared(format!("http://{address}"))
        .unwrap()
        .initial_stream_window_size(64 << 10)
        .connect()
        .await
        .unwrap();

    let request = axum::http::Request::post("/test.Long/Read").body(tonic::body::Body::empty());
    std::future::poll_fn(|context| tower::Service::poll_ready(&mut channel, context))
        .await
        .unwrap();
    let response = tower::Service::call(&mut channel, request.unwrap()).await.unwrap();
    let mut body = std::pin::pin!(response.into_body());

    let started = tokio::time::Instant::now();
    let mut read = 0;
    while let Some(frame) = tokio::time::timeout(
        WAIT_MAX,
        std::future::poll_fn(|context| http_body::Body::poll_frame(body.as_mut(), context)),
    )
    .await
    .unwrap()
    {
        read += frame.unwrap().into_data().unwrap().len();
        tokio::time::sleep(idle_timeout / 8).await;
    }
    assert_eq!(read, LONG_RESPONSE_BYTES);
    assert!(started.elapsed() > idle_timeout * 2, "{:?}", started.elapsed());

    tokio::time::timeout(WAIT_MAX, async {
        let mut next = health_client(address).await;
        next.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_client_cut_off_as_idle_connects_again_on_its_next_call() {
    let idle_timeout = std::time::Duration::from_millis(400);
    let limits = test_limits_with(1, 1, std::time::Duration::from_secs(5), idle_timeout, 8);
    let (address, _drain, _tasks) = start_server(tonic::service::Routes::default(), limits).await;

    let mut client = health_client(address).await;
    for _ in 0..2 {
        client
            .check(tonic_health::pb::HealthCheckRequest { service: String::new() })
            .await
            .unwrap();
        tokio::time::sleep(idle_timeout * 2).await;
    }
    client.check(tonic_health::pb::HealthCheckRequest { service: String::new() }).await.unwrap();
}
