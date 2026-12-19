use base64::Engine as _;
use rustls::pki_types::pem::PemObject as _;
use sha2::Digest as _;

pub const TLS_CERTIFICATE_BYTES_MAX: usize = 256 * 1024;

const TLS_CERTIFICATE_BASE64_BYTES_MAX: usize = TLS_CERTIFICATE_BYTES_MAX.div_ceil(3) * 4;

const OID_SHA384_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0c];
const OID_SHA512_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0d];
const OID_ECDSA_WITH_SHA384: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x03];
const OID_ECDSA_WITH_SHA512: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x04];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SslMode {
    Disable,
    Prefer,
    Require,
}

impl SslMode {
    pub(crate) const fn from_postgres(mode: tokio_postgres::config::SslMode) -> Self {
        match mode {
            tokio_postgres::config::SslMode::Disable => Self::Disable,
            tokio_postgres::config::SslMode::Prefer => Self::Prefer,
            _ => Self::Require,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Unix,
    Loopback,
    Remote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TlsPosture {
    pub ssl_mode: SslMode,
    pub transport: Transport,
}

impl TlsPosture {
    pub(crate) fn from_config(config: &tokio_postgres::Config) -> Self {
        let ssl_mode = SslMode::from_postgres(config.get_ssl_mode());
        let hosts = config.get_hosts();
        let hostaddrs = config.get_hostaddrs();
        let mut has_tcp = false;
        let mut has_remote = false;

        for host in hosts {
            match host {
                tokio_postgres::config::Host::Unix(_) => {},
                tokio_postgres::config::Host::Tcp(name) => {
                    has_tcp = true;
                    if !is_loopback_host(name) {
                        has_remote = true;
                    }
                },
            }
        }
        for addr in hostaddrs {
            has_tcp = true;
            if !addr.is_loopback() {
                has_remote = true;
            }
        }

        let transport = if has_remote {
            Transport::Remote
        } else if has_tcp {
            Transport::Loopback
        } else {
            Transport::Unix
        };
        Self { ssl_mode, transport }
    }
}

fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let trimmed = host.strip_prefix('[').and_then(|value| value.strip_suffix(']')).unwrap_or(host);
    trimmed.parse::<std::net::IpAddr>().is_ok_and(|addr| addr.is_loopback())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CertificateValidity {
    pub not_before: time::OffsetDateTime,
    pub not_after: time::OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TlsCertificateError {
    NotBase64,
    Empty,
    TooLarge,
    NotUtf8,
    NotPemCertificate,
    InvalidCertificate,
}

impl std::fmt::Display for TlsCertificateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotBase64 => formatter.write_str("not base64 of the standard alphabet, padded"),
            Self::Empty => formatter.write_str("decoded PEM certificate bundle is empty"),
            Self::TooLarge => write!(
                formatter,
                "decoded PEM certificate bundle exceeds {TLS_CERTIFICATE_BYTES_MAX} bytes"
            ),
            Self::NotUtf8 => formatter.write_str("decoded certificate bundle is not UTF-8"),
            Self::NotPemCertificate => {
                formatter.write_str("decoded certificate bundle is not valid PEM CERTIFICATE data")
            },
            Self::InvalidCertificate => {
                formatter.write_str("decoded certificate bundle contains an invalid X.509 CA cert")
            },
        }
    }
}

impl std::error::Error for TlsCertificateError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsCertificate {
    certificates: Vec<rustls::pki_types::CertificateDer<'static>>,
    validities: Vec<CertificateValidity>,
}

impl TlsCertificate {
    pub fn from_pem(pem: &str) -> Result<Self, TlsCertificateError> {
        if pem.is_empty() {
            return Err(TlsCertificateError::Empty);
        }
        if pem.len() > TLS_CERTIFICATE_BYTES_MAX {
            return Err(TlsCertificateError::TooLarge);
        }
        let mut certificates = Vec::new();
        let mut validities = Vec::new();
        let mut roots = rustls::RootCertStore::empty();

        for section in
            <(rustls::pki_types::pem::SectionKind, Vec<u8>)>::pem_slice_iter(pem.as_bytes())
        {
            let (kind, der_bytes) = section.map_err(|_| TlsCertificateError::NotPemCertificate)?;
            if kind != rustls::pki_types::pem::SectionKind::Certificate || der_bytes.is_empty() {
                return Err(TlsCertificateError::NotPemCertificate);
            }
            let validity = parse_certificate_validity(&der_bytes)
                .ok_or(TlsCertificateError::InvalidCertificate)?;
            let der = rustls::pki_types::CertificateDer::from(der_bytes);
            roots.add(der.clone()).map_err(|_| TlsCertificateError::InvalidCertificate)?;
            certificates.push(der);
            validities.push(validity);
        }

        if certificates.is_empty() {
            return Err(TlsCertificateError::NotPemCertificate);
        }
        let begin_count =
            pem.split(['\n', '\r']).filter(|line| line.starts_with("-----BEGIN ")).count();
        let end_count =
            pem.split(['\n', '\r']).filter(|line| line.starts_with("-----END ")).count();
        if begin_count != certificates.len() || end_count != certificates.len() {
            return Err(TlsCertificateError::NotPemCertificate);
        }

        assert_eq!(certificates.len(), validities.len());
        Ok(Self { certificates, validities })
    }

    #[must_use]
    pub fn certificates(&self) -> &[rustls::pki_types::CertificateDer<'static>] {
        &self.certificates
    }

    #[must_use]
    pub fn validities(&self) -> &[CertificateValidity] {
        &self.validities
    }
}

impl std::str::FromStr for TlsCertificate {
    type Err = TlsCertificateError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.len() > TLS_CERTIFICATE_BASE64_BYTES_MAX {
            return Err(TlsCertificateError::TooLarge);
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(raw)
            .map_err(|_| TlsCertificateError::NotBase64)?;
        if bytes.is_empty() {
            return Err(TlsCertificateError::Empty);
        }
        if bytes.len() > TLS_CERTIFICATE_BYTES_MAX {
            return Err(TlsCertificateError::TooLarge);
        }
        let pem = std::str::from_utf8(&bytes).map_err(|_| TlsCertificateError::NotUtf8)?;
        Self::from_pem(pem)
    }
}

#[derive(Clone)]
pub(crate) struct TlsConfig(std::sync::Arc<rustls::ClientConfig>);

impl TlsConfig {
    pub(crate) fn build(custom_ca: Option<&TlsCertificate>) -> Self {
        let mut roots = rustls::RootCertStore::empty();
        if let Some(bundle) = custom_ca {
            for cert in bundle.certificates() {
                roots.add(cert.clone()).unwrap_or_else(|error| {
                    unreachable!("validated by TlsCertificate::from_pem: {error}")
                });
            }
        } else {
            let native = rustls_native_certs::load_native_certs();
            let added = roots.add_parsable_certificates(native.certs).0;
            if should_warn_native_certs(added, native.errors.len()) {
                tracing::warn!(
                    errors = native.errors.len(),
                    "failed to load system root certificates for PostgreSQL TLS"
                );
            }
        }
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap_or_else(|error| {
                unreachable!("ring provider supports default TLS versions: {error}")
            })
            .with_root_certificates(roots)
            .with_no_client_auth();
        Self(std::sync::Arc::new(config))
    }
}

const fn should_warn_native_certs(added: usize, error_count: usize) -> bool {
    added == 0 && error_count > 0
}

fn is_tcp_target(domain: &str, config: &tokio_postgres::Config) -> bool {
    !domain.is_empty() || (config.get_hosts().is_empty() && !config.get_hostaddrs().is_empty())
}

#[derive(Debug)]
enum TlsError {
    InvalidServerName(String),
    Io(std::io::Error),
}

impl std::fmt::Display for TlsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidServerName(domain) => {
                write!(formatter, "invalid TLS server name: {domain:?}")
            },
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for TlsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidServerName(_) => None,
            Self::Io(error) => Some(error),
        }
    }
}

struct AttemptState {
    negotiated: std::sync::atomic::AtomicBool,
    domain: std::sync::Mutex<String>,
}

impl AttemptState {
    fn new() -> Self {
        Self {
            negotiated: std::sync::atomic::AtomicBool::new(false),
            domain: std::sync::Mutex::new(String::new()),
        }
    }

    fn record_attempt(&self, domain: &str) {
        self.negotiated.store(false, std::sync::atomic::Ordering::SeqCst);
        let mut guard = self.domain.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.clear();
        guard.push_str(domain);
    }

    fn mark_negotiated(&self) {
        self.negotiated.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn was_negotiated(&self) -> bool {
        self.negotiated.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn last_domain(&self) -> String {
        self.domain.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }
}

struct MakeRustlsConnect {
    config: std::sync::Arc<rustls::ClientConfig>,
    state: std::sync::Arc<AttemptState>,
}

struct RustlsConnect {
    config: std::sync::Arc<rustls::ClientConfig>,
    domain: String,
    state: std::sync::Arc<AttemptState>,
}

struct RustlsStream<S>(tokio_rustls::client::TlsStream<S>);

impl<S> tokio::io::AsyncRead for RustlsStream<S>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().0).poll_read(context, buf)
    }
}

impl<S> tokio::io::AsyncWrite for RustlsStream<S>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.get_mut().0).poll_write(context, buf)
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().0).poll_flush(context)
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().0).poll_shutdown(context)
    }
}

impl<S> tokio_postgres::tls::TlsStream for RustlsStream<S>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    fn channel_binding(&self) -> tokio_postgres::tls::ChannelBinding {
        let (_, session) = self.0.get_ref();
        let Some(peer_cert) = session.peer_certificates().and_then(|certs| certs.first()) else {
            return tokio_postgres::tls::ChannelBinding::none();
        };
        tokio_postgres::tls::ChannelBinding::tls_server_end_point(tls_server_end_point_hash(
            peer_cert.as_ref(),
        ))
    }
}

impl<S> tokio_postgres::tls::MakeTlsConnect<S> for MakeRustlsConnect
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    type Stream = RustlsStream<S>;
    type TlsConnect = RustlsConnect;
    type Error = std::convert::Infallible;

    fn make_tls_connect(&mut self, domain: &str) -> Result<Self::TlsConnect, Self::Error> {
        self.state.record_attempt(domain);
        Ok(RustlsConnect {
            config: std::sync::Arc::clone(&self.config),
            domain: domain.to_owned(),
            state: std::sync::Arc::clone(&self.state),
        })
    }
}

impl<S> tokio_postgres::tls::TlsConnect<S> for RustlsConnect
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    type Stream = RustlsStream<S>;
    type Error = TlsError;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Stream, Self::Error>> + Send>,
    >;

    fn connect(self, stream: S) -> Self::Future {
        Box::pin(async move {
            let server_name = rustls::pki_types::ServerName::try_from(self.domain.clone())
                .map_err(|_| TlsError::InvalidServerName(self.domain))?;
            let connector = tokio_rustls::TlsConnector::from(self.config);
            let tls_stream = connector.connect(server_name, stream).await.map_err(TlsError::Io)?;
            self.state.mark_negotiated();
            Ok(RustlsStream(tls_stream))
        })
    }
}

pub(crate) async fn connect_postgres(
    config: &tokio_postgres::Config,
    tls: &TlsConfig,
) -> Result<crate::Connection, diesel::ConnectionError> {
    let state = std::sync::Arc::new(AttemptState::new());
    let connector = MakeRustlsConnect {
        config: std::sync::Arc::clone(&tls.0),
        state: std::sync::Arc::clone(&state),
    };
    let (client, connection) = config
        .connect(connector)
        .await
        .map_err(|error| diesel::ConnectionError::BadConnection(error.to_string()))?;

    if config.get_ssl_mode() == tokio_postgres::config::SslMode::Prefer && !state.was_negotiated() {
        let domain = state.last_domain();
        if is_tcp_target(&domain, config) {
            tracing::warn!(
                sslmode = "prefer",
                host = domain.as_str(),
                "PostgreSQL server declined TLS; connected in plaintext"
            );
        }
    }

    crate::Connection::try_from_client_and_connection(client, connection).await
}

fn tls_server_end_point_hash(der: &[u8]) -> Vec<u8> {
    match parse_signature_algorithm_oid(der) {
        Some(OID_SHA384_WITH_RSA | OID_ECDSA_WITH_SHA384) => sha2::Sha384::digest(der).to_vec(),
        Some(OID_SHA512_WITH_RSA | OID_ECDSA_WITH_SHA512) => sha2::Sha512::digest(der).to_vec(),
        _ => sha2::Sha256::digest(der).to_vec(),
    }
}

fn parse_signature_algorithm_oid(der: &[u8]) -> Option<&[u8]> {
    let (cert_tag, cert_seq, cert_trailing) = read_der_tlv(der)?;
    if cert_tag != 0x30 || !cert_trailing.is_empty() {
        return None;
    }
    let (tbs_tag, _, after_tbs) = read_der_tlv(cert_seq)?;
    if tbs_tag != 0x30 {
        return None;
    }
    let (sig_alg_tag, sig_alg_seq, _) = read_der_tlv(after_tbs)?;
    if sig_alg_tag != 0x30 {
        return None;
    }
    let (oid_tag, oid_bytes, _) = read_der_tlv(sig_alg_seq)?;
    if oid_tag != 0x06 {
        return None;
    }
    Some(oid_bytes)
}

fn read_der_tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first_len, rest) = rest.split_first()?;
    let (len, rest) = if first_len & 0x80 == 0 {
        (usize::from(first_len), rest)
    } else {
        let count = usize::from(first_len & 0x7f);
        if count == 0 {
            return None;
        }
        let (len_bytes, rest) = rest.split_at_checked(count)?;
        if len_bytes[0] == 0 {
            return None;
        }
        let mut len: usize = 0;
        for &byte in len_bytes {
            len = len.checked_mul(256)?.checked_add(usize::from(byte))?;
        }
        if len < 0x80 {
            return None;
        }
        (len, rest)
    };
    let (value, remaining) = rest.split_at_checked(len)?;
    Some((tag, value, remaining))
}

fn parse_two_digits(tens: u8, ones: u8) -> Option<u8> {
    if !tens.is_ascii_digit() || !ones.is_ascii_digit() {
        return None;
    }
    Some((tens - b'0') * 10 + (ones - b'0'))
}

fn parse_x509_time(tag: u8, bytes: &[u8]) -> Option<time::OffsetDateTime> {
    let (year, rest) = match tag {
        0x17 => {
            if bytes.len() != 13 || bytes[12] != b'Z' {
                return None;
            }
            let yy = i32::from(parse_two_digits(bytes[0], bytes[1])?);
            let year = if yy >= 50 { 1900 + yy } else { 2000 + yy };
            (year, &bytes[2..12])
        },
        0x18 => {
            if bytes.len() != 15 || bytes[14] != b'Z' {
                return None;
            }
            let century = i32::from(parse_two_digits(bytes[0], bytes[1])?);
            let yy = i32::from(parse_two_digits(bytes[2], bytes[3])?);
            (century * 100 + yy, &bytes[4..14])
        },
        _ => return None,
    };
    let month = parse_two_digits(rest[0], rest[1])?;
    let day = parse_two_digits(rest[2], rest[3])?;
    let hour = parse_two_digits(rest[4], rest[5])?;
    let minute = parse_two_digits(rest[6], rest[7])?;
    let second = parse_two_digits(rest[8], rest[9])?;
    let month = time::Month::try_from(month).ok()?;
    let date = time::Date::from_calendar_date(year, month, day).ok()?;
    let clock = time::Time::from_hms(hour, minute, second).ok()?;
    Some(time::PrimitiveDateTime::new(date, clock).assume_utc())
}

fn parse_certificate_validity(der: &[u8]) -> Option<CertificateValidity> {
    let (cert_tag, cert_seq, cert_trailing) = read_der_tlv(der)?;
    if cert_tag != 0x30 || !cert_trailing.is_empty() {
        return None;
    }
    let (tbs_tag, tbs_seq, _) = read_der_tlv(cert_seq)?;
    if tbs_tag != 0x30 {
        return None;
    }
    let (first_tag, _, mut cursor) = read_der_tlv(tbs_seq)?;
    if first_tag == 0xa0 {
        let (serial_tag, _, after_serial) = read_der_tlv(cursor)?;
        if serial_tag != 0x02 {
            return None;
        }
        cursor = after_serial;
    } else if first_tag != 0x02 {
        return None;
    }
    let (sig_tag, _, after_sig) = read_der_tlv(cursor)?;
    if sig_tag != 0x30 {
        return None;
    }
    let (issuer_tag, _, after_issuer) = read_der_tlv(after_sig)?;
    if issuer_tag != 0x30 {
        return None;
    }
    let (validity_tag, validity_seq, _) = read_der_tlv(after_issuer)?;
    if validity_tag != 0x30 {
        return None;
    }
    let (start_tag, start_bytes, after_start) = read_der_tlv(validity_seq)?;
    let (end_tag, end_bytes, validity_trailing) = read_der_tlv(after_start)?;
    if !validity_trailing.is_empty() {
        return None;
    }
    let not_before = parse_x509_time(start_tag, start_bytes)?;
    let not_after = parse_x509_time(end_tag, end_bytes)?;
    if not_before > not_after {
        return None;
    }
    Some(CertificateValidity { not_before, not_after })
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use rustls::pki_types::pem::PemObject as _;
    use sha2::Digest as _;
    use tokio::io::AsyncReadExt as _;
    use tokio::io::AsyncWriteExt as _;
    use tracing_subscriber::layer::SubscriberExt as _;

    const CA_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBcTCCARigAwIBAgICEAAwCgYIKoZIzj0EAwIwIDEeMBwGA1UEAwwVc2VyaWFs
bWludC10ZXN0LXBnLWNhMB4XDTIwMDEwMTAwMDAwMFoXDTQ5MTIzMTIzNTk1OVow
IDEeMBwGA1UEAwwVc2VyaWFsbWludC10ZXN0LXBnLWNhMFkwEwYHKoZIzj0CAQYI
KoZIzj0DAQcDQgAEY9KbkSpISz3UTCzhFhHNRHcNmzBEzQ5U6qI7YWSTsPedDMiq
lO1o5eaJGTOqmNH/tDBjQj5h0QPtLz985giyEaNCMEAwDwYDVR0TAQH/BAUwAwEB
/zAOBgNVHQ8BAf8EBAMCAQYwHQYDVR0OBBYEFFuxgcbL+ReVTmUzYvj6uxtXop9C
MAoGCCqGSM49BAMCA0cAMEQCIC3kZJpK2B4GiJMyH+L2xQPO0U2i2zMYzZr1ZrZM
ctleAiB69BIMDPs9o8ECtAdYJSJ1geI8++N/3x8YAQbnlFojZQ==
-----END CERTIFICATE-----
";

    const SERVER_KEY_PEM: &str = "\
-----BEGIN EC PRIVATE KEY-----
MHcCAQEEICKvkgA90Hj+4YitMfP50fFHirgFelRxzJ6dMt6WGgiToAoGCCqGSM49
AwEHoUQDQgAE10VQXyc2mOX7on6tSmKE55+ZiIKTu2mIO3sX2YuiWb8qtpBxgLz0
Flqsy6XoQY7mRKzsZ7/1PYCkX/z45m5BdQ==
-----END EC PRIVATE KEY-----
";

    const SERVER_LOCALHOST_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBsTCCAVegAwIBAgICEAAwCgYIKoZIzj0EAwIwIDEeMBwGA1UEAwwVc2VyaWFs
bWludC10ZXN0LXBnLWNhMB4XDTIwMDEwMTAwMDAwMFoXDTQ5MTIzMTIzNTk1OVow
FDESMBAGA1UEAwwJbG9jYWxob3N0MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE
10VQXyc2mOX7on6tSmKE55+ZiIKTu2mIO3sX2YuiWb8qtpBxgLz0Flqsy6XoQY7m
RKzsZ7/1PYCkX/z45m5BdaOBjDCBiTAJBgNVHRMEAjAAMAsGA1UdDwQEAwIHgDAT
BgNVHSUEDDAKBggrBgEFBQcDATAaBgNVHREEEzARgglsb2NhbGhvc3SHBH8AAAEw
HQYDVR0OBBYEFNn+7cwv3ekV2O4aloFRvy1wTTAzMB8GA1UdIwQYMBaAFFuxgcbL
+ReVTmUzYvj6uxtXop9CMAoGCCqGSM49BAMCA0gAMEUCIF+cpT4TLOEuHzu9xnVj
Sn5s2Ig0XgZqOteGtbA6I9CHAiEAkDr4534L0llEdLsudiJLda4npKtKxqKLWkjA
rB7dojs=
-----END CERTIFICATE-----
";

    const SERVER_WRONGHOST_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBszCCAVmgAwIBAgICEAEwCgYIKoZIzj0EAwIwIDEeMBwGA1UEAwwVc2VyaWFs
bWludC10ZXN0LXBnLWNhMB4XDTIwMDEwMTAwMDAwMFoXDTQ5MTIzMTIzNTk1OVow
FDESMBAGA1UEAwwJbG9jYWxob3N0MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE
10VQXyc2mOX7on6tSmKE55+ZiIKTu2mIO3sX2YuiWb8qtpBxgLz0Flqsy6XoQY7m
RKzsZ7/1PYCkX/z45m5BdaOBjjCBizAJBgNVHRMEAjAAMAsGA1UdDwQEAwIHgDAT
BgNVHSUEDDAKBggrBgEFBQcDATAcBgNVHREEFTATghFvdGhlci5leGFtcGxlLmNv
bTAdBgNVHQ4EFgQU2f7tzC/d6RXY7hqWgVG/LXBNMDMwHwYDVR0jBBgwFoAUW7GB
xsv5F5VOZTNi+Pq7G1ein0IwCgYIKoZIzj0EAwIDSAAwRQIgCuXx8fETxpB9Ksii
r4hhqeIhJrccmd9dBfQyYERuKPQCIQCjvoQA/4Us/apOR5GHIivTDZxjHjuC5HzT
skGFOyXgag==
-----END CERTIFICATE-----
";

    const SERVER_EXPIRED_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBsDCCAVegAwIBAgICEAIwCgYIKoZIzj0EAwIwIDEeMBwGA1UEAwwVc2VyaWFs
bWludC10ZXN0LXBnLWNhMB4XDTIwMDEwMTAwMDAwMFoXDTIxMDEwMTAwMDAwMFow
FDESMBAGA1UEAwwJbG9jYWxob3N0MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE
10VQXyc2mOX7on6tSmKE55+ZiIKTu2mIO3sX2YuiWb8qtpBxgLz0Flqsy6XoQY7m
RKzsZ7/1PYCkX/z45m5BdaOBjDCBiTAJBgNVHRMEAjAAMAsGA1UdDwQEAwIHgDAT
BgNVHSUEDDAKBggrBgEFBQcDATAaBgNVHREEEzARgglsb2NhbGhvc3SHBH8AAAEw
HQYDVR0OBBYEFNn+7cwv3ekV2O4aloFRvy1wTTAzMB8GA1UdIwQYMBaAFFuxgcbL
+ReVTmUzYvj6uxtXop9CMAoGCCqGSM49BAMCA0cAMEQCIAUsRUarMLJn9Bnrj80A
bjEJnz2g0JbAcYojSmFmsj3fAiBRHBo+zBwQJDJDX2qpCe2xXq1aRfgU6HmTcv4r
mx1J1A==
-----END CERTIFICATE-----
";

    fn encode_b64(pem: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(pem)
    }

    fn tls_acceptor(cert_pem: &str) -> tokio_rustls::TlsAcceptor {
        let cert = rustls::pki_types::CertificateDer::from_pem_slice(cert_pem.as_bytes()).unwrap();
        let key =
            rustls::pki_types::PrivateKeyDer::from_pem_slice(SERVER_KEY_PEM.as_bytes()).unwrap();
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
        tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config))
    }

    async fn serve_pg_startup<S>(mut stream: S)
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        let mut len_buf = [0u8; 4];
        if stream.read_exact(&mut len_buf).await.is_err() {
            return;
        }
        let len = usize::try_from(u32::from_be_bytes(len_buf)).unwrap();
        let mut startup = vec![0u8; len.saturating_sub(4)];
        if stream.read_exact(&mut startup).await.is_err() {
            return;
        }
        let auth_ok: [u8; 9] = [b'R', 0, 0, 0, 8, 0, 0, 0, 0];
        let ready: [u8; 6] = [b'Z', 0, 0, 0, 5, b'I'];
        let _ = stream.write_all(&auth_ok).await;
        let _ = stream.write_all(&ready).await;
        let _ = stream.flush().await;

        let mut header = [0u8; 5];
        while stream.read_exact(&mut header).await.is_ok() {
            let msg_type = header[0];
            let msg_len =
                usize::try_from(u32::from_be_bytes([header[1], header[2], header[3], header[4]]))
                    .unwrap();
            let mut body = vec![0u8; msg_len.saturating_sub(4)];
            if stream.read_exact(&mut body).await.is_err() {
                break;
            }
            if msg_type == b'Q' {
                let tag = b"SET\0";
                let cmd_len = u32::try_from(4 + tag.len()).unwrap().to_be_bytes();
                let mut resp = Vec::new();
                resp.push(b'C');
                resp.extend_from_slice(&cmd_len);
                resp.extend_from_slice(tag);
                resp.extend_from_slice(&ready);
                if stream.write_all(&resp).await.is_err() {
                    break;
                }
                let _ = stream.flush().await;
            } else if msg_type == b'P' {
                if stream.write_all(&[b'1', 0, 0, 0, 4]).await.is_err() {
                    break;
                }
            } else if msg_type == b'B' {
                if stream.write_all(&[b'2', 0, 0, 0, 4]).await.is_err() {
                    break;
                }
            } else if msg_type == b'D' {
                if body.first() == Some(&b'S')
                    && stream.write_all(&[b't', 0, 0, 0, 6, 0, 0]).await.is_err()
                {
                    break;
                }
                if stream.write_all(&[b'n', 0, 0, 0, 4]).await.is_err() {
                    break;
                }
            } else if msg_type == b'E' {
                let tag = b"SET\0";
                let cmd_len = u32::try_from(4 + tag.len()).unwrap().to_be_bytes();
                let mut resp = Vec::new();
                resp.push(b'C');
                resp.extend_from_slice(&cmd_len);
                resp.extend_from_slice(tag);
                if stream.write_all(&resp).await.is_err() {
                    break;
                }
            } else if msg_type == b'S' {
                if stream.write_all(&ready).await.is_err() {
                    break;
                }
                let _ = stream.flush().await;
            } else if msg_type == b'X' {
                break;
            }
        }
    }

    async fn spawn_mock_pg(
        acceptor: Option<tokio_rustls::TlsAcceptor>,
    ) -> (u16, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::spawn(async move {
            let Ok((mut tcp, _)) = listener.accept().await else {
                return;
            };
            let mut probe = [0u8; 8];
            if tcp.read_exact(&mut probe).await.is_err() {
                return;
            }
            let is_ssl_request = probe == [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f];
            if is_ssl_request {
                if let Some(acceptor) = acceptor {
                    if tcp.write_all(b"S").await.is_err() {
                        return;
                    }
                    let Ok(tls_stream) = acceptor.accept(tcp).await else {
                        return;
                    };
                    serve_pg_startup(tls_stream).await;
                } else {
                    if tcp.write_all(b"N").await.is_err() {
                        return;
                    }
                    serve_pg_startup(tcp).await;
                }
            }
        });
        (port, handle)
    }

    #[test]
    fn url_parse_accepts_tls_modes_and_rejects_channel_binding_without_tls() {
        for url in [
            "postgres://u@localhost/db?sslmode=disable",
            "postgres://u@localhost/db?sslmode=prefer",
            "postgres://u@localhost/db?sslmode=require",
            "postgres://u@localhost/db?sslmode=require&channel_binding=require",
            "postgres://u@localhost/db?sslmode=prefer&channel_binding=require",
            "postgres://u@localhost/db?sslmode=disable&channel_binding=disable",
            "postgres://u@localhost/db?sslmode=disable&channel_binding=prefer",
        ] {
            assert!(crate::Url::parse(url).is_ok(), "expected valid: {url}");
        }

        let err =
            crate::Url::parse("postgres://u@localhost/db?sslmode=disable&channel_binding=require")
                .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("channel_binding=require"), "{msg}");
        assert!(msg.contains("sslmode=disable"), "{msg}");
    }

    #[test]
    fn url_tls_posture_classifies_unix_loopback_and_remote() {
        let unix = crate::Url::parse("postgres://u@%2Fvar%2Frun%2Fpostgresql/db").unwrap();
        assert_eq!(
            unix.tls_posture(),
            crate::tls::TlsPosture {
                ssl_mode: crate::tls::SslMode::Prefer,
                transport: crate::tls::Transport::Unix,
            }
        );

        for loopback in [
            "postgres://u@localhost/db?sslmode=disable",
            "postgres://u@127.0.0.1/db?sslmode=disable",
            "postgres://u@[::1]/db?sslmode=disable",
        ] {
            let parsed = crate::Url::parse(loopback).unwrap();
            assert_eq!(
                parsed.tls_posture(),
                crate::tls::TlsPosture {
                    ssl_mode: crate::tls::SslMode::Disable,
                    transport: crate::tls::Transport::Loopback,
                },
                "{loopback}"
            );
        }

        let remote = crate::Url::parse("postgres://u@db.example.com/db?sslmode=require").unwrap();
        assert_eq!(
            remote.tls_posture(),
            crate::tls::TlsPosture {
                ssl_mode: crate::tls::SslMode::Require,
                transport: crate::tls::Transport::Remote,
            }
        );

        let mixed =
            crate::Url::parse("postgres://u@127.0.0.1,db.example.com/db?sslmode=prefer").unwrap();
        assert_eq!(mixed.tls_posture().transport, crate::tls::Transport::Remote);

        let hostaddr_loopback =
            crate::Url::parse("postgres://u@/db?hostaddr=127.0.0.1&sslmode=disable").unwrap();
        assert_eq!(hostaddr_loopback.tls_posture().transport, crate::tls::Transport::Loopback);

        let hostaddr_remote =
            crate::Url::parse("postgres://u@/db?hostaddr=192.0.2.1&sslmode=require").unwrap();
        assert_eq!(hostaddr_remote.tls_posture().transport, crate::tls::Transport::Remote);

        assert!(crate::tls::is_loopback_host("LOCALHOST"));
        assert!(crate::tls::is_loopback_host("::1"));
        assert!(!crate::tls::is_loopback_host("db.example.com"));
    }

    #[test]
    fn tls_certificate_parses_single_and_multi_cert_bundles_and_rejects_malformed() {
        assert_eq!(crate::tls::TLS_CERTIFICATE_BYTES_MAX, 262_144);
        assert_eq!(crate::tls::TLS_CERTIFICATE_BASE64_BYTES_MAX, 349_528);

        let single: crate::tls::TlsCertificate = encode_b64(CA_CERT_PEM).parse().unwrap();
        assert_eq!(single.certificates().len(), 1);
        assert_eq!(single.validities().len(), 1);
        assert_eq!(single.validities()[0].not_before.year(), 2020);
        assert_eq!(single.validities()[0].not_after.year(), 2049);

        let base_url = crate::Url::parse("postgres://u@localhost/db?sslmode=require").unwrap();
        assert!(base_url.tls_certificate().is_none());
        let with_ca = base_url.with_tls_certificate(single.clone());
        assert_eq!(with_ca.tls_certificate(), Some(&single));

        let bundle_pem = format!("{CA_CERT_PEM}\n{SERVER_LOCALHOST_CERT_PEM}");
        let bundle: crate::tls::TlsCertificate = encode_b64(&bundle_pem).parse().unwrap();
        assert_eq!(bundle.certificates().len(), 2);
        assert_eq!(bundle.validities().len(), 2);

        let mut max_pem = String::from(CA_CERT_PEM);
        max_pem.extend(std::iter::repeat_n(
            '\n',
            crate::tls::TLS_CERTIFICATE_BYTES_MAX - max_pem.len(),
        ));
        assert_eq!(max_pem.len(), crate::tls::TLS_CERTIFICATE_BYTES_MAX);
        assert!(crate::tls::TlsCertificate::from_pem(&max_pem).is_ok());
        let max_b64 = encode_b64(&max_pem);
        assert_eq!(max_b64.len(), crate::tls::TLS_CERTIFICATE_BASE64_BYTES_MAX);
        assert!(max_b64.parse::<crate::tls::TlsCertificate>().is_ok());

        let mut over_by_one = max_pem;
        over_by_one.push('\n');
        assert_eq!(
            crate::tls::TlsCertificate::from_pem(&over_by_one),
            Err(crate::tls::TlsCertificateError::TooLarge),
        );
        let over_b64_same_len = encode_b64(&over_by_one);
        assert_eq!(over_b64_same_len.len(), crate::tls::TLS_CERTIFICATE_BASE64_BYTES_MAX);
        assert_eq!(
            over_b64_same_len.parse::<crate::tls::TlsCertificate>(),
            Err(crate::tls::TlsCertificateError::TooLarge),
        );
        let over_raw = "A".repeat(crate::tls::TLS_CERTIFICATE_BASE64_BYTES_MAX + 1);
        assert_eq!(
            over_raw.parse::<crate::tls::TlsCertificate>(),
            Err(crate::tls::TlsCertificateError::TooLarge),
        );

        assert_eq!(
            crate::tls::TlsCertificate::from_pem(""),
            Err(crate::tls::TlsCertificateError::Empty),
        );
        assert_eq!(
            "not-base64!!!".parse::<crate::tls::TlsCertificate>(),
            Err(crate::tls::TlsCertificateError::NotBase64),
        );
        assert_eq!(
            "".parse::<crate::tls::TlsCertificate>(),
            Err(crate::tls::TlsCertificateError::Empty),
        );
        let non_utf8 = base64::engine::general_purpose::STANDARD.encode([0xff, 0xfe]);
        assert_eq!(
            non_utf8.parse::<crate::tls::TlsCertificate>(),
            Err(crate::tls::TlsCertificateError::NotUtf8),
        );
        assert_eq!(
            encode_b64("not pem").parse::<crate::tls::TlsCertificate>(),
            Err(crate::tls::TlsCertificateError::NotPemCertificate),
        );
        assert_eq!(
            encode_b64(SERVER_KEY_PEM).parse::<crate::tls::TlsCertificate>(),
            Err(crate::tls::TlsCertificateError::NotPemCertificate),
        );
        let extra_begin = format!("{CA_CERT_PEM}-----BEGIN CERTIFICATE-----\n");
        assert_eq!(
            crate::tls::TlsCertificate::from_pem(&extra_begin),
            Err(crate::tls::TlsCertificateError::NotPemCertificate),
        );
        let extra_end = format!("{CA_CERT_PEM}-----END CERTIFICATE-----\n");
        assert_eq!(
            crate::tls::TlsCertificate::from_pem(&extra_end),
            Err(crate::tls::TlsCertificateError::NotPemCertificate),
        );
        let bad_der = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
        assert_eq!(
            encode_b64(bad_der).parse::<crate::tls::TlsCertificate>(),
            Err(crate::tls::TlsCertificateError::InvalidCertificate),
        );
    }

    fn der_tlv(tag: u8, value: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        if value.len() < 0x80 {
            out.push(u8::try_from(value.len()).unwrap());
        } else if value.len() <= 0xff {
            out.push(0x81);
            out.push(u8::try_from(value.len()).unwrap());
        } else {
            out.push(0x82);
            let len = u16::try_from(value.len()).unwrap();
            out.extend_from_slice(&len.to_be_bytes());
        }
        out.extend_from_slice(value);
        out
    }

    fn synthetic_cert_with_oid(oid: &[u8]) -> Vec<u8> {
        let tbs = der_tlv(0x30, &[0x02, 0x01, 0x01]);
        let sig_alg = der_tlv(0x30, &der_tlv(0x06, oid));
        let mut cert_body = Vec::new();
        cert_body.extend_from_slice(&tbs);
        cert_body.extend_from_slice(&sig_alg);
        der_tlv(0x30, &cert_body)
    }

    #[test]
    fn channel_binding_hash_uses_sha256_for_ecdsa_sha256_cert() {
        let cert =
            rustls::pki_types::CertificateDer::from_pem_slice(SERVER_LOCALHOST_CERT_PEM.as_bytes())
                .unwrap();
        let expected = sha2::Sha256::digest(cert.as_ref()).to_vec();
        assert_eq!(crate::tls::tls_server_end_point_hash(cert.as_ref()), expected);

        for oid in [crate::tls::OID_SHA384_WITH_RSA, crate::tls::OID_ECDSA_WITH_SHA384] {
            let der = synthetic_cert_with_oid(oid);
            assert_eq!(crate::tls::parse_signature_algorithm_oid(&der), Some(oid));
            assert_eq!(
                crate::tls::tls_server_end_point_hash(&der),
                sha2::Sha384::digest(&der).to_vec(),
            );
        }

        for oid in [crate::tls::OID_SHA512_WITH_RSA, crate::tls::OID_ECDSA_WITH_SHA512] {
            let der = synthetic_cert_with_oid(oid);
            assert_eq!(crate::tls::parse_signature_algorithm_oid(&der), Some(oid));
            assert_eq!(
                crate::tls::tls_server_end_point_hash(&der),
                sha2::Sha512::digest(&der).to_vec(),
            );
        }

        let mut with_trailing = synthetic_cert_with_oid(crate::tls::OID_SHA384_WITH_RSA);
        with_trailing.push(0x00);
        assert_eq!(crate::tls::parse_signature_algorithm_oid(&with_trailing), None);
        assert_eq!(crate::tls::parse_signature_algorithm_oid(&der_tlv(0x31, &[])), None,);
        let bad_tbs =
            der_tlv(0x30, &[der_tlv(0x31, &[]), der_tlv(0x30, &der_tlv(0x06, &[0x01]))].concat());
        assert_eq!(crate::tls::parse_signature_algorithm_oid(&bad_tbs), None);
        let bad_sig_alg =
            der_tlv(0x30, &[der_tlv(0x30, &[]), der_tlv(0x31, &der_tlv(0x06, &[0x01]))].concat());
        assert_eq!(crate::tls::parse_signature_algorithm_oid(&bad_sig_alg), None);
        let bad_oid =
            der_tlv(0x30, &[der_tlv(0x30, &[]), der_tlv(0x30, &der_tlv(0x05, &[0x01]))].concat());
        assert_eq!(crate::tls::parse_signature_algorithm_oid(&bad_oid), None);
    }

    #[test]
    fn der_and_x509_time_and_tls_helpers_enforce_boundaries() {
        assert!(!crate::tls::should_warn_native_certs(0, 0));
        assert!(crate::tls::should_warn_native_certs(0, 1));
        assert!(!crate::tls::should_warn_native_certs(1, 0));
        assert!(!crate::tls::should_warn_native_certs(1, 1));

        let empty_cfg = tokio_postgres::Config::new();
        assert!(!crate::tls::is_tcp_target("", &empty_cfg));
        assert!(crate::tls::is_tcp_target("localhost", &empty_cfg));
        let unix_cfg = crate::Url::parse("postgres://u@%2Ftmp/db").unwrap().config();
        assert!(!crate::tls::is_tcp_target("", &unix_cfg));
        let hostaddr_cfg =
            crate::Url::parse("postgres://u@/db?hostaddr=127.0.0.1").unwrap().config();
        assert!(crate::tls::is_tcp_target("", &hostaddr_cfg));

        let state = crate::tls::AttemptState::new();
        assert_eq!(state.last_domain(), "");
        state.record_attempt("db.example.com");
        assert_eq!(state.last_domain(), "db.example.com");
        assert!(!state.was_negotiated());
        state.mark_negotiated();
        assert!(state.was_negotiated());

        let name_err = crate::tls::TlsError::InvalidServerName("bad".to_owned());
        assert!(std::error::Error::source(&name_err).is_none());
        let io_err = crate::tls::TlsError::Io(std::io::Error::other("boom"));
        assert!(std::error::Error::source(&io_err).is_some());

        let exact_128 = der_tlv(0x04, &[0xaa; 128]);
        assert_eq!(
            crate::tls::read_der_tlv(&exact_128),
            Some((0x04, [0xaa; 128].as_slice(), [].as_slice())),
        );
        let mut non_canonical_127 = vec![0x04, 0x81, 0x7f];
        non_canonical_127.extend_from_slice(&[0xaa; 127]);
        assert_eq!(crate::tls::read_der_tlv(&non_canonical_127), None);
        assert_eq!(crate::tls::read_der_tlv(&[0x04, 0x80]), None);
        let mut leading_zero = vec![0x04, 0x82, 0x00, 0x80];
        leading_zero.extend_from_slice(&[0xaa; 128]);
        assert_eq!(crate::tls::read_der_tlv(&leading_zero), None);

        assert_eq!(crate::tls::parse_two_digits(b'1', b'a'), None);
        assert_eq!(crate::tls::parse_two_digits(b'a', b'1'), None);
        assert_eq!(crate::tls::parse_two_digits(b'4', b'2'), Some(42));

        let utc_1999 = crate::tls::parse_x509_time(0x17, b"991231235959Z").unwrap();
        assert_eq!(utc_1999.year(), 1999);
        let utc_2049 = crate::tls::parse_x509_time(0x17, b"491231235959Z").unwrap();
        assert_eq!(utc_2049.year(), 2049);
        assert_eq!(crate::tls::parse_x509_time(0x17, b"2001010000000Z"), None);
        assert_eq!(crate::tls::parse_x509_time(0x17, b"200101000000X"), None);

        let gen_2050 = crate::tls::parse_x509_time(0x18, b"20500615123456Z").unwrap();
        assert_eq!(gen_2050.year(), 2050);
        assert_eq!(crate::tls::parse_x509_time(0x18, b"205006151234560Z"), None);
        assert_eq!(crate::tls::parse_x509_time(0x18, b"20500615123456X"), None);
        assert_eq!(crate::tls::parse_x509_time(0x19, b"20500615123456Z"), None);

        let build_validity_cert = |start: &[u8], end: &[u8]| {
            let validity = der_tlv(0x30, &[der_tlv(0x17, start), der_tlv(0x17, end)].concat());
            let tbs = der_tlv(
                0x30,
                &[der_tlv(0x02, &[0x01]), der_tlv(0x30, &[]), der_tlv(0x30, &[]), validity]
                    .concat(),
            );
            der_tlv(0x30, &tbs)
        };
        let equal_dates = build_validity_cert(b"250101000000Z", b"250101000000Z");
        assert!(crate::tls::parse_certificate_validity(&equal_dates).is_some());
        let mut with_trailing = equal_dates.clone();
        with_trailing.push(0x00);
        assert!(crate::tls::parse_certificate_validity(&with_trailing).is_none());
        let mut wrong_outer_tag = equal_dates;
        wrong_outer_tag[0] = 0x31;
        assert!(crate::tls::parse_certificate_validity(&wrong_outer_tag).is_none());
        let inverted_dates = build_validity_cert(b"260101000000Z", b"250101000000Z");
        assert!(crate::tls::parse_certificate_validity(&inverted_dates).is_none());
    }

    #[tokio::test]
    async fn tls_require_succeeds_with_trusted_custom_ca_for_pool_and_sessions() {
        let ca: crate::tls::TlsCertificate = encode_b64(CA_CERT_PEM).parse().unwrap();

        let (port, server) = spawn_mock_pg(Some(tls_acceptor(SERVER_LOCALHOST_CERT_PEM))).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap()
        .with_tls_certificate(ca.clone());
        let connected = crate::tls::connect_postgres(&url.config(), &url.tls_config()).await;
        match connected {
            Ok(conn) => drop(conn),
            Err(error) => panic!("{error}"),
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;

        let (port, server) = spawn_mock_pg(Some(tls_acceptor(SERVER_LOCALHOST_CERT_PEM))).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap()
        .with_tls_certificate(ca);
        let wait = crate::WaitTimeout::new(std::time::Duration::from_secs(5)).unwrap();
        let (database, close_pool) = crate::Database::build(
            &url,
            crate::PoolOptions::new("tls-test", std::num::NonZeroU16::MIN, wait),
        );
        let conn = database.pool().connections.get().await.unwrap();
        drop(conn);
        close_pool.close();
        drop(database);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;

        let (port, server) = spawn_mock_pg(Some(tls_acceptor(SERVER_LOCALHOST_CERT_PEM))).await;
        let ca: crate::tls::TlsCertificate = encode_b64(CA_CERT_PEM).parse().unwrap();
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap()
        .with_tls_certificate(ca);
        let (sessions, close_sessions) = crate::Sessions::new(&url);
        let listener = sessions.listen(crate::listen::Channel::Outbox).await.unwrap();
        drop(listener);
        close_sessions.close();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;
    }

    #[tokio::test]
    async fn tls_rejects_untrusted_ca_wrong_hostname_expired_cert_and_plaintext_server() {
        let ca: crate::tls::TlsCertificate = encode_b64(CA_CERT_PEM).parse().unwrap();

        let (port, server) = spawn_mock_pg(Some(tls_acceptor(SERVER_LOCALHOST_CERT_PEM))).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap();
        let untrusted = crate::tls::connect_postgres(&url.config(), &url.tls_config()).await;
        assert!(untrusted.is_err(), "untrusted CA must fail");
        let _ = server.await;

        let (port, server) = spawn_mock_pg(Some(tls_acceptor(SERVER_WRONGHOST_CERT_PEM))).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap()
        .with_tls_certificate(ca.clone());
        let wrong_host = crate::tls::connect_postgres(&url.config(), &url.tls_config()).await;
        assert!(wrong_host.is_err(), "hostname mismatch must fail");
        let _ = server.await;

        let (port, server) = spawn_mock_pg(Some(tls_acceptor(SERVER_EXPIRED_CERT_PEM))).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap()
        .with_tls_certificate(ca.clone());
        let expired = crate::tls::connect_postgres(&url.config(), &url.tls_config()).await;
        assert!(expired.is_err(), "expired server cert must fail");
        let _ = server.await;

        let (port, server) = spawn_mock_pg(None).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap()
        .with_tls_certificate(ca);
        let plaintext = crate::tls::connect_postgres(&url.config(), &url.tls_config()).await;
        assert!(plaintext.is_err(), "sslmode=require must reject plaintext server");
        let _ = server.await;
    }

    struct WarnCapture(std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for WarnCapture {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _context: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if *event.metadata().level() == tracing::Level::WARN {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    #[tokio::test]
    async fn sslmode_prefer_warns_on_plaintext_fallback_and_negotiates_tls_when_available() {
        let (port, server) = spawn_mock_pg(None).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=prefer"
        ))
        .unwrap();
        let tls_config = url.tls_config();

        let warnings = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let subscriber =
            tracing_subscriber::registry().with(WarnCapture(std::sync::Arc::clone(&warnings)));
        let _guard = tracing::subscriber::set_default(subscriber);

        let connected = crate::tls::connect_postgres(&url.config(), &tls_config).await;
        match connected {
            Ok(conn) => drop(conn),
            Err(error) => panic!("{error}"),
        }
        assert_eq!(warnings.load(std::sync::atomic::Ordering::SeqCst), 1);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;

        warnings.store(0, std::sync::atomic::Ordering::SeqCst);
        let ca: crate::tls::TlsCertificate = encode_b64(CA_CERT_PEM).parse().unwrap();
        let (port, server) = spawn_mock_pg(Some(tls_acceptor(SERVER_LOCALHOST_CERT_PEM))).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=prefer"
        ))
        .unwrap()
        .with_tls_certificate(ca);
        let connected = crate::tls::connect_postgres(&url.config(), &url.tls_config()).await;
        match connected {
            Ok(conn) => drop(conn),
            Err(error) => panic!("{error}"),
        }
        assert_eq!(warnings.load(std::sync::atomic::Ordering::SeqCst), 0);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;
    }
}
