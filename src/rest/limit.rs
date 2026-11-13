use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    extract::connect_info::Connected,
    serve::{IncomingStream, Listener},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Instant, Sleep, sleep},
};

pub(super) struct Limited {
    listener: TcpListener,
    permits: Arc<Semaphore>,
    client_wait_max: Duration,
}

impl Limited {
    pub(super) fn new(
        listener: TcpListener,
        connections_max: usize,
        client_wait_max: Duration,
    ) -> Self {
        assert!(connections_max > 0);
        assert!(connections_max <= Semaphore::MAX_PERMITS);
        assert!(!client_wait_max.is_zero());
        Self { listener, permits: Arc::new(Semaphore::new(connections_max)), client_wait_max }
    }
}

impl Listener for Limited {
    type Io = Held;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let permit = match Arc::clone(&self.permits).acquire_owned().await {
            Ok(permit) => permit,
            Err(_closed) => unreachable!("nothing closes the permits"),
        };
        let (stream, address) = Listener::accept(&mut self.listener).await;
        if let Err(error) = stream.set_nodelay(true) {
            tracing::warn!(%error, "REST: TCP_NODELAY");
        }
        let held = Held {
            stream,
            serving: Serving::default(),
            left: 0,
            client_wait_max: self.client_wait_max,
            deadline: Box::pin(sleep(self.client_wait_max)),
            _permit: permit,
        };
        (held, address)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

#[derive(Clone, Default)]
pub(super) struct Serving(Arc<Counts>);

#[derive(Default)]
struct Counts {
    in_service: AtomicUsize,
    left: AtomicU64,
}

impl Serving {
    pub(super) fn enter(&self) -> InService {
        self.0.in_service.fetch_add(1, Ordering::SeqCst);
        InService(self.clone())
    }
}

impl Connected<IncomingStream<'_, Limited>> for Serving {
    fn connect_info(stream: IncomingStream<'_, Limited>) -> Self {
        stream.io().serving.clone()
    }
}

pub(super) struct InService(Serving);

impl Drop for InService {
    fn drop(&mut self) {
        let counts = &(self.0).0;
        counts.left.fetch_add(1, Ordering::SeqCst);
        let in_service = counts.in_service.fetch_sub(1, Ordering::SeqCst);
        assert!(in_service > 0);
    }
}

pub(super) struct Held {
    stream: TcpStream,
    serving: Serving,
    left: u64,
    client_wait_max: Duration,
    deadline: Pin<Box<Sleep>>,
    _permit: OwnedSemaphorePermit,
}

impl Held {
    fn poll_waited_out(&mut self, context: &mut Context<'_>) -> Poll<()> {
        if self.serving.0.in_service.load(Ordering::SeqCst) > 0 {
            return Poll::Pending;
        }
        let left = self.serving.0.left.load(Ordering::SeqCst);
        if left != self.left {
            self.left = left;
            self.wait_again();
        }
        self.deadline.as_mut().poll(context)
    }

    fn wait_again(&mut self) {
        self.deadline.as_mut().reset(Instant::now() + self.client_wait_max);
    }
}

fn waited_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "the client kept the connection waiting past its most")
}

impl AsyncRead for Held {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.poll_waited_out(context).is_ready() {
            return Poll::Ready(Err(waited_out()));
        }
        Pin::new(&mut this.stream).poll_read(context, buffer)
    }
}

impl AsyncWrite for Held {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.poll_waited_out(context).is_ready() {
            return Poll::Ready(Err(waited_out()));
        }
        let written = Pin::new(&mut this.stream).poll_write(context, buffer);
        if let Poll::Ready(Ok(1..)) = written {
            this.wait_again();
        }
        written
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_flush(context)
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_shutdown(context)
    }
}

#[cfg(test)]
mod tests {
    use std::{io::ErrorKind, time::Duration};

    use axum::serve::Listener;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        time::{Instant, sleep, timeout},
    };

    use super::{Held, Limited};

    const WAIT_MAX: Duration = Duration::from_secs(10);

    const WAIT_REFUSED: Duration = Duration::from_millis(200);

    const CLIENT_WAIT: Duration = Duration::from_millis(500);

    async fn limited(permits: usize) -> (Limited, std::net::SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        (Limited::new(listener, permits, CLIENT_WAIT), address)
    }

    async fn connected() -> (TcpStream, Held) {
        let (mut limited, address) = limited(1).await;
        let client = TcpStream::connect(address).await.unwrap();
        let (held, _) = timeout(WAIT_MAX, limited.accept()).await.unwrap();
        (client, held)
    }

    async fn read_error(held: &mut Held) -> ErrorKind {
        let read = timeout(WAIT_MAX, held.read(&mut [0; 1])).await.unwrap();
        read.unwrap_err().kind()
    }

    #[tokio::test]
    async fn accepts_no_more_than_its_permits_until_a_connection_closes() {
        let (mut limited, address) = limited(1).await;

        let _first = TcpStream::connect(address).await.unwrap();
        let (held, _) = timeout(WAIT_MAX, limited.accept()).await.unwrap();

        let _second = TcpStream::connect(address).await.unwrap();
        assert!(timeout(WAIT_REFUSED, limited.accept()).await.is_err());

        drop(held);
        timeout(WAIT_MAX, limited.accept()).await.unwrap();
    }

    #[tokio::test]
    async fn a_client_that_sends_nothing_is_cut_off_past_the_wait() {
        let started = Instant::now();
        let (_client, mut held) = connected().await;

        assert_eq!(read_error(&mut held).await, ErrorKind::TimedOut);
        assert!(started.elapsed() >= CLIENT_WAIT, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_client_that_sends_a_byte_at_a_time_is_cut_off_all_the_same() {
        let started = Instant::now();
        let (mut client, mut held) = connected().await;
        tokio::spawn(async move {
            while client.write_all(b"a").await.is_ok() {
                sleep(CLIENT_WAIT / 10).await;
            }
        });

        let mut buffer = [0; 1];
        let failed = timeout(WAIT_MAX, async {
            loop {
                match held.read(&mut buffer).await {
                    Ok(0) => panic!("the client closed the connection"),
                    Ok(_) => {},
                    Err(error) => return error.kind(),
                }
            }
        });
        assert_eq!(failed.await.unwrap(), ErrorKind::TimedOut);
        assert!(started.elapsed() < CLIENT_WAIT * 2, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_request_in_the_service_isnt_cut_off_and_the_wait_starts_when_it_leaves() {
        let (_client, mut held) = connected().await;

        let in_service = held.serving.enter();
        assert!(timeout(CLIENT_WAIT * 3, held.read(&mut [0; 1])).await.is_err());

        drop(in_service);
        let left = Instant::now();
        assert_eq!(read_error(&mut held).await, ErrorKind::TimedOut);
        assert!(left.elapsed() >= CLIENT_WAIT, "{:?}", left.elapsed());
    }

    #[tokio::test]
    async fn a_client_that_reads_a_long_response_as_it_comes_isnt_cut_off() {
        const LENGTH: usize = 64 << 20;
        const BURST: usize = 8 << 20;
        let (mut client, mut held) = connected().await;

        let write = tokio::spawn(async move { held.write_all(&vec![0; LENGTH]).await });
        let started = Instant::now();
        let mut buffer = vec![0; 64 << 10];
        let mut read = 0;
        while read < LENGTH {
            sleep(CLIENT_WAIT * 2 / 5).await;
            let burst_end = (read + BURST).min(LENGTH);
            while read < burst_end {
                let length = (burst_end - read).min(buffer.len());
                client.read_exact(&mut buffer[..length]).await.unwrap();
                read += length;
            }
        }

        timeout(WAIT_MAX, write).await.unwrap().unwrap().unwrap();
        assert!(started.elapsed() > CLIENT_WAIT * 2, "{:?}", started.elapsed());
    }
}
