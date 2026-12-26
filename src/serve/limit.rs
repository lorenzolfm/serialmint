pub(super) struct Limited {
    listener: tokio::net::TcpListener,
    name: telemetry::Listener,
    permits: std::sync::Arc<tokio::sync::Semaphore>,
    admission: crate::serve::peers::Admission,
    client_wait_max: std::time::Duration,
    connection_lifetime_max: std::time::Duration,
}

impl Limited {
    pub(super) fn new(
        listener: tokio::net::TcpListener,
        name: telemetry::Listener,
        connections_max: usize,
        connections_per_ip_max: std::num::NonZeroUsize,
        client_wait_max: std::time::Duration,
        connection_lifetime_max: std::time::Duration,
        trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
        meter: &opentelemetry::metrics::Meter,
    ) -> Self {
        assert!(connections_max > 0);
        assert!(connections_max <= tokio::sync::Semaphore::MAX_PERMITS);
        assert!(connections_per_ip_max.get() <= connections_max);
        assert!(!client_wait_max.is_zero());
        assert!(connection_lifetime_max >= client_wait_max);
        Self {
            listener,
            name,
            permits: std::sync::Arc::new(tokio::sync::Semaphore::new(connections_max)),
            admission: crate::serve::peers::Admission::new(
                connections_per_ip_max,
                trusted_proxies,
                crate::serve::rejections::Rejections::new(name, meter),
            ),
            client_wait_max,
            connection_lifetime_max,
        }
    }
}

impl axum::serve::Listener for Limited {
    type Io = Held;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let permit = match std::sync::Arc::clone(&self.permits).acquire_owned().await {
            Ok(permit) => permit,
            Err(_closed) => unreachable!("nothing closes the permits"),
        };
        loop {
            let (stream, address) = axum::serve::Listener::accept(&mut self.listener).await;
            let Some(admitted) = self.admission.admit(address.ip()) else {
                drop(stream);
                continue;
            };
            let peer = match admitted {
                crate::serve::peers::Admitted::TrustedProxy => Peer::TrustedProxy,
                crate::serve::peers::Admitted::Client(permit) => {
                    let lifetime = Box::pin(tokio::time::sleep(self.connection_lifetime_max));
                    Peer::Client { lifetime, _permit: permit }
                },
            };
            if let Err(error) = stream.set_nodelay(true) {
                tracing::warn!(%error, listener = self.name.as_str(), "TCP_NODELAY");
            }
            let held = Held {
                stream,
                idle: crate::serve::idle::IdleTimer::new(self.client_wait_max),
                peer,
                unsent: false,
                _permit: permit,
            };
            return (held, address);
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

enum Peer {
    TrustedProxy,
    Client {
        lifetime: std::pin::Pin<Box<tokio::time::Sleep>>,
        _permit: crate::serve::peers::PeerPermit,
    },
}

impl Peer {
    fn poll_lifetime(&mut self, context: &mut std::task::Context<'_>) -> std::task::Poll<()> {
        match self {
            Self::TrustedProxy => std::task::Poll::Pending,
            Self::Client { lifetime, .. } => lifetime.as_mut().poll(context),
        }
    }
}

pub(super) struct Held {
    stream: tokio::net::TcpStream,
    idle: crate::serve::idle::IdleTimer,
    peer: Peer,
    unsent: bool,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl Held {
    pub(super) fn serving(&self) -> crate::serve::idle::Serving {
        self.idle.serving()
    }
}

fn waited_out() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "the client kept the connection waiting past its most",
    )
}

impl tokio::io::AsyncRead for Held {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.idle.poll_idle(context).is_ready() {
            return std::task::Poll::Ready(Err(waited_out()));
        }
        let between_requests = !this.idle.is_in_service() && !this.unsent;
        if between_requests && this.peer.poll_lifetime(context).is_ready() {
            return std::task::Poll::Ready(Err(waited_out()));
        }
        std::pin::Pin::new(&mut this.stream).poll_read(context, buffer)
    }
}

impl tokio::io::AsyncWrite for Held {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        if this.idle.poll_idle(context).is_ready() {
            return std::task::Poll::Ready(Err(waited_out()));
        }
        let written = std::pin::Pin::new(&mut this.stream).poll_write(context, buffer);
        this.unsent = match &written {
            std::task::Poll::Pending => true,
            std::task::Poll::Ready(Ok(bytes)) => {
                assert!(*bytes <= buffer.len());
                *bytes < buffer.len()
            },
            std::task::Poll::Ready(Err(_)) => false,
        };
        if let std::task::Poll::Ready(Ok(bytes)) = written {
            this.idle.wrote(bytes);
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

#[cfg(test)]
mod tests {
    use axum::serve::Listener as _;
    use futures_util::FutureExt as _;
    use tokio::io::AsyncReadExt as _;
    use tokio::io::AsyncWriteExt as _;

    const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

    const WAIT_REFUSED: std::time::Duration = std::time::Duration::from_millis(200);

    const CLIENT_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

    async fn limited_with(
        permits: usize,
        per_ip: usize,
        client_wait: std::time::Duration,
        connection_lifetime: std::time::Duration,
        trusted_proxies: features::forwarded::TrustedProxies,
    ) -> (crate::serve::limit::Limited, std::net::SocketAddr) {
        let meter = telemetry::meter();
        limited_on(permits, per_ip, client_wait, connection_lifetime, trusted_proxies, &meter).await
    }

    async fn limited_on(
        permits: usize,
        per_ip: usize,
        client_wait: std::time::Duration,
        connection_lifetime: std::time::Duration,
        trusted_proxies: features::forwarded::TrustedProxies,
        meter: &opentelemetry::metrics::Meter,
    ) -> (crate::serve::limit::Limited, std::net::SocketAddr) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limited = crate::serve::limit::Limited::new(
            listener,
            telemetry::Listener::Rest,
            permits,
            std::num::NonZeroUsize::new(per_ip).unwrap(),
            client_wait,
            connection_lifetime,
            std::sync::Arc::new(trusted_proxies),
            meter,
        );
        (limited, address)
    }

    async fn limited(permits: usize) -> (crate::serve::limit::Limited, std::net::SocketAddr) {
        limited_with(
            permits,
            permits,
            CLIENT_WAIT,
            WAIT_MAX,
            features::forwarded::TrustedProxies::none(),
        )
        .await
    }

    async fn connected() -> (tokio::net::TcpStream, crate::serve::limit::Held) {
        let (mut limited, address) = limited(1).await;
        let client = tokio::net::TcpStream::connect(address).await.unwrap();
        let (held, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();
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

    async fn read_error(held: &mut crate::serve::limit::Held) -> std::io::ErrorKind {
        let read = tokio::time::timeout(WAIT_MAX, held.read(&mut [0; 1])).await.unwrap();
        read.unwrap_err().kind()
    }

    #[tokio::test]
    async fn accepts_no_more_than_its_permits_until_a_connection_closes() {
        let (mut limited, address) = limited(1).await;

        let _first = tokio::net::TcpStream::connect(address).await.unwrap();
        let (held, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();

        let _second = tokio::net::TcpStream::connect(address).await.unwrap();
        assert!(tokio::time::timeout(WAIT_REFUSED, limited.accept()).await.is_err());

        drop(held);
        tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();
    }

    #[tokio::test]
    async fn per_ip_cap_drops_excess_while_serving_other_ip_and_releases_on_drop() {
        let (mut limited, address) =
            limited_with(3, 1, CLIENT_WAIT, WAIT_MAX, features::forwarded::TrustedProxies::none())
                .await;

        let _first_client = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        let (first_held, first_addr) =
            tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();
        assert_eq!(first_addr.ip(), std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));

        let mut excess_client = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        let mut other_ip_client =
            connect_from(std::net::Ipv4Addr::new(127, 0, 0, 2), address).await;

        let (mut second_held, second_addr) =
            tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();
        assert_eq!(second_addr.ip(), std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 2)));

        second_held.write_all(b"ok").await.unwrap();
        let mut reply = [0; 2];
        other_ip_client.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"ok");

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

        assert_eq!(limited.admission.peers.active.lock().unwrap().len(), 2);
        assert_eq!(limited.permits.available_permits(), 1);

        drop(first_held);
        drop(second_held);
        assert!(limited.admission.peers.active.lock().unwrap().is_empty());
        assert_eq!(limited.permits.available_permits(), 3);
    }

    #[tokio::test]
    async fn each_connection_past_the_per_ip_cap_is_counted_and_the_first_is_warned_of() {
        const EXCESS: usize = 5;
        let observed = crate::testing::Observed::start();
        let (mut limited, address) = limited_on(
            2,
            1,
            CLIENT_WAIT,
            WAIT_MAX,
            features::forwarded::TrustedProxies::none(),
            &observed.meter(),
        )
        .await;

        let _first = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        let (_first_held, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();
        assert_eq!(observed.rejected("rest", "per_ip_cap"), 0);

        let mut excess = Vec::with_capacity(EXCESS);
        for _ in 0..EXCESS {
            excess.push(connect_from(std::net::Ipv4Addr::LOCALHOST, address).await);
        }
        let _other = connect_from(std::net::Ipv4Addr::new(127, 0, 0, 2), address).await;
        let (_other_held, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();

        assert_eq!(observed.rejected("rest", "per_ip_cap"), u64::try_from(EXCESS).unwrap());
        assert_eq!(observed.rejected("rest", "peer_addr_unavailable"), 0);
        let warnings = observed.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("listener=\"rest\""), "{warnings:?}");
        assert!(warnings[0].contains("peer=127.0.0.1 "), "{warnings:?}");
    }

    #[tokio::test]
    async fn ipv4_and_ipv4_mapped_ipv6_share_the_same_per_ip_counter() {
        let (mut limited, address) =
            limited_with(3, 1, CLIENT_WAIT, WAIT_MAX, features::forwarded::TrustedProxies::none())
                .await;

        let _client = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        let (held, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();

        let mapped_v6 = std::net::IpAddr::V6(std::net::Ipv4Addr::LOCALHOST.to_ipv6_mapped());
        assert!(limited.admission.admit(mapped_v6).is_none());

        drop(held);
        assert!(limited.admission.peers.active.lock().unwrap().is_empty());

        let mapped_permit = limited.admission.admit(mapped_v6);
        assert!(mapped_permit.is_some());
        assert!(
            limited.admission.admit(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)).is_none()
        );
        drop(mapped_permit);
        assert!(limited.admission.peers.active.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn trusted_proxy_bypasses_per_ip_cap_but_remains_bounded_by_connections_max() {
        let trusted: features::forwarded::TrustedProxies = "127.0.0.1/32".parse().unwrap();
        let (mut limited, address) = limited_with(3, 1, CLIENT_WAIT, WAIT_MAX, trusted).await;

        let _first = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        let (held_first, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();
        let _second = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        let (held_second, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();
        let _third = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        let (held_third, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();

        assert!(limited.admission.peers.active.lock().unwrap().is_empty());
        assert_eq!(limited.permits.available_permits(), 0);

        let _fourth = connect_from(std::net::Ipv4Addr::LOCALHOST, address).await;
        assert!(tokio::time::timeout(WAIT_REFUSED, limited.accept()).await.is_err());

        drop(held_first);
        let (held_fourth, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();
        drop(held_second);
        drop(held_third);
        drop(held_fourth);
        assert_eq!(limited.permits.available_permits(), 3);
    }

    #[tokio::test]
    async fn a_client_that_sends_nothing_is_cut_off_past_the_wait() {
        let started = tokio::time::Instant::now();
        let (_client, mut held) = connected().await;

        assert_eq!(read_error(&mut held).await, std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() >= CLIENT_WAIT, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_client_that_sends_a_byte_at_a_time_is_cut_off_all_the_same() {
        let started = tokio::time::Instant::now();
        let (mut client, mut held) = connected().await;
        tokio::spawn(async move {
            while client.write_all(b"a").await.is_ok() {
                tokio::time::sleep(CLIENT_WAIT / 10).await;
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
        assert!(started.elapsed() < CLIENT_WAIT * 2, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_request_in_the_service_isnt_cut_off_and_the_wait_starts_when_it_leaves() {
        let (_client, mut held) = connected().await;

        let in_service = held.serving().enter();
        assert!(tokio::time::timeout(CLIENT_WAIT * 3, held.read(&mut [0; 1])).await.is_err());

        drop(in_service);
        let left = tokio::time::Instant::now();
        assert_eq!(read_error(&mut held).await, std::io::ErrorKind::TimedOut);
        assert!(left.elapsed() >= CLIENT_WAIT, "{:?}", left.elapsed());
    }

    #[tokio::test]
    async fn a_client_that_reads_a_long_response_as_it_comes_isnt_cut_off() {
        const LENGTH: usize = 64 << 20;
        const BURST: usize = 8 << 20;
        let (mut client, mut held) = connected().await;

        let write = tokio::spawn(async move { held.write_all(&vec![0; LENGTH]).await });
        let started = tokio::time::Instant::now();
        let mut buffer = vec![0; 64 << 10];
        let mut read = 0;
        while read < LENGTH {
            tokio::time::sleep(CLIENT_WAIT * 2 / 5).await;
            let burst_end = (read + BURST).min(LENGTH);
            while read < burst_end {
                let length = (burst_end - read).min(buffer.len());
                client.read_exact(&mut buffer[..length]).await.unwrap();
                read += length;
            }
        }

        tokio::time::timeout(WAIT_MAX, write).await.unwrap().unwrap().unwrap();
        assert!(started.elapsed() > CLIENT_WAIT * 2, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn trivial_writes_do_not_reset_the_idle_deadline() {
        let started = tokio::time::Instant::now();
        let (_client, mut held) = connected().await;

        let failed = tokio::time::timeout(WAIT_MAX, async {
            loop {
                match held.write(b"a").await {
                    Ok(_) => tokio::time::sleep(CLIENT_WAIT / 4).await,
                    Err(error) => return error.kind(),
                }
            }
        });
        assert_eq!(failed.await.unwrap(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() >= CLIENT_WAIT, "{:?}", started.elapsed());
        assert!(started.elapsed() < CLIENT_WAIT * 2, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn connection_lifetime_caps_keep_alive_squatting_without_cutting_active_requests() {
        const SHORT_WAIT: std::time::Duration = std::time::Duration::from_millis(250);
        const SHORT_LIFETIME: std::time::Duration = std::time::Duration::from_millis(400);
        let (mut limited, address) = limited_with(
            1,
            1,
            SHORT_WAIT,
            SHORT_LIFETIME,
            features::forwarded::TrustedProxies::none(),
        )
        .await;
        let _client = tokio::net::TcpStream::connect(address).await.unwrap();
        let (mut held, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();

        let started = tokio::time::Instant::now();
        let in_service = held.serving().enter();
        assert!(
            tokio::time::timeout(SHORT_LIFETIME + SHORT_WAIT, held.read(&mut [0; 1]))
                .await
                .is_err()
        );

        drop(in_service);
        assert_eq!(read_error(&mut held).await, std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() >= SHORT_LIFETIME, "{:?}", started.elapsed());
        assert!(started.elapsed() < SHORT_LIFETIME + SHORT_WAIT * 2, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_trusted_proxy_s_connection_outlives_the_lifetime() {
        const LIFETIME: std::time::Duration = std::time::Duration::from_millis(500);
        let trusted: features::forwarded::TrustedProxies = "127.0.0.1/32".parse().unwrap();
        let (mut limited, address) = limited_with(1, 1, LIFETIME, LIFETIME, trusted).await;
        let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
        let (mut held, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();

        let in_service = held.serving().enter();
        tokio::time::sleep(LIFETIME * 2).await;
        drop(in_service);

        client.write_all(b"a").await.unwrap();
        let mut request = [0; 1];
        tokio::time::timeout(WAIT_MAX, held.read_exact(&mut request)).await.unwrap().unwrap();
        assert_eq!(&request, b"a");
    }

    async fn past_its_lifetime_after_a_write_of(
        length: usize,
    ) -> (tokio::net::TcpStream, crate::serve::limit::Held, usize) {
        assert!(length >= crate::serve::idle::WRITE_RESET_BYTES_MIN);
        let (mut limited, address) = limited_with(
            1,
            1,
            CLIENT_WAIT,
            CLIENT_WAIT,
            features::forwarded::TrustedProxies::none(),
        )
        .await;
        let client = tokio::net::TcpStream::connect(address).await.unwrap();
        let (mut held, _) = tokio::time::timeout(WAIT_MAX, limited.accept()).await.unwrap();
        tokio::time::pause();
        tokio::time::advance(CLIENT_WAIT * 3 / 5).await;
        let written = held.write(&vec![0; length]).await.unwrap();
        tokio::time::advance(CLIENT_WAIT * 3 / 5).await;
        (client, held, written)
    }

    #[tokio::test]
    async fn a_connection_past_its_lifetime_is_cut_off_once_its_response_is_written() {
        const LENGTH: usize = crate::serve::idle::WRITE_RESET_BYTES_MIN;
        let (_client, mut held, written) = past_its_lifetime_after_a_write_of(LENGTH).await;
        assert_eq!(written, LENGTH);

        let read = held.read(&mut [0; 1]).now_or_never().expect("the lifetime has passed");
        assert_eq!(read.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    }

    #[tokio::test]
    async fn a_connection_past_its_lifetime_isnt_cut_off_after_a_short_write() {
        const LENGTH: usize = 64 << 20;
        let (_client, mut held, written) = past_its_lifetime_after_a_write_of(LENGTH).await;
        assert!(written >= crate::serve::idle::WRITE_RESET_BYTES_MIN, "{written}");
        assert!(written < LENGTH, "{written}");

        assert!(held.read(&mut [0; 1]).now_or_never().is_none());
    }
}
