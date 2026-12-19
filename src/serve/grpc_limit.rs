const HTTP2_PREFACE_BYTES: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".len()).unwrap();

#[derive(Clone, Default)]
pub(super) struct Serving(std::sync::Arc<Counts>);

#[derive(Default)]
struct Counts {
    in_service: std::sync::atomic::AtomicUsize,
    left: std::sync::atomic::AtomicU64,
    waker: std::sync::Mutex<Option<std::task::Waker>>,
}

impl Serving {
    pub(super) fn enter(&self) -> InService {
        self.0.in_service.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        InService(self.clone())
    }

    fn register_waker(&self, waker: &std::task::Waker) {
        let mut slot = self.0.waker.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match &mut *slot {
            Some(existing) => existing.clone_from(waker),
            None => *slot = Some(waker.clone()),
        }
    }

    fn wake(&self) {
        let waker = self.0.waker.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

pub(super) struct InService(Serving);

impl InService {
    fn enter_again(&self) -> Self {
        self.0.enter()
    }
}

impl Drop for InService {
    fn drop(&mut self) {
        let counts = &(self.0).0;
        counts.left.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let in_service = counts.in_service.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        assert!(in_service > 0);
        if in_service == 1 {
            self.0.wake();
        }
    }
}

struct PeerConnections {
    connections_per_ip_max: std::num::NonZeroUsize,
    active: std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, usize>>,
}

impl PeerConnections {
    fn new(connections_per_ip_max: std::num::NonZeroUsize) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            connections_per_ip_max,
            active: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    fn try_acquire(self: &std::sync::Arc<Self>, ip: std::net::IpAddr) -> Option<PeerPermit> {
        let ip = ip.to_canonical();
        let mut active = self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = active.entry(ip).or_insert(0);
        if *count >= self.connections_per_ip_max.get() {
            return None;
        }
        *count += 1;
        Some(PeerPermit { peers: std::sync::Arc::clone(self), ip })
    }
}

struct PeerPermit {
    peers: std::sync::Arc<PeerConnections>,
    ip: std::net::IpAddr,
}

impl Drop for PeerPermit {
    fn drop(&mut self) {
        let mut active =
            self.peers.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match active.entry(self.ip) {
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                let count = entry.get_mut();
                assert!(*count > 0);
                *count -= 1;
                if *count == 0 {
                    let removed = entry.remove();
                    assert_eq!(removed, 0);
                }
            },
            std::collections::hash_map::Entry::Vacant(_) => {
                unreachable!("an active peer permit always has a map entry")
            },
        }
    }
}

pub(super) struct LimitedIncoming {
    inner: tonic::transport::server::TcpIncoming,
    permits: tokio_util::sync::PollSemaphore,
    pending_permit: Option<tokio::sync::OwnedSemaphorePermit>,
    peers: std::sync::Arc<PeerConnections>,
    handshake_timeout: std::time::Duration,
    idle_timeout: std::time::Duration,
}

impl LimitedIncoming {
    pub(super) fn new(listener: tokio::net::TcpListener, limits: crate::serve::GrpcLimits) -> Self {
        let inner = tonic::transport::server::TcpIncoming::from(listener)
            .with_nodelay(Some(true))
            .with_keepalive(Some(limits.tcp_keepalive));
        let permits = tokio_util::sync::PollSemaphore::new(std::sync::Arc::new(
            tokio::sync::Semaphore::new(limits.connections_max.get()),
        ));
        let peers = PeerConnections::new(limits.connections_per_ip_max);
        Self {
            inner,
            permits,
            pending_permit: None,
            peers,
            handshake_timeout: limits.handshake_timeout,
            idle_timeout: limits.idle_timeout,
        }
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
                    let peer_permit =
                        stream.peer_addr().ok().and_then(|peer| this.peers.try_acquire(peer.ip()));
                    let Some(peer_permit) = peer_permit else {
                        drop(stream);
                        continue;
                    };
                    return std::task::Poll::Ready(Some(Ok(GrpcStream::new(
                        stream,
                        permit,
                        peer_permit,
                        this.handshake_timeout,
                        this.idle_timeout,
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
    serving: Serving,
}

impl GrpcConnectInfo {
    pub(super) fn remote_addr(&self) -> Option<std::net::SocketAddr> {
        self.tcp.remote_addr()
    }

    #[cfg(test)]
    fn local_addr(&self) -> Option<std::net::SocketAddr> {
        self.tcp.local_addr()
    }

    pub(super) fn serving(&self) -> &Serving {
        &self.serving
    }
}

enum Handshake {
    Waiting { remaining: std::num::NonZeroUsize },
    Done,
}

pub(super) struct GrpcStream {
    stream: tokio::net::TcpStream,
    handshake: Handshake,
    serving: Serving,
    left: u64,
    idle_timeout: std::time::Duration,
    deadline: std::pin::Pin<Box<tokio::time::Sleep>>,
    _peer_permit: PeerPermit,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl GrpcStream {
    fn new(
        stream: tokio::net::TcpStream,
        permit: tokio::sync::OwnedSemaphorePermit,
        peer_permit: PeerPermit,
        handshake_timeout: std::time::Duration,
        idle_timeout: std::time::Duration,
    ) -> Self {
        assert!(!handshake_timeout.is_zero());
        assert!(!idle_timeout.is_zero());
        Self {
            stream,
            handshake: Handshake::Waiting { remaining: HTTP2_PREFACE_BYTES },
            serving: Serving::default(),
            left: 0,
            idle_timeout,
            deadline: Box::pin(tokio::time::sleep(handshake_timeout)),
            _peer_permit: peer_permit,
            _permit: permit,
        }
    }

    fn poll_idle(&mut self, context: &mut std::task::Context<'_>) -> std::task::Poll<()> {
        if self.serving.0.in_service.load(std::sync::atomic::Ordering::SeqCst) != 0 {
            self.serving.register_waker(context.waker());
            if self.serving.0.in_service.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                return std::task::Poll::Pending;
            }
        }
        let left = self.serving.0.left.load(std::sync::atomic::Ordering::SeqCst);
        if left != self.left {
            self.left = left;
            self.deadline.as_mut().reset(tokio::time::Instant::now() + self.idle_timeout);
        }
        self.deadline.as_mut().poll(context)
    }
}

impl tonic::transport::server::Connected for GrpcStream {
    type ConnectInfo = GrpcConnectInfo;

    fn connect_info(&self) -> Self::ConnectInfo {
        GrpcConnectInfo { tcp: self.stream.connect_info(), serving: self.serving.clone() }
    }
}

fn handshake_timed_out() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "the client did not send the HTTP/2 connection preface in time",
    )
}

fn idle_timed_out() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "the gRPC connection stayed idle without an active RPC past its limit",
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
                if this.poll_idle(context).is_ready() {
                    return std::task::Poll::Ready(Err(idle_timed_out()));
                }
                std::pin::Pin::new(&mut this.stream).poll_read(context, buffer)
            },
            Handshake::Waiting { remaining } => {
                assert!(remaining.get() <= HTTP2_PREFACE_BYTES.get());
                if this.deadline.as_mut().poll(context).is_ready() {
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
                        this.deadline
                            .as_mut()
                            .reset(tokio::time::Instant::now() + this.idle_timeout);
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
                if this.deadline.as_mut().poll(context).is_ready() {
                    return std::task::Poll::Ready(Err(handshake_timed_out()));
                }
            },
            Handshake::Done => {
                if this.poll_idle(context).is_ready() {
                    return std::task::Poll::Ready(Err(idle_timed_out()));
                }
            },
        }
        std::pin::Pin::new(&mut this.stream).poll_write(context, buffer)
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
            axum::http::Request<RequestBody>,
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
        let in_service = info.serving().enter();
        TrackedFuture { inner: Box::pin(self.inner.call(request)), in_service }
    }
}

pub(super) struct TrackedFuture<F> {
    inner: std::pin::Pin<Box<F>>,
    in_service: InService,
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
        let in_service = this.in_service.enter_again();
        let response = response.map(|inner| TrackedBody { inner: Box::pin(inner), in_service });
        std::task::Poll::Ready(Ok(response))
    }
}

pub(super) struct TrackedBody<B> {
    inner: std::pin::Pin<Box<B>>,
    in_service: InService,
}

impl<B: http_body::Body<Data = axum::body::Bytes>> http_body::Body for TrackedBody<B> {
    type Data = axum::body::Bytes;
    type Error = B::Error;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        let frame = std::task::ready!(this.inner.as_mut().poll_frame(context));
        std::task::Poll::Ready(frame.map(|frame| {
            frame.map(|frame| {
                frame.map_data(|data| {
                    let in_service = this.in_service.enter_again();
                    axum::body::Bytes::from_owner(UnsentData { data, _in_service: in_service })
                })
            })
        }))
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

struct UnsentData {
    data: axum::body::Bytes,
    _in_service: InService,
}

impl AsRef<[u8]> for UnsentData {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

#[cfg(test)]
mod tests {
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
    fn tracked_body_forwards_end_stream_and_size_hint() {
        let empty = crate::serve::grpc_limit::TrackedBody {
            inner: Box::pin(StubBody { remaining: 0 }),
            in_service: crate::serve::grpc_limit::Serving::default().enter(),
        };
        assert!(http_body::Body::is_end_stream(&empty));
        assert_eq!(http_body::Body::size_hint(&empty).exact(), Some(0));

        let non_empty = crate::serve::grpc_limit::TrackedBody {
            inner: Box::pin(StubBody { remaining: 5 }),
            in_service: crate::serve::grpc_limit::Serving::default().enter(),
        };
        assert!(!http_body::Body::is_end_stream(&non_empty));
        assert_eq!(http_body::Body::size_hint(&non_empty).exact(), Some(5));
    }
}
