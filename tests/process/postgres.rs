use base64::Engine as _;
use rustls::pki_types::pem::PemObject as _;
use tokio::io::AsyncReadExt as _;
use tokio::io::AsyncWriteExt as _;

const SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tls {
    Offered,
    Declined,
}

pub struct RemotePostgres {
    url: String,
    task: tokio::task::JoinHandle<()>,
}

impl RemotePostgres {
    pub async fn start(database_url: &str, tls: Tls) -> Self {
        let config: tokio_postgres::Config = database_url.parse().unwrap();
        let [tokio_postgres::config::Host::Unix(directory)] = config.get_hosts() else {
            panic!("the test Postgres listens on one socket: {:?}", config.get_hosts());
        };
        let socket_port = config.get_ports().first().copied().unwrap_or(5432);
        let socket = directory.join(format!(".s.PGSQL.{socket_port}"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let acceptor = (tls == Tls::Offered).then(acceptor);
        let task = tokio::spawn(async move {
            let mut proxied = tokio::task::JoinSet::new();
            while let Ok((client, _)) = listener.accept().await {
                proxied.spawn(proxy(client, socket.clone(), acceptor.clone()));
            }
        });
        let (user, database) = (config.get_user().unwrap(), config.get_dbname().unwrap());
        let url = format!("postgres://{user}@localhost:{port}/{database}?hostaddr=0.0.0.0");
        Self { url, task }
    }

    pub fn url(&self, sslmode: &str) -> String {
        format!("{}&sslmode={sslmode}", self.url)
    }

    pub fn ca_base64() -> String {
        base64::engine::general_purpose::STANDARD.encode(database_runtime::testing::TLS_CA_PEM)
    }
}

impl Drop for RemotePostgres {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn acceptor() -> tokio_rustls::TlsAcceptor {
    let certificate = rustls::pki_types::CertificateDer::from_pem_slice(
        database_runtime::testing::TLS_SERVER_PEM.as_bytes(),
    )
    .unwrap();
    let key = rustls::pki_types::PrivateKeyDer::from_pem_slice(
        database_runtime::testing::TLS_SERVER_KEY_PEM.as_bytes(),
    )
    .unwrap();
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
    tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config))
}

async fn proxy(
    mut client: tokio::net::TcpStream,
    socket: std::path::PathBuf,
    acceptor: Option<tokio_rustls::TlsAcceptor>,
) -> std::io::Result<()> {
    let mut server = tokio::net::UnixStream::connect(socket).await?;
    let mut first = [0; SSL_REQUEST.len()];
    client.read_exact(&mut first).await?;
    if first != SSL_REQUEST {
        server.write_all(&first).await?;
        tokio::io::copy_bidirectional(&mut client, &mut server).await?;
        return Ok(());
    }
    if let Some(acceptor) = acceptor {
        client.write_all(b"S").await?;
        let mut client = acceptor.accept(client).await?;
        tokio::io::copy_bidirectional(&mut client, &mut server).await?;
    } else {
        client.write_all(b"N").await?;
        tokio::io::copy_bidirectional(&mut client, &mut server).await?;
    }
    Ok(())
}
