use bitcoin::hashes::Hash as _;
use tokio::io::AsyncBufReadExt as _;
use tokio::io::AsyncReadExt as _;
use tokio::io::AsyncWriteExt as _;

pub const SHUTDOWN_MAX: std::time::Duration = std::time::Duration::from_secs(25);

pub const FINISHED_BY: std::time::Duration = std::time::Duration::from_secs(20);

pub const EXIT_AFTER_DRAIN_MAX: std::time::Duration =
    serialmint::cron::WRITE_AFTER_STOP.checked_add(std::time::Duration::from_secs(1)).unwrap();

const _: () = assert!(EXIT_AFTER_DRAIN_MAX.as_nanos() < serialmint::cron::STOP_WAIT.as_nanos());

pub const VERSION: &str = "1.2.3-test";

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

pub struct Booted {
    child: tokio::process::Child,
    _test_database: Option<database::testing::TestDatabase>,
    lnd: Option<crate::lnd::MockLnd>,
    pub grpc_address: std::net::SocketAddr,
    pub rest_address: std::net::SocketAddr,
    pub admin_address: std::net::SocketAddr,
    lines: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stdout: tokio::task::JoinHandle<String>,
    stderr: tokio::task::JoinHandle<String>,
}

pub struct Ended {
    pub status: std::process::ExitStatus,
    pub took: std::time::Duration,
    pub stdout: String,
    pub stderr: String,
}

impl Booted {
    pub async fn start(name: &str, database_url: &str, environment: &[(&str, &str)]) -> Self {
        let lnd = if environment.iter().any(|(key, _)| *key == "LND_ENDPOINT") {
            None
        } else {
            Some(crate::lnd::MockLnd::start(crate::LND_MACAROON.1).await)
        };
        let command = command(name, database_url, lnd.as_ref(), environment);
        Self::spawn(command, lnd).await
    }

    pub async fn spawn(
        mut command: tokio::process::Command,
        lnd: Option<crate::lnd::MockLnd>,
    ) -> Self {
        let mut child = command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let (bound, addresses) = tokio::sync::oneshot::channel();
        let lines: std::sync::Arc<std::sync::Mutex<Vec<String>>> = std::sync::Arc::default();
        let (pipe, lines_so_far) = (child.stdout.take().unwrap(), std::sync::Arc::clone(&lines));
        let stdout = tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(pipe).lines();
            let (mut grpc, mut rest, mut admin, mut bound) = (None, None, None, Some(bound));
            let mut text = String::new();
            while let Some(line) = lines.next_line().await.unwrap() {
                let address = |server: &str| {
                    let (before, after) = line.split_once(" listening address=")?;
                    let named = before.strip_suffix(server)?;
                    (named.ends_with(' ') && !named.ends_with(" admin ")).then_some(())?;
                    after.split_whitespace().next()?.parse::<std::net::SocketAddr>().ok()
                };
                grpc = grpc.or_else(|| address("gRPC"));
                rest = rest.or_else(|| address("REST"));
                admin = admin.or_else(|| address("admin gRPC"));
                if let (Some(grpc), Some(rest), Some(admin)) = (grpc, rest, admin)
                    && let Some(bound) = bound.take()
                {
                    let _gone = bound.send(Addresses { grpc, rest, admin });
                }
                text.push_str(&line);
                text.push('\n');
                lines_so_far.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(line);
            }
            text
        });
        let mut pipe = child.stderr.take().unwrap();
        let stderr = tokio::spawn(async move {
            let mut text = String::new();
            pipe.read_to_string(&mut text).await.unwrap();
            text
        });
        let Ok(Addresses { grpc: grpc_address, rest: rest_address, admin: admin_address }) =
            tokio::time::timeout(crate::WAIT_MAX, addresses).await.unwrap()
        else {
            let status = child.wait().await.unwrap();
            let (stdout, stderr) = (stdout.await.unwrap(), stderr.await.unwrap());
            panic!("exited before every server listened, {status}: {stdout}{stderr}");
        };
        crate::connect(&mut child, grpc_address).await;
        Self {
            child,
            _test_database: None,
            lnd,
            grpc_address,
            rest_address,
            admin_address,
            lines,
            stdout,
            stderr,
        }
    }

    pub async fn refused(name: &str, database_url: &str, environment: &[(&str, &str)]) -> Ended {
        let lnd = if environment.iter().any(|(key, _)| *key == "LND_ENDPOINT") {
            None
        } else {
            Some(crate::lnd::MockLnd::start(crate::LND_MACAROON.1).await)
        };
        let started = tokio::time::Instant::now();
        let output = tokio::time::timeout(
            crate::WAIT_MAX,
            command(name, database_url, lnd.as_ref(), environment).output(),
        )
        .await;
        let output = output.unwrap().unwrap();
        let took = started.elapsed();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{}: {stdout}{stderr}", output.status);
        assert!(!stdout.contains(" listening "), "{stdout}");
        Ended { status: output.status, took, stdout, stderr }
    }

    pub async fn start_on_its_own(name: &str, environment: &[(&str, &str)]) -> Self {
        let test_database = database::testing::test_database().await;
        let booted = Self::start(name, test_database.url(), environment).await;
        Self { _test_database: Some(test_database), ..booted }
    }

    pub async fn line(&self, text: &str) -> String {
        let waited = tokio::time::timeout(crate::WAIT_MAX, async {
            loop {
                if let Some(line) = self.lines().into_iter().find(|line| line.contains(text)) {
                    return line;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        });
        waited.await.unwrap_or_else(|_| {
            let lines = self.lines().join("\n");
            panic!("no line with {text:?} in:\n{lines}")
        })
    }

    pub async fn mcp_address(&self) -> std::net::SocketAddr {
        let line = self.line(" MCP listening address=").await;
        let (_, address) = line.split_once(" address=").unwrap();
        address.split_whitespace().next().unwrap().parse().unwrap()
    }

    pub async fn subscribed(&self) {
        let lnd = self.lnd.as_ref().unwrap();
        let waited = tokio::time::timeout(crate::WAIT_MAX, async {
            while lnd.subscribe_calls() == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        waited.await.unwrap();
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub async fn channel(&mut self) -> tonic::transport::Channel {
        crate::connect(&mut self.child, self.grpc_address).await
    }

    pub async fn admin_channel(&mut self) -> tonic::transport::Channel {
        crate::connect(&mut self.child, self.admin_address).await
    }

    pub fn runs(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    pub async fn signal(&self, signal: &str) -> tokio::time::Instant {
        let pid = self.child.id().unwrap().to_string();
        let sent = tokio::time::Instant::now();
        let kill_status =
            tokio::process::Command::new("kill").args([&format!("-{signal}"), &pid]).status().await;
        assert!(kill_status.unwrap().success());
        sent
    }

    pub async fn terminate(self) -> Ended {
        let signalled = self.signal("TERM").await;
        self.ended(signalled).await
    }

    pub async fn ended(mut self, since: tokio::time::Instant) -> Ended {
        let status =
            tokio::time::timeout(crate::WAIT_MAX, self.child.wait()).await.unwrap().unwrap();
        let took = since.elapsed();
        let stdout = self.stdout.await.unwrap();
        let stderr = self.stderr.await.unwrap();
        Ended { status, took, stdout, stderr }
    }
}

impl Ended {
    pub fn well(&self) {
        assert!(self.status.success(), "{}: {}{}", self.status, self.stdout, self.stderr);
        assert!(self.took < SHUTDOWN_MAX, "{:?}", self.took);
        assert_eq!(self.stderr, "");
    }
}

pub(super) fn command(
    name: &str,
    database_url: &str,
    lnd: Option<&crate::lnd::MockLnd>,
    environment: &[(&str, &str)],
) -> tokio::process::Command {
    let lnd_endpoint = lnd.map_or(crate::LND_ENDPOINT.1, crate::lnd::MockLnd::endpoint);
    let lnd_tls_cert = lnd.map_or(crate::LND_TLS_CERT.1, crate::lnd::MockLnd::tls_cert_base64);
    let mut all = vec![
        ("GRPC_SOCKET", "127.0.0.1:0"),
        ("REST_SOCKET", "127.0.0.1:0"),
        crate::ADMIN_SOCKET,
        crate::ADMIN_SLOTS,
        crate::ERROR_FLOOR,
        crate::TRUSTED,
        crate::RELYING_PARTY_ID,
        crate::ORIGIN,
        ("DATABASE_URL", database_url),
        crate::SENSITIVE,
        crate::REGULAR,
        crate::TOTP,
        crate::ADMIN_LOG,
        crate::BLIND_INDEX,
        crate::MINT_SEED,
        ("LND_ENDPOINT", lnd_endpoint),
        ("LND_TLS_CERT", lnd_tls_cert),
        crate::LND_MACAROON,
        ("SERVICE_VERSION", VERSION),
    ];
    for default in [crate::LOG, crate::DRAIN, crate::MIGRATE_WAIT] {
        if !environment.iter().any(|(key, _)| *key == default.0) {
            all.push(default);
        }
    }
    all.extend_from_slice(environment);
    crate::binary(&crate::directory(name), &all)
}

pub struct Addresses {
    grpc: std::net::SocketAddr,
    rest: std::net::SocketAddr,
    admin: std::net::SocketAddr,
}

pub async fn rest(
    address: std::net::SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> String {
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: serialmint\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.extend([name, ": ", value, "\r\n"]);
    }
    if !body.is_empty() {
        request.push_str("Content-Type: application/json\r\n");
    }
    let length = body.len().to_string();
    request.extend(["Content-Length: ", &length, "\r\n\r\n", body]);

    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    tokio::time::timeout(crate::WAIT_MAX, stream.read_to_string(&mut response))
        .await
        .unwrap()
        .unwrap();
    response
}

pub fn body(response: &str) -> serde_json::Value {
    let (_, body) = response.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(body).unwrap_or_else(|error| panic!("{error}: {response}"))
}

pub async fn active_keyset(address: std::net::SocketAddr) -> String {
    let listed = rest(address, "GET", "/v1/keysets", &[], "").await;
    assert!(listed.starts_with("HTTP/1.1 200 OK\r\n"), "{listed}");
    let listed = body(&listed);
    let keysets = listed["keysets"].as_array().unwrap();
    let active = keysets.iter().find(|keyset| keyset["active"] == true).unwrap();
    active["id"].as_str().unwrap().to_owned()
}

pub fn invoice(amount_satoshis: u64, hash: u8) -> String {
    let secp = bitcoin::secp256k1::Secp256k1::new();
    let secret_key = bitcoin::secp256k1::SecretKey::from_slice(&[0x44; 32]).unwrap();
    let payment_hash = bitcoin::hashes::sha256::Hash::from_slice(&[hash; 32]).unwrap();
    lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Regtest)
        .description("a process test".to_owned())
        .amount_milli_satoshis(amount_satoshis * 1000)
        .payment_hash(payment_hash)
        .payment_secret(lightning_invoice::PaymentSecret([0x66; 32]))
        .duration_since_epoch(std::time::Duration::from_secs(2_000_000_000))
        .expiry_time(std::time::Duration::from_hours(1))
        .min_final_cltv_expiry_delta(144)
        .build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &secret_key))
        .unwrap()
        .to_string()
}

pub fn melt_quote_json(amount_satoshis: u64, hash: u8) -> String {
    let request = invoice(amount_satoshis, hash);
    format!(r#"{{"request":"{request}","unit":"sat"}}"#)
}

pub async fn melt_quote(address: std::net::SocketAddr, amount_satoshis: u64, hash: u8) -> String {
    let json = melt_quote_json(amount_satoshis, hash);
    let quoted = rest(address, "POST", "/v1/melt/quote/bolt11", &[], &json).await;
    assert!(quoted.starts_with("HTTP/1.1 200 OK\r\n"), "{quoted}");
    body(&quoted)["quote"].as_str().unwrap().to_owned()
}

pub fn blinded(label: &str) -> (cashu::Scalar, cashu::Point) {
    let mut bytes = [0_u8; 32];
    for (slot, byte) in bytes.iter_mut().zip(label.as_bytes().iter().cycle()) {
        *slot = byte.wrapping_add(31);
    }
    bytes[0] |= 1;
    let blinding = cashu::Scalar::from_bytes(&bytes).unwrap();
    let blinded = cashu::blind(label.as_bytes(), &blinding).unwrap();
    (blinding, blinded)
}

pub fn mint_json(quote: &str, keyset_id: &str, amount: u64, label: &str) -> String {
    let (_, blinded) = blinded(label);
    let output = serde_json::json!({ "amount": amount, "id": keyset_id, "B_": blinded.to_hex() });
    serde_json::json!({ "quote": quote, "outputs": [output] }).to_string()
}

pub fn pool(database_url: &str) -> (database::Pool, database_runtime::Closer) {
    let url: database_runtime::Url = database_url.parse().unwrap();
    let options =
        database_runtime::PoolOptions::new("test", std::num::NonZeroU16::MIN, CONNECTION_WAIT_MAX);
    let (database, close) = database_runtime::Database::build(&url, options);
    (database.pool(), close)
}

pub async fn record_invoice(database_url: &str, quote_digest: &str, index: u8) {
    let (pool, _close) = pool(database_url);
    let digest = database::queries::mint_quotes::QuoteDigest::from_hex(quote_digest).unwrap();
    let request = format!("lnbcrt8n1p0fake{}", char::from(b"qpzry9x8"[usize::from(index)]));
    let request = database::queries::mint_quotes::Bolt11Invoice::new(request).unwrap();
    let payment_hash = database::queries::mint_quotes::PaymentHash::new([index; 32]);
    let recorded = database::within(
        database::Budget::of(1),
        features::mint::record_invoice(&pool, digest, request, payment_hash),
    )
    .await
    .unwrap();
    assert!(matches!(recorded, features::mint::RecordInvoiceOutcome::Recorded(_)), "{recorded:?}");
}

pub async fn paid_quote(database_url: &str, amount_satoshis: u64) -> String {
    let (pool, _close) = pool(database_url);
    let quoted = database::within(
        database::Budget::of(1),
        features::mint::quote(
            &pool,
            database::queries::keysets::MintUnit::Sat,
            amount_satoshis,
            None,
            None,
        ),
    )
    .await
    .unwrap();
    let features::mint::QuoteOutcome::Quoted { quote_id, quote } = quoted else {
        panic!("{quoted:?}");
    };
    let digest = quote.core().quote_digest().to_hex();
    record_invoice(database_url, &digest, 1).await;
    let settled = features::mint::SettledInvoice {
        payment_hash: database::queries::mint_quotes::PaymentHash::new([1; 32]),
        amount_paid_satoshis: database::types::NonNegativeBigint::try_from(
            i64::try_from(amount_satoshis).unwrap(),
        )
        .unwrap(),
        settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
    };
    let paid =
        database::within(database::Budget::of(1), features::mint::paid(&pool, vec![settled], None))
            .await
            .unwrap();
    assert_eq!(paid.credited, 1, "{paid:?}");
    quote_id.to_hyphenated_string()
}
