use base64::Engine as _;
use rustls::pki_types::pem::PemObject as _;
use sha2::Digest as _;

pub const TLS_CERTIFICATE_BYTES_MAX: usize = 256 * 1024;

const TLS_CERTIFICATE_BASE64_BYTES_MAX: usize = TLS_CERTIFICATE_BYTES_MAX.div_ceil(3) * 4;

const ALPN_POSTGRESQL: &[u8] = b"postgresql";

const SECONDS_PER_DAY: u64 = 86_400;

pub const TLS_CERTIFICATE_EXPIRY_WARNING_SECONDS: u64 = 30 * SECONDS_PER_DAY;

const _: () = assert!(TLS_CERTIFICATE_EXPIRY_WARNING_SECONDS == 2_592_000);

const OID_SHA256_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
const OID_SHA384_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0c];
const OID_SHA512_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0d];
const OID_ECDSA_WITH_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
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

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Disable => "disable",
            Self::Prefer => "prefer",
            Self::Require => "require",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsPosture {
    Unix,
    Loopback(SslMode),
    Remote(SslMode),
}

impl TlsPosture {
    pub(crate) fn from_config(config: &tokio_postgres::Config) -> Self {
        let ssl_mode = SslMode::from_postgres(config.get_ssl_mode());
        let hostaddrs = config.get_hostaddrs();
        if !hostaddrs.is_empty() {
            return if hostaddrs.iter().all(std::net::IpAddr::is_loopback) {
                Self::Loopback(ssl_mode)
            } else {
                Self::Remote(ssl_mode)
            };
        }
        let mut posture = Self::Unix;
        for host in config.get_hosts() {
            match host {
                tokio_postgres::config::Host::Unix(_) => {},
                tokio_postgres::config::Host::Tcp(name) if is_loopback_host(name) => {
                    posture = Self::Loopback(ssl_mode);
                },
                tokio_postgres::config::Host::Tcp(_) => return Self::Remote(ssl_mode),
            }
        }
        posture
    }

    const fn can_negotiate_tls(self) -> bool {
        match self {
            Self::Unix | Self::Loopback(SslMode::Disable) | Self::Remote(SslMode::Disable) => false,
            Self::Loopback(SslMode::Prefer | SslMode::Require)
            | Self::Remote(SslMode::Prefer | SslMode::Require) => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Unix,
    Plaintext,
    Tls,
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|address| address.is_loopback())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CertificateValidity {
    pub not_before: time::OffsetDateTime,
    pub not_after: time::OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertificateValidityError {
    InvalidDer,
    InvalidTime,
}

impl std::fmt::Display for CertificateValidityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidDer => {
                formatter.write_str("certificate DER does not contain a valid X.509 Validity")
            },
            Self::InvalidTime => {
                formatter.write_str("certificate X.509 Validity contains an invalid timestamp")
            },
        }
    }
}

impl std::error::Error for CertificateValidityError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveCertificate {
    pub not_after: time::OffsetDateTime,
    pub remaining_seconds: u64,
}

impl ActiveCertificate {
    #[must_use]
    pub const fn expires_soon(self) -> bool {
        self.remaining_seconds <= TLS_CERTIFICATE_EXPIRY_WARNING_SECONDS
    }

    #[must_use]
    pub const fn remaining_days(self) -> u64 {
        self.remaining_seconds / SECONDS_PER_DAY
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertificateWindow {
    NotYetValid { not_before: time::OffsetDateTime },
    Active(ActiveCertificate),
    Expired { not_after: time::OffsetDateTime },
}

impl CertificateValidity {
    #[must_use]
    pub fn window_at(self, now: time::OffsetDateTime) -> CertificateWindow {
        let Self { not_before, not_after } = self;
        assert!(not_before <= not_after);
        let now_seconds = now.unix_timestamp();
        if now_seconds < not_before.unix_timestamp() {
            return CertificateWindow::NotYetValid { not_before };
        }
        if now_seconds > not_after.unix_timestamp() {
            return CertificateWindow::Expired { not_after };
        }
        let remaining_seconds = u64::try_from(not_after.unix_timestamp() - now_seconds)
            .unwrap_or_else(|_| unreachable!("valid certificate not_after >= now"));
        CertificateWindow::Active(ActiveCertificate { not_after, remaining_seconds })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveCertificates {
    pub count: std::num::NonZeroUsize,
    pub soonest: ActiveCertificate,
    pub latest_not_after: time::OffsetDateTime,
}

impl ActiveCertificates {
    fn including(group: Option<Self>, certificate: ActiveCertificate) -> Self {
        let Some(group) = group else {
            return Self {
                count: std::num::NonZeroUsize::MIN,
                soonest: certificate,
                latest_not_after: certificate.not_after,
            };
        };
        let soonest = if group.soonest.not_after <= certificate.not_after {
            group.soonest
        } else {
            certificate
        };
        let latest_not_after = group.latest_not_after.max(certificate.not_after);
        assert!(soonest.not_after <= latest_not_after);
        Self { count: count_next(group.count), soonest, latest_not_after }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpiredCertificates {
    pub count: std::num::NonZeroUsize,
    pub latest_not_after: time::OffsetDateTime,
}

impl ExpiredCertificates {
    fn including(group: Option<Self>, not_after: time::OffsetDateTime) -> Self {
        match group {
            Some(group) => Self {
                count: count_next(group.count),
                latest_not_after: group.latest_not_after.max(not_after),
            },
            None => Self { count: std::num::NonZeroUsize::MIN, latest_not_after: not_after },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotYetValidCertificates {
    pub count: std::num::NonZeroUsize,
    pub earliest_not_before: time::OffsetDateTime,
}

impl NotYetValidCertificates {
    fn including(group: Option<Self>, not_before: time::OffsetDateTime) -> Self {
        match group {
            Some(group) => Self {
                count: count_next(group.count),
                earliest_not_before: group.earliest_not_before.min(not_before),
            },
            None => Self { count: std::num::NonZeroUsize::MIN, earliest_not_before: not_before },
        }
    }
}

fn count_next(count: std::num::NonZeroUsize) -> std::num::NonZeroUsize {
    count.checked_add(1).unwrap_or_else(|| unreachable!("bundle size bounds the count"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsBundleValidity {
    Active {
        active: ActiveCertificates,
        expired: Option<ExpiredCertificates>,
        not_yet_valid: Option<NotYetValidCertificates>,
    },
    Expired(ExpiredCertificates),
    NotYetValid(NotYetValidCertificates),
    ExpiredAndNotYetValid {
        expired: ExpiredCertificates,
        not_yet_valid: NotYetValidCertificates,
    },
}

impl TlsBundleValidity {
    #[must_use]
    pub const fn remaining_seconds(&self) -> u64 {
        match self {
            Self::Active { active, .. } => active.soonest.remaining_seconds,
            Self::Expired(_) | Self::NotYetValid(_) | Self::ExpiredAndNotYetValid { .. } => 0,
        }
    }

    #[must_use]
    pub fn total(&self) -> usize {
        match self {
            Self::Active { active, expired, not_yet_valid } => {
                active.count.get()
                    + expired.map_or(0, |group| group.count.get())
                    + not_yet_valid.map_or(0, |group| group.count.get())
            },
            Self::Expired(expired) => expired.count.get(),
            Self::NotYetValid(not_yet_valid) => not_yet_valid.count.get(),
            Self::ExpiredAndNotYetValid { expired, not_yet_valid } => {
                expired.count.get() + not_yet_valid.count.get()
            },
        }
    }
}

#[must_use]
pub fn assess_certificate_validities(
    validities: &[CertificateValidity],
    now: time::OffsetDateTime,
) -> TlsBundleValidity {
    assert!(!validities.is_empty(), "a TLS bundle holds at least one certificate");
    let mut active: Option<ActiveCertificates> = None;
    let mut expired: Option<ExpiredCertificates> = None;
    let mut not_yet_valid: Option<NotYetValidCertificates> = None;

    for validity in validities {
        match validity.window_at(now) {
            CertificateWindow::NotYetValid { not_before } => {
                not_yet_valid = Some(NotYetValidCertificates::including(not_yet_valid, not_before));
            },
            CertificateWindow::Active(certificate) => {
                active = Some(ActiveCertificates::including(active, certificate));
            },
            CertificateWindow::Expired { not_after } => {
                expired = Some(ExpiredCertificates::including(expired, not_after));
            },
        }
    }

    let assessment = match (active, expired, not_yet_valid) {
        (Some(active), expired, not_yet_valid) => {
            TlsBundleValidity::Active { active, expired, not_yet_valid }
        },
        (None, Some(expired), Some(not_yet_valid)) => {
            TlsBundleValidity::ExpiredAndNotYetValid { expired, not_yet_valid }
        },
        (None, Some(expired), None) => TlsBundleValidity::Expired(expired),
        (None, None, Some(not_yet_valid)) => TlsBundleValidity::NotYetValid(not_yet_valid),
        (None, None, None) => unreachable!("each certificate is in one of the groups"),
    };
    assert_eq!(assessment.total(), validities.len());
    assessment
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
    fn parse_pem(pem: &str) -> Result<Self, TlsCertificateError> {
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
                .map_err(|_| TlsCertificateError::InvalidCertificate)?;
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

    #[cfg(feature = "testing")]
    pub fn from_pem(pem: &str) -> Result<Self, TlsCertificateError> {
        Self::parse_pem(pem)
    }

    #[must_use]
    fn certificates(&self) -> &[rustls::pki_types::CertificateDer<'static>] {
        assert!(!self.certificates.is_empty(), "a TLS bundle holds at least one certificate");
        assert_eq!(self.certificates.len(), self.validities.len());
        &self.certificates
    }

    #[cfg(feature = "testing")]
    #[must_use]
    pub fn validities(&self) -> &[CertificateValidity] {
        assert!(!self.validities.is_empty(), "a TLS bundle holds at least one certificate");
        assert_eq!(self.certificates.len(), self.validities.len());
        &self.validities
    }

    #[must_use]
    pub fn assess_validity(&self, now: time::OffsetDateTime) -> TlsBundleValidity {
        assess_certificate_validities(&self.validities, now)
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
        Self::parse_pem(pem)
    }
}

#[derive(Clone)]
pub(crate) struct TlsConfig(std::sync::Arc<rustls::ClientConfig>);

impl TlsConfig {
    pub(crate) fn build(custom_ca: Option<&TlsCertificate>, posture: TlsPosture) -> Self {
        let roots = trusted_roots(custom_ca, posture, rustls_native_certs::load_native_certs);
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap_or_else(|error| {
                unreachable!("ring provider supports default TLS versions: {error}")
            })
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![ALPN_POSTGRESQL.to_vec()];
        Self(std::sync::Arc::new(config))
    }
}

fn trusted_roots(
    custom_ca: Option<&TlsCertificate>,
    posture: TlsPosture,
    load_system: impl FnOnce() -> rustls_native_certs::CertificateResult,
) -> rustls::RootCertStore {
    match custom_ca {
        Some(bundle) => custom_roots(bundle),
        None if posture.can_negotiate_tls() => system_roots(load_system()),
        None => rustls::RootCertStore::empty(),
    }
}

fn custom_roots(bundle: &TlsCertificate) -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore::empty();
    for certificate in bundle.certificates() {
        roots.add(certificate.clone()).unwrap_or_else(|error| {
            unreachable!("validated by TlsCertificate::parse_pem: {error}")
        });
    }
    assert_eq!(roots.len(), bundle.certificates().len());
    roots
}

fn system_roots(native: rustls_native_certs::CertificateResult) -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore::empty();
    let (_, ignored) = roots.add_parsable_certificates(native.certs);
    if roots.is_empty() {
        tracing::warn!(
            errors = native.errors.len(),
            ignored,
            "no system root certificates for PostgreSQL TLS"
        );
    }
    roots
}

enum Channel {
    Raw { host: String },
    Tls,
}

#[derive(Clone, Default)]
struct LastAttempt(std::sync::Arc<std::sync::Mutex<Option<Channel>>>);

impl LastAttempt {
    fn set(&self, channel: Channel) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(channel);
    }

    fn take(&self) -> Option<Channel> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
    }
}

struct MakeRustlsConnect {
    config: std::sync::Arc<rustls::ClientConfig>,
    last_attempt: LastAttempt,
}

struct RustlsConnect {
    config: std::sync::Arc<rustls::ClientConfig>,
    domain: String,
    last_attempt: LastAttempt,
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
        tls_server_end_point_hash(peer_cert.as_ref()).map_or_else(
            tokio_postgres::tls::ChannelBinding::none,
            tokio_postgres::tls::ChannelBinding::tls_server_end_point,
        )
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
        self.last_attempt.set(Channel::Raw { host: domain.to_owned() });
        Ok(RustlsConnect {
            config: std::sync::Arc::clone(&self.config),
            domain: domain.to_owned(),
            last_attempt: self.last_attempt.clone(),
        })
    }
}

impl<S> tokio_postgres::tls::TlsConnect<S> for RustlsConnect
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    type Stream = RustlsStream<S>;
    type Error = std::io::Error;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Stream, Self::Error>> + Send>,
    >;

    fn connect(self, stream: S) -> Self::Future {
        Box::pin(async move {
            let server_name = rustls::pki_types::ServerName::try_from(self.domain)
                .map_err(std::io::Error::other)?;
            let connector = tokio_rustls::TlsConnector::from(self.config);
            let tls_stream = connector.connect(server_name, stream).await?;
            self.last_attempt.set(Channel::Tls);
            Ok(RustlsStream(tls_stream))
        })
    }
}

async fn connect_raw(
    config: &tokio_postgres::Config,
    tls: &TlsConfig,
) -> Result<
    (
        tokio_postgres::Client,
        tokio_postgres::Connection<tokio_postgres::Socket, RustlsStream<tokio_postgres::Socket>>,
        Transport,
    ),
    diesel::ConnectionError,
> {
    let last_attempt = LastAttempt::default();
    let connector = MakeRustlsConnect {
        config: std::sync::Arc::clone(&tls.0),
        last_attempt: last_attempt.clone(),
    };
    let (client, connection) =
        config.connect(connector).await.map_err(|error| connect_failure(&error))?;

    let ssl_mode = SslMode::from_postgres(config.get_ssl_mode());
    let transport = match last_attempt.take() {
        Some(Channel::Tls) => Transport::Tls,
        Some(Channel::Raw { host }) if is_tcp_target(&host, config) => {
            if ssl_mode == SslMode::Prefer {
                tracing::warn!(
                    sslmode = "prefer",
                    host,
                    "PostgreSQL server declined TLS; connected in plaintext"
                );
            }
            Transport::Plaintext
        },
        Some(Channel::Raw { .. }) => Transport::Unix,
        None => unreachable!("tokio-postgres asks for a TLS connector on every attempt"),
    };
    match ssl_mode {
        SslMode::Disable => assert_ne!(transport, Transport::Tls, "sslmode=disable"),
        SslMode::Prefer => {},
        SslMode::Require => assert_eq!(transport, Transport::Tls, "sslmode=require"),
    }
    crate::metrics::connection_opened(TlsPosture::from_config(config), transport);

    Ok((client, connection, transport))
}

pub(crate) async fn connect_postgres(
    config: &tokio_postgres::Config,
    tls: &TlsConfig,
) -> Result<(crate::Connection, Transport), diesel::ConnectionError> {
    let (client, connection, transport) = connect_raw(config, tls).await?;
    let connection = crate::Connection::try_from_client_and_connection(client, connection).await?;
    Ok((connection, transport))
}

pub(crate) async fn connect_pooled(
    config: &tokio_postgres::Config,
    tls: &TlsConfig,
) -> Result<(crate::connection::PooledConnection, Transport), diesel::ConnectionError> {
    let (client, connection, transport) = connect_raw(config, tls).await?;
    let connection =
        crate::connection::PooledConnection::from_client_and_connection(client, connection).await?;
    Ok((connection, transport))
}

fn is_tcp_target(host: &str, config: &tokio_postgres::Config) -> bool {
    !host.is_empty() || !config.get_hostaddrs().is_empty()
}

fn connect_failure(error: &tokio_postgres::Error) -> diesel::ConnectionError {
    diesel::ConnectionError::BadConnection(match std::error::Error::source(error) {
        Some(cause) => format!("{error}: {cause}"),
        None => error.to_string(),
    })
}

fn tls_server_end_point_hash(der: &[u8]) -> Option<Vec<u8>> {
    match parse_signature_algorithm_oid(der)? {
        OID_SHA256_WITH_RSA | OID_ECDSA_WITH_SHA256 => Some(sha2::Sha256::digest(der).to_vec()),
        OID_SHA384_WITH_RSA | OID_ECDSA_WITH_SHA384 => Some(sha2::Sha384::digest(der).to_vec()),
        OID_SHA512_WITH_RSA | OID_ECDSA_WITH_SHA512 => Some(sha2::Sha512::digest(der).to_vec()),
        _ => None,
    }
}

fn parse_signature_algorithm_oid(der: &[u8]) -> Option<&[u8]> {
    let (cert_tag, cert_seq, cert_trailing) = read_der_tlv(der).ok()?;
    if cert_tag != 0x30 || !cert_trailing.is_empty() {
        return None;
    }
    let (tbs_tag, _, after_tbs) = read_der_tlv(cert_seq).ok()?;
    if tbs_tag != 0x30 {
        return None;
    }
    let (sig_alg_tag, sig_alg_seq, _) = read_der_tlv(after_tbs).ok()?;
    if sig_alg_tag != 0x30 {
        return None;
    }
    let (oid_tag, oid_bytes, _) = read_der_tlv(sig_alg_seq).ok()?;
    if oid_tag != 0x06 {
        return None;
    }
    Some(oid_bytes)
}

fn read_der_tlv(input: &[u8]) -> Result<(u8, &[u8], &[u8]), CertificateValidityError> {
    let (&tag, rest) = input.split_first().ok_or(CertificateValidityError::InvalidDer)?;
    let (&first_len, rest) = rest.split_first().ok_or(CertificateValidityError::InvalidDer)?;
    let (len, rest) = if first_len & 0x80 == 0 {
        (usize::from(first_len), rest)
    } else {
        let count = usize::from(first_len & 0x7f);
        if count == 0 {
            return Err(CertificateValidityError::InvalidDer);
        }
        let (len_bytes, rest) =
            rest.split_at_checked(count).ok_or(CertificateValidityError::InvalidDer)?;
        if len_bytes[0] == 0 {
            return Err(CertificateValidityError::InvalidDer);
        }
        let mut len: usize = 0;
        for &byte in len_bytes {
            len = len
                .checked_mul(256)
                .and_then(|shifted| shifted.checked_add(usize::from(byte)))
                .ok_or(CertificateValidityError::InvalidDer)?;
        }
        if len < 0x80 {
            return Err(CertificateValidityError::InvalidDer);
        }
        (len, rest)
    };
    let (value, remaining) =
        rest.split_at_checked(len).ok_or(CertificateValidityError::InvalidDer)?;
    Ok((tag, value, remaining))
}

fn parse_two_digits(tens: u8, ones: u8) -> Result<u8, CertificateValidityError> {
    if !tens.is_ascii_digit() || !ones.is_ascii_digit() {
        return Err(CertificateValidityError::InvalidTime);
    }
    Ok((tens - b'0') * 10 + (ones - b'0'))
}

fn parse_x509_time(
    tag: u8,
    bytes: &[u8],
) -> Result<time::OffsetDateTime, CertificateValidityError> {
    let (year, rest) = match tag {
        0x17 => {
            if bytes.len() != 13 || bytes[12] != b'Z' {
                return Err(CertificateValidityError::InvalidTime);
            }
            let yy = i32::from(parse_two_digits(bytes[0], bytes[1])?);
            let year = if yy >= 50 { 1900 + yy } else { 2000 + yy };
            (year, &bytes[2..12])
        },
        0x18 => {
            if bytes.len() != 15 || bytes[14] != b'Z' {
                return Err(CertificateValidityError::InvalidTime);
            }
            let century = i32::from(parse_two_digits(bytes[0], bytes[1])?);
            let yy = i32::from(parse_two_digits(bytes[2], bytes[3])?);
            (century * 100 + yy, &bytes[4..14])
        },
        _ => return Err(CertificateValidityError::InvalidDer),
    };
    let month = parse_two_digits(rest[0], rest[1])?;
    let day = parse_two_digits(rest[2], rest[3])?;
    let hour = parse_two_digits(rest[4], rest[5])?;
    let minute = parse_two_digits(rest[6], rest[7])?;
    let second = parse_two_digits(rest[8], rest[9])?;
    let month = time::Month::try_from(month).map_err(|_| CertificateValidityError::InvalidTime)?;
    let date = time::Date::from_calendar_date(year, month, day)
        .map_err(|_| CertificateValidityError::InvalidTime)?;
    let clock = time::Time::from_hms(hour, minute, second)
        .map_err(|_| CertificateValidityError::InvalidTime)?;
    Ok(time::PrimitiveDateTime::new(date, clock).assume_utc())
}

pub fn parse_certificate_validity(
    der: &[u8],
) -> Result<CertificateValidity, CertificateValidityError> {
    let (cert_tag, cert_seq, cert_trailing) = read_der_tlv(der)?;
    if cert_tag != 0x30 || !cert_trailing.is_empty() {
        return Err(CertificateValidityError::InvalidDer);
    }
    let (tbs_tag, tbs_seq, _) = read_der_tlv(cert_seq)?;
    if tbs_tag != 0x30 {
        return Err(CertificateValidityError::InvalidDer);
    }
    let (first_tag, _, mut cursor) = read_der_tlv(tbs_seq)?;
    if first_tag == 0xa0 {
        let (serial_tag, _, after_serial) = read_der_tlv(cursor)?;
        if serial_tag != 0x02 {
            return Err(CertificateValidityError::InvalidDer);
        }
        cursor = after_serial;
    } else if first_tag != 0x02 {
        return Err(CertificateValidityError::InvalidDer);
    }
    let (sig_tag, _, after_sig) = read_der_tlv(cursor)?;
    if sig_tag != 0x30 {
        return Err(CertificateValidityError::InvalidDer);
    }
    let (issuer_tag, _, after_issuer) = read_der_tlv(after_sig)?;
    if issuer_tag != 0x30 {
        return Err(CertificateValidityError::InvalidDer);
    }
    let (validity_tag, validity_seq, _) = read_der_tlv(after_issuer)?;
    if validity_tag != 0x30 {
        return Err(CertificateValidityError::InvalidDer);
    }
    let (start_tag, start_bytes, after_start) = read_der_tlv(validity_seq)?;
    let (end_tag, end_bytes, validity_trailing) = read_der_tlv(after_start)?;
    if !validity_trailing.is_empty() {
        return Err(CertificateValidityError::InvalidDer);
    }
    let not_before = parse_x509_time(start_tag, start_bytes)?;
    let not_after = parse_x509_time(end_tag, end_bytes)?;
    if not_before > not_after {
        return Err(CertificateValidityError::InvalidTime);
    }
    Ok(CertificateValidity { not_before, not_after })
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use rustls::pki_types::pem::PemObject as _;
    use sha2::Digest as _;
    use tokio::io::AsyncReadExt as _;
    use tokio::io::AsyncWriteExt as _;
    use tracing_subscriber::layer::SubscriberExt as _;

    const CA_CERT_PEM: &str = crate::testing::TLS_CA_PEM;

    const SERVER_KEY_PEM: &str = crate::testing::TLS_SERVER_KEY_PEM;

    const SERVER_LOCALHOST_CERT_PEM: &str = crate::testing::TLS_SERVER_PEM;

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

    const FUTURE_CA_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBfzCCASWgAwIBAgIUNOpuSKIG1YxlHxg44JEDtPCQaZUwCgYIKoZIzj0EAwIw
FTETMBEGA1UEAwwKZWFybGllci1jYTAeFw0yNjEyMTkyMzQzNDFaFw00MDA4Mjcy
MzQzNDFaMBUxEzARBgNVBAMMCmVhcmxpZXItY2EwWTATBgcqhkjOPQIBBggqhkjO
PQMBBwNCAATUz3CZreSewgZEJZzjcCfDMwfvaKaEGCTZkf5lzhaYdPdL3hb6Rpqy
K62dBMsTxj1jblpGGrhV/p9xbF+G3w2eo1MwUTAdBgNVHQ4EFgQURbfQDE1HUsoU
gp8NimZRSBJYMWEwHwYDVR0jBBgwFoAURbfQDE1HUsoUgp8NimZRSBJYMWEwDwYD
VR0TAQH/BAUwAwEB/zAKBggqhkjOPQQDAgNIADBFAiBpKxCk3Lvpl3yi93wjVu3N
LCu0OeLaok7rDdDKYpUvlQIhAPX7SF+pNKTJqps9+S3BZee/TVRuiQoai3D8+41T
u7DF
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
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap();
        config.alpn_protocols = vec![b"postgresql".to_vec()];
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
            } else {
                let (read, write) = tcp.into_split();
                let read = std::io::Cursor::new(probe).chain(read);
                serve_pg_startup(tokio::io::join(read, write)).await;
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
        let unix = crate::tls::TlsPosture::Unix;
        let loopback = crate::tls::TlsPosture::Loopback;
        let remote = crate::tls::TlsPosture::Remote;
        let disable = crate::tls::SslMode::Disable;
        let prefer = crate::tls::SslMode::Prefer;
        let require = crate::tls::SslMode::Require;
        for (url, posture) in [
            ("postgres://u@%2Fvar%2Frun%2Fpostgresql/db", unix),
            ("postgres://u@localhost/db?sslmode=disable", loopback(disable)),
            ("postgres://u@LOCALHOST/db", loopback(prefer)),
            ("postgres://u@127.0.0.1/db?sslmode=require", loopback(require)),
            ("postgres://u@[::1]/db?sslmode=disable", loopback(disable)),
            ("postgres://u@db.example.com/db?sslmode=require", remote(require)),
            ("postgres://u@127.0.0.1,db.example.com/db", remote(prefer)),
            ("postgres://u@db.example.com,127.0.0.1/db", remote(prefer)),
            ("postgres://u@%2Ftmp,127.0.0.1/db", loopback(prefer)),
            ("postgres://u@/db?hostaddr=127.0.0.1&sslmode=disable", loopback(disable)),
            ("postgres://u@/db?hostaddr=192.0.2.1&sslmode=require", remote(require)),
            ("postgres://u@db.example.com/db?hostaddr=127.0.0.1", loopback(prefer)),
            ("postgres://u@localhost/db?hostaddr=192.0.2.1", remote(prefer)),
        ] {
            assert_eq!(crate::Url::parse(url).unwrap().tls_posture(), posture, "{url}");
        }

        for (posture, can_negotiate_tls) in [
            (unix, false),
            (loopback(disable), false),
            (loopback(prefer), true),
            (loopback(require), true),
            (remote(disable), false),
            (remote(prefer), true),
            (remote(require), true),
        ] {
            assert_eq!(posture.can_negotiate_tls(), can_negotiate_tls, "{posture:?}");
        }
        assert_eq!(
            [disable, prefer, require].map(crate::tls::SslMode::name),
            ["disable", "prefer", "require"]
        );
    }

    #[test]
    fn a_url_whose_every_connection_would_fail_to_negotiate_tls_is_rejected() {
        for (url, reason) in [
            ("postgres://u@%2Ftmp/db?sslmode=require", "Unix sockets"),
            ("postgres://u@%2Ftmp/db?channel_binding=require", "Unix sockets"),
            ("postgres://u@localhost/db?sslnegotiation=direct", "sslnegotiation=direct"),
        ] {
            let message = crate::Url::parse(url).unwrap_err().to_string();
            assert!(message.contains(reason), "{url}: {message}");
        }
        for url in [
            "postgres://u@%2Ftmp,localhost/db?sslmode=require",
            "postgres://u@localhost/db?sslnegotiation=direct&sslmode=require",
            "postgres://u@localhost/db?sslnegotiation=direct&sslmode=disable",
        ] {
            assert!(crate::Url::parse(url).is_ok(), "expected valid: {url}");
        }
    }

    #[test]
    fn a_hostaddr_without_a_host_is_the_name_that_tls_verifies() {
        let url = crate::Url::parse("postgres://u@/db?hostaddr=127.0.0.1,::1").unwrap();
        let hosts = ["127.0.0.1", "::1"];
        let hosts = hosts.map(|host| tokio_postgres::config::Host::Tcp(host.to_owned()));
        assert_eq!(url.config().get_hosts(), hosts);

        let url = crate::Url::parse("postgres://u@db.example.com/db?hostaddr=127.0.0.1").unwrap();
        let hosts = [tokio_postgres::config::Host::Tcp("db.example.com".to_owned())];
        assert_eq!(url.config().get_hosts(), hosts);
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

        let forward: crate::tls::TlsCertificate =
            encode_b64(&format!("{CA_CERT_PEM}\n{SERVER_EXPIRED_CERT_PEM}")).parse().unwrap();
        assert_eq!(forward.certificates().len(), 2);
        assert_eq!(forward.validities().len(), 2);
        assert_eq!(forward.validities()[0].not_before.year(), 2020);
        assert_eq!(forward.validities()[0].not_after.year(), 2049);
        assert_eq!(forward.validities()[1].not_before.year(), 2020);
        assert_eq!(forward.validities()[1].not_after.year(), 2021);

        let reversed: crate::tls::TlsCertificate =
            encode_b64(&format!("{SERVER_EXPIRED_CERT_PEM}\n{CA_CERT_PEM}")).parse().unwrap();
        assert_eq!(reversed.certificates().len(), 2);
        assert_eq!(reversed.validities().len(), 2);
        assert_eq!(reversed.validities()[0].not_before.year(), 2020);
        assert_eq!(reversed.validities()[0].not_after.year(), 2021);
        assert_eq!(reversed.validities()[1].not_before.year(), 2020);
        assert_eq!(reversed.validities()[1].not_after.year(), 2049);

        let disjoint_forward: crate::tls::TlsCertificate =
            encode_b64(&format!("{SERVER_EXPIRED_CERT_PEM}\n{FUTURE_CA_CERT_PEM}"))
                .parse()
                .unwrap();
        let disjoint_reversed: crate::tls::TlsCertificate =
            encode_b64(&format!("{FUTURE_CA_CERT_PEM}\n{SERVER_EXPIRED_CERT_PEM}"))
                .parse()
                .unwrap();
        for validity in disjoint_forward.validities().iter().chain(disjoint_reversed.validities()) {
            assert!(validity.not_before <= validity.not_after);
        }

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

    #[test]
    fn tls_certificate_assesses_single_and_multi_cert_bundles_independently_of_order() {
        let ca: crate::tls::TlsCertificate = encode_b64(CA_CERT_PEM).parse().unwrap();
        let expired: crate::tls::TlsCertificate =
            encode_b64(SERVER_EXPIRED_CERT_PEM).parse().unwrap();
        let future: crate::tls::TlsCertificate = encode_b64(FUTURE_CA_CERT_PEM).parse().unwrap();
        let ca_validity = ca.validities()[0];
        let expired_validity = expired.validities()[0];
        let future_validity = future.validities()[0];

        let count = |count: usize| std::num::NonZeroUsize::new(count).unwrap();
        let active_at = |validity: crate::tls::CertificateValidity, now: time::OffsetDateTime| {
            crate::tls::ActiveCertificate {
                not_after: validity.not_after,
                remaining_seconds: u64::try_from((validity.not_after - now).whole_seconds())
                    .unwrap(),
            }
        };
        let one_active = |validity: crate::tls::CertificateValidity, now: time::OffsetDateTime| {
            crate::tls::ActiveCertificates {
                count: count(1),
                soonest: active_at(validity, now),
                latest_not_after: validity.not_after,
            }
        };
        let expired_group = |total: usize, latest: crate::tls::CertificateValidity| {
            crate::tls::ExpiredCertificates {
                count: count(total),
                latest_not_after: latest.not_after,
            }
        };
        let future_group = |total: usize, earliest: crate::tls::CertificateValidity| {
            crate::tls::NotYetValidCertificates {
                count: count(total),
                earliest_not_before: earliest.not_before,
            }
        };
        let second = time::Duration::seconds(1);

        let at_start = ca.assess_validity(ca_validity.not_before);
        let at_start_active = one_active(ca_validity, ca_validity.not_before);
        assert_eq!(
            at_start,
            crate::tls::TlsBundleValidity::Active {
                active: at_start_active,
                expired: None,
                not_yet_valid: None,
            },
        );
        assert!(!at_start_active.soonest.expires_soon());
        assert_eq!(at_start.remaining_seconds(), at_start_active.soonest.remaining_seconds);
        assert_eq!(at_start.total(), 1);

        let warning_window = time::Duration::seconds(
            i64::try_from(crate::tls::TLS_CERTIFICATE_EXPIRY_WARNING_SECONDS).unwrap(),
        );
        let soon = active_at(ca_validity, ca_validity.not_after - warning_window);
        assert!(soon.expires_soon());
        assert_eq!(soon.remaining_days(), 30);
        assert!(
            !active_at(ca_validity, ca_validity.not_after - warning_window - second).expires_soon()
        );

        let under_one_day =
            active_at(ca_validity, ca_validity.not_after - time::Duration::days(1) + second);
        assert_eq!(under_one_day.remaining_days(), 0);

        let at_expiry = ca.assess_validity(ca_validity.not_after);
        assert_eq!(
            at_expiry,
            crate::tls::TlsBundleValidity::Active {
                active: one_active(ca_validity, ca_validity.not_after),
                expired: None,
                not_yet_valid: None,
            },
        );
        assert_eq!(at_expiry.remaining_seconds(), 0);

        let single_expired = ca.assess_validity(ca_validity.not_after + second);
        assert_eq!(
            single_expired,
            crate::tls::TlsBundleValidity::Expired(expired_group(1, ca_validity)),
        );
        assert_eq!(single_expired.remaining_seconds(), 0);

        let single_future = ca.assess_validity(ca_validity.not_before - second);
        assert_eq!(
            single_future,
            crate::tls::TlsBundleValidity::NotYetValid(future_group(1, ca_validity)),
        );
        assert_eq!(single_future.remaining_seconds(), 0);

        let assess_both = |pems: [&str; 3], now: time::OffsetDateTime| {
            let [first, middle, last] = pems;
            let forward: crate::tls::TlsCertificate =
                encode_b64(&format!("{first}{middle}{last}")).parse().unwrap();
            let rotated: crate::tls::TlsCertificate =
                encode_b64(&format!("{last}{first}{middle}")).parse().unwrap();
            let reversed: crate::tls::TlsCertificate =
                encode_b64(&format!("{last}{middle}{first}")).parse().unwrap();
            let assessment = forward.assess_validity(now);
            assert_eq!(assessment, rotated.assess_validity(now));
            assert_eq!(assessment, reversed.assess_validity(now));
            assert_eq!(assessment.total(), forward.certificates().len());
            assessment
        };
        let pair = [SERVER_EXPIRED_CERT_PEM, FUTURE_CA_CERT_PEM, ""];
        let triple = [SERVER_EXPIRED_CERT_PEM, FUTURE_CA_CERT_PEM, CA_CERT_PEM];

        let early_now = expired_validity.not_before + time::Duration::days(10);
        assert_eq!(
            assess_both(pair, early_now),
            crate::tls::TlsBundleValidity::Active {
                active: one_active(expired_validity, early_now),
                expired: None,
                not_yet_valid: Some(future_group(1, future_validity)),
            },
        );

        let gap_now = expired_validity.not_after + time::Duration::days(1);
        let gapped = assess_both(pair, gap_now);
        assert_eq!(
            gapped,
            crate::tls::TlsBundleValidity::ExpiredAndNotYetValid {
                expired: expired_group(1, expired_validity),
                not_yet_valid: future_group(1, future_validity),
            },
        );
        assert_eq!(gapped.remaining_seconds(), 0);
        assert_eq!(
            assess_both(triple, gap_now),
            crate::tls::TlsBundleValidity::Active {
                active: one_active(ca_validity, gap_now),
                expired: Some(expired_group(1, expired_validity)),
                not_yet_valid: Some(future_group(1, future_validity)),
            },
        );

        let late_now = future_validity.not_before + time::Duration::days(1);
        assert_eq!(
            assess_both(pair, late_now),
            crate::tls::TlsBundleValidity::Active {
                active: one_active(future_validity, late_now),
                expired: Some(expired_group(1, expired_validity)),
                not_yet_valid: None,
            },
        );
        assert_eq!(
            assess_both(triple, late_now),
            crate::tls::TlsBundleValidity::Active {
                active: crate::tls::ActiveCertificates {
                    count: count(2),
                    soonest: active_at(future_validity, late_now),
                    latest_not_after: ca_validity.not_after,
                },
                expired: Some(expired_group(1, expired_validity)),
                not_yet_valid: None,
            },
        );

        let all_expired = assess_both(triple, ca_validity.not_after + second);
        assert_eq!(
            all_expired,
            crate::tls::TlsBundleValidity::Expired(expired_group(3, ca_validity)),
        );
        assert_eq!(all_expired.remaining_seconds(), 0);

        let all_future = assess_both(triple, ca_validity.not_before - second);
        assert_eq!(
            all_future,
            crate::tls::TlsBundleValidity::NotYetValid(future_group(3, ca_validity)),
        );
        assert_eq!(all_future.remaining_seconds(), 0);
    }

    #[test]
    #[should_panic = "a TLS bundle holds at least one certificate"]
    fn no_validities_are_no_bundle_to_assess() {
        let _assessment =
            crate::tls::assess_certificate_validities(&[], time::OffsetDateTime::UNIX_EPOCH);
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
    fn channel_binding_hashes_with_the_signature_hash_and_is_absent_when_unknown() {
        let cert =
            rustls::pki_types::CertificateDer::from_pem_slice(SERVER_LOCALHOST_CERT_PEM.as_bytes())
                .unwrap();
        let expected = sha2::Sha256::digest(cert.as_ref()).to_vec();
        assert_eq!(crate::tls::tls_server_end_point_hash(cert.as_ref()), Some(expected));

        let rsa_sha256 = synthetic_cert_with_oid(crate::tls::OID_SHA256_WITH_RSA);
        assert_eq!(
            crate::tls::tls_server_end_point_hash(&rsa_sha256),
            Some(sha2::Sha256::digest(&rsa_sha256).to_vec()),
        );

        let ed25519 = synthetic_cert_with_oid(&[0x2b, 0x65, 0x70]);
        assert_eq!(crate::tls::tls_server_end_point_hash(&ed25519), None);
        assert_eq!(crate::tls::tls_server_end_point_hash(&[]), None);

        for oid in [crate::tls::OID_SHA384_WITH_RSA, crate::tls::OID_ECDSA_WITH_SHA384] {
            let der = synthetic_cert_with_oid(oid);
            assert_eq!(crate::tls::parse_signature_algorithm_oid(&der), Some(oid));
            assert_eq!(
                crate::tls::tls_server_end_point_hash(&der),
                Some(sha2::Sha384::digest(&der).to_vec()),
            );
        }

        for oid in [crate::tls::OID_SHA512_WITH_RSA, crate::tls::OID_ECDSA_WITH_SHA512] {
            let der = synthetic_cert_with_oid(oid);
            assert_eq!(crate::tls::parse_signature_algorithm_oid(&der), Some(oid));
            assert_eq!(
                crate::tls::tls_server_end_point_hash(&der),
                Some(sha2::Sha512::digest(&der).to_vec()),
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
    fn tcp_target_accounts_for_configured_host_address() {
        let unix_cfg = crate::Url::parse("postgres://u@%2Ftmp/db").unwrap().config();
        assert!(!crate::tls::is_tcp_target("", &unix_cfg));
        assert!(crate::tls::is_tcp_target("localhost", &unix_cfg));
        let hostaddr_cfg =
            crate::Url::parse("postgres://u@%2Ftmp/db?hostaddr=127.0.0.1").unwrap().config();
        assert!(crate::tls::is_tcp_target("", &hostaddr_cfg));
    }

    #[test]
    fn der_lengths_must_be_canonical_and_fit_in_memory() {
        let exact_128 = der_tlv(0x04, &[0xaa; 128]);
        assert_eq!(
            crate::tls::read_der_tlv(&exact_128),
            Ok((0x04, [0xaa; 128].as_slice(), [].as_slice())),
        );
        let mut non_canonical_127 = vec![0x04, 0x81, 0x7f];
        non_canonical_127.extend_from_slice(&[0xaa; 127]);
        assert_eq!(
            crate::tls::read_der_tlv(&non_canonical_127),
            Err(crate::tls::CertificateValidityError::InvalidDer),
        );
        assert_eq!(
            crate::tls::read_der_tlv(&[0x04, 0x80]),
            Err(crate::tls::CertificateValidityError::InvalidDer),
        );
        let mut leading_zero = vec![0x04, 0x82, 0x00, 0x80];
        leading_zero.extend_from_slice(&[0xaa; 128]);
        assert_eq!(
            crate::tls::read_der_tlv(&leading_zero),
            Err(crate::tls::CertificateValidityError::InvalidDer),
        );
        let mut overflow = vec![0x04, 0x89, 1];
        overflow.extend([0; 7]);
        overflow.push(128);
        overflow.extend([0; 128]);
        assert_eq!(
            crate::tls::read_der_tlv(&overflow),
            Err(crate::tls::CertificateValidityError::InvalidDer),
        );
    }

    #[test]
    fn x509_time_checks_digits_year_cutoff_and_encoding() {
        assert_eq!(
            crate::tls::parse_two_digits(b'1', b'a'),
            Err(crate::tls::CertificateValidityError::InvalidTime),
        );
        assert_eq!(
            crate::tls::parse_two_digits(b'a', b'1'),
            Err(crate::tls::CertificateValidityError::InvalidTime),
        );
        assert_eq!(crate::tls::parse_two_digits(b'4', b'2'), Ok(42));

        let utc_1950 = crate::tls::parse_x509_time(0x17, b"500101000000Z").unwrap();
        assert_eq!(utc_1950.year(), 1950);
        let utc_1999 = crate::tls::parse_x509_time(0x17, b"991231235959Z").unwrap();
        assert_eq!(utc_1999.year(), 1999);
        let utc_2049 = crate::tls::parse_x509_time(0x17, b"491231235959Z").unwrap();
        assert_eq!(utc_2049.year(), 2049);
        assert_eq!(
            crate::tls::parse_x509_time(0x17, b"20010100000Z"),
            Err(crate::tls::CertificateValidityError::InvalidTime),
        );
        assert_eq!(
            crate::tls::parse_x509_time(0x17, b"2001010000000Z"),
            Err(crate::tls::CertificateValidityError::InvalidTime),
        );
        assert_eq!(
            crate::tls::parse_x509_time(0x17, b"200101000000X"),
            Err(crate::tls::CertificateValidityError::InvalidTime),
        );

        let gen_2050 = crate::tls::parse_x509_time(0x18, b"20500102030405Z").unwrap();
        assert_eq!(gen_2050.year(), 2050);
        assert_eq!(gen_2050.month(), time::Month::January);
        assert_eq!(gen_2050.day(), 2);
        assert_eq!(gen_2050.hour(), 3);
        assert_eq!(gen_2050.minute(), 4);
        assert_eq!(gen_2050.second(), 5);
        assert_eq!(
            crate::tls::parse_x509_time(0x18, b"2050061512345Z"),
            Err(crate::tls::CertificateValidityError::InvalidTime),
        );
        assert_eq!(
            crate::tls::parse_x509_time(0x18, b"205006151234560Z"),
            Err(crate::tls::CertificateValidityError::InvalidTime),
        );
        assert_eq!(
            crate::tls::parse_x509_time(0x18, b"20500615123456X"),
            Err(crate::tls::CertificateValidityError::InvalidTime),
        );
        assert_eq!(
            crate::tls::parse_x509_time(0x19, b"20500615123456Z"),
            Err(crate::tls::CertificateValidityError::InvalidDer),
        );
    }

    #[test]
    fn certificate_validity_distinguishes_invalid_der_from_inverted_dates() {
        let build_validity_cert = |include_version: bool, start: (u8, &[u8]), end: (u8, &[u8])| {
            let mut tbs = Vec::new();
            if include_version {
                tbs.extend_from_slice(&der_tlv(0xa0, &der_tlv(0x02, &[0x02])));
            }
            tbs.extend_from_slice(&der_tlv(0x02, &[0x01]));
            tbs.extend_from_slice(&der_tlv(0x30, &[]));
            tbs.extend_from_slice(&der_tlv(0x30, &[]));
            let validity =
                der_tlv(0x30, &[der_tlv(start.0, start.1), der_tlv(end.0, end.1)].concat());
            tbs.extend_from_slice(&validity);
            der_tlv(0x30, &der_tlv(0x30, &tbs))
        };
        let v1_equal =
            build_validity_cert(false, (0x17, b"250101000000Z"), (0x18, b"20250101000000Z"));
        let parsed_v1 = crate::tls::parse_certificate_validity(&v1_equal).unwrap();
        assert_eq!(parsed_v1.not_before, parsed_v1.not_after);
        let mut with_trailing = v1_equal.clone();
        with_trailing.push(0x00);
        assert_eq!(
            crate::tls::parse_certificate_validity(&with_trailing),
            Err(crate::tls::CertificateValidityError::InvalidDer),
        );
        let mut wrong_outer_tag = v1_equal;
        wrong_outer_tag[0] = 0x31;
        assert_eq!(
            crate::tls::parse_certificate_validity(&wrong_outer_tag),
            Err(crate::tls::CertificateValidityError::InvalidDer),
        );
        let inverted_dates =
            build_validity_cert(true, (0x17, b"260101000000Z"), (0x17, b"250101000000Z"));
        assert_eq!(
            crate::tls::parse_certificate_validity(&inverted_dates),
            Err(crate::tls::CertificateValidityError::InvalidTime),
        );
        let bad_v1_first_field = der_tlv(0x30, &der_tlv(0x30, &der_tlv(0x05, &[])));
        assert_eq!(
            crate::tls::parse_certificate_validity(&bad_v1_first_field),
            Err(crate::tls::CertificateValidityError::InvalidDer),
        );
        assert_eq!(
            crate::tls::CertificateValidityError::InvalidDer.to_string(),
            "certificate DER does not contain a valid X.509 Validity",
        );
        assert_eq!(
            crate::tls::CertificateValidityError::InvalidTime.to_string(),
            "certificate X.509 Validity contains an invalid timestamp",
        );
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

    async fn connect_error(url: &crate::Url) -> String {
        match crate::tls::connect_postgres(&url.config(), &url.tls_config()).await {
            Ok(_) => panic!("connected"),
            Err(error) => error.to_string(),
        }
    }

    #[tokio::test]
    async fn direct_tls_negotiates_the_postgresql_protocol() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let stream = tls_acceptor(SERVER_LOCALHOST_CERT_PEM).accept(tcp).await.unwrap();
            let protocol = stream.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);
            serve_pg_startup(stream).await;
            protocol
        });
        let url = crate::Url::parse(&format!(
            "postgres://postgres@/serialmint?hostaddr=127.0.0.1&port={port}\
             &sslmode=require&sslnegotiation=direct"
        ))
        .unwrap()
        .with_tls_certificate(encode_b64(CA_CERT_PEM).parse().unwrap());
        match crate::tls::connect_postgres(&url.config(), &url.tls_config()).await {
            Ok(connection) => drop(connection),
            Err(error) => panic!("{error}"),
        }
        let protocol = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;
        assert_eq!(protocol.unwrap().unwrap().as_deref(), Some(b"postgresql".as_slice()));
    }

    #[tokio::test]
    async fn tls_rejects_untrusted_ca_wrong_hostname_expired_cert_and_plaintext_server() {
        let ca: crate::tls::TlsCertificate = encode_b64(CA_CERT_PEM).parse().unwrap();

        let (port, server) = spawn_mock_pg(Some(tls_acceptor(SERVER_LOCALHOST_CERT_PEM))).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap();
        let untrusted = connect_error(&url).await;
        assert!(untrusted.contains("invalid peer certificate: UnknownIssuer"), "{untrusted}");
        let _ = server.await;

        let (port, server) = spawn_mock_pg(Some(tls_acceptor(SERVER_WRONGHOST_CERT_PEM))).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap()
        .with_tls_certificate(ca.clone());
        let wrong_host = connect_error(&url).await;
        assert!(wrong_host.contains("not valid for name \"localhost\""), "{wrong_host}");
        let _ = server.await;

        let (port, server) = spawn_mock_pg(Some(tls_acceptor(SERVER_EXPIRED_CERT_PEM))).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap()
        .with_tls_certificate(ca.clone());
        let expired = connect_error(&url).await;
        assert!(expired.contains("certificate expired"), "{expired}");
        let _ = server.await;

        let (port, server) = spawn_mock_pg(None).await;
        let url = crate::Url::parse(&format!(
            "postgres://postgres@localhost:{port}/serialmint?sslmode=require"
        ))
        .unwrap()
        .with_tls_certificate(ca);
        let plaintext = connect_error(&url).await;
        assert!(plaintext.contains("server does not support TLS"), "{plaintext}");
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

    fn connections_opened(
        exporter: &opentelemetry_sdk::metrics::InMemoryMetricExporter,
    ) -> Vec<(String, u64)> {
        let finished = exporter.get_finished_metrics().unwrap();
        let Some(last) = finished.last() else {
            return Vec::new();
        };
        let mut counted = Vec::new();
        for scope in last.scope_metrics() {
            assert_eq!(scope.scope().name(), "database");
            for metric in scope.metrics() {
                assert_eq!(metric.name(), crate::metrics::CONNECTIONS_OPENED_METRIC);
                assert_eq!(metric.unit(), "{connection}");
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                    opentelemetry_sdk::metrics::data::MetricData::Sum(sum),
                ) = metric.data()
                else {
                    panic!("{:?}", metric.data());
                };
                assert!(sum.is_monotonic());
                for point in sum.data_points() {
                    let mut labels: Vec<String> = point
                        .attributes()
                        .map(|label| format!("{}={}", label.key, label.value))
                        .collect();
                    labels.sort_unstable();
                    counted.push((labels.join(" "), point.value()));
                }
            }
        }
        counted.sort_unstable();
        counted
    }

    #[tokio::test]
    async fn each_tcp_connection_is_counted_by_target_sslmode_and_transport() {
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let meters = opentelemetry_sdk::metrics::SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        opentelemetry::global::set_meter_provider(meters.clone());
        let ca = crate::tls::TlsCertificate::from_pem(CA_CERT_PEM).unwrap();
        let connect = async |options: &str, offers_tls: bool| {
            let acceptor = offers_tls.then(|| tls_acceptor(SERVER_LOCALHOST_CERT_PEM));
            let (port, server) = spawn_mock_pg(acceptor).await;
            let url = format!("postgres://postgres@localhost:{port}/serialmint?{options}");
            let url = crate::Url::parse(&url).unwrap().with_tls_certificate(ca.clone());
            let connected = crate::tls::connect_postgres(&url.config(), &url.tls_config()).await;
            let transport = connected.map(|(_, transport)| transport);
            tokio::time::timeout(std::time::Duration::from_secs(5), server).await.unwrap().unwrap();
            transport
        };

        let refused = connect("hostaddr=0.0.0.0&sslmode=require", false).await;
        assert!(refused.is_err(), "{refused:?}");
        let test_database = crate::testing::test_database().await;
        let url = test_database.database_url();
        let (connection, transport) =
            crate::tls::connect_postgres(&url.config(), &url.tls_config()).await.unwrap();
        drop(connection);
        assert_eq!(transport, crate::tls::Transport::Unix);
        meters.force_flush().unwrap();
        assert_eq!(connections_opened(&exporter), []);

        let (plaintext, tls) = (crate::tls::Transport::Plaintext, crate::tls::Transport::Tls);
        for (options, offers_tls, transport) in [
            ("hostaddr=0.0.0.0&sslmode=prefer", false, plaintext),
            ("hostaddr=0.0.0.0&sslmode=prefer", false, plaintext),
            ("hostaddr=0.0.0.0&sslmode=prefer", true, tls),
            ("hostaddr=0.0.0.0&sslmode=disable", true, plaintext),
            ("hostaddr=0.0.0.0&sslmode=require", true, tls),
            ("sslmode=prefer", false, plaintext),
            ("sslmode=disable", false, plaintext),
        ] {
            assert_eq!(connect(options, offers_tls).await.unwrap(), transport, "{options}");
        }
        meters.force_flush().unwrap();
        let labels = |target: &str, sslmode: &str, transport: &str| {
            format!(
                "connection.sslmode={sslmode} connection.target={target} \
                 connection.transport={transport}"
            )
        };
        assert_eq!(
            connections_opened(&exporter),
            [
                (labels("loopback", "disable", "plaintext"), 1),
                (labels("remote", "disable", "plaintext"), 1),
                (labels("loopback", "prefer", "plaintext"), 1),
                (labels("remote", "prefer", "plaintext"), 2),
                (labels("remote", "prefer", "tls"), 1),
                (labels("remote", "require", "tls"), 1),
            ],
        );
    }

    #[test]
    fn system_roots_are_loaded_only_where_tls_can_use_them() {
        let custom = crate::tls::TlsCertificate::from_pem(CA_CERT_PEM).unwrap();
        let prefer = crate::tls::TlsPosture::Remote(crate::tls::SslMode::Prefer);
        let unix = crate::tls::TlsPosture::Unix;
        for (custom_ca, posture, loads, roots) in
            [(None, prefer, true, 2), (None, unix, false, 0), (Some(&custom), prefer, false, 1)]
        {
            let mut loaded = false;
            let trusted = crate::tls::trusted_roots(custom_ca, posture, || {
                loaded = true;
                let mut native = rustls_native_certs::CertificateResult::default();
                native.certs = [CA_CERT_PEM, SERVER_LOCALHOST_CERT_PEM]
                    .map(|pem| {
                        rustls::pki_types::CertificateDer::from_pem_slice(pem.as_bytes()).unwrap()
                    })
                    .to_vec();
                native
            });
            assert_eq!(loaded, loads, "{posture:?}");
            assert_eq!(trusted.len(), roots, "{posture:?}");
        }
    }

    #[test]
    fn system_roots_warn_only_when_there_are_none() {
        let warnings = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let subscriber =
            tracing_subscriber::registry().with(WarnCapture(std::sync::Arc::clone(&warnings)));
        let _guard = tracing::subscriber::set_default(subscriber);

        let mut native = rustls_native_certs::CertificateResult::default();
        native.certs.push(
            rustls::pki_types::CertificateDer::from_pem_slice(CA_CERT_PEM.as_bytes()).unwrap(),
        );
        assert_eq!(crate::tls::system_roots(native).len(), 1);
        assert_eq!(warnings.load(std::sync::atomic::Ordering::SeqCst), 0);

        let none = rustls_native_certs::CertificateResult::default();
        assert!(crate::tls::system_roots(none).is_empty());
        assert_eq!(warnings.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
