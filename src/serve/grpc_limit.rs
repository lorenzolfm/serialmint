const HTTP2_PREFACE_BYTES: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".len()).unwrap();

pub(super) struct LimitedIncoming {
    inner: tonic::transport::server::TcpIncoming,
    permits: tokio_util::sync::PollSemaphore,
    pending_permit: Option<tokio::sync::OwnedSemaphorePermit>,
    peers: std::sync::Arc<crate::serve::peers::PeerConnections>,
    trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
    rejections: crate::serve::rejections::Rejections,
    limits: crate::serve::GrpcLimits,
}

impl LimitedIncoming {
    pub(super) fn new(
        listener: tokio::net::TcpListener,
        limits: crate::serve::GrpcLimits,
        trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
        rejections: crate::serve::rejections::Rejections,
    ) -> Self {
        let inner = tonic::transport::server::TcpIncoming::from(listener)
            .with_nodelay(Some(true))
            .with_keepalive(Some(limits.tcp_keepalive));
        let permits = tokio_util::sync::PollSemaphore::new(std::sync::Arc::new(
            tokio::sync::Semaphore::new(limits.connections_max.get()),
        ));
        let peers = crate::serve::peers::PeerConnections::new(limits.connections_per_ip_max);
        Self { inner, permits, pending_permit: None, peers, trusted_proxies, rejections, limits }
    }
}

impl tonic::codegen::tokio_stream::Stream for LimitedIncoming {
    type Item = std::io::Result<GrpcStream>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        let permit = match this.pending_permit.take() {
            Some(permit) => permit,
            None => match this.permits.poll_acquire(context) {
                std::task::Poll::Pending => return std::task::Poll::Pending,
                std::task::Poll::Ready(Some(permit)) => permit,
                std::task::Poll::Ready(None) => unreachable!("nothing closes the permits"),
            },
        };

        loop {
            match std::pin::Pin::new(&mut this.inner).poll_next(context) {
                std::task::Poll::Pending => {
                    this.pending_permit = Some(permit);
                    return std::task::Poll::Pending;
                },
                std::task::Poll::Ready(Some(Ok(stream))) => {
                    let address = match stream.peer_addr() {
                        Ok(address) => address.ip(),
                        Err(error) => {
                            this.rejections.peer_addr_unavailable(&error);
                            drop(stream);
                            continue;
                        },
                    };
                    let peer = if this.trusted_proxies.trusts(address) {
                        Peer::TrustedProxy
                    } else {
                        let Some(permit) = this.peers.try_acquire(address) else {
                            this.rejections.per_ip_cap(address);
                            drop(stream);
                            continue;
                        };
                        Peer::Client { _permit: permit }
                    };
                    return std::task::Poll::Ready(Some(Ok(GrpcStream::new(
                        stream,
                        permit,
                        peer,
                        &this.limits,
                    ))));
                },
                std::task::Poll::Ready(Some(Err(error))) => {
                    drop(permit);
                    return std::task::Poll::Ready(Some(Err(error)));
                },
                std::task::Poll::Ready(None) => {
                    drop(permit);
                    return std::task::Poll::Ready(None);
                },
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct GrpcConnectInfo {
    tcp: tonic::transport::server::TcpConnectInfo,
    serving: crate::serve::idle::Serving,
}

impl GrpcConnectInfo {
    pub(super) fn remote_addr(&self) -> Option<std::net::SocketAddr> {
        self.tcp.remote_addr()
    }

    #[cfg(test)]
    fn local_addr(&self) -> Option<std::net::SocketAddr> {
        self.tcp.local_addr()
    }

    pub(super) fn serving(&self) -> &crate::serve::idle::Serving {
        &self.serving
    }
}

enum Peer {
    TrustedProxy,
    Client { _permit: crate::serve::peers::PeerPermit },
}

enum Handshake {
    Waiting { remaining: std::num::NonZeroUsize },
    Done,
}

pub(super) struct GrpcStream {
    stream: tokio::net::TcpStream,
    handshake: Handshake,
    idle: crate::serve::idle::IdleTimer,
    open_until: std::pin::Pin<Box<tokio::time::Sleep>>,
    _peer: Peer,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl GrpcStream {
    fn new(
        stream: tokio::net::TcpStream,
        permit: tokio::sync::OwnedSemaphorePermit,
        peer: Peer,
        limits: &crate::serve::GrpcLimits,
    ) -> Self {
        Self {
            stream,
            handshake: Handshake::Waiting { remaining: HTTP2_PREFACE_BYTES },
            idle: crate::serve::idle::IdleTimer::with_initial(
                limits.handshake_timeout,
                limits.idle_timeout,
            ),
            open_until: Box::pin(tokio::time::sleep(limits.connection_open_max())),
            _peer: peer,
            _permit: permit,
        }
    }

    fn poll_cut_off(
        &mut self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Error> {
        if self.open_until.as_mut().poll(context).is_ready() {
            return std::task::Poll::Ready(lifetime_passed());
        }
        self.idle.poll_idle(context).map(|()| idle_timed_out())
    }
}

impl tonic::transport::server::Connected for GrpcStream {
    type ConnectInfo = GrpcConnectInfo;

    fn connect_info(&self) -> Self::ConnectInfo {
        GrpcConnectInfo { tcp: self.stream.connect_info(), serving: self.idle.serving() }
    }
}

fn handshake_timed_out() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "the client did not send an HTTP/2 connection preface or an HTTP/1.1 request in time",
    )
}

fn idle_timed_out() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "the gRPC connection stayed idle without an active RPC past its limit",
    )
}

fn lifetime_passed() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "the gRPC connection stayed open past its lifetime",
    )
}

impl tokio::io::AsyncRead for GrpcStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = self.get_mut();
        match &mut this.handshake {
            Handshake::Done => {
                if let std::task::Poll::Ready(error) = this.poll_cut_off(context) {
                    return std::task::Poll::Ready(Err(error));
                }
                std::pin::Pin::new(&mut this.stream).poll_read(context, buffer)
            },
            Handshake::Waiting { remaining } => {
                assert!(remaining.get() <= HTTP2_PREFACE_BYTES.get());
                if this.idle.poll_deadline(context).is_ready() {
                    return std::task::Poll::Ready(Err(handshake_timed_out()));
                }
                let before = buffer.filled().len();
                let read = std::pin::Pin::new(&mut this.stream).poll_read(context, buffer);
                if let std::task::Poll::Ready(Ok(())) = &read {
                    let after = buffer.filled().len();
                    assert!(after >= before);
                    let added = after - before;
                    if let Some(left) =
                        remaining.get().checked_sub(added).and_then(std::num::NonZeroUsize::new)
                    {
                        *remaining = left;
                    } else {
                        this.handshake = Handshake::Done;
                        this.idle.reset();
                    }
                }
                read
            },
        }
    }
}

impl tokio::io::AsyncWrite for GrpcStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        match &this.handshake {
            Handshake::Waiting { .. } => {
                if this.idle.poll_deadline(context).is_ready() {
                    return std::task::Poll::Ready(Err(handshake_timed_out()));
                }
            },
            Handshake::Done => {
                if let std::task::Poll::Ready(error) = this.poll_cut_off(context) {
                    return std::task::Poll::Ready(Err(error));
                }
            },
        }
        let written = std::pin::Pin::new(&mut this.stream).poll_write(context, buffer);
        if let (Handshake::Done, std::task::Poll::Ready(Ok(bytes))) = (&this.handshake, &written) {
            this.idle.wrote(*bytes);
        }
        written
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().stream).poll_flush(context)
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().stream).poll_shutdown(context)
    }
}

#[derive(Clone, Copy)]
pub(super) struct TrackInService;

impl<S> tower::Layer<S> for TrackInService {
    type Service = TrackedService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        TrackedService { inner }
    }
}

#[derive(Clone)]
pub(super) struct TrackedService<S> {
    inner: S,
}

impl<S, RequestBody, ResponseBody> tower::Service<axum::http::Request<RequestBody>>
    for TrackedService<S>
where
    S: tower::Service<
            axum::http::Request<ReceivedBody<RequestBody>>,
            Response = axum::http::Response<ResponseBody>,
        >,
{
    type Response = axum::http::Response<TrackedBody<ResponseBody>>;
    type Error = S::Error;
    type Future = TrackedFuture<S::Future>;

    fn poll_ready(
        &mut self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, request: axum::http::Request<RequestBody>) -> Self::Future {
        #[expect(clippy::expect_used, reason = "tonic gives each request its connection's info")]
        let info = request
            .extensions()
            .get::<GrpcConnectInfo>()
            .expect("tonic gives each request its connection's info");
        let handling = std::sync::Arc::new(Handling::new(info.serving().clone()));
        let request = request
            .map(|inner| ReceivedBody { inner, handling: std::sync::Arc::downgrade(&handling) });
        TrackedFuture { handling, inner: Box::pin(self.inner.call(request)) }
    }
}

struct Handling {
    serving: crate::serve::idle::Serving,
    in_service: std::sync::OnceLock<crate::serve::idle::InService>,
}

impl Handling {
    fn new(serving: crate::serve::idle::Serving) -> Self {
        Self { serving, in_service: std::sync::OnceLock::new() }
    }

    fn begin(&self) {
        self.in_service.get_or_init(|| self.serving.enter());
    }
}

pub(super) struct ReceivedBody<B> {
    inner: B,
    handling: std::sync::Weak<Handling>,
}

impl<B> ReceivedBody<B> {
    fn received(&self) {
        if let Some(handling) = self.handling.upgrade() {
            handling.begin();
        }
    }
}

impl<B> Drop for ReceivedBody<B> {
    fn drop(&mut self) {
        self.received();
    }
}

impl<B: http_body::Body + Unpin> http_body::Body for ReceivedBody<B> {
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        let frame = std::task::ready!(std::pin::Pin::new(&mut this.inner).poll_frame(context));
        if matches!(frame, None | Some(Err(_))) {
            this.received();
        }
        std::task::Poll::Ready(frame)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

pub(super) struct TrackedFuture<F> {
    handling: std::sync::Arc<Handling>,
    inner: std::pin::Pin<Box<F>>,
}

impl<F, B, E> Future for TrackedFuture<F>
where
    F: Future<Output = Result<axum::http::Response<B>, E>>,
{
    type Output = Result<axum::http::Response<TrackedBody<B>>, E>;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let this = self.get_mut();
        let response = std::task::ready!(this.inner.as_mut().poll(context))?;
        let serving = this.handling.serving.clone();
        std::task::Poll::Ready(Ok(response.map(|inner| TrackedBody::new(inner, serving))))
    }
}

pub(super) struct TrackedBody<B> {
    inner: std::pin::Pin<Box<B>>,
    serving: crate::serve::idle::Serving,
    producing: Option<crate::serve::idle::InService>,
}

impl<B> TrackedBody<B> {
    fn new(inner: B, serving: crate::serve::idle::Serving) -> Self {
        Self { inner: Box::pin(inner), serving, producing: None }
    }
}

impl<B: http_body::Body> http_body::Body for TrackedBody<B> {
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        let polled = this.inner.as_mut().poll_frame(context);
        if polled.is_pending() {
            this.producing.get_or_insert_with(|| this.serving.enter());
        } else {
            this.producing = None;
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt as _;
    use tokio::io::AsyncReadExt as _;
    use tokio::io::AsyncWriteExt as _;
    use tokio_stream::StreamExt as _;
    use tonic::transport::server::Connected as _;

    const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

    const WAIT_REFUSED: std::time::Duration = std::time::Duration::from_millis(200);

    const HANDSHAKE_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

    const IDLE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

    const IDLE_WAIT_SHORT: std::time::Duration = std::time::Duration::from_millis(400);

    async fn limited_with(
        permits: usize,
        per_ip: usize,
        handshake_wait: std::time::Duration,
        idle_wait: std::time::Duration,
    ) -> (crate::serve::grpc_limit::LimitedIncoming, std::net::SocketAddr) {
        limited_behind(
            features::forwarded::TrustedProxies::none(),
            permits,
            per_ip,
            handshake_wait,
            idle_wait,
            &telemetry::meter(),
        )
        .await
    }

    async fn limited_behind(
        trusted_proxies: features::forwarded::TrustedProxies,
        permits: usize,
        per_ip: usize,
        handshake_wait: std::time::Duration,
        idle_wait: std::time::Duration,
        meter: &opentelemetry::metrics::Meter,
    ) -> (crate::serve::grpc_limit::LimitedIncoming, std::net::SocketAddr) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = crate::serve::grpc_limit::LimitedIncoming::new(
            listener,
            crate::serve::GrpcLimits {
                connections_max: std::num::NonZeroUsize::new(permits).unwrap(),
                connections_per_ip_max: std::num::NonZeroUsize::new(per_ip).unwrap(),
                handshake_timeout: handshake_wait,
                idle_timeout: idle_wait,
                ..crate::serve::GrpcLimits::PUBLIC
            },
            std::sync::Arc::new(trusted_proxies),
            crate::serve::rejections::Rejections::new(telemetry::Listener::Grpc, meter),
        );
        (incoming, address)
    }

    async fn limited(
        permits: usize,
    ) -> (crate::serve::grpc_limit::LimitedIncoming, std::net::SocketAddr) {
        limited_with(permits, permits, HANDSHAKE_WAIT, IDLE_WAIT).await
    }

    async fn connected() -> (tokio::net::TcpStream, crate::serve::grpc_limit::GrpcStream) {
        let (mut incoming, address) = limited(1).await;
        let client = tokio::net::TcpStream::connect(address).await.unwrap();
        let held = tokio::time::timeout(WAIT_MAX, incoming.next()).await.unwrap().unwrap().unwrap();
        (client, held)
    }

    async fn connect_from(
        source: std::net::Ipv4Addr,
        destination: std::net::SocketAddr,
    ) -> tokio::net::TcpStream {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind(std::net::SocketAddr::from((source, 0))).unwrap();
        socket.connect(destination).await.unwrap()
    }

    #[tokio::test]
    async fn accepts_no_more_than_its_permits_until_a_connection_closes() {
        let (mut incoming, address) = limited(1).await;

        let _first = tokio::net::TcpStream::connect(address).await.unwrap();
        let held = tokio::time::timeout(WAIT_MAX, incoming.next()).await.unwrap().unwrap().unwrap();

        let _second = tokio::net::TcpStream::connect(address).await.unwrap();
        assert!(tokio::time::timeout(WAIT_REFUSED, incoming.next()).await.is_err());

        drop(held);
        tokio::time::timeout(WAIT_MAX, incoming.next()).await.unwrap().unwrap().unwrap();
    }

    async fn accept(
        incoming: &mut crate::serve::grpc_limit::LimitedIncoming,
    ) -> crate::serve::grpc_limit::GrpcStream {
        tokio::time::timeout(WAIT_MAX, incoming.next()).await.unwrap().unwrap().unwrap()
    }

    #[tokio::test]
    async fn a_trusted_proxy_bypasses_the_per_ip_cap_but_not_connections_max_or_the_timeouts() {
        let observed = crate::testing::Observed::start();
        let trusted = "127.0.0.1/32".parse().unwrap();
        let (mut incoming, address) =
            limited_behind(trusted, 3, 1, HANDSHAKE_WAIT, IDLE_WAIT, &observed.meter()).await;

        let mut clients = Vec::new();
        let mut held = Vec::new();
        for _ in 0..3 {
            clients.push(connect_from(std::net::Ipv4Addr::LOCALHOST, address).await);
            held.push(accept(&mut incoming).await);
        }
        assert!(incoming.peers.active.lock().unwrap().is_empty());

        clients.push(connect_from(std::net::Ipv4Addr::LOCALHOST, address).await);
        assert!(tokio::time::timeout(WAIT_REFUSED, incoming.next()).await.is_err());

        let mut first = held.remove(0);
        let read = tokio::time::timeout(WAIT_MAX, first.read(&mut [0; 1])).await.unwrap();
        assert_eq!(read.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        drop(first);
        held.push(accept(&mut incoming).await);

        assert_eq!(observed.rejected("grpc", "per_ip_cap"), 0);
        assert_eq!(observed.warnings(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_peer_that_isn_t_a_trusted_proxy_is_capped_counted_and_warned_of() {
        const EXCESS: usize = 5;
        let observed = crate::testing::Observed::start();
        let trusted = "127.0.0.2/32".parse().unwrap();
        let (mut incoming, address) =
            limited_behind(trusted, 2, 1, HANDSHAKE_WAIT, IDLE_WAIT, &observed.meter()).await;

        let _first = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        let first_held = accept(&mut incoming).await;
        let mut excess = Vec::with_capacity(EXCESS);
        for _ in 0..EXCESS {
            excess.push(connect_from(std::net::Ipv4Addr::LOCALHOST, address).await);
        }
        let proxy = std::net::Ipv4Addr::new(127, 0, 0, 2);
        let _proxied = connect_from(proxy, address).await;
        let proxied_held = accept(&mut incoming).await;

        let peer = proxied_held.connect_info().remote_addr().unwrap().ip();
        assert_eq!(peer, std::net::IpAddr::V4(proxy));
        assert_eq!(incoming.peers.active.lock().unwrap().len(), 1);
        assert_eq!(observed.rejected("grpc", "per_ip_cap"), u64::try_from(EXCESS).unwrap());
        assert_eq!(observed.rejected("grpc", "peer_addr_unavailable"), 0);
        let warnings = observed.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("peer=127.0.0.1 "), "{warnings:?}");

        drop(first_held);
        assert!(incoming.peers.active.lock().unwrap().is_empty());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_connection_reset_before_it_is_accepted_is_counted_as_one_with_no_peer_address() {
        let observed = crate::testing::Observed::start();
        let trusted = features::forwarded::TrustedProxies::none();
        let (mut incoming, address) =
            limited_behind(trusted, 1, 1, HANDSHAKE_WAIT, IDLE_WAIT, &observed.meter()).await;

        let reset = tokio::net::TcpStream::connect(address).await.unwrap();
        reset.set_zero_linger().unwrap();
        drop(reset);
        let _client = tokio::net::TcpStream::connect(address).await.unwrap();
        let _held = accept(&mut incoming).await;

        assert_eq!(observed.rejected("grpc", "peer_addr_unavailable"), 1);
        assert_eq!(observed.rejected("grpc", "per_ip_cap"), 0);
        let warnings = observed.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("reason=\"peer_addr_unavailable\""), "{warnings:?}");
    }

    #[tokio::test]
    async fn a_client_that_sends_nothing_is_cut_off_past_the_handshake_wait() {
        let started = tokio::time::Instant::now();
        let (_client, mut held) = connected().await;

        let read = tokio::time::timeout(WAIT_MAX, held.read(&mut [0; 1])).await.unwrap();
        assert_eq!(read.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() >= HANDSHAKE_WAIT, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_client_that_trickles_bytes_without_finishing_the_preface_is_cut_off() {
        let started = tokio::time::Instant::now();
        let (mut client, mut held) = connected().await;
        tokio::spawn(async move {
            for _ in 0..20 {
                if client.write_all(b"a").await.is_err() {
                    break;
                }
                tokio::time::sleep(HANDSHAKE_WAIT / 5).await;
            }
        });

        let mut buffer = [0; 1];
        let failed = tokio::time::timeout(WAIT_MAX, async {
            loop {
                match held.read(&mut buffer).await {
                    Ok(0) => panic!("the client closed the connection"),
                    Ok(_) => {},
                    Err(error) => return error.kind(),
                }
            }
        });
        assert_eq!(failed.await.unwrap(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() < HANDSHAKE_WAIT * 2, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_client_that_completes_the_preface_is_not_cut_off_by_the_handshake_wait() {
        let (mut client, mut held) = connected().await;
        client.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await.unwrap();
        let mut buffer = [0; 24];
        held.read_exact(&mut buffer).await.unwrap();

        assert!(tokio::time::timeout(HANDSHAKE_WAIT * 2, held.read(&mut [0; 1])).await.is_err());
    }

    #[tokio::test]
    async fn a_client_that_completes_the_preface_in_chunks_is_not_cut_off_by_the_handshake_wait() {
        let (mut client, mut held) = connected().await;
        client.write_all(b"PRI * HTTP/2").await.unwrap();
        let mut first = [0; 12];
        held.read_exact(&mut first).await.unwrap();

        client.write_all(b".0\r\n\r\nSM\r\n\r\n").await.unwrap();
        let mut second = [0; 12];
        held.read_exact(&mut second).await.unwrap();

        assert!(tokio::time::timeout(HANDSHAKE_WAIT * 2, held.read(&mut [0; 1])).await.is_err());
    }

    #[tokio::test]
    async fn pre_filled_read_buffer_counts_only_bytes_read_from_the_stream() {
        let (mut client, mut held) = connected().await;
        client.write_all(b"P").await.unwrap();

        let mut backing = [0_u8; 32];
        let mut buffer = tokio::io::ReadBuf::new(&mut backing);
        buffer.put_slice(&[0_u8; 24]);
        std::future::poll_fn(|context| {
            tokio::io::AsyncRead::poll_read(std::pin::Pin::new(&mut held), context, &mut buffer)
        })
        .await
        .unwrap();
        assert_eq!(buffer.filled().len(), 25);

        let read = tokio::time::timeout(HANDSHAKE_WAIT * 2, held.read(&mut [0; 1])).await.unwrap();
        assert_eq!(read.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    }

    #[tokio::test]
    async fn writing_past_the_handshake_wait_before_the_preface_times_out() {
        let (_client, mut held) = connected().await;
        tokio::time::sleep(HANDSHAKE_WAIT + std::time::Duration::from_millis(50)).await;

        let written = held.write(b"x").await;
        assert_eq!(written.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    }

    #[tokio::test]
    async fn writing_past_the_handshake_wait_after_the_preface_succeeds() {
        let (mut client, mut held) = connected().await;
        client.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await.unwrap();
        let mut buffer = [0; 24];
        held.read_exact(&mut buffer).await.unwrap();

        tokio::time::sleep(HANDSHAKE_WAIT + std::time::Duration::from_millis(50)).await;

        held.write_all(b"ok").await.unwrap();
        let mut reply = [0; 2];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"ok");
    }

    #[tokio::test]
    async fn preserves_tcp_connect_info_for_peer_address_resolution() {
        let (client, held) = connected().await;
        let info = held.connect_info();

        assert_eq!(info.remote_addr(), Some(client.local_addr().unwrap()));
        assert_eq!(info.local_addr(), Some(client.peer_addr().unwrap()));
    }

    #[tokio::test]
    async fn idle_post_preface_client_is_cut_off_after_idle_timeout() {
        let (mut incoming, address) = limited_with(1, 1, HANDSHAKE_WAIT * 4, IDLE_WAIT_SHORT).await;
        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        let mut held =
            tokio::time::timeout(WAIT_MAX, incoming.next()).await.unwrap().unwrap().unwrap();

        client.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await.unwrap();
        let mut preface = [0; 24];
        held.read_exact(&mut preface).await.unwrap();

        let started = tokio::time::Instant::now();
        let read = tokio::time::timeout(WAIT_MAX, held.read(&mut [0; 1])).await.unwrap();
        assert_eq!(read.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() >= IDLE_WAIT_SHORT, "{:?}", started.elapsed());
        assert!(started.elapsed() < HANDSHAKE_WAIT * 4, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn active_rpc_suspends_idle_timeout_until_it_leaves() {
        let (mut incoming, address) = limited_with(1, 1, HANDSHAKE_WAIT * 4, IDLE_WAIT_SHORT).await;
        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        let mut held =
            tokio::time::timeout(WAIT_MAX, incoming.next()).await.unwrap().unwrap().unwrap();

        client.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await.unwrap();
        let mut preface = [0; 24];
        held.read_exact(&mut preface).await.unwrap();

        let in_service = held.connect_info().serving().enter();
        assert!(tokio::time::timeout(IDLE_WAIT_SHORT * 2, held.read(&mut [0; 1])).await.is_err());

        let reader = tokio::spawn(async move {
            let mut buffer = [0; 1];
            held.read(&mut buffer).await.unwrap_err().kind()
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let left = tokio::time::Instant::now();
        drop(in_service);

        let kind = tokio::time::timeout(WAIT_MAX, reader).await.unwrap().unwrap();
        assert_eq!(kind, std::io::ErrorKind::TimedOut);
        assert!(left.elapsed() >= IDLE_WAIT_SHORT, "{:?}", left.elapsed());
    }

    #[tokio::test]
    async fn writes_before_the_preface_do_not_extend_the_handshake_wait() {
        let (_client, mut held) = connected().await;
        tokio::time::pause();
        tokio::time::advance(HANDSHAKE_WAIT * 3 / 5).await;
        held.write_all(&[0; crate::serve::idle::WRITE_RESET_BYTES_MIN]).await.unwrap();
        tokio::time::advance(HANDSHAKE_WAIT * 3 / 5).await;

        let read = held.read(&mut [0; 1]).now_or_never().expect("the handshake wait has passed");
        assert_eq!(read.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    }

    async fn read_past_the_idle_wait_after_a_write_of(
        length: usize,
    ) -> Option<std::io::Result<usize>> {
        let (mut client, mut held) = connected().await;
        client.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await.unwrap();
        held.read_exact(&mut [0; 24]).await.unwrap();
        tokio::time::pause();
        tokio::time::advance(IDLE_WAIT * 3 / 5).await;
        held.write_all(&vec![0; length]).await.unwrap();
        tokio::time::advance(IDLE_WAIT * 3 / 5).await;
        held.read(&mut [0; 1]).now_or_never()
    }

    #[tokio::test]
    async fn only_a_write_of_the_least_that_counts_as_progress_resets_the_idle_wait() {
        const LENGTH: usize = crate::serve::idle::WRITE_RESET_BYTES_MIN;
        assert!(read_past_the_idle_wait_after_a_write_of(LENGTH).await.is_none());
        tokio::time::resume();

        let read = read_past_the_idle_wait_after_a_write_of(LENGTH - 1).await;
        let error = read.expect("the idle wait has passed").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }

    #[tokio::test]
    async fn a_connection_that_ignores_its_lifetime_is_cut_off_even_with_an_rpc_in_service() {
        let limits = crate::serve::GrpcLimits::PUBLIC;
        let (mut client, mut held) = connected().await;
        client.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n").await.unwrap();
        held.read_exact(&mut [0; 24]).await.unwrap();
        let _in_service = held.connect_info().serving().enter();
        tokio::time::pause();

        tokio::time::advance(limits.connection_lifetime_max + limits.rpc_timeout).await;
        assert!(held.read(&mut [0; 1]).now_or_never().is_none());

        tokio::time::advance(limits.idle_timeout * 2).await;
        let read = held.read(&mut [0; 1]).now_or_never().expect("the lifetime has passed");
        assert_eq!(read.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        let written = held.write(b"a").now_or_never().expect("the lifetime has passed");
        assert_eq!(written.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    }

    #[tokio::test]
    async fn per_ip_cap_rejects_excess_without_blocking_other_ips_and_cleans_up_on_drop() {
        let (mut incoming, address) = limited_with(3, 1, HANDSHAKE_WAIT, IDLE_WAIT).await;

        let _first_client = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        let first_held =
            tokio::time::timeout(WAIT_MAX, incoming.next()).await.unwrap().unwrap().unwrap();

        let mut excess_client = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        let _other_ip_client = connect_from(std::net::Ipv4Addr::new(127, 0, 0, 2), address).await;

        let second_held =
            tokio::time::timeout(WAIT_MAX, incoming.next()).await.unwrap().unwrap().unwrap();
        assert_eq!(
            second_held.connect_info().remote_addr().map(|addr| addr.ip()),
            Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 2)))
        );

        let mut drained = Vec::new();
        let excess_read =
            tokio::time::timeout(WAIT_MAX, excess_client.read_to_end(&mut drained)).await.unwrap();
        match excess_read {
            Ok(0) => {},
            Err(error) => assert!(
                matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ),
                "{error}"
            ),
            Ok(bytes) => panic!("expected excess connection to close, read {bytes} bytes"),
        }

        let mapped_v6 = std::net::IpAddr::V6(std::net::Ipv4Addr::LOCALHOST.to_ipv6_mapped());
        assert!(incoming.peers.try_acquire(mapped_v6).is_none());

        assert_eq!(incoming.peers.active.lock().unwrap().len(), 2);
        drop(first_held);
        drop(second_held);
        assert!(incoming.peers.active.lock().unwrap().is_empty());
    }

    struct StubBody {
        remaining: u64,
    }

    impl http_body::Body for StubBody {
        type Data = tokio_util::bytes::Bytes;
        type Error = std::convert::Infallible;

        fn poll_frame(
            self: std::pin::Pin<&mut Self>,
            _context: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
            std::task::Poll::Ready(None)
        }

        fn is_end_stream(&self) -> bool {
            self.remaining == 0
        }

        fn size_hint(&self) -> http_body::SizeHint {
            http_body::SizeHint::with_exact(self.remaining)
        }
    }

    #[test]
    fn received_body_forwards_end_stream_and_size_hint() {
        for remaining in [0, 5] {
            let body = crate::serve::grpc_limit::ReceivedBody {
                inner: StubBody { remaining },
                handling: std::sync::Weak::new(),
            };
            assert_eq!(http_body::Body::is_end_stream(&body), remaining == 0);
            assert_eq!(http_body::Body::size_hint(&body).exact(), Some(remaining));
        }
    }

    #[tokio::test]
    async fn an_rpc_whose_request_body_is_dropped_unread_is_in_service_until_it_ends() {
        let idle = crate::serve::idle::IdleTimer::new(IDLE_WAIT);
        let handling = std::sync::Arc::new(crate::serve::grpc_limit::Handling::new(idle.serving()));
        let body = crate::serve::grpc_limit::ReceivedBody {
            inner: StubBody { remaining: 5 },
            handling: std::sync::Arc::downgrade(&handling),
        };
        assert!(!idle.is_in_service());

        drop(body);
        assert!(idle.is_in_service());

        drop(handling);
        assert!(!idle.is_in_service());
    }

    #[tokio::test(start_paused = true)]
    async fn an_rpc_cancelled_before_its_request_body_ends_does_not_reset_the_idle_wait() {
        let mut idle = crate::serve::idle::IdleTimer::new(IDLE_WAIT);
        let handling = std::sync::Arc::new(crate::serve::grpc_limit::Handling::new(idle.serving()));
        let body = crate::serve::grpc_limit::ReceivedBody {
            inner: StubBody { remaining: 5 },
            handling: std::sync::Arc::downgrade(&handling),
        };
        let stalled = crate::serve::grpc_limit::TrackedFuture {
            handling,
            inner: Box::pin(async move {
                let _body = body;
                std::future::pending::<()>().await;
            }),
        };

        tokio::time::advance(IDLE_WAIT * 3 / 5).await;
        drop(stalled);
        tokio::time::advance(IDLE_WAIT * 3 / 5).await;

        let idled = std::future::poll_fn(|context| idle.poll_idle(context)).now_or_never();
        assert_eq!(idled, Some(()));
    }

    #[test]
    fn tracked_body_forwards_end_stream_and_size_hint() {
        let empty = crate::serve::grpc_limit::TrackedBody::new(
            StubBody { remaining: 0 },
            crate::serve::idle::Serving::default(),
        );
        assert!(http_body::Body::is_end_stream(&empty));
        assert_eq!(http_body::Body::size_hint(&empty).exact(), Some(0));

        let non_empty = crate::serve::grpc_limit::TrackedBody::new(
            StubBody { remaining: 5 },
            crate::serve::idle::Serving::default(),
        );
        assert!(!http_body::Body::is_end_stream(&non_empty));
        assert_eq!(http_body::Body::size_hint(&non_empty).exact(), Some(5));
    }
}
