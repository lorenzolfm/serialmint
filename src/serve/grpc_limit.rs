const HTTP2_PREFACE_BYTES: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".len()).unwrap();

pub(super) struct LimitedIncoming {
    inner: tonic::transport::server::TcpIncoming,
    permits: tokio_util::sync::PollSemaphore,
    pending_permit: Option<tokio::sync::OwnedSemaphorePermit>,
    handshake_timeout: std::time::Duration,
}

impl LimitedIncoming {
    pub(super) fn new(
        listener: tokio::net::TcpListener,
        connections_max: std::num::NonZeroUsize,
        handshake_timeout: std::time::Duration,
        tcp_keepalive: std::time::Duration,
    ) -> Self {
        assert!(connections_max.get() <= tokio::sync::Semaphore::MAX_PERMITS);
        assert!(!handshake_timeout.is_zero());
        assert!(!tcp_keepalive.is_zero());
        let inner = tonic::transport::server::TcpIncoming::from(listener)
            .with_nodelay(Some(true))
            .with_keepalive(Some(tcp_keepalive));
        let permits = tokio_util::sync::PollSemaphore::new(std::sync::Arc::new(
            tokio::sync::Semaphore::new(connections_max.get()),
        ));
        Self { inner, permits, pending_permit: None, handshake_timeout }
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

        match std::pin::Pin::new(&mut this.inner).poll_next(context) {
            std::task::Poll::Pending => {
                this.pending_permit = Some(permit);
                std::task::Poll::Pending
            },
            std::task::Poll::Ready(Some(Ok(stream))) => std::task::Poll::Ready(Some(Ok(
                GrpcStream::new(stream, permit, this.handshake_timeout),
            ))),
            std::task::Poll::Ready(Some(Err(error))) => {
                drop(permit);
                std::task::Poll::Ready(Some(Err(error)))
            },
            std::task::Poll::Ready(None) => {
                drop(permit);
                std::task::Poll::Ready(None)
            },
        }
    }
}

enum Handshake {
    Waiting { remaining: std::num::NonZeroUsize, deadline: std::pin::Pin<Box<tokio::time::Sleep>> },
    Done,
}

pub(super) struct GrpcStream {
    stream: tokio::net::TcpStream,
    handshake: Handshake,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl GrpcStream {
    fn new(
        stream: tokio::net::TcpStream,
        permit: tokio::sync::OwnedSemaphorePermit,
        handshake_timeout: std::time::Duration,
    ) -> Self {
        assert!(!handshake_timeout.is_zero());
        Self {
            stream,
            handshake: Handshake::Waiting {
                remaining: HTTP2_PREFACE_BYTES,
                deadline: Box::pin(tokio::time::sleep(handshake_timeout)),
            },
            _permit: permit,
        }
    }
}

impl tonic::transport::server::Connected for GrpcStream {
    type ConnectInfo = tonic::transport::server::TcpConnectInfo;

    fn connect_info(&self) -> Self::ConnectInfo {
        self.stream.connect_info()
    }
}

fn handshake_timed_out() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "the client did not send the HTTP/2 connection preface in time",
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
            Handshake::Done => std::pin::Pin::new(&mut this.stream).poll_read(context, buffer),
            Handshake::Waiting { remaining, deadline } => {
                assert!(remaining.get() <= HTTP2_PREFACE_BYTES.get());
                if deadline.as_mut().poll(context).is_ready() {
                    return std::task::Poll::Ready(Err(handshake_timed_out()));
                }
                let before = buffer.filled().len();
                let read = std::pin::Pin::new(&mut this.stream).poll_read(context, buffer);
                if let std::task::Poll::Ready(Ok(())) = &read {
                    let after = buffer.filled().len();
                    assert!(after >= before);
                    let added = after - before;
                    match remaining.get().checked_sub(added).and_then(std::num::NonZeroUsize::new) {
                        Some(left) => *remaining = left,
                        None => this.handshake = Handshake::Done,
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
        if let Handshake::Waiting { deadline, .. } = &mut this.handshake
            && deadline.as_mut().poll(context).is_ready()
        {
            return std::task::Poll::Ready(Err(handshake_timed_out()));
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

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt as _;
    use tokio::io::AsyncWriteExt as _;
    use tokio_stream::StreamExt as _;
    use tonic::transport::server::Connected as _;

    const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

    const WAIT_REFUSED: std::time::Duration = std::time::Duration::from_millis(200);

    const HANDSHAKE_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

    const TCP_KEEPALIVE: std::time::Duration = std::time::Duration::from_secs(60);

    async fn limited(
        permits: usize,
    ) -> (crate::serve::grpc_limit::LimitedIncoming, std::net::SocketAddr) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = crate::serve::grpc_limit::LimitedIncoming::new(
            listener,
            std::num::NonZeroUsize::new(permits).unwrap(),
            HANDSHAKE_WAIT,
            TCP_KEEPALIVE,
        );
        (incoming, address)
    }

    async fn connected() -> (tokio::net::TcpStream, crate::serve::grpc_limit::GrpcStream) {
        let (mut incoming, address) = limited(1).await;
        let client = tokio::net::TcpStream::connect(address).await.unwrap();
        let held = tokio::time::timeout(WAIT_MAX, incoming.next()).await.unwrap().unwrap().unwrap();
        (client, held)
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

        let read = tokio::time::timeout(WAIT_MAX, held.read(&mut [0; 1])).await.unwrap();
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
}
