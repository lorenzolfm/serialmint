use base64::Engine as _;
use rustls::pki_types::pem::PemObject as _;

pub use database_runtime::{
    ActiveCertificate, CertificateValidity, CertificateValidityError, TlsBundleValidity,
};

const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

const HTTP2_KEEP_ALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

const HTTP2_KEEP_ALIVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const TCP_KEEPALIVE: std::time::Duration = std::time::Duration::from_secs(30);

pub const CONNECTION_SILENCE_MAX: std::time::Duration =
    match HTTP2_KEEP_ALIVE_INTERVAL.checked_add(HTTP2_KEEP_ALIVE_TIMEOUT) {
        Some(total) => total,
        None => panic!("connection silence timeout overflowed"),
    };

const LND_CLIENT_PING_MIN_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

pub const UNARY_RPC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

pub const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

const STREAM_OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

const SILENCE_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1500);

const SILENCE_CHECK_REVERSE_BUDGET: std::time::Duration = std::time::Duration::from_millis(750);

pub const STREAM_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(150);

const STREAM_TOTAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

const MPP_CONFIRM_TIMEOUT_MAX: std::time::Duration = std::time::Duration::from_secs(1);

const MPP_CONFIRM_TIMEOUT_DIVISOR: u32 = 4;

const STREAM_MESSAGES_MAX: usize = 1000;

const TIP_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

const TIP_DRAIN_MESSAGES_MAX: usize = 100_000;

const LND_PAYMENT_TIMEOUT_SECONDS: i32 = 60;

const LIST_PAGE_SIZE: u64 = 100;

const LIST_PAGE_SIZE_USIZE: usize = 100;

const LIST_PAGES_MAX: usize = 100;

const LIST_PAGES_PER_DIRECTION_MAX: usize = LIST_PAGES_MAX / 2;

const LIST_SCAN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

const LIST_SCAN_REVERSE_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone, Copy)]
struct InvoiceScanBudget {
    total_timeout: std::time::Duration,
    reverse_budget: std::time::Duration,
}

impl InvoiceScanBudget {
    const fn new(total_timeout: std::time::Duration, reverse_budget: std::time::Duration) -> Self {
        assert!(!reverse_budget.is_zero(), "reverse scan budget must be positive");
        assert!(
            reverse_budget.as_nanos() < total_timeout.as_nanos(),
            "reverse scan budget must be under total timeout"
        );
        Self { total_timeout, reverse_budget }
    }
}

const LIST_SCAN_BUDGET: InvoiceScanBudget =
    InvoiceScanBudget::new(LIST_SCAN_TIMEOUT, LIST_SCAN_REVERSE_BUDGET);

const SILENCE_CHECK_BUDGET: InvoiceScanBudget =
    InvoiceScanBudget::new(SILENCE_CHECK_TIMEOUT, SILENCE_CHECK_REVERSE_BUDGET);

pub const SETTLED_SYNC_TIMEOUT_MAX: std::time::Duration =
    match LIST_SCAN_TIMEOUT.checked_add(STREAM_OPEN_TIMEOUT) {
        Some(partial) => match partial.checked_add(STREAM_TOTAL_TIMEOUT) {
            Some(total) => total,
            None => panic!("settled sync timeout overflowed"),
        },
        None => panic!("settled sync timeout overflowed"),
    };

pub const SUBSCRIBE_OPEN_TIMEOUT_MAX: std::time::Duration =
    match LIST_SCAN_TIMEOUT.checked_add(STREAM_OPEN_TIMEOUT) {
        Some(partial) => match partial.checked_add(STREAM_OPEN_TIMEOUT) {
            Some(opened) => match opened.checked_add(SILENCE_CHECK_TIMEOUT) {
                Some(total) => total,
                None => panic!("subscribe open timeout overflowed"),
            },
            None => panic!("subscribe open timeout overflowed"),
        },
        None => panic!("subscribe open timeout overflowed"),
    };

pub const TRACK_PAYMENT_TIMEOUT_MAX: std::time::Duration =
    match STREAM_OPEN_TIMEOUT.checked_add(STREAM_TOTAL_TIMEOUT) {
        Some(total) => total,
        None => panic!("track payment timeout overflowed"),
    };

const TLS_CERTIFICATE_BYTES_MAX: usize = 32 * 1024;

const TLS_CERTIFICATE_BASE64_BYTES_MAX: usize = TLS_CERTIFICATE_BYTES_MAX.div_ceil(3) * 4;

const TLS_CERTIFICATES_MAX: usize = 2;

pub const TLS_CERTIFICATE_EXPIRY_WARNING_WINDOW: time::Duration =
    time::Duration::seconds(database_runtime::TLS_CERTIFICATE_EXPIRY_WARNING_SECONDS.cast_signed());

const MACAROON_HEX_MAX: usize = 8192;

const NODE_CHAINS_MAX: usize = 16;

const _: () = assert!(NODE_CHAINS_MAX >= 1);

const _: () = assert!(!UNARY_RPC_TIMEOUT.is_zero());
const _: () = assert!(features::mint::QUOTE_LIFE_MIN.as_secs() > UNARY_RPC_TIMEOUT.as_secs());
const _: () = assert!(!PROBE_TIMEOUT.is_zero());
const _: () =
    assert!(PROBE_TIMEOUT.as_nanos() == CONNECT_TIMEOUT.as_nanos() + UNARY_RPC_TIMEOUT.as_nanos());
const _: () = assert!(!TRACK_PAYMENT_TIMEOUT_MAX.is_zero());
const _: () = assert!(!MPP_CONFIRM_TIMEOUT_MAX.is_zero());
const _: () = assert!(MPP_CONFIRM_TIMEOUT_DIVISOR >= 2);
const _: () = assert!(MPP_CONFIRM_TIMEOUT_MAX.as_nanos() <= TRACK_PAYMENT_TIMEOUT_MAX.as_nanos());
const _: () = assert!(!STREAM_IDLE_TIMEOUT.is_zero());
const _: () = assert!(STREAM_IDLE_TIMEOUT.as_nanos() < STREAM_TOTAL_TIMEOUT.as_nanos());
const _: () = assert!(STREAM_IDLE_TIMEOUT.as_nanos() < TIP_DRAIN_TIMEOUT.as_nanos());
const _: () = assert!(TIP_DRAIN_MESSAGES_MAX >= STREAM_MESSAGES_MAX);
const _: () = assert!(!SILENCE_CHECK_TIMEOUT.is_zero());
const _: () = assert!(!SILENCE_CHECK_REVERSE_BUDGET.is_zero());
const _: () = assert!(SILENCE_CHECK_REVERSE_BUDGET.as_nanos() < SILENCE_CHECK_TIMEOUT.as_nanos());
const _: () = assert!(SILENCE_CHECK_TIMEOUT.as_nanos() <= STREAM_TOTAL_TIMEOUT.as_nanos());
const _: () = assert!(LIST_PAGE_SIZE == 100);
const _: () = assert!(LIST_PAGE_SIZE_USIZE == 100);
const _: () = assert!(LIST_PAGES_PER_DIRECTION_MAX >= 1);
const _: () = assert!(LIST_PAGES_PER_DIRECTION_MAX * 2 == LIST_PAGES_MAX);
const _: () = assert!(LIST_SCAN_REVERSE_BUDGET.as_nanos() < LIST_SCAN_TIMEOUT.as_nanos());
const _: () = assert!(TLS_CERTIFICATE_BYTES_MAX == 32_768);
const _: () = assert!(TLS_CERTIFICATE_BASE64_BYTES_MAX == 43_692);
const _: () = assert!(TLS_CERTIFICATES_MAX == 2);
const _: () = assert!(TLS_CERTIFICATE_EXPIRY_WARNING_WINDOW.whole_seconds() == 2_592_000);
const _: () = assert!(HTTP2_KEEP_ALIVE_INTERVAL.as_nanos() >= LND_CLIENT_PING_MIN_WAIT.as_nanos());
const _: () = assert!(!HTTP2_KEEP_ALIVE_TIMEOUT.is_zero());
const _: () = assert!(HTTP2_KEEP_ALIVE_TIMEOUT.as_nanos() < HTTP2_KEEP_ALIVE_INTERVAL.as_nanos());
const _: () = assert!(!TCP_KEEPALIVE.is_zero());

#[expect(
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    clippy::as_conversions,
    clippy::pedantic,
    dead_code,
    reason = "generated protobuf client and server for LND lnrpc"
)]
mod lnrpc {
    tonic::include_proto!("lnrpc");
}

#[expect(
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    clippy::as_conversions,
    clippy::pedantic,
    dead_code,
    reason = "generated protobuf client and server for LND routerrpc"
)]
mod routerrpc {
    tonic::include_proto!("routerrpc");
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LightningError {
    InvalidConfiguration(String),
    Rpc(String),
    InvalidResponse(String),
}

impl std::fmt::Display for LightningError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfiguration(message) => {
                write!(formatter, "invalid LND configuration: {message}")
            },
            Self::Rpc(message) => write!(formatter, "LND RPC error: {message}"),
            Self::InvalidResponse(message) => write!(formatter, "invalid LND response: {message}"),
        }
    }
}

impl std::error::Error for LightningError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LndEndpointError {
    InvalidUri,
    SchemeNotHttps,
    MissingHost,
    ContainsCredentials,
    ContainsPath,
    ContainsQuery,
}

impl std::fmt::Display for LndEndpointError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUri => formatter.write_str("is not a valid URI"),
            Self::SchemeNotHttps => formatter.write_str("scheme must be https"),
            Self::MissingHost => formatter.write_str("is missing a host"),
            Self::ContainsCredentials => {
                formatter.write_str("must not contain embedded credentials")
            },
            Self::ContainsPath => formatter.write_str("must not contain a path"),
            Self::ContainsQuery => formatter.write_str("must not contain a query string"),
        }
    }
}

impl std::error::Error for LndEndpointError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LndEndpoint(tonic::transport::Uri);

impl LndEndpoint {
    #[must_use]
    pub const fn uri(&self) -> &tonic::transport::Uri {
        &self.0
    }
}

impl std::str::FromStr for LndEndpoint {
    type Err = LndEndpointError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let uri: tonic::transport::Uri = raw.parse().map_err(|_| LndEndpointError::InvalidUri)?;
        if uri.scheme_str() != Some("https") {
            return Err(LndEndpointError::SchemeNotHttps);
        }
        let Some(authority) = uri.authority() else {
            return Err(LndEndpointError::MissingHost);
        };
        if authority.host().is_empty() {
            return Err(LndEndpointError::MissingHost);
        }
        if authority.as_str().contains('@') {
            return Err(LndEndpointError::ContainsCredentials);
        }
        if uri.path() != "/" {
            return Err(LndEndpointError::ContainsPath);
        }
        if uri.query().is_some() {
            return Err(LndEndpointError::ContainsQuery);
        }
        Ok(Self(uri))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LndTlsCertificateError {
    NotBase64,
    Empty,
    TooLarge,
    NotUtf8,
    NotPemCertificate,
    TooManyCertificates,
    DuplicateCertificate,
}

impl std::fmt::Display for LndTlsCertificateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotBase64 => formatter.write_str("not base64 of the standard alphabet, padded"),
            Self::Empty => formatter.write_str("decoded PEM certificate is empty"),
            Self::TooLarge => {
                write!(
                    formatter,
                    "decoded PEM certificate exceeds {TLS_CERTIFICATE_BYTES_MAX} bytes"
                )
            },
            Self::NotUtf8 => formatter.write_str("decoded certificate is not UTF-8"),
            Self::NotPemCertificate => {
                formatter.write_str("decoded certificate is not a valid PEM CERTIFICATE block")
            },
            Self::TooManyCertificates => {
                write!(
                    formatter,
                    "decoded PEM must contain at most {TLS_CERTIFICATES_MAX} CERTIFICATE blocks"
                )
            },
            Self::DuplicateCertificate => {
                formatter.write_str("decoded PEM contains duplicate CERTIFICATE blocks")
            },
        }
    }
}

impl std::error::Error for LndTlsCertificateError {}

const PAY_WRITE_PERMISSION: (&str, &str) = ("offchain", "write");

const PAY_READ_PERMISSION: (&str, &str) = ("offchain", "read");

const PAY_MACAROON_PERMISSIONS: [(&str, &str); 2] = [PAY_WRITE_PERMISSION, PAY_READ_PERMISSION];

const UNPAYING_MACAROON_PERMISSIONS: [(&str, &str); 4] =
    [("info", "read"), ("invoices", "read"), ("invoices", "write"), PAY_READ_PERMISSION];

pub const REQUIRED_MACAROON_PERMISSIONS: [(&str, &str); 5] = {
    let [info, invoices_read, invoices_write, offchain_read] = UNPAYING_MACAROON_PERMISSIONS;
    [info, invoices_read, invoices_write, offchain_read, PAY_WRITE_PERMISSION]
};

const CUSTOM_CAVEAT_REFUSAL: &str = "cannot accept macaroon with custom caveat";

const REFUSED_BEFORE_DISPATCH: [&str; 2] = ["account balance insufficient", CUSTOM_CAVEAT_REFUSAL];

const _: () = assert!(PAY_MACAROON_PERMISSIONS.len() <= REQUIRED_MACAROON_PERMISSIONS.len());

const MACAROON_PERMISSION_DENIED: &str = "permission denied";

#[derive(Debug, Clone, PartialEq, Eq)]
enum PinnedCertificates {
    One([rustls::pki_types::CertificateDer<'static>; 1]),
    Two([rustls::pki_types::CertificateDer<'static>; 2]),
}

impl PinnedCertificates {
    const fn as_slice(&self) -> &[rustls::pki_types::CertificateDer<'static>] {
        match self {
            Self::One(certificates) => certificates,
            Self::Two(certificates) => certificates,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LndTlsCertificate {
    certificates: PinnedCertificates,
}

impl LndTlsCertificate {
    #[must_use]
    pub const fn certificates(&self) -> &[rustls::pki_types::CertificateDer<'static>] {
        self.certificates.as_slice()
    }

    pub fn validities(
        &self,
    ) -> Result<
        Vec<database_runtime::CertificateValidity>,
        database_runtime::CertificateValidityError,
    > {
        self.certificates().iter().map(certificate_validity).collect()
    }

    pub fn assess_validity(
        &self,
        now: time::OffsetDateTime,
    ) -> Result<database_runtime::TlsBundleValidity, database_runtime::CertificateValidityError>
    {
        Ok(database_runtime::assess_certificate_validities(&self.validities()?, now))
    }
}

fn certificate_validity(
    der: &rustls::pki_types::CertificateDer<'_>,
) -> Result<database_runtime::CertificateValidity, database_runtime::CertificateValidityError> {
    let parsed = rustls::server::ParsedCertificate::try_from(der)
        .map_err(|_| database_runtime::CertificateValidityError::InvalidDer)?;
    assert!(!parsed.subject_public_key_info().is_empty());
    let validity = database_runtime::parse_certificate_validity(der.as_ref())?;
    assert!(validity.not_before <= validity.not_after);
    Ok(validity)
}

impl std::str::FromStr for LndTlsCertificate {
    type Err = LndTlsCertificateError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.len() > TLS_CERTIFICATE_BASE64_BYTES_MAX {
            return Err(LndTlsCertificateError::TooLarge);
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(raw)
            .map_err(|_| LndTlsCertificateError::NotBase64)?;
        if bytes.is_empty() {
            return Err(LndTlsCertificateError::Empty);
        }
        if bytes.len() > TLS_CERTIFICATE_BYTES_MAX {
            return Err(LndTlsCertificateError::TooLarge);
        }
        let pem = std::str::from_utf8(&bytes).map_err(|_| LndTlsCertificateError::NotUtf8)?;
        let mut sections =
            <(rustls::pki_types::pem::SectionKind, Vec<u8>)>::pem_slice_iter(pem.as_bytes());
        let mut first: Option<rustls::pki_types::CertificateDer<'static>> = None;
        let mut second: Option<rustls::pki_types::CertificateDer<'static>> = None;
        for _ in 0..=TLS_CERTIFICATES_MAX {
            let Some(section) = sections.next() else {
                break;
            };
            let (kind, der_bytes) =
                section.map_err(|_| LndTlsCertificateError::NotPemCertificate)?;
            if kind != rustls::pki_types::pem::SectionKind::Certificate || der_bytes.is_empty() {
                return Err(LndTlsCertificateError::NotPemCertificate);
            }
            let der = rustls::pki_types::CertificateDer::from(der_bytes);
            if let Some(existing) = &first {
                if second.is_some() {
                    return Err(LndTlsCertificateError::TooManyCertificates);
                }
                if existing.as_ref() == der.as_ref() {
                    return Err(LndTlsCertificateError::DuplicateCertificate);
                }
                second = Some(der);
            } else {
                first = Some(der);
            }
        }
        let Some(first) = first else {
            return Err(LndTlsCertificateError::NotPemCertificate);
        };
        let certificates = match second {
            Some(second) => {
                assert_ne!(first.as_ref(), second.as_ref());
                PinnedCertificates::Two([first, second])
            },
            None => PinnedCertificates::One([first]),
        };
        let count = certificates.as_slice().len();
        let begin_count =
            pem.split(['\n', '\r']).filter(|line| line.starts_with("-----BEGIN ")).count();
        let end_count =
            pem.split(['\n', '\r']).filter(|line| line.starts_with("-----END ")).count();
        if begin_count != count || end_count != count {
            return Err(LndTlsCertificateError::NotPemCertificate);
        }
        assert!(count >= 1);
        assert!(count <= TLS_CERTIFICATES_MAX);
        for der in certificates.as_slice() {
            assert!(!der.is_empty());
            assert!(der.len() <= TLS_CERTIFICATE_BYTES_MAX);
        }
        Ok(Self { certificates })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LndMacaroonError {
    Empty,
    TooLong,
    NotHexadecimal,
}

impl std::fmt::Display for LndMacaroonError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("empty"),
            Self::TooLong => write!(formatter, "exceeds {MACAROON_HEX_MAX} hex characters"),
            Self::NotHexadecimal => formatter.write_str("not an even-length hexadecimal string"),
        }
    }
}

impl std::error::Error for LndMacaroonError {}

#[derive(PartialEq, Eq)]
pub struct LndMacaroon(zeroize::Zeroizing<String>);

impl zeroize::ZeroizeOnDrop for LndMacaroon {}

impl std::fmt::Debug for LndMacaroon {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LndMacaroon(..)")
    }
}

impl LndMacaroon {
    fn metadata_value(&self) -> tonic::metadata::MetadataValue<tonic::metadata::Ascii> {
        let mut value: tonic::metadata::MetadataValue<tonic::metadata::Ascii> = self
            .0
            .as_str()
            .parse()
            .unwrap_or_else(|_| unreachable!("hexadecimal ASCII is valid gRPC metadata"));
        value.set_sensitive(true);
        assert!(value.is_sensitive());
        value
    }

    fn to_bytes(&self) -> zeroize::Zeroizing<Vec<u8>> {
        let hex = self.0.as_bytes();
        assert!(hex.len().is_multiple_of(2));
        let (pairs, remainder) = hex.as_chunks::<2>();
        assert_eq!(remainder, b"");
        let bytes = pairs
            .iter()
            .map(|pair| {
                let text = std::str::from_utf8(pair)
                    .unwrap_or_else(|_| unreachable!("LndMacaroon is validated ASCII hexadecimal"));
                u8::from_str_radix(text, 16)
                    .unwrap_or_else(|_| unreachable!("LndMacaroon is validated ASCII hexadecimal"))
            })
            .collect();
        zeroize::Zeroizing::new(bytes)
    }
}

impl std::str::FromStr for LndMacaroon {
    type Err = LndMacaroonError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.is_empty() {
            return Err(LndMacaroonError::Empty);
        }
        if raw.len() > MACAROON_HEX_MAX {
            return Err(LndMacaroonError::TooLong);
        }
        if !raw.len().is_multiple_of(2) || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(LndMacaroonError::NotHexadecimal);
        }
        Ok(Self(zeroize::Zeroizing::new(raw.to_ascii_lowercase())))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InvoiceRequest {
    pub amount_satoshis: database::types::PositiveBigint,
    pub memo: Option<database::queries::mint_quotes::QuoteDescription>,
    pub expires_at: time::OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct SettledInvoices {
    pub invoices: Vec<features::mint::SettledInvoice>,
    pub caught_up: bool,
}

#[must_use]
pub fn invoice_expiry_seconds(
    expires_at: time::OffsetDateTime,
    now: time::OffsetDateTime,
    rpc_timeout: std::time::Duration,
) -> Option<database::types::PositiveBigint> {
    assert!(!rpc_timeout.is_zero(), "AddInvoice RPC timeout must be positive");
    let rpc_timeout = time::Duration::try_from(rpc_timeout).ok()?;
    let latest_lnd_creation = now.checked_add(rpc_timeout)?;
    let remaining = expires_at - latest_lnd_creation;
    let expiry = database::types::PositiveBigint::try_from(remaining.whole_seconds()).ok()?;
    assert!(latest_lnd_creation + time::Duration::seconds(*expiry) <= expires_at);
    Some(expiry)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedInvoice {
    pub request: database::queries::mint_quotes::Bolt11Invoice,
    pub payment_hash: database::queries::mint_quotes::PaymentHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum AddInvoiceOutcome {
    Created(CreatedInvoice),
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayInvoiceRequest {
    pub request: database::queries::melt_quotes::MeltRequest,
    pub payment_hash: database::queries::mint_quotes::PaymentHash,
    pub fee_limit_satoshis: u64,
    pub timeout: std::time::Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum PaymentState {
    NotFound,
    InFlight,
    Succeeded { preimage: database::queries::melt_quotes::PaymentPreimage, fee_paid_satoshis: u64 },
    Failed { created_at: Option<time::OffsetDateTime> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum FailedPaymentOrigin {
    CurrentAttempt { created_at: time::OffsetDateTime },
    PredatesAttempt { created_at: time::OffsetDateTime },
    MissingTimestamp,
}

pub fn classify_failed_payment(
    created_at: Option<time::OffsetDateTime>,
    pending_at: time::OffsetDateTime,
) -> FailedPaymentOrigin {
    match created_at {
        Some(at) if at >= pending_at => FailedPaymentOrigin::CurrentAttempt { created_at: at },
        Some(at) => FailedPaymentOrigin::PredatesAttempt { created_at: at },
        None => FailedPaymentOrigin::MissingTimestamp,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum PaymentOutcome {
    Succeeded { preimage: database::queries::melt_quotes::PaymentPreimage, fee_paid_satoshis: u64 },
    Failed,
    Unavailable,
    InFlight,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEnded {
    Closed,
    Rpc(String),
    InvalidResponse(String),
}

impl std::fmt::Display for StreamEnded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed => formatter.write_str("LND SubscribeInvoices stream closed"),
            Self::Rpc(message) => write!(formatter, "LND RPC error: {message}"),
            Self::InvalidResponse(message) => write!(formatter, "invalid LND response: {message}"),
        }
    }
}

impl std::error::Error for StreamEnded {}

type SubscribeInvoicesResponse =
    Result<tonic::Response<tonic::Streaming<lnrpc::Invoice>>, tonic::Status>;

enum InvoiceStream {
    Silent(std::pin::Pin<Box<dyn Future<Output = SubscribeInvoicesResponse> + Send>>),
    Answered(Box<tonic::Streaming<lnrpc::Invoice>>),
    Failed,
}

impl InvoiceStream {
    const fn is_answered(&self) -> bool {
        matches!(self, Self::Answered(_))
    }

    async fn answered(&mut self) -> Result<(), tonic::Status> {
        if let Self::Silent(response) = self {
            match response.await {
                Ok(response) => *self = Self::Answered(Box::new(response.into_inner())),
                Err(status) => {
                    *self = Self::Failed;
                    return Err(status);
                },
            }
        }
        assert!(!matches!(self, Self::Silent(_)));
        Ok(())
    }

    async fn message(&mut self) -> Result<Option<lnrpc::Invoice>, tonic::Status> {
        self.answered().await?;
        match self {
            Self::Answered(stream) => stream.message().await,
            Self::Failed => Ok(None),
            Self::Silent(_) => unreachable!("answered leaves no silent stream"),
        }
    }
}

#[cfg(feature = "testing")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelAnswer {
    Silent,
    Answered,
}

enum SettledStreamInner {
    LndFirstThenTail {
        first: features::mint::SettledInvoice,
        tail: InvoiceStream,
    },
    LndTail {
        stream: InvoiceStream,
        after_settle_index: u64,
    },
    #[cfg(feature = "testing")]
    Channel {
        receiver: tokio::sync::mpsc::Receiver<Result<features::mint::SettledInvoice, StreamEnded>>,
        answer: ChannelAnswer,
    },
    Ended,
}

pub struct SettledStream {
    inner: SettledStreamInner,
    last_settle_index: u64,
}

impl SettledStream {
    const fn lnd_after(stream: InvoiceStream, after_settle_index: u64) -> Self {
        Self {
            inner: SettledStreamInner::LndTail { stream, after_settle_index },
            last_settle_index: after_settle_index,
        }
    }

    fn lnd_from_first(first: features::mint::SettledInvoice, tail: InvoiceStream) -> Self {
        assert_eq!(*first.settle_index, 1, "initial settled invoice must have settle_index 1");
        Self { inner: SettledStreamInner::LndFirstThenTail { first, tail }, last_settle_index: 0 }
    }

    #[cfg(feature = "testing")]
    const fn channel(
        receiver: tokio::sync::mpsc::Receiver<Result<features::mint::SettledInvoice, StreamEnded>>,
        last_settle_index: u64,
        answer: ChannelAnswer,
    ) -> Self {
        Self { inner: SettledStreamInner::Channel { receiver, answer }, last_settle_index }
    }

    #[must_use]
    pub const fn last_settle_index(&self) -> u64 {
        self.last_settle_index
    }

    #[must_use]
    pub const fn is_answered(&self) -> bool {
        match &self.inner {
            SettledStreamInner::LndFirstThenTail { tail, .. } => tail.is_answered(),
            SettledStreamInner::LndTail { stream, .. } => stream.is_answered(),
            #[cfg(feature = "testing")]
            SettledStreamInner::Channel { answer, .. } => matches!(answer, ChannelAnswer::Answered),
            SettledStreamInner::Ended => false,
        }
    }

    fn take_first(&mut self) -> Option<Result<features::mint::SettledInvoice, StreamEnded>> {
        if !matches!(self.inner, SettledStreamInner::LndFirstThenTail { .. }) {
            return None;
        }
        let SettledStreamInner::LndFirstThenTail { first, tail } =
            std::mem::replace(&mut self.inner, SettledStreamInner::Ended)
        else {
            unreachable!("checked LndFirstThenTail above");
        };
        let accepted = accept_monotonic(&mut self.last_settle_index, first);
        if accepted.is_ok() {
            self.inner = SettledStreamInner::LndTail { stream: tail, after_settle_index: 1 };
        }
        Some(accepted)
    }

    fn finish_outcome(
        &mut self,
        outcome: Result<features::mint::SettledInvoice, StreamEnded>,
    ) -> Result<features::mint::SettledInvoice, StreamEnded> {
        if outcome.is_err() {
            self.inner = SettledStreamInner::Ended;
        }
        outcome
    }

    pub async fn next(&mut self) -> Result<features::mint::SettledInvoice, StreamEnded> {
        if let Some(first) = self.take_first() {
            return first;
        }
        let outcome = match &mut self.inner {
            SettledStreamInner::Ended => return Err(StreamEnded::Closed),
            SettledStreamInner::LndFirstThenTail { .. } => {
                unreachable!("take_first handled LndFirstThenTail")
            },
            SettledStreamInner::LndTail { stream, after_settle_index } => {
                let after = *after_settle_index;
                loop {
                    if let Some(outcome) = decode_lnd_tail_message(
                        &mut self.last_settle_index,
                        after,
                        stream.message().await,
                    ) {
                        break outcome;
                    }
                }
            },
            #[cfg(feature = "testing")]
            SettledStreamInner::Channel { receiver, answer } => match receiver.recv().await {
                Some(item) => accept_channel_item(&mut self.last_settle_index, answer, item),
                None => Err(StreamEnded::Closed),
            },
        };
        self.finish_outcome(outcome)
    }

    pub fn try_next(&mut self) -> Option<Result<features::mint::SettledInvoice, StreamEnded>> {
        if let Some(first) = self.take_first() {
            return Some(first);
        }
        let outcome = match &mut self.inner {
            SettledStreamInner::Ended => return Some(Err(StreamEnded::Closed)),
            SettledStreamInner::LndFirstThenTail { .. } => {
                unreachable!("take_first handled LndFirstThenTail")
            },
            SettledStreamInner::LndTail { stream, after_settle_index } => {
                let after = *after_settle_index;
                let mut context = std::task::Context::from_waker(std::task::Waker::noop());
                let mut ready = None;
                for _ in 0..STREAM_MESSAGES_MAX {
                    let mut message = std::pin::pin!(stream.message());
                    let std::task::Poll::Ready(item) =
                        std::future::Future::poll(message.as_mut(), &mut context)
                    else {
                        break;
                    };
                    if let Some(outcome) =
                        decode_lnd_tail_message(&mut self.last_settle_index, after, item)
                    {
                        ready = Some(outcome);
                        break;
                    }
                }
                ready
            },
            #[cfg(feature = "testing")]
            SettledStreamInner::Channel { receiver, answer } => match receiver.try_recv() {
                Ok(item) => Some(accept_channel_item(&mut self.last_settle_index, answer, item)),
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => None,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    Some(Err(StreamEnded::Closed))
                },
            },
        };
        outcome.map(|result| self.finish_outcome(result))
    }
}

fn decode_lnd_tail_message(
    last_settle_index: &mut u64,
    after_settle_index: u64,
    message: Result<Option<lnrpc::Invoice>, tonic::Status>,
) -> Option<Result<features::mint::SettledInvoice, StreamEnded>> {
    match message {
        Ok(Some(invoice)) => match parse_settled_invoice(&invoice, after_settle_index) {
            Ok(Some(parsed)) if *last_settle_index == 0 && *parsed.settle_index != 1 => {
                Some(Err(StreamEnded::InvalidResponse(format!(
                    "SubscribeInvoices delivered settle_index {} before settle_index 1",
                    *parsed.settle_index
                ))))
            },
            Ok(Some(parsed)) => Some(accept_monotonic(last_settle_index, parsed)),
            Ok(None) => None,
            Err(error) => Some(Err(StreamEnded::InvalidResponse(error))),
        },
        Ok(None) => Some(Err(StreamEnded::Closed)),
        Err(status) => Some(Err(StreamEnded::Rpc(status.to_string()))),
    }
}

#[cfg(feature = "testing")]
fn accept_channel_item(
    last_settle_index: &mut u64,
    answer: &mut ChannelAnswer,
    item: Result<features::mint::SettledInvoice, StreamEnded>,
) -> Result<features::mint::SettledInvoice, StreamEnded> {
    item.and_then(|invoice| {
        *answer = ChannelAnswer::Answered;
        accept_monotonic(last_settle_index, invoice)
    })
}

fn accept_monotonic(
    last_settle_index: &mut u64,
    invoice: features::mint::SettledInvoice,
) -> Result<features::mint::SettledInvoice, StreamEnded> {
    let previous = *last_settle_index;
    let index = u64::try_from(*invoice.settle_index)
        .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
    assert!(index > 0, "positive_bigint settle_index is positive");
    if index <= previous {
        return Err(StreamEnded::InvalidResponse(format!(
            "SubscribeInvoices delivered non-monotonic settle_index {index} after {previous}"
        )));
    }
    *last_settle_index = index;
    assert!(*last_settle_index > previous);
    Ok(invoice)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ChainSync {
    #[default]
    Synced,
    Lagging,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeLiveness {
    pub info: features::melt::LightningNodeInfo,
    pub chain_sync: ChainSync,
}

impl NodeLiveness {
    fn into_synced_info(self) -> Result<features::melt::LightningNodeInfo, LightningError> {
        match self.chain_sync {
            ChainSync::Synced => Ok(self.info),
            ChainSync::Lagging => Err(LightningError::Rpc("LND is not synced to chain".to_owned())),
        }
    }
}

pub trait Lightning: features::solvency::ReserveBalance {
    fn add_invoice<'client>(
        &'client self,
        request: InvoiceRequest,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<AddInvoiceOutcome, LightningError>> + Send + 'client>,
    >;

    fn settled_invoices_after<'client>(
        &'client self,
        settle_index: u64,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<SettledInvoices, LightningError>> + Send + 'client>,
    >;

    fn track_payment<'client>(
        &'client self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<PaymentState, LightningError>> + Send + 'client>,
    >;

    fn pay_invoice<'client>(
        &'client self,
        request: PayInvoiceRequest,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<PaymentOutcome, LightningError>> + Send + 'client>,
    >;

    fn subscribe_settled<'client>(
        &'client self,
        settle_index: u64,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<SettledStream, LightningError>> + Send + 'client>,
    >;

    fn node_info<'client>(
        &'client self,
    ) -> std::pin::Pin<
        Box<
            dyn Future<Output = Result<features::melt::LightningNodeInfo, LightningError>>
                + Send
                + 'client,
        >,
    >;

    fn node_liveness<'client>(
        &'client self,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<NodeLiveness, LightningError>> + Send + 'client>,
    >;
}

async fn balance_rpc<T>(
    name: &str,
    permission: &str,
    request: impl Future<Output = Result<tonic::Response<T>, tonic::Status>>,
) -> Result<T, LightningError> {
    let response = tokio::time::timeout(PROBE_TIMEOUT, request)
        .await
        .map_err(|_| LightningError::Rpc(format!("{name} timed out")))?
        .map_err(|status| lnd_rpc_error(name, permission, &status, ErrorDetail::Include))?;
    Ok(response.into_inner())
}

struct ChannelBalances {
    local: u64,
    pending_open: Option<u64>,
    unsettled: Option<u64>,
}

struct WalletBalances {
    confirmed: u64,
    unconfirmed: u64,
}

#[derive(Debug)]
struct PinnedCertificateVerifier {
    pinned: LndTlsCertificate,
    supported_algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl PinnedCertificateVerifier {
    fn new(pinned: LndTlsCertificate) -> Self {
        assert_ne!(
            pinned.certificates(),
            [],
            "pinned LND TLS certificate bundle must not be empty"
        );
        assert!(
            pinned.certificates().len() <= TLS_CERTIFICATES_MAX,
            "pinned LND TLS certificate bundle exceeds maximum size"
        );
        assert!(
            pinned.certificates().iter().all(|der| !der.is_empty()),
            "pinned LND TLS certificate DER must not be empty"
        );
        let supported_algorithms =
            rustls::crypto::ring::default_provider().signature_verification_algorithms;
        assert!(
            !supported_algorithms.mapping.is_empty(),
            "TLS signature verification algorithms must not be empty"
        );
        Self { pinned, supported_algorithms }
    }

    fn find_pinned(
        &self,
        certificate: &rustls::pki_types::CertificateDer<'_>,
    ) -> Option<&rustls::pki_types::CertificateDer<'static>> {
        self.pinned.certificates().iter().find(|pinned| pinned.as_ref() == certificate.as_ref())
    }
}

impl rustls::client::danger::ServerCertVerifier for PinnedCertificateVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        assert_ne!(self.pinned.certificates(), []);
        let Some(matched) = self.find_pinned(end_entity) else {
            return Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer));
        };
        let validity = certificate_validity(matched).map_err(|_| {
            rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding)
        })?;
        let now = i64::try_from(now.as_secs())
            .ok()
            .and_then(|seconds| time::OffsetDateTime::from_unix_timestamp(seconds).ok())
            .ok_or(rustls::Error::InvalidCertificate(rustls::CertificateError::Expired))?;
        match validity.window_at(now) {
            database_runtime::CertificateWindow::Active(_) => {
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            },
            database_runtime::CertificateWindow::NotYetValid { .. } => {
                Err(rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidYet))
            },
            database_runtime::CertificateWindow::Expired { .. } => {
                Err(rustls::Error::InvalidCertificate(rustls::CertificateError::Expired))
            },
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &rustls::pki_types::CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        assert_ne!(message, b"");
        let Some(matched) = self.find_pinned(certificate) else {
            return Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer));
        };
        rustls::crypto::verify_tls12_signature(
            message,
            matched,
            signature,
            &self.supported_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &rustls::pki_types::CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        assert_ne!(message, b"");
        let Some(matched) = self.find_pinned(certificate) else {
            return Err(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer));
        };
        rustls::crypto::verify_tls13_signature(
            message,
            matched,
            signature,
            &self.supported_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        let schemes = self.supported_algorithms.supported_schemes();
        assert_ne!(schemes.as_slice(), []);
        schemes
    }
}

fn unary_request<T>(
    macaroon: &LndMacaroon,
    message: T,
    timeout: std::time::Duration,
) -> tonic::Request<T> {
    let mut request = tonic::Request::new(message);
    request.set_timeout(timeout);
    request.metadata_mut().insert("macaroon", macaroon.metadata_value());
    request
}

enum ChannelBalanceError {
    TimedOut,
    Status(tonic::Status),
    MissingLocalBalance,
}

async fn channel_balances_raw(
    channel: tonic::transport::Channel,
    macaroon: &LndMacaroon,
) -> Result<ChannelBalances, ChannelBalanceError> {
    let mut client = lnrpc::lightning_client::LightningClient::new(channel);
    let request = unary_request(macaroon, lnrpc::ChannelBalanceRequest {}, UNARY_RPC_TIMEOUT);
    let balances = tokio::time::timeout(PROBE_TIMEOUT, client.channel_balance(request))
        .await
        .map_err(|_| ChannelBalanceError::TimedOut)?
        .map_err(ChannelBalanceError::Status)?
        .into_inner();
    let local = balances.local_balance.ok_or(ChannelBalanceError::MissingLocalBalance)?;
    Ok(ChannelBalances {
        local: local.sat,
        pending_open: balances.pending_open_local_balance.map(|amount| amount.sat),
        unsettled: balances.unsettled_local_balance.map(|amount| amount.sat),
    })
}

async fn channel_balances(
    channel: tonic::transport::Channel,
    macaroon: &LndMacaroon,
) -> Result<ChannelBalances, LightningError> {
    channel_balances_raw(channel, macaroon).await.map_err(channel_balance_error)
}

async fn pay_macaroon_channel_balances(
    channel: tonic::transport::Channel,
    macaroon: &LndMacaroon,
) -> Result<ChannelBalances, LightningError> {
    channel_balances_raw(channel, macaroon).await.map_err(pay_macaroon_balance_error)
}

pub struct PayingAccountClient {
    channel: tonic::transport::Channel,
    macaroon: std::sync::Arc<LndMacaroon>,
}

impl features::solvency::PayingAccount for PayingAccountClient {
    fn balance_satoshis(&self) -> features::solvency::PayingAccountFuture<'_> {
        Box::pin(async move {
            let balances =
                pay_macaroon_channel_balances(self.channel.clone(), &self.macaroon).await;
            balances.map(|balances| balances.local).map_err(|error| {
                features::solvency::ReserveBalanceError::Unavailable(error.to_string())
            })
        })
    }
}

pub struct LndClient {
    channel: tonic::transport::Channel,
    macaroon: LndMacaroon,
    pay_macaroon: Option<std::sync::Arc<LndMacaroon>>,
}

impl LndClient {
    pub fn connect_lazy(
        endpoint: &LndEndpoint,
        tls_certificate: &LndTlsCertificate,
        macaroon: LndMacaroon,
    ) -> Result<Self, LightningError> {
        assert_eq!(endpoint.uri().scheme_str(), Some("https"));
        assert!(endpoint.uri().authority().is_some());
        assert_ne!(tls_certificate.certificates(), []);
        assert!(tls_certificate.certificates().iter().all(|der| !der.is_empty()));
        let verifier = std::sync::Arc::new(PinnedCertificateVerifier::new(tls_certificate.clone()));
        let tls = tonic::transport::ClientTlsConfig::new().timeout(CONNECT_TIMEOUT);
        let builder = tonic::transport::Endpoint::from(endpoint.uri().clone())
            .connect_timeout(CONNECT_TIMEOUT)
            .http2_keep_alive_interval(HTTP2_KEEP_ALIVE_INTERVAL)
            .keep_alive_timeout(HTTP2_KEEP_ALIVE_TIMEOUT)
            .keep_alive_while_idle(false)
            .tcp_keepalive(Some(TCP_KEEPALIVE))
            .tls_config_with_verifier(tls, verifier)
            .map_err(|error| LightningError::InvalidConfiguration(error.to_string()))?;
        let channel = builder.connect_lazy();
        Ok(Self { channel, macaroon, pay_macaroon: None })
    }

    #[must_use]
    pub fn with_pay_macaroon(self, pay_macaroon: Option<LndMacaroon>) -> Self {
        Self { pay_macaroon: pay_macaroon.map(std::sync::Arc::new), ..self }
    }

    #[must_use]
    pub fn paying_account(&self) -> Option<PayingAccountClient> {
        self.pay_macaroon
            .clone()
            .map(|macaroon| PayingAccountClient { channel: self.channel.clone(), macaroon })
    }

    const fn required_permissions(&self) -> &'static [(&'static str, &'static str)] {
        if self.pay_macaroon.is_some() {
            &UNPAYING_MACAROON_PERMISSIONS
        } else {
            &REQUIRED_MACAROON_PERMISSIONS
        }
    }

    pub async fn probe_pay_macaroon(&self) -> Result<(), LightningError> {
        let Some(pay_macaroon) = &self.pay_macaroon else {
            return Ok(());
        };
        let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
        let permissions = self.check_pay_macaroon_permissions(&mut client, pay_macaroon);
        tokio::time::timeout(PROBE_TIMEOUT, permissions).await.map_err(|_| {
            LightningError::Rpc("CheckMacaroonPermissions probe timed out".to_owned())
        })??;
        pay_macaroon_channel_balances(self.channel.clone(), pay_macaroon).await.map(drop)
    }

    async fn check_pay_macaroon_permissions(
        &self,
        client: &mut lnrpc::lightning_client::LightningClient<tonic::transport::Channel>,
        pay_macaroon: &LndMacaroon,
    ) -> Result<(), LightningError> {
        let bytes = pay_macaroon.to_bytes();
        assert_ne!(bytes.as_slice(), b"");
        if self.check_permissions(client, &bytes, &PAY_MACAROON_PERMISSIONS).await? {
            return Ok(());
        }
        let write_ok = self.check_permissions(client, &bytes, &[PAY_WRITE_PERMISSION]).await?;
        let read_ok = self.check_permissions(client, &bytes, &[PAY_READ_PERMISSION]).await?;
        let detail = match (write_ok, read_ok) {
            (false, true) => {
                "LND does not accept LND_PAY_MACAROON for offchain:write, so melts can't be paid"
            },
            (true, false) => {
                "LND does not accept LND_PAY_MACAROON for offchain:read, so paying-account \
                 balance checks can't run"
            },
            (false, false) => {
                "LND does not accept LND_PAY_MACAROON for offchain:write, offchain:read, so melts \
                 and paying-account balance checks can't run"
            },
            (true, true) => {
                return Err(LightningError::InvalidResponse(
                    "CheckMacaroonPermissions rejected combined scopes for LND_PAY_MACAROON but \
                     accepted each individually"
                        .to_owned(),
                ));
            },
        };
        Err(LightningError::InvalidConfiguration(detail.to_owned()))
    }

    pub async fn probe(&self) -> Result<features::melt::LightningNodeInfo, LightningError> {
        let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
        let request = self.unary_request(
            lnrpc::ListInvoiceRequest {
                pending_only: false,
                index_offset: 0,
                num_max_invoices: 1,
                reversed: false,
            },
            UNARY_RPC_TIMEOUT,
        );
        let response = tokio::time::timeout(PROBE_TIMEOUT, client.list_invoices(request))
            .await
            .map_err(|_| LightningError::Rpc("ListInvoices probe timed out".to_owned()))?
            .map_err(|status| {
                lnd_rpc_error("ListInvoices", "invoices:read", &status, ErrorDetail::Include)
            })?
            .into_inner();
        if response.invoices.len() > 1 {
            return Err(LightningError::InvalidResponse(format!(
                "ListInvoices probe returned {} invoices, exceeding limit 1",
                response.invoices.len()
            )));
        }
        assert!(response.invoices.len() <= 1);

        let node_info = self.node_info().await?;
        self.channel_balances().await?;

        let permissions = self.check_macaroon_permissions(&mut client);
        tokio::time::timeout(PROBE_TIMEOUT, permissions).await.map_err(|_| {
            LightningError::Rpc("CheckMacaroonPermissions probe timed out".to_owned())
        })??;
        Ok(node_info)
    }

    async fn get_info(&self) -> Result<lnrpc::GetInfoResponse, LightningError> {
        let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
        let request = self.unary_request(lnrpc::GetInfoRequest {}, UNARY_RPC_TIMEOUT);
        let response = tokio::time::timeout(PROBE_TIMEOUT, client.get_info(request))
            .await
            .map_err(|_| LightningError::Rpc("GetInfo timed out".to_owned()))?
            .map_err(|status| lnd_rpc_error("GetInfo", "info:read", &status, ErrorDetail::Include))?
            .into_inner();
        Ok(response)
    }

    async fn channel_balances(&self) -> Result<ChannelBalances, LightningError> {
        channel_balances(self.channel.clone(), &self.macaroon).await
    }

    pub async fn probe_wallet_balance(&self) -> Result<(), LightningError> {
        self.wallet_balances().await.map(drop)
    }

    async fn wallet_balances(&self) -> Result<WalletBalances, LightningError> {
        let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
        let request = self.unary_request(lnrpc::WalletBalanceRequest {}, UNARY_RPC_TIMEOUT);
        let balances =
            balance_rpc("WalletBalance", "onchain:read", client.wallet_balance(request)).await?;
        let nonnegative = |amount, field| {
            u64::try_from(amount).map_err(|_| {
                LightningError::InvalidResponse(format!("wallet balance {field} is negative"))
            })
        };
        Ok(WalletBalances {
            confirmed: nonnegative(balances.confirmed_balance, "confirmed_balance")?,
            unconfirmed: nonnegative(balances.unconfirmed_balance, "unconfirmed_balance")?,
        })
    }

    async fn pending_channels_limbo_balance(&self) -> Result<u64, LightningError> {
        let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
        let request = self.unary_request(lnrpc::PendingChannelsRequest {}, UNARY_RPC_TIMEOUT);
        let pending =
            balance_rpc("PendingChannels", "offchain:read", client.pending_channels(request))
                .await?;
        u64::try_from(pending.total_limbo_balance).map_err(|_| {
            LightningError::InvalidResponse(
                "pending channels total_limbo_balance is negative".to_owned(),
            )
        })
    }

    async fn check_permissions(
        &self,
        client: &mut lnrpc::lightning_client::LightningClient<tonic::transport::Channel>,
        macaroon: &[u8],
        scopes: &[(&str, &str)],
    ) -> Result<bool, LightningError> {
        assert_ne!(scopes, []);
        assert!(scopes.len() <= REQUIRED_MACAROON_PERMISSIONS.len());
        let permissions = scopes
            .iter()
            .map(|&(entity, action)| lnrpc::MacaroonPermission {
                entity: entity.to_owned(),
                action: action.to_owned(),
            })
            .collect();
        let request = self.unary_request(
            lnrpc::CheckMacPermRequest {
                macaroon: macaroon.to_vec(),
                permissions,
                full_method: String::new(),
            },
            UNARY_RPC_TIMEOUT,
        );
        match client.check_macaroon_permissions(request).await {
            Ok(response) => Ok(response.into_inner().valid),
            Err(status) if status.code() == tonic::Code::InvalidArgument => Ok(false),
            Err(status) => Err(lnd_rpc_error(
                "CheckMacaroonPermissions",
                "uri:/lnrpc.Lightning/CheckMacaroonPermissions or macaroon:read",
                &status,
                ErrorDetail::Redact,
            )),
        }
    }

    async fn check_macaroon_permissions(
        &self,
        client: &mut lnrpc::lightning_client::LightningClient<tonic::transport::Channel>,
    ) -> Result<(), LightningError> {
        let macaroon = self.macaroon.to_bytes();
        let required = self.required_permissions();
        if self.check_permissions(client, &macaroon, required).await? {
            return Ok(());
        }
        let mut missing = Vec::new();
        for &(entity, action) in required {
            if !self.check_permissions(client, &macaroon, &[(entity, action)]).await? {
                missing.push(format!("{entity}:{action}"));
            }
        }
        if missing.is_empty() {
            return Err(LightningError::InvalidResponse(
                "CheckMacaroonPermissions rejected combined scopes but accepted each individually"
                    .to_owned(),
            ));
        }
        Err(LightningError::InvalidConfiguration(format!(
            "LND macaroon is missing required permissions: {}",
            missing.join(", ")
        )))
    }

    #[cfg(test)]
    fn connect_insecure_for_test(address: std::net::SocketAddr, macaroon: LndMacaroon) -> Self {
        let uri: tonic::transport::Uri = format!("http://{address}").parse().unwrap();
        let channel = tonic::transport::Endpoint::from(uri)
            .connect_timeout(CONNECT_TIMEOUT)
            .tcp_nodelay(true)
            .connect_lazy();
        Self { channel, macaroon, pay_macaroon: None }
    }

    fn unary_request<T>(&self, message: T, timeout: std::time::Duration) -> tonic::Request<T> {
        unary_request(&self.macaroon, message, timeout)
    }

    fn streaming_request<T>(&self, message: T) -> tonic::Request<T> {
        let mut request = tonic::Request::new(message);
        request.metadata_mut().insert("macaroon", self.macaroon.metadata_value());
        request
    }

    fn pay_request<T>(&self, message: T) -> tonic::Request<T> {
        let macaroon = self.pay_macaroon.as_deref().unwrap_or(&self.macaroon);
        let mut request = tonic::Request::new(message);
        request.metadata_mut().insert("macaroon", macaroon.metadata_value());
        request
    }

    async fn confirm_mpp_after_timeout(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
        deadline: tokio::time::Instant,
    ) -> Result<PaymentOutcome, LightningError> {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(LightningError::Rpc("MPP payment timed out".to_owned()));
        }
        assert!(deadline.saturating_duration_since(now) <= MPP_CONFIRM_TIMEOUT_MAX);
        let tracked =
            tokio::time::timeout_at(deadline, Lightning::track_payment(self, payment_hash))
                .await
                .map_err(|_| {
                    LightningError::Rpc("MPP payment timed out confirming status".to_owned())
                })??;
        match tracked {
            PaymentState::InFlight => Ok(PaymentOutcome::InFlight),
            PaymentState::Succeeded { preimage, fee_paid_satoshis } => {
                Ok(PaymentOutcome::Succeeded { preimage, fee_paid_satoshis })
            },
            PaymentState::Failed { .. } => Err(LightningError::Rpc(
                "MPP payment timed out with failed LND payment record".to_owned(),
            )),
            PaymentState::NotFound => Err(LightningError::Rpc(
                "MPP payment timed out without LND payment record".to_owned(),
            )),
        }
    }

    async fn pay_mpp(
        &self,
        invoice: database::queries::mint_quotes::FixedBolt11Invoice,
        payment_hash: database::queries::mint_quotes::PaymentHash,
        share: database::types::PositiveBigint,
        fee_limit_msat: i64,
        timeout: std::time::Duration,
    ) -> Result<PaymentOutcome, LightningError> {
        assert!(fee_limit_msat > 0);
        assert!(!timeout.is_zero(), "MPP payment timeout must be positive");
        let deadline = tokio::time::Instant::now() + timeout;
        let confirm_budget = (timeout / MPP_CONFIRM_TIMEOUT_DIVISOR).min(MPP_CONFIRM_TIMEOUT_MAX);
        assert!(confirm_budget <= MPP_CONFIRM_TIMEOUT_MAX);
        let dispatch_deadline = deadline - confirm_budget;
        assert!(dispatch_deadline <= deadline);
        let parsed =
            invoice.as_invoice().as_str().parse::<lightning_invoice::Bolt11Invoice>().map_err(
                |_| LightningError::InvalidConfiguration("invalid MPP invoice".to_owned()),
            )?;
        let amount_msat = *share;
        let invoice_hash: &[u8] = parsed.payment_hash().as_ref();
        if invoice_hash != payment_hash.as_bytes() {
            return Err(LightningError::InvalidConfiguration(
                "MPP payment hash mismatch".to_owned(),
            ));
        }
        if !matches!(parsed.features(), Some(features) if features.supports_basic_mpp()) {
            return Ok(PaymentOutcome::Failed);
        }
        let total_amt_msat = parsed
            .amount_milli_satoshis()
            .and_then(|value| i64::try_from(value).ok())
            .filter(|total| *total >= amount_msat)
            .ok_or_else(|| LightningError::InvalidConfiguration("invalid MPP total".to_owned()))?;
        let Ok(final_cltv_delta) = u16::try_from(parsed.min_final_cltv_expiry_delta()) else {
            return Ok(PaymentOutcome::Failed);
        };
        let pub_key = parsed.get_payee_pub_key().to_string();
        let route_hints = parsed
            .route_hints()
            .into_iter()
            .map(|hint| lnrpc::RouteHint {
                hop_hints: hint
                    .0
                    .into_iter()
                    .map(|hop| lnrpc::HopHint {
                        node_id: hop.src_node_id.to_string(),
                        chan_id: hop.short_channel_id,
                        fee_base_msat: hop.fees.base_msat,
                        fee_proportional_millionths: hop.fees.proportional_millionths,
                        cltv_expiry_delta: u32::from(hop.cltv_expiry_delta),
                    })
                    .collect(),
            })
            .collect();
        let query_budget = dispatch_deadline.saturating_duration_since(tokio::time::Instant::now());
        if query_budget.is_zero() {
            return Err(LightningError::Rpc("MPP QueryRoutes timed out".to_owned()));
        }
        let query = self.unary_request(
            lnrpc::QueryRoutesRequest {
                pub_key: pub_key.clone(),
                amt_msat: amount_msat,
                final_cltv_delta: i32::from(final_cltv_delta),
                fee_limit: Some(lnrpc::FeeLimit { fixed_msat: fee_limit_msat }),
                use_mission_control: true,
                route_hints,
            },
            UNARY_RPC_TIMEOUT.min(query_budget),
        );
        let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
        let response =
            match tokio::time::timeout_at(dispatch_deadline, client.query_routes(query)).await {
                Ok(Ok(response)) => response,
                Ok(Err(status))
                    if matches!(
                        status.code(),
                        tonic::Code::DeadlineExceeded | tonic::Code::Cancelled
                    ) =>
                {
                    return Err(LightningError::Rpc("MPP QueryRoutes timed out".to_owned()));
                },
                Ok(Err(status))
                    if is_macaroon_permission_denied(&status)
                        || matches!(
                            status.code(),
                            tonic::Code::Unavailable
                                | tonic::Code::ResourceExhausted
                                | tonic::Code::Internal
                                | tonic::Code::Aborted
                                | tonic::Code::Unauthenticated
                        ) =>
                {
                    return Err(lnd_rpc_error(
                        "QueryRoutes",
                        "info:read",
                        &status,
                        ErrorDetail::Redact,
                    ));
                },
                Ok(Err(status)) => {
                    tracing::warn!(
                        code = ?status.code(),
                        "LND QueryRoutes failed before MPP dispatch"
                    );
                    return Ok(PaymentOutcome::Failed);
                },
                Err(_) => {
                    return Err(LightningError::Rpc("MPP QueryRoutes timed out".to_owned()));
                },
            };
        let Some(mut route) = response.into_inner().routes.into_iter().next() else {
            return Ok(PaymentOutcome::Failed);
        };
        let Some(last) = route.hops.last_mut() else {
            return Ok(PaymentOutcome::Failed);
        };
        if last.pub_key != pub_key
            || last.amt_to_forward_msat != amount_msat
            || !(0..=fee_limit_msat).contains(&route.total_fees_msat)
            || amount_msat.checked_add(route.total_fees_msat) != Some(route.total_amt_msat)
        {
            return Ok(PaymentOutcome::Failed);
        }
        last.tlv_payload = true;
        last.mpp_record = Some(lnrpc::MppRecord {
            total_amt_msat,
            payment_addr: parsed.payment_secret().0.to_vec(),
        });
        last.metadata = parsed.payment_metadata().cloned().unwrap_or_default();
        let fee_paid_satoshis = u64::try_from(route.total_fees_msat)
            .unwrap_or_else(|_| unreachable!("validated nonnegative route fee"))
            .div_ceil(1000);
        if parsed.expires_at().is_none_or(|expiry| expiry.as_secs() <= crate::clock::unix_seconds())
        {
            return Ok(PaymentOutcome::Failed);
        }
        if tokio::time::Instant::now() >= dispatch_deadline {
            return Err(LightningError::Rpc("MPP payment timed out before dispatch".to_owned()));
        }
        let request = self.pay_request(routerrpc::SendToRouteRequest {
            payment_hash: payment_hash.as_bytes().to_vec(),
            route: Some(route),
        });
        let mut router = routerrpc::router_client::RouterClient::new(self.channel.clone());
        let attempt = match tokio::time::timeout_at(
            dispatch_deadline,
            router.send_to_route_v2(request),
        )
        .await
        {
            Ok(Ok(response)) => response.into_inner(),
            Ok(Err(status)) if status.code() == tonic::Code::AlreadyExists => {
                return Ok(PaymentOutcome::InFlight);
            },
            Ok(Err(status)) if is_refused_before_dispatch(&status) => {
                return Ok(PaymentOutcome::Unavailable);
            },
            Ok(Err(status)) => {
                return Err(lnd_rpc_error(
                    "SendToRouteV2",
                    "offchain:write",
                    &status,
                    ErrorDetail::Redact,
                ));
            },
            Err(_) => return self.confirm_mpp_after_timeout(payment_hash, deadline).await,
        };
        match attempt.status() {
            lnrpc::htlc_attempt::HtlcStatus::InFlight => Ok(PaymentOutcome::InFlight),
            lnrpc::htlc_attempt::HtlcStatus::Failed => Ok(PaymentOutcome::Failed),
            lnrpc::htlc_attempt::HtlcStatus::Succeeded => {
                let bytes = attempt.preimage.try_into().map_err(|_| {
                    LightningError::InvalidResponse("invalid MPP preimage".to_owned())
                })?;
                let preimage = database::queries::melt_quotes::PaymentPreimage::new(bytes);
                Ok(PaymentOutcome::Succeeded { preimage, fee_paid_satoshis })
            },
        }
    }

    async fn list_invoices_page_before_deadline(
        &self,
        index_offset: u64,
        reversed: bool,
        deadline: tokio::time::Instant,
    ) -> Result<Option<lnrpc::ListInvoiceResponse>, LightningError> {
        if tokio::time::Instant::now() >= deadline {
            return Ok(None);
        }
        let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
        let request = self.unary_request(
            lnrpc::ListInvoiceRequest {
                pending_only: false,
                index_offset,
                num_max_invoices: LIST_PAGE_SIZE,
                reversed,
            },
            UNARY_RPC_TIMEOUT,
        );
        let Ok(result) = tokio::time::timeout_at(deadline, client.list_invoices(request)).await
        else {
            return Ok(None);
        };
        let response =
            result.map_err(|status| LightningError::Rpc(status.to_string()))?.into_inner();
        if response.invoices.len() > LIST_PAGE_SIZE_USIZE {
            return Err(LightningError::InvalidResponse(format!(
                "ListInvoices returned {} invoices, exceeding page size {LIST_PAGE_SIZE_USIZE}",
                response.invoices.len()
            )));
        }
        assert!(response.invoices.len() <= LIST_PAGE_SIZE_USIZE);
        Ok(Some(response))
    }

    async fn scan_invoices_bounded<T>(
        &self,
        scan_page: impl FnMut(&[lnrpc::Invoice]) -> Result<Option<T>, LightningError>,
    ) -> Result<BoundedInvoiceScan<T>, LightningError> {
        self.scan_invoices_bounded_within(LIST_SCAN_BUDGET, scan_page).await
    }

    async fn scan_invoices_bounded_within<T>(
        &self,
        budget: InvoiceScanBudget,
        mut scan_page: impl FnMut(&[lnrpc::Invoice]) -> Result<Option<T>, LightningError>,
    ) -> Result<BoundedInvoiceScan<T>, LightningError> {
        assert!(!budget.reverse_budget.is_zero(), "reverse scan budget must be positive");
        assert!(
            budget.reverse_budget < budget.total_timeout,
            "reverse scan budget must be under total timeout"
        );
        let started_at = tokio::time::Instant::now();
        let scan_deadline = started_at + budget.total_timeout;
        let reverse_deadline = started_at + budget.reverse_budget;
        let mut found: Option<T> = None;
        let mut exhausted = false;
        let mut pages_scanned: usize = 0;
        let mut reverse_lowest_offset: Option<u64> = None;

        let mut reverse_offset: u64 = 0;
        for _ in 0..LIST_PAGES_PER_DIRECTION_MAX {
            let Some(response) = self
                .list_invoices_page_before_deadline(reverse_offset, true, reverse_deadline)
                .await?
            else {
                break;
            };
            pages_scanned += 1;
            if let Some(matched) = scan_page(&response.invoices)? {
                found = Some(matched);
                break;
            }
            let page_len = response.invoices.len();
            if page_len == 0 {
                exhausted = true;
                break;
            }
            if response.first_index_offset == 0 {
                return Err(LightningError::InvalidResponse(
                    "ListInvoices non-empty reversed page returned first_index_offset 0".to_owned(),
                ));
            }
            if reverse_offset > 0 && response.first_index_offset >= reverse_offset {
                return Err(LightningError::InvalidResponse(format!(
                    "ListInvoices reversed page did not decrease first_index_offset from \
                     {reverse_offset}"
                )));
            }
            reverse_lowest_offset = Some(response.first_index_offset);
            if page_len < LIST_PAGE_SIZE_USIZE || response.first_index_offset <= 1 {
                exhausted = true;
                break;
            }
            reverse_offset = response.first_index_offset;
        }

        if found.is_none() && !exhausted {
            let mut forward_offset: u64 = 0;
            for _ in 0..LIST_PAGES_PER_DIRECTION_MAX {
                let Some(response) = self
                    .list_invoices_page_before_deadline(forward_offset, false, scan_deadline)
                    .await?
                else {
                    break;
                };
                pages_scanned += 1;
                if let Some(matched) = scan_page(&response.invoices)? {
                    found = Some(matched);
                    break;
                }
                let page_len = response.invoices.len();
                if page_len < LIST_PAGE_SIZE_USIZE {
                    exhausted = true;
                    break;
                }
                if response.last_index_offset <= forward_offset {
                    return Err(LightningError::InvalidResponse(format!(
                        "ListInvoices full page did not advance index_offset from {forward_offset}"
                    )));
                }
                if let Some(lowest) = reverse_lowest_offset
                    && response.last_index_offset >= lowest
                {
                    exhausted = true;
                    break;
                }
                forward_offset = response.last_index_offset;
            }
        }

        assert!(pages_scanned <= LIST_PAGES_MAX);
        if let Some(matched) = found {
            return Ok(BoundedInvoiceScan::Found(matched));
        }
        if exhausted {
            return Ok(BoundedInvoiceScan::Exhausted);
        }
        if pages_scanned == 0 {
            return Ok(BoundedInvoiceScan::TimedOut);
        }
        Ok(BoundedInvoiceScan::BoundReached)
    }

    async fn find_first_settled(
        &self,
    ) -> Result<Option<features::mint::SettledInvoice>, LightningError> {
        let mut saw_higher_settled = false;
        let outcome = self
            .scan_invoices_bounded(|invoices| {
                scan_page_for_first_settled(invoices, &mut saw_higher_settled)
            })
            .await?;
        match (outcome, saw_higher_settled) {
            (BoundedInvoiceScan::Found(first), _) => {
                assert_eq!(*first.settle_index, 1);
                Ok(Some(first))
            },
            (BoundedInvoiceScan::Exhausted, false) => Ok(None),
            (BoundedInvoiceScan::Exhausted | BoundedInvoiceScan::BoundReached, true) => {
                Err(LightningError::Rpc(
                    "ListInvoices observed settled invoices without settle_index 1".to_owned(),
                ))
            },
            (BoundedInvoiceScan::BoundReached, false) => Err(LightningError::Rpc(
                "ListInvoices scan reached bound before locating settle_index 1".to_owned(),
            )),
            (BoundedInvoiceScan::TimedOut, _) => {
                Err(LightningError::Rpc("ListInvoices scan timed out".to_owned()))
            },
        }
    }

    pub async fn check_first_settled(&self) -> Result<(), LightningError> {
        if let Some(first) = self.find_first_settled().await? {
            assert_eq!(*first.settle_index, 1);
        }
        Ok(())
    }

    async fn find_any_settled(
        &self,
    ) -> Result<Option<database::types::PositiveBigint>, LightningError> {
        match self.scan_invoices_bounded(scan_page_for_highest_settled).await? {
            BoundedInvoiceScan::Found(settle_index) => Ok(Some(settle_index)),
            BoundedInvoiceScan::Exhausted => Ok(None),
            BoundedInvoiceScan::BoundReached => Err(LightningError::Rpc(
                "ListInvoices scan reached bound before locating a settled invoice".to_owned(),
            )),
            BoundedInvoiceScan::TimedOut => {
                Err(LightningError::Rpc("ListInvoices scan timed out".to_owned()))
            },
        }
    }

    async fn drain_settled_tip(
        &self,
        start_tip: database::types::PositiveBigint,
    ) -> Result<database::types::PositiveBigint, LightningError> {
        let start_index = u64::try_from(*start_tip)
            .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        assert!(start_index > 0);
        let mut stream = self.open_listening_stream(start_index).await?;
        if !stream.is_answered() {
            return Ok(start_tip);
        }
        let mut tip = start_tip;
        let drained = Self::drain_settled_stream(
            &mut stream,
            start_index,
            TIP_DRAIN_TIMEOUT,
            TIP_DRAIN_MESSAGES_MAX,
            |invoice| {
                tip = invoice.settle_index;
                std::ops::ControlFlow::Continue(())
            },
        )
        .await?;
        assert!(*tip >= *start_tip);
        let stopped_short = match drained {
            BoundedInvoiceDrain::Idle => return Ok(tip),
            BoundedInvoiceDrain::Deadline => "timed out",
            BoundedInvoiceDrain::StreamClosed => "stream closed",
            BoundedInvoiceDrain::MessageBound => "exceeded message bound",
            BoundedInvoiceDrain::Stopped => unreachable!("the tip drain takes every invoice"),
        };
        Err(LightningError::Rpc(format!(
            "SubscribeInvoices {stopped_short} before reaching settled tip"
        )))
    }

    pub async fn discover_settled_tip(
        &self,
    ) -> Result<Option<database::types::PositiveBigint>, LightningError> {
        let Some(anchor) = self.find_any_settled().await? else {
            return Ok(None);
        };
        let tip = self.drain_settled_tip(anchor).await?;
        assert!(*tip >= *anchor);
        Ok(Some(tip))
    }

    async fn open_subscribe_stream(
        &self,
        after_settle_index: u64,
    ) -> Result<InvoiceStream, LightningError> {
        let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
        let request = self.streaming_request(lnrpc::InvoiceSubscription {
            add_index: 0,
            settle_index: after_settle_index,
        });
        let mut stream =
            InvoiceStream::Silent(Box::pin(
                async move { client.subscribe_invoices(request).await },
            ));
        match tokio::time::timeout(STREAM_OPEN_TIMEOUT, stream.answered()).await {
            Ok(Err(status)) => Err(LightningError::Rpc(status.to_string())),
            Ok(Ok(())) | Err(_) => Ok(stream),
        }
    }

    async fn verify_stream_silence(
        &self,
        after_settle_index: u64,
    ) -> Result<SilenceVerification, LightningError> {
        assert!(after_settle_index > 0);
        let scan = self.scan_invoices_bounded_within(SILENCE_CHECK_BUDGET, |invoices| {
            scan_page_for_settled_after(invoices, after_settle_index)
        });
        let outcome = tokio::time::timeout(SILENCE_CHECK_TIMEOUT, scan).await.map_err(|_| {
            LightningError::Rpc("ListInvoices timed out checking a silent stream".to_owned())
        })??;
        match outcome {
            BoundedInvoiceScan::Exhausted => Ok(SilenceVerification::CaughtUp),
            BoundedInvoiceScan::Found(()) => Ok(SilenceVerification::Behind),
            BoundedInvoiceScan::BoundReached => Ok(SilenceVerification::ScanBoundReached),
            BoundedInvoiceScan::TimedOut => Err(LightningError::Rpc(
                "ListInvoices timed out checking a silent stream".to_owned(),
            )),
        }
    }

    async fn open_listening_stream(
        &self,
        after_settle_index: u64,
    ) -> Result<InvoiceStream, LightningError> {
        assert!(after_settle_index > 0);
        let stream = self.open_subscribe_stream(after_settle_index).await?;
        if stream.is_answered() {
            return Ok(stream);
        }
        match self.verify_stream_silence(after_settle_index).await? {
            SilenceVerification::CaughtUp => Ok(stream),
            SilenceVerification::Behind => Err(LightningError::Rpc(format!(
                "SubscribeInvoices is silent about the invoices settled after {after_settle_index}"
            ))),
            SilenceVerification::ScanBoundReached => Err(LightningError::Rpc(format!(
                "SubscribeInvoices is silent about the invoices settled after \
                 {after_settle_index}: ListInvoices scan reached bound before verifying history"
            ))),
        }
    }

    async fn drain_settled_stream(
        stream: &mut InvoiceStream,
        after_settle_index: u64,
        total_timeout: std::time::Duration,
        messages_max: usize,
        mut on_settled: impl FnMut(features::mint::SettledInvoice) -> std::ops::ControlFlow<()>,
    ) -> Result<BoundedInvoiceDrain, LightningError> {
        assert!(after_settle_index > 0);
        assert!(stream.is_answered());
        let start = tokio::time::Instant::now();
        let deadline = start + total_timeout;
        let mut idle_deadline = start + STREAM_IDLE_TIMEOUT;
        let mut last_settle_index: Option<database::types::PositiveBigint> = None;
        for _ in 0..messages_max {
            let wait_until = idle_deadline.min(deadline);
            let timed_out = if idle_deadline <= deadline {
                BoundedInvoiceDrain::Idle
            } else {
                BoundedInvoiceDrain::Deadline
            };
            if tokio::time::Instant::now() >= wait_until {
                return Ok(timed_out);
            }
            let Ok(message) = tokio::time::timeout_at(wait_until, stream.message()).await else {
                return Ok(timed_out);
            };
            let Some(invoice) =
                message.map_err(|status| LightningError::Rpc(status.to_string()))?
            else {
                return Ok(BoundedInvoiceDrain::StreamClosed);
            };
            let Some(parsed) = parse_settled_invoice(&invoice, after_settle_index)
                .map_err(LightningError::InvalidResponse)?
            else {
                continue;
            };
            if let Some(previous) = last_settle_index
                && *parsed.settle_index <= *previous
            {
                return Err(LightningError::InvalidResponse(format!(
                    "SubscribeInvoices delivered non-monotonic settle_index {} after {}",
                    *parsed.settle_index, *previous
                )));
            }
            last_settle_index = Some(parsed.settle_index);
            if on_settled(parsed).is_break() {
                return Ok(BoundedInvoiceDrain::Stopped);
            }
            idle_deadline = tokio::time::Instant::now() + STREAM_IDLE_TIMEOUT;
        }
        Ok(BoundedInvoiceDrain::MessageBound)
    }

    async fn settled_from_start(&self) -> Result<SettledInvoices, LightningError> {
        let Some(first) = self.find_first_settled().await? else {
            return Ok(SettledInvoices { invoices: Vec::new(), caught_up: true });
        };
        let tail_max = features::mint::SETTLED_BATCH_MAX - 1;
        let tail = self.subscribe_settled_after(1, tail_max).await?;
        let mut batch = Vec::with_capacity(1 + tail.invoices.len());
        batch.push(first);
        batch.extend(tail.invoices);
        assert!(batch.len() <= features::mint::SETTLED_BATCH_MAX);
        assert_eq!(*batch[0].settle_index, 1);
        assert!(batch.windows(2).all(|pair| *pair[0].settle_index < *pair[1].settle_index));
        Ok(SettledInvoices { invoices: batch, caught_up: tail.caught_up })
    }

    async fn subscribe_settled_after(
        &self,
        after_settle_index: u64,
        batch_max: usize,
    ) -> Result<SettledInvoices, LightningError> {
        assert!(after_settle_index > 0);
        assert!(batch_max >= 1);
        assert!(batch_max <= features::mint::SETTLED_BATCH_MAX);
        let mut stream = self.open_subscribe_stream(after_settle_index).await?;
        if !stream.is_answered() {
            let caught_up = match self.verify_stream_silence(after_settle_index).await? {
                SilenceVerification::CaughtUp => true,
                SilenceVerification::Behind | SilenceVerification::ScanBoundReached => false,
            };
            return Ok(SettledInvoices { invoices: Vec::new(), caught_up });
        }
        let mut settled: Vec<features::mint::SettledInvoice> = Vec::with_capacity(batch_max);
        let drained = Self::drain_settled_stream(
            &mut stream,
            after_settle_index,
            STREAM_TOTAL_TIMEOUT,
            STREAM_MESSAGES_MAX,
            |invoice| {
                settled.push(invoice);
                if settled.len() < batch_max {
                    std::ops::ControlFlow::Continue(())
                } else {
                    std::ops::ControlFlow::Break(())
                }
            },
        )
        .await?;
        let caught_up = drained == BoundedInvoiceDrain::Idle;
        assert!(settled.len() <= batch_max);
        assert!(settled.windows(2).all(|pair| *pair[0].settle_index < *pair[1].settle_index));
        if caught_up {
            assert!(settled.len() < batch_max);
        }
        Ok(SettledInvoices { invoices: settled, caught_up })
    }
}

fn parse_settled_invoice(
    invoice: &lnrpc::Invoice,
    after_settle_index: u64,
) -> Result<Option<features::mint::SettledInvoice>, String> {
    let state = lnrpc::invoice::InvoiceState::try_from(invoice.state)
        .map_err(|_| format!("unknown invoice state: {}", invoice.state))?;
    if state != lnrpc::invoice::InvoiceState::Settled {
        return Ok(None);
    }
    if invoice.settle_index == 0 {
        return Err("settled invoice has settle_index 0".to_owned());
    }
    if invoice.settle_index <= after_settle_index {
        return Ok(None);
    }
    let hash_bytes: [u8; 32] = invoice.r_hash.as_slice().try_into().map_err(|_| {
        format!("settled invoice r_hash is {} bytes, expected 32", invoice.r_hash.len())
    })?;
    let amount_paid_satoshis = database::types::NonNegativeBigint::try_from(invoice.amt_paid_sat)
        .map_err(|_| {
        format!("settled invoice amt_paid_sat is negative: {}", invoice.amt_paid_sat)
    })?;
    let settle_index_i64 = i64::try_from(invoice.settle_index).map_err(|_| {
        format!("settled invoice settle_index exceeds i64: {}", invoice.settle_index)
    })?;
    let settle_index = database::types::PositiveBigint::try_from(settle_index_i64)
        .map_err(|_| "settled invoice settle_index is not positive".to_owned())?;
    Ok(Some(features::mint::SettledInvoice {
        payment_hash: database::queries::mint_quotes::PaymentHash::new(hash_bytes),
        amount_paid_satoshis,
        settle_index,
    }))
}

enum BoundedInvoiceScan<T> {
    Found(T),
    Exhausted,
    BoundReached,
    TimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SilenceVerification {
    CaughtUp,
    Behind,
    ScanBoundReached,
}

#[derive(Debug, PartialEq, Eq)]
enum BoundedInvoiceDrain {
    Idle,
    Deadline,
    StreamClosed,
    MessageBound,
    Stopped,
}

fn scan_page_for_first_settled(
    invoices: &[lnrpc::Invoice],
    saw_higher_settled: &mut bool,
) -> Result<Option<features::mint::SettledInvoice>, LightningError> {
    assert!(invoices.len() <= LIST_PAGE_SIZE_USIZE);
    for invoice in invoices {
        if let Some(parsed) =
            parse_settled_invoice(invoice, 0).map_err(LightningError::InvalidResponse)?
        {
            if *parsed.settle_index == 1 {
                return Ok(Some(parsed));
            }
            *saw_higher_settled = true;
        }
    }
    Ok(None)
}

fn scan_page_for_settled_after(
    invoices: &[lnrpc::Invoice],
    after_settle_index: u64,
) -> Result<Option<()>, LightningError> {
    assert!(after_settle_index > 0);
    assert!(invoices.len() <= LIST_PAGE_SIZE_USIZE);
    for invoice in invoices {
        let later = parse_settled_invoice(invoice, after_settle_index)
            .map_err(LightningError::InvalidResponse)?;
        if later.is_some() {
            return Ok(Some(()));
        }
    }
    Ok(None)
}

fn scan_page_for_highest_settled(
    invoices: &[lnrpc::Invoice],
) -> Result<Option<database::types::PositiveBigint>, LightningError> {
    assert!(invoices.len() <= LIST_PAGE_SIZE_USIZE);
    let mut highest: Option<database::types::PositiveBigint> = None;
    for invoice in invoices {
        if let Some(parsed) =
            parse_settled_invoice(invoice, 0).map_err(LightningError::InvalidResponse)?
        {
            highest = Some(
                highest.map_or(parsed.settle_index, |current| current.max(parsed.settle_index)),
            );
        }
    }
    Ok(highest)
}

impl Lightning for LndClient {
    fn add_invoice<'client>(
        &'client self,
        request: InvoiceRequest,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<AddInvoiceOutcome, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let value = *request.amount_satoshis;
            let Some(expiry_seconds) = invoice_expiry_seconds(
                request.expires_at,
                crate::clock::now_utc(),
                UNARY_RPC_TIMEOUT,
            ) else {
                return Ok(AddInvoiceOutcome::Expired);
            };
            let expiry = *expiry_seconds;
            assert!(value > 0);
            assert!(expiry > 0);
            let memo = request
                .memo
                .map_or_else(String::new, |description| description.as_str().to_owned());
            let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
            let rpc_request = self.unary_request(
                lnrpc::Invoice { memo, value, expiry, ..Default::default() },
                UNARY_RPC_TIMEOUT,
            );
            let response = client
                .add_invoice(rpc_request)
                .await
                .map_err(|status| LightningError::Rpc(status.to_string()))?
                .into_inner();
            let hash_bytes: [u8; 32] = response.r_hash.try_into().map_err(|raw: Vec<u8>| {
                LightningError::InvalidResponse(format!(
                    "AddInvoice r_hash is {} bytes, expected 32",
                    raw.len()
                ))
            })?;
            let bolt11 = database::queries::mint_quotes::Bolt11Invoice::new(
                response.payment_request.to_ascii_lowercase(),
            )
            .map_err(|error| {
                LightningError::InvalidResponse(format!("AddInvoice payment_request: {error}"))
            })?;
            Ok(AddInvoiceOutcome::Created(CreatedInvoice {
                request: bolt11,
                payment_hash: database::queries::mint_quotes::PaymentHash::new(hash_bytes),
            }))
        })
    }

    fn settled_invoices_after<'client>(
        &'client self,
        settle_index: u64,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<SettledInvoices, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            if settle_index == 0 {
                self.settled_from_start().await
            } else {
                self.subscribe_settled_after(settle_index, features::mint::SETTLED_BATCH_MAX).await
            }
        })
    }

    fn track_payment<'client>(
        &'client self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<PaymentState, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let mut client = routerrpc::router_client::RouterClient::new(self.channel.clone());
            let request = self.streaming_request(routerrpc::TrackPaymentRequest {
                payment_hash: payment_hash.as_bytes().to_vec(),
                no_inflight_updates: false,
            });
            let opened =
                tokio::time::timeout(STREAM_OPEN_TIMEOUT, client.track_payment_v2(request))
                    .await
                    .map_err(|_| {
                    LightningError::Rpc("TrackPaymentV2 timed out opening stream".to_owned())
                })?;
            let mut stream = match opened {
                Ok(response) => response.into_inner(),
                Err(status) if status.code() == tonic::Code::NotFound => {
                    return Ok(PaymentState::NotFound);
                },
                Err(status) => return Err(LightningError::Rpc(status.to_string())),
            };
            let first =
                tokio::time::timeout(STREAM_TOTAL_TIMEOUT, stream.message()).await.map_err(
                    |_| LightningError::Rpc("TrackPaymentV2 timed out reading status".to_owned()),
                )?;
            match first {
                Ok(Some(payment)) => parse_payment_state(&payment),
                Ok(None) => Ok(PaymentState::InFlight),
                Err(status) if status.code() == tonic::Code::NotFound => Ok(PaymentState::NotFound),
                Err(status) => Err(LightningError::Rpc(status.to_string())),
            }
        })
    }

    fn pay_invoice<'client>(
        &'client self,
        request: PayInvoiceRequest,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<PaymentOutcome, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            assert!(
                request.fee_limit_satoshis > 0,
                "fee_limit_satoshis must be positive so LND does not apply an unbounded default"
            );
            let fee_limit_milli_satoshis = request
                .fee_limit_satoshis
                .checked_mul(1000)
                .and_then(|value| i64::try_from(value).ok())
                .ok_or_else(|| {
                    LightningError::InvalidConfiguration(
                        "fee_limit_satoshis exceeds i64 millisatoshis".to_owned(),
                    )
                })?;
            assert!(fee_limit_milli_satoshis > 0);
            let (payment_request, amt_msat) = match request.request {
                database::queries::melt_quotes::MeltRequest::Mpp {
                    invoice,
                    amount_milli_satoshis,
                } => {
                    return self
                        .pay_mpp(
                            invoice,
                            request.payment_hash,
                            amount_milli_satoshis,
                            fee_limit_milli_satoshis,
                            request.timeout,
                        )
                        .await;
                },
                database::queries::melt_quotes::MeltRequest::Fixed(invoice) => {
                    (invoice.into_string(), 0_i64)
                },
                database::queries::melt_quotes::MeltRequest::Amountless {
                    invoice,
                    amount_milli_satoshis,
                } => {
                    assert!(*amount_milli_satoshis > 0);
                    (invoice.into_string(), *amount_milli_satoshis)
                },
            };
            let mut client = routerrpc::router_client::RouterClient::new(self.channel.clone());
            let rpc_request = self.pay_request(routerrpc::SendPaymentRequest {
                payment_request,
                timeout_seconds: LND_PAYMENT_TIMEOUT_SECONDS,
                fee_limit_sat: 0,
                amt_msat,
                fee_limit_msat: fee_limit_milli_satoshis,
                no_inflight_updates: false,
            });
            let deadline = tokio::time::Instant::now() + request.timeout;
            let opened =
                match tokio::time::timeout(request.timeout, client.send_payment_v2(rpc_request))
                    .await
                {
                    Ok(Ok(response)) => response.into_inner(),
                    Ok(Err(status)) if status.code() == tonic::Code::AlreadyExists => {
                        return Ok(PaymentOutcome::InFlight);
                    },
                    Ok(Err(status)) if is_refused_before_dispatch(&status) => {
                        return Ok(PaymentOutcome::Unavailable);
                    },
                    Ok(Err(status)) if is_permanent_pay_rejection(status.code()) => {
                        tracing::warn!(
                            payment_hash = %request.payment_hash.to_hex(),
                            code = ?status.code(),
                            error = %status,
                            "LND permanently rejected SendPaymentV2"
                        );
                        return Ok(PaymentOutcome::Failed);
                    },
                    Ok(Err(status)) => return Err(LightningError::Rpc(status.to_string())),
                    Err(_) => {
                        return Err(LightningError::Rpc(
                            "SendPaymentV2 timed out opening stream".to_owned(),
                        ));
                    },
                };
            let mut stream = opened;
            let mut saw_payment = false;
            for _ in 0..STREAM_MESSAGES_MAX {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return payment_stream_incomplete(
                        saw_payment,
                        "SendPaymentV2 timed out before confirming payment",
                    );
                }
                let remaining = deadline.saturating_duration_since(now);
                match tokio::time::timeout(remaining, stream.message()).await {
                    Ok(Ok(Some(payment))) => {
                        saw_payment = true;
                        match parse_payment_state(&payment)? {
                            PaymentState::Succeeded { preimage, fee_paid_satoshis } => {
                                return Ok(PaymentOutcome::Succeeded {
                                    preimage,
                                    fee_paid_satoshis,
                                });
                            },
                            PaymentState::Failed { .. } => return Ok(PaymentOutcome::Failed),
                            PaymentState::InFlight | PaymentState::NotFound => {},
                        }
                    },
                    Ok(Ok(None)) => {
                        return payment_stream_incomplete(
                            saw_payment,
                            "SendPaymentV2 stream ended before confirming payment",
                        );
                    },
                    Err(_) => {
                        return payment_stream_incomplete(
                            saw_payment,
                            "SendPaymentV2 timed out before confirming payment",
                        );
                    },
                    Ok(Err(status)) if status.code() == tonic::Code::AlreadyExists => {
                        return Ok(PaymentOutcome::InFlight);
                    },
                    Ok(Err(status)) if !saw_payment && is_refused_before_dispatch(&status) => {
                        return Ok(PaymentOutcome::Unavailable);
                    },
                    Ok(Err(status))
                        if !saw_payment && is_permanent_pay_rejection(status.code()) =>
                    {
                        tracing::warn!(
                            payment_hash = %request.payment_hash.to_hex(),
                            code = ?status.code(),
                            error = %status,
                            "LND permanently rejected SendPaymentV2 stream"
                        );
                        return Ok(PaymentOutcome::Failed);
                    },
                    Ok(Err(status)) => return Err(LightningError::Rpc(status.to_string())),
                }
            }
            Ok(PaymentOutcome::InFlight)
        })
    }

    fn subscribe_settled<'client>(
        &'client self,
        settle_index: u64,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<SettledStream, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            if settle_index > 0 {
                let stream = self.open_listening_stream(settle_index).await?;
                let settled = SettledStream::lnd_after(stream, settle_index);
                assert_eq!(settled.last_settle_index(), settle_index);
                return Ok(settled);
            }
            let live = self.open_subscribe_stream(0).await?;
            if let Some(first) = self.find_first_settled().await? {
                drop(live);
                assert_eq!(*first.settle_index, 1);
                let tail = self.open_listening_stream(1).await?;
                let settled = SettledStream::lnd_from_first(first, tail);
                assert_eq!(settled.last_settle_index(), 0);
                Ok(settled)
            } else {
                let settled = SettledStream::lnd_after(live, 0);
                assert_eq!(settled.last_settle_index(), 0);
                Ok(settled)
            }
        })
    }

    fn node_info<'client>(
        &'client self,
    ) -> std::pin::Pin<
        Box<
            dyn Future<Output = Result<features::melt::LightningNodeInfo, LightningError>>
                + Send
                + 'client,
        >,
    > {
        Box::pin(async move {
            let response = self.get_info().await?;
            parse_node_info(&response)
        })
    }

    fn node_liveness<'client>(
        &'client self,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<NodeLiveness, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let response = self.get_info().await?;
            parse_node_liveness(&response)
        })
    }
}

impl features::solvency::ReserveBalance for LndClient {
    fn reserve_balances(&self) -> features::solvency::ReserveBalanceFuture<'_> {
        Box::pin(async move {
            let (channel, wallet, limbo) = tokio::join!(
                self.channel_balances(),
                self.wallet_balances(),
                self.pending_channels_limbo_balance(),
            );
            let channel = channel.map_err(|error| {
                features::solvency::ReserveBalanceError::Unavailable(error.to_string())
            })?;
            let limbo = limbo.map_err(|error| {
                features::solvency::ReserveBalanceError::Unavailable(error.to_string())
            })?;
            let wallet = wallet.map_err(|error| {
                features::solvency::ReserveBalanceError::WalletUnavailable {
                    channel_local_satoshis: channel.local,
                    message: error.to_string(),
                }
            })?;
            Ok(features::solvency::LndBalances {
                channel_local_satoshis: channel.local,
                channel_pending_open_satoshis: channel.pending_open,
                channel_unsettled_satoshis: channel.unsettled,
                channel_limbo_satoshis: limbo,
                onchain_confirmed_satoshis: wallet.confirmed,
                onchain_unconfirmed_satoshis: wallet.unconfirmed,
            })
        })
    }
}

fn is_custom_caveat_refusal(status: &tonic::Status) -> bool {
    status.code() == tonic::Code::Unknown && status.message().contains(CUSTOM_CAVEAT_REFUSAL)
}

fn channel_balance_error(error: ChannelBalanceError) -> LightningError {
    match error {
        ChannelBalanceError::TimedOut => LightningError::Rpc("ChannelBalance timed out".to_owned()),
        ChannelBalanceError::Status(status) => {
            lnd_rpc_error("ChannelBalance", "offchain:read", &status, ErrorDetail::Include)
        },
        ChannelBalanceError::MissingLocalBalance => {
            LightningError::InvalidResponse("channel balance missing local_balance".to_owned())
        },
    }
}

fn pay_macaroon_balance_error(error: ChannelBalanceError) -> LightningError {
    if let ChannelBalanceError::Status(status) = &error
        && is_custom_caveat_refusal(status)
    {
        return LightningError::InvalidConfiguration(
            "LND_PAY_MACAROON failed live ChannelBalance because LND rejected its custom caveat \
             (no litd account middleware registered); verify litd is running and LND_ENDPOINT \
             reaches it"
                .to_owned(),
        );
    }
    match channel_balance_error(error) {
        LightningError::InvalidConfiguration(message) => LightningError::InvalidConfiguration(
            format!("LND_PAY_MACAROON failed live ChannelBalance: {message}"),
        ),
        LightningError::InvalidResponse(message) => LightningError::InvalidResponse(format!(
            "LND_PAY_MACAROON failed live ChannelBalance: {message}"
        )),
        LightningError::Rpc(message) => {
            LightningError::Rpc(format!("LND_PAY_MACAROON failed live ChannelBalance: {message}"))
        },
    }
}

fn is_refused_before_dispatch(status: &tonic::Status) -> bool {
    status.code() == tonic::Code::Unknown
        && REFUSED_BEFORE_DISPATCH.iter().any(|refusal| status.message().contains(refusal))
}

fn is_macaroon_permission_denied(status: &tonic::Status) -> bool {
    match status.code() {
        tonic::Code::PermissionDenied => true,
        tonic::Code::Unknown => status.message() == MACAROON_PERMISSION_DENIED,
        _ => false,
    }
}

const fn is_permanent_pay_rejection(code: tonic::Code) -> bool {
    matches!(code, tonic::Code::InvalidArgument)
}

#[derive(Clone, Copy)]
enum ErrorDetail {
    Include,
    Redact,
}

fn lnd_rpc_error(
    rpc: &str,
    scope: &str,
    status: &tonic::Status,
    detail: ErrorDetail,
) -> LightningError {
    if is_macaroon_permission_denied(status) {
        return LightningError::InvalidConfiguration(format!(
            "{rpc} failed ({}, requires {scope})",
            tonic::Code::PermissionDenied
        ));
    }
    let code = status.code();
    let message = match detail {
        ErrorDetail::Include => match status.message().trim() {
            "" => format!("{rpc} failed ({code})"),
            text => format!("{rpc} failed ({code}: {text})"),
        },
        ErrorDetail::Redact => format!("{rpc} failed ({code})"),
    };
    LightningError::Rpc(message)
}

fn parse_node_liveness(info: &lnrpc::GetInfoResponse) -> Result<NodeLiveness, LightningError> {
    if info.chains.len() > NODE_CHAINS_MAX {
        return Err(LightningError::InvalidResponse(format!(
            "GetInfo returned {} chains, exceeding limit {NODE_CHAINS_MAX}",
            info.chains.len()
        )));
    }
    assert!(info.chains.len() <= NODE_CHAINS_MAX);
    let identity_pubkey =
        features::melt::NodePubkey::from_hex(&info.identity_pubkey).map_err(|_| {
            LightningError::InvalidResponse("GetInfo invalid identity_pubkey".to_owned())
        })?;
    let mut network = None;
    for chain in &info.chains {
        if !chain.chain.eq_ignore_ascii_case("bitcoin") {
            continue;
        }
        let parsed = features::melt::LightningNetwork::from_lnd_chain(&chain.chain, &chain.network)
            .ok_or_else(|| {
                LightningError::InvalidResponse("GetInfo unsupported bitcoin network".to_owned())
            })?;
        if network.replace(parsed).is_some() {
            return Err(LightningError::InvalidResponse(
                "GetInfo returned multiple bitcoin chains".to_owned(),
            ));
        }
    }
    let network = network.ok_or_else(|| {
        LightningError::InvalidResponse("GetInfo missing supported bitcoin chain".to_owned())
    })?;
    let chain_sync = if info.synced_to_chain { ChainSync::Synced } else { ChainSync::Lagging };
    Ok(NodeLiveness {
        info: features::melt::LightningNodeInfo { network, identity_pubkey },
        chain_sync,
    })
}

fn parse_node_info(
    info: &lnrpc::GetInfoResponse,
) -> Result<features::melt::LightningNodeInfo, LightningError> {
    parse_node_liveness(info)?.into_synced_info()
}

fn payment_stream_incomplete(
    saw_payment: bool,
    unconfirmed_reason: &str,
) -> Result<PaymentOutcome, LightningError> {
    if saw_payment {
        Ok(PaymentOutcome::InFlight)
    } else {
        Err(LightningError::Rpc(unconfirmed_reason.to_owned()))
    }
}

fn parse_payment_state(payment: &lnrpc::Payment) -> Result<PaymentState, LightningError> {
    match payment.status() {
        lnrpc::payment::PaymentStatus::Succeeded => {
            let preimage = database::queries::melt_quotes::PaymentPreimage::from_hex(
                &payment.payment_preimage.to_ascii_lowercase(),
            )
            .map_err(|_| {
                LightningError::InvalidResponse(
                    "succeeded payment returned invalid payment_preimage".to_owned(),
                )
            })?;
            let fee_satoshis = u64::try_from(payment.fee_sat).map_err(|_| {
                LightningError::InvalidResponse(format!(
                    "succeeded payment fee_sat is negative: {}",
                    payment.fee_sat
                ))
            })?;
            let fee_milli_satoshis = u64::try_from(payment.fee_msat).map_err(|_| {
                LightningError::InvalidResponse(format!(
                    "succeeded payment fee_msat is negative: {}",
                    payment.fee_msat
                ))
            })?;
            let fee_paid_satoshis = fee_satoshis.max(fee_milli_satoshis.div_ceil(1000));
            Ok(PaymentState::Succeeded { preimage, fee_paid_satoshis })
        },
        lnrpc::payment::PaymentStatus::Failed => {
            let created_at = if payment.creation_time_ns > 0 {
                time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(
                    payment.creation_time_ns,
                ))
                .ok()
            } else {
                None
            };
            Ok(PaymentState::Failed { created_at })
        },
        lnrpc::payment::PaymentStatus::InFlight
        | lnrpc::payment::PaymentStatus::Initiated
        | lnrpc::payment::PaymentStatus::Unknown => Ok(PaymentState::InFlight),
    }
}

#[cfg(feature = "testing")]
#[derive(Clone)]
pub enum FakePaymentBehavior {
    Succeed { preimage: database::queries::melt_quotes::PaymentPreimage, fee_paid_satoshis: u64 },
    Fail,
    Unavailable,
    HangInFlight,
    Error(String),
}

#[cfg(feature = "testing")]
type FakeSender = tokio::sync::mpsc::Sender<Result<features::mint::SettledInvoice, StreamEnded>>;

#[cfg(feature = "testing")]
#[derive(Default)]
enum NextSubscribe {
    #[default]
    Normal,
    Fail(String),
    Stall,
    OutOfOrder,
    Silent,
}

#[cfg(feature = "testing")]
enum SubscribePlan {
    Stall,
    Ready(Result<SettledStream, LightningError>),
}

#[cfg(feature = "testing")]
#[derive(Default)]
enum FakeGetInfoBehavior {
    #[default]
    Normal,
    Error(LightningError),
    Stall,
}

#[cfg(feature = "testing")]
enum GetInfoPlan {
    Stall,
    Ready(Result<NodeLiveness, LightningError>),
}

#[cfg(feature = "testing")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakePaymentAttempt {
    pub request: database::queries::melt_quotes::MeltRequest,
    pub fee_limit_satoshis: u64,
}

#[cfg(feature = "testing")]
#[derive(Default)]
struct FakeState {
    next_id: u64,
    next_settle_index: i64,
    fail_with: Option<String>,
    invoices: Vec<FakeInvoice>,
    settled: Vec<features::mint::SettledInvoice>,
    payment_behaviors:
        std::collections::HashMap<database::queries::mint_quotes::PaymentHash, FakePaymentBehavior>,
    tracked_payments:
        std::collections::HashMap<database::queries::mint_quotes::PaymentHash, PaymentState>,
    payment_records: std::collections::HashMap<
        database::queries::mint_quotes::PaymentHash,
        Vec<FakePaymentAttempt>,
    >,
    track_attempts: std::collections::HashMap<database::queries::mint_quotes::PaymentHash, u32>,
    track_errors: std::collections::HashMap<database::queries::mint_quotes::PaymentHash, String>,
    subscribers: Vec<FakeSender>,
    subscribe_cursors: Vec<u64>,
    next_subscribe: NextSubscribe,
    reserve_balances: features::solvency::LndBalances,
    paying_account_satoshis: Option<u64>,
    now_override: Option<time::OffsetDateTime>,
    node_info: Option<features::melt::LightningNodeInfo>,
    chain_sync: ChainSync,
    get_info_behavior: FakeGetInfoBehavior,
    settled_poll_calls: usize,
    node_liveness_calls: usize,
    reserve_balance_calls: usize,
    paying_account_calls: usize,
}

#[cfg(feature = "testing")]
impl FakeState {
    fn check_failure(&self) -> Result<(), LightningError> {
        if let Some(message) = &self.fail_with {
            return Err(LightningError::Rpc(message.clone()));
        }
        Ok(())
    }

    fn get_info_plan(&self) -> GetInfoPlan {
        if let Err(error) = self.check_failure() {
            return GetInfoPlan::Ready(Err(error));
        }
        match &self.get_info_behavior {
            FakeGetInfoBehavior::Normal => GetInfoPlan::Ready(Ok(NodeLiveness {
                info: self.node_info.unwrap_or_else(default_fake_node_info),
                chain_sync: self.chain_sync,
            })),
            FakeGetInfoBehavior::Error(error) => GetInfoPlan::Ready(Err(error.clone())),
            FakeGetInfoBehavior::Stall => GetInfoPlan::Stall,
        }
    }

    fn settled_after(&self, settle_index: u64) -> Vec<features::mint::SettledInvoice> {
        self.settled
            .iter()
            .filter(|invoice| {
                let index_u64 = u64::try_from(*invoice.settle_index)
                    .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
                index_u64 > settle_index
            })
            .copied()
            .collect()
    }
}

#[cfg(feature = "testing")]
fn default_fake_node_info() -> features::melt::LightningNodeInfo {
    let identity_pubkey = features::melt::NodePubkey::from_hex(
        "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5",
    )
    .unwrap_or_else(|_| unreachable!("2*G is a valid compressed secp256k1 public key"));
    features::melt::LightningNodeInfo {
        network: features::melt::LightningNetwork::Regtest,
        identity_pubkey,
    }
}

#[cfg(feature = "testing")]
struct FakeInvoice {
    payment_hash: database::queries::mint_quotes::PaymentHash,
    amount_satoshis: u64,
    memo: String,
    expiry_seconds: i64,
}

#[cfg(feature = "testing")]
pub struct FakeLightning {
    state: std::sync::Mutex<FakeState>,
    reserves_held: tokio::sync::RwLock<()>,
    invoices_held: tokio::sync::RwLock<()>,
}

#[cfg(feature = "testing")]
impl Default for FakeLightning {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "testing")]
impl FakeLightning {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(FakeState::default()),
            reserves_held: tokio::sync::RwLock::new(()),
            invoices_held: tokio::sync::RwLock::new(()),
        }
    }

    #[must_use]
    pub fn failing(message: impl Into<String>) -> Self {
        let state = FakeState { fail_with: Some(message.into()), ..FakeState::default() };
        Self { state: std::sync::Mutex::new(state), ..Self::new() }
    }

    pub async fn hold_reserve_balances(&self) -> tokio::sync::RwLockWriteGuard<'_, ()> {
        self.reserves_held.write().await
    }

    pub async fn hold_invoices(&self) -> tokio::sync::RwLockWriteGuard<'_, ()> {
        self.invoices_held.write().await
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn clear_failure(&self) {
        let mut state = self.lock_state();
        state.fail_with = None;
    }

    pub fn set_failure(&self, message: impl Into<String>) {
        let mut state = self.lock_state();
        state.fail_with = Some(message.into());
    }

    pub fn settle(&self, payment_hash: database::queries::mint_quotes::PaymentHash) -> u64 {
        let state = self.lock_state();
        let amount = state
            .invoices
            .iter()
            .find(|invoice| invoice.payment_hash == payment_hash)
            .map_or(0, |invoice| invoice.amount_satoshis);
        drop(state);
        self.settle_with_amount(payment_hash, amount)
    }

    pub fn settle_with_amount(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
        amount_paid_satoshis: u64,
    ) -> u64 {
        let mut state = self.lock_state();
        state.next_settle_index += 1;
        let settle_index = database::types::PositiveBigint::try_from(state.next_settle_index)
            .unwrap_or_else(|_| unreachable!("settle_index is positive"));
        let amount_paid_i64 = i64::try_from(amount_paid_satoshis)
            .unwrap_or_else(|_| unreachable!("test settled amount fits in i64"));
        let amount_paid_satoshis = database::types::NonNegativeBigint::try_from(amount_paid_i64)
            .unwrap_or_else(|_| unreachable!("test settled amount is non-negative"));
        let invoice =
            features::mint::SettledInvoice { payment_hash, amount_paid_satoshis, settle_index };
        state.settled.push(invoice);
        state.subscribers.retain(|sender| sender.try_send(Ok(invoice)).is_ok());
        u64::try_from(*settle_index).unwrap_or_else(|_| unreachable!("positive i64 fits in u64"))
    }

    pub fn fail_next_subscribe(&self, message: impl Into<String>) {
        let mut state = self.lock_state();
        state.next_subscribe = NextSubscribe::Fail(message.into());
    }

    pub fn stall_next_subscribe(&self) {
        let mut state = self.lock_state();
        state.next_subscribe = NextSubscribe::Stall;
    }

    pub fn out_of_order_next_subscribe(&self) {
        let mut state = self.lock_state();
        state.next_subscribe = NextSubscribe::OutOfOrder;
    }

    pub fn silent_next_subscribe(&self) {
        let mut state = self.lock_state();
        state.next_subscribe = NextSubscribe::Silent;
    }

    pub fn drop_streams(&self) {
        let mut state = self.lock_state();
        state.subscribers.clear();
    }

    pub fn fail_streams(&self, message: impl Into<String>) {
        let message = message.into();
        let mut state = self.lock_state();
        for sender in state.subscribers.drain(..) {
            drop(sender.try_send(Err(StreamEnded::Rpc(message.clone()))));
        }
    }

    pub fn push_raw_invoice(&self, invoice: features::mint::SettledInvoice) {
        let mut state = self.lock_state();
        state.subscribers.retain(|sender| sender.try_send(Ok(invoice)).is_ok());
    }

    #[must_use]
    pub fn subscribe_cursors(&self) -> Vec<u64> {
        let state = self.lock_state();
        state.subscribe_cursors.clone()
    }

    #[must_use]
    pub fn subscriber_count(&self) -> usize {
        let mut state = self.lock_state();
        state.subscribers.retain(|sender| !sender.is_closed());
        state.subscribers.len()
    }

    #[must_use]
    pub fn last_invoice(
        &self,
    ) -> Option<(database::queries::mint_quotes::PaymentHash, u64, String)> {
        let state = self.lock_state();
        state
            .invoices
            .last()
            .map(|invoice| (invoice.payment_hash, invoice.amount_satoshis, invoice.memo.clone()))
    }

    #[must_use]
    pub fn last_invoice_expiry_seconds(&self) -> Option<i64> {
        let state = self.lock_state();
        state.invoices.last().map(|invoice| invoice.expiry_seconds)
    }

    pub fn set_now(&self, now: Option<time::OffsetDateTime>) {
        let mut state = self.lock_state();
        state.now_override = now;
    }

    pub fn set_node_info(&self, info: features::melt::LightningNodeInfo) {
        let mut state = self.lock_state();
        state.node_info = Some(info);
    }

    pub fn set_chain_sync(&self, chain_sync: ChainSync) {
        let mut state = self.lock_state();
        state.chain_sync = chain_sync;
    }

    pub fn set_node_liveness_error(&self, error: LightningError) {
        let mut state = self.lock_state();
        state.get_info_behavior = FakeGetInfoBehavior::Error(error);
    }

    pub fn stall_node_liveness(&self) {
        let mut state = self.lock_state();
        state.get_info_behavior = FakeGetInfoBehavior::Stall;
    }

    async fn resolve_get_info(plan: GetInfoPlan) -> Result<NodeLiveness, LightningError> {
        match plan {
            GetInfoPlan::Ready(result) => result,
            GetInfoPlan::Stall => std::future::pending().await,
        }
    }

    #[must_use]
    pub fn settled_poll_calls(&self) -> usize {
        self.lock_state().settled_poll_calls
    }

    #[must_use]
    pub fn node_liveness_calls(&self) -> usize {
        self.lock_state().node_liveness_calls
    }

    #[must_use]
    pub fn reserve_balance_calls(&self) -> usize {
        self.lock_state().reserve_balance_calls
    }

    #[must_use]
    pub fn paying_account_calls(&self) -> usize {
        self.lock_state().paying_account_calls
    }

    #[must_use]
    pub fn node_info_snapshot(&self) -> features::melt::LightningNodeInfo {
        let state = self.lock_state();
        state.node_info.unwrap_or_else(default_fake_node_info)
    }

    pub fn set_payment_behavior(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
        behavior: FakePaymentBehavior,
    ) {
        let mut state = self.lock_state();
        drop(state.payment_behaviors.insert(payment_hash, behavior));
    }

    pub fn set_channel_balance_satoshis(&self, satoshis: u64) {
        let mut state = self.lock_state();
        state.reserve_balances.channel_local_satoshis = satoshis;
    }

    pub fn set_paying_account_satoshis(&self, satoshis: Option<u64>) {
        self.lock_state().paying_account_satoshis = satoshis;
    }

    pub fn set_reserve_balances(&self, balances: features::solvency::LndBalances) {
        let mut state = self.lock_state();
        state.reserve_balances = balances;
    }

    pub fn set_tracked_payment(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
        payment_state: PaymentState,
    ) {
        let mut state = self.lock_state();
        drop(state.track_errors.remove(&payment_hash));
        state.tracked_payments.extend([(payment_hash, payment_state)]);
    }

    pub fn set_track_error(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
        error: Option<String>,
    ) {
        let mut state = self.lock_state();
        match error {
            Some(message) => drop(state.track_errors.insert(payment_hash, message)),
            None => drop(state.track_errors.remove(&payment_hash)),
        }
    }

    #[must_use]
    pub fn track_attempts(&self, payment_hash: database::queries::mint_quotes::PaymentHash) -> u32 {
        let state = self.lock_state();
        state.track_attempts.get(&payment_hash).copied().unwrap_or(0)
    }

    #[must_use]
    pub fn payment_attempts(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
    ) -> u32 {
        let state = self.lock_state();
        state.payment_records.get(&payment_hash).map_or(0, |entries| {
            u32::try_from(entries.len())
                .unwrap_or_else(|_| unreachable!("payment attempt count fits in u32"))
        })
    }

    #[must_use]
    pub fn last_payment(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
    ) -> Option<FakePaymentAttempt> {
        let state = self.lock_state();
        state.payment_records.get(&payment_hash).and_then(|entries| entries.last().cloned())
    }
}

#[cfg(feature = "testing")]
impl Lightning for FakeLightning {
    fn add_invoice<'client>(
        &'client self,
        request: InvoiceRequest,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<AddInvoiceOutcome, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            drop(self.invoices_held.read().await);
            let mut state = self.lock_state();
            state.check_failure()?;
            let now = state.now_override.unwrap_or_else(crate::clock::now_utc);
            let Some(expiry_seconds) =
                invoice_expiry_seconds(request.expires_at, now, UNARY_RPC_TIMEOUT)
            else {
                return Ok(AddInvoiceOutcome::Expired);
            };
            state.next_id += 1;
            let id = state.next_id;
            let amount_satoshis = u64::try_from(*request.amount_satoshis)
                .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
            let memo = request
                .memo
                .map_or_else(String::new, |description| description.as_str().to_owned());
            let mut hash_bytes = [0_u8; 32];
            hash_bytes[24..32].copy_from_slice(&id.to_be_bytes());
            let payment_hash = database::queries::mint_quotes::PaymentHash::new(hash_bytes);
            let suffix = encode_bech32_u64(id);
            let raw = format!("lnbcrt{amount_satoshis}n1p0fake{suffix}");
            let bolt11 = database::queries::mint_quotes::Bolt11Invoice::new(raw)
                .unwrap_or_else(|error| unreachable!("fake invoice is valid bolt11: {error}"));
            state.invoices.push(FakeInvoice {
                payment_hash,
                amount_satoshis,
                memo,
                expiry_seconds: *expiry_seconds,
            });
            Ok(AddInvoiceOutcome::Created(CreatedInvoice { request: bolt11, payment_hash }))
        })
    }

    fn settled_invoices_after<'client>(
        &'client self,
        settle_index: u64,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<SettledInvoices, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let mut state = self.lock_state();
            state.settled_poll_calls += 1;
            state.check_failure()?;
            let mut settled = state.settled_after(settle_index);
            settled.sort_unstable_by_key(|invoice| *invoice.settle_index);
            let caught_up = settled.len() <= features::mint::SETTLED_BATCH_MAX;
            settled.truncate(features::mint::SETTLED_BATCH_MAX);
            Ok(SettledInvoices { invoices: settled, caught_up })
        })
    }

    fn track_payment<'client>(
        &'client self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<PaymentState, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let mut state = self.lock_state();
            state.check_failure()?;
            *state.track_attempts.entry(payment_hash).or_insert(0) += 1;
            if let Some(message) = state.track_errors.get(&payment_hash) {
                return Err(LightningError::Rpc(message.clone()));
            }
            Ok(state.tracked_payments.get(&payment_hash).copied().unwrap_or(PaymentState::NotFound))
        })
    }

    fn pay_invoice<'client>(
        &'client self,
        request: PayInvoiceRequest,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<PaymentOutcome, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let mut state = self.lock_state();
            state.check_failure()?;
            state.payment_records.entry(request.payment_hash).or_default().push(
                FakePaymentAttempt {
                    request: request.request,
                    fee_limit_satoshis: request.fee_limit_satoshis,
                },
            );
            let behavior = state
                .payment_behaviors
                .get(&request.payment_hash)
                .cloned()
                .unwrap_or(FakePaymentBehavior::HangInFlight);
            match behavior {
                FakePaymentBehavior::Succeed { preimage, fee_paid_satoshis } => {
                    state.tracked_payments.extend([(
                        request.payment_hash,
                        PaymentState::Succeeded { preimage, fee_paid_satoshis },
                    )]);
                    Ok(PaymentOutcome::Succeeded { preimage, fee_paid_satoshis })
                },
                FakePaymentBehavior::Fail => {
                    let now = state.now_override.unwrap_or_else(crate::clock::now_utc);
                    state.tracked_payments.extend([(
                        request.payment_hash,
                        PaymentState::Failed { created_at: Some(now) },
                    )]);
                    Ok(PaymentOutcome::Failed)
                },
                FakePaymentBehavior::Unavailable => Ok(PaymentOutcome::Unavailable),
                FakePaymentBehavior::HangInFlight => {
                    state.tracked_payments.extend([(request.payment_hash, PaymentState::InFlight)]);
                    Ok(PaymentOutcome::InFlight)
                },
                FakePaymentBehavior::Error(message) => Err(LightningError::Rpc(message)),
            }
        })
    }

    fn subscribe_settled<'client>(
        &'client self,
        settle_index: u64,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<SettledStream, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let plan = {
                let mut state = self.lock_state();
                state.subscribe_cursors.push(settle_index);
                let next_mode = std::mem::take(&mut state.next_subscribe);
                match next_mode {
                    NextSubscribe::Stall => SubscribePlan::Stall,
                    NextSubscribe::Fail(message) => {
                        SubscribePlan::Ready(Err(LightningError::Rpc(message)))
                    },
                    NextSubscribe::Normal | NextSubscribe::OutOfOrder | NextSubscribe::Silent => {
                        if let Err(error) = state.check_failure() {
                            SubscribePlan::Ready(Err(error))
                        } else {
                            let mut backlog = state.settled_after(settle_index);
                            let answer = if matches!(next_mode, NextSubscribe::Silent)
                                && backlog.is_empty()
                            {
                                ChannelAnswer::Silent
                            } else {
                                ChannelAnswer::Answered
                            };
                            if matches!(next_mode, NextSubscribe::OutOfOrder) {
                                backlog.sort_unstable_by_key(|invoice| {
                                    std::cmp::Reverse(*invoice.settle_index)
                                });
                            } else {
                                backlog.sort_unstable_by_key(|invoice| *invoice.settle_index);
                            }
                            let capacity = backlog.len().saturating_add(256);
                            let (sender, receiver) = tokio::sync::mpsc::channel(capacity);
                            for invoice in backlog {
                                let sent = sender.try_send(Ok(invoice));
                                assert!(sent.is_ok(), "backlog fits inside channel capacity");
                            }
                            state.subscribers.retain(|existing| !existing.is_closed());
                            state.subscribers.push(sender);
                            SubscribePlan::Ready(Ok(SettledStream::channel(
                                receiver,
                                settle_index,
                                answer,
                            )))
                        }
                    },
                }
            };
            match plan {
                SubscribePlan::Stall => std::future::pending().await,
                SubscribePlan::Ready(result) => result,
            }
        })
    }

    fn node_info<'client>(
        &'client self,
    ) -> std::pin::Pin<
        Box<
            dyn Future<Output = Result<features::melt::LightningNodeInfo, LightningError>>
                + Send
                + 'client,
        >,
    > {
        Box::pin(async move {
            let plan = self.lock_state().get_info_plan();
            Self::resolve_get_info(plan).await?.into_synced_info()
        })
    }

    fn node_liveness<'client>(
        &'client self,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<NodeLiveness, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let plan = {
                let mut state = self.lock_state();
                state.node_liveness_calls += 1;
                state.get_info_plan()
            };
            Self::resolve_get_info(plan).await
        })
    }
}

#[cfg(feature = "testing")]
impl features::solvency::ReserveBalance for FakeLightning {
    fn reserve_balances(&self) -> features::solvency::ReserveBalanceFuture<'_> {
        Box::pin(async move {
            self.lock_state().reserve_balance_calls += 1;
            drop(self.reserves_held.read().await);
            let state = self.lock_state();
            state.check_failure().map_err(|error| {
                features::solvency::ReserveBalanceError::Unavailable(error.to_string())
            })?;
            Ok(state.reserve_balances)
        })
    }
}

#[cfg(feature = "testing")]
impl features::solvency::PayingAccount for FakeLightning {
    fn balance_satoshis(&self) -> features::solvency::PayingAccountFuture<'_> {
        Box::pin(async move {
            let mut state = self.lock_state();
            state.paying_account_calls += 1;
            state.paying_account_satoshis.ok_or_else(|| {
                features::solvency::ReserveBalanceError::Unavailable("no paying account".to_owned())
            })
        })
    }
}

#[cfg(feature = "testing")]
fn encode_bech32_u64(mut value: u64) -> String {
    const ALPHABET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";
    const DIGITS_MAX: usize = 13;
    const _: () = assert!(DIGITS_MAX * 5 >= 64);
    let mut digits = Vec::with_capacity(DIGITS_MAX);
    for _ in 0..DIGITS_MAX {
        let nibble = usize::try_from(value & 0x1f)
            .unwrap_or_else(|_| unreachable!("5-bit value fits in usize"));
        digits.push(ALPHABET[nibble]);
        value >>= 5;
        if value == 0 {
            break;
        }
    }
    assert_eq!(value, 0);
    digits.reverse();
    String::from_utf8(digits).unwrap_or_else(|_| unreachable!("bech32 alphabet is ASCII"))
}

#[cfg(test)]
mod tests {
    use crate::lightning::Lightning as _;
    use base64::Engine as _;
    use rustls::client::danger::ServerCertVerifier as _;
    use rustls::pki_types::pem::PemObject as _;

    #[tokio::test(start_paused = true)]
    async fn balance_rpc_bounds_a_stalled_request() {
        let start = tokio::time::Instant::now();
        let request = std::future::pending();
        let result =
            crate::lightning::balance_rpc::<()>("WalletBalance", "onchain:read", request).await;
        assert_eq!(start.elapsed(), crate::lightning::PROBE_TIMEOUT);
        assert_eq!(result.unwrap_err().to_string(), "LND RPC error: WalletBalance timed out");
    }

    const PINNED_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIB2jCCAYCgAwIBAgICEAEwCgYIKoZIzj0EAwIwRjEfMB0GA1UECgwWbG5kIGF1
dG9nZW5lcmF0ZWQgY2VydDEjMCEGA1UEAwwac2VyaWFsbWludC10ZXN0LWxuZC1w
aW5uZWQwHhcNMjAwMTAxMDAwMDAwWhcNNDkxMjMxMjM1OTU5WjBGMR8wHQYDVQQK
DBZsbmQgYXV0b2dlbmVyYXRlZCBjZXJ0MSMwIQYDVQQDDBpzZXJpYWxtaW50LXRl
c3QtbG5kLXBpbm5lZDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABBIqqQU6jLpB
2YSueBNRjDE+Q7XV1DNIjtkT3pFRXjU96sKix4aJfCY+xE9i+nfs2gqbV4mIkcxt
reTXqEoeMSGjXjBcMA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/BAQDAgKkMBoG
A1UdEQQTMBGCCWxvY2FsaG9zdIcEfwAAATAdBgNVHQ4EFgQU/Ii7IkCg+TJDZHvo
Btzl19Pa8F8wCgYIKoZIzj0EAwIDSAAwRQIgOhkh5637I01w0UDiw8lElwsqvbgi
olkbfWkBjr3YAr4CIQD0rAqMtNNuA77AXRtPtbWz1IBQtBs9ihqjzFU6P0vIVg==
-----END CERTIFICATE-----
";

    const THIRD_CERT_PEM: &str = "\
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

    const EXPIRED_2021_CERT_PEM: &str = "\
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

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SubscribeMode {
        Normal,
        Stall,
        OutOfOrder,
        CloseAfterSnapshot,
    }

    struct MockLnd {
        expected_macaroon: String,
        expected_pay_macaroon: Option<String>,
        pay_channel_balance_error: Option<tonic::Status>,
        invoices: std::sync::Arc<std::sync::Mutex<Vec<crate::lightning::lnrpc::Invoice>>>,
        list_calls: std::sync::Arc<std::sync::Mutex<Vec<(u64, bool)>>>,
        live: tokio::sync::broadcast::Sender<Result<crate::lightning::lnrpc::Invoice, tonic::Code>>,
        base_add_index: u64,
        forward_page_limit: Option<usize>,
        subscribe_mode: SubscribeMode,
        list_delay: Option<std::time::Duration>,
        stall_list_offset: bool,
        ignore_max_invoices: bool,
        channel_balance_satoshis: std::sync::Arc<std::sync::Mutex<Option<u64>>>,
        channel_pending_open_satoshis: std::sync::Arc<std::sync::Mutex<Option<u64>>>,
        channel_unsettled_satoshis: std::sync::Arc<std::sync::Mutex<Option<u64>>>,
        pending_channels_limbo_balance: std::sync::Arc<std::sync::Mutex<i64>>,
        wallet_confirmed_balance: std::sync::Arc<std::sync::Mutex<i64>>,
        wallet_unconfirmed_balance: std::sync::Arc<std::sync::Mutex<i64>>,
        granted_permissions: Vec<(String, String)>,
        synced_to_chain: bool,
    }

    impl MockLnd {
        fn new(
            invoices: std::sync::Arc<std::sync::Mutex<Vec<crate::lightning::lnrpc::Invoice>>>,
        ) -> Self {
            let (live, _) = tokio::sync::broadcast::channel(32);
            let granted_permissions = crate::lightning::REQUIRED_MACAROON_PERMISSIONS
                .iter()
                .chain([&("onchain", "read")])
                .map(|&(entity, action)| (entity.to_owned(), action.to_owned()))
                .collect();
            Self {
                expected_macaroon: "deadbeef".to_owned(),
                expected_pay_macaroon: None,
                pay_channel_balance_error: None,
                invoices,
                list_calls: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
                live,
                base_add_index: 0,
                forward_page_limit: None,
                subscribe_mode: SubscribeMode::Normal,
                list_delay: None,
                stall_list_offset: false,
                ignore_max_invoices: false,
                channel_balance_satoshis: std::sync::Arc::new(std::sync::Mutex::new(Some(123_456))),
                channel_pending_open_satoshis: std::sync::Arc::new(std::sync::Mutex::new(Some(0))),
                channel_unsettled_satoshis: std::sync::Arc::new(std::sync::Mutex::new(Some(0))),
                pending_channels_limbo_balance: std::sync::Arc::new(std::sync::Mutex::new(0)),
                wallet_confirmed_balance: std::sync::Arc::new(std::sync::Mutex::new(0)),
                wallet_unconfirmed_balance: std::sync::Arc::new(std::sync::Mutex::new(0)),
                granted_permissions,
                synced_to_chain: true,
            }
        }

        fn has_permission(&self, entity: &str, action: &str) -> bool {
            self.granted_permissions.iter().any(|(e, a)| e == entity && a == action)
        }

        fn check_macaroon<T>(&self, request: &tonic::Request<T>) -> Result<(), tonic::Status> {
            let actual = request.metadata().get("macaroon").and_then(|value| value.to_str().ok());
            if actual != Some(self.expected_macaroon.as_str()) {
                return Err(tonic::Status::unauthenticated("wrong macaroon"));
            }
            Ok(())
        }
    }

    #[tonic::async_trait]
    impl crate::lightning::lnrpc::lightning_server::Lightning for MockLnd {
        async fn query_routes(
            &self,
            request: tonic::Request<crate::lightning::lnrpc::QueryRoutesRequest>,
        ) -> Result<tonic::Response<crate::lightning::lnrpc::QueryRoutesResponse>, tonic::Status>
        {
            self.check_macaroon(&request)?;
            let query = request.into_inner();
            if query.amt_msat == 9_510 {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                return Err(tonic::Status::deadline_exceeded("query routes stalled"));
            }
            if query.amt_msat == 9_511 {
                return Err(tonic::Status::unavailable("lnd restarting"));
            }
            if query.amt_msat == 9_512 {
                return Err(tonic::Status::permission_denied("missing info:read"));
            }
            if query.amt_msat == 9_513 {
                return Err(tonic::Status::not_found("unable to find a path to destination"));
            }
            assert_eq!(query.final_cltv_delta, 144);
            assert_eq!(query.fee_limit.unwrap().fixed_msat, 2_000);
            let fee = if query.amt_msat == 9_504 { 2_001 } else { 1_001 };
            let route = crate::lightning::lnrpc::Route {
                total_time_lock: 800_144,
                total_amt_msat: query.amt_msat + fee,
                total_fees_msat: fee,
                hops: vec![
                    crate::lightning::lnrpc::Hop {
                        chan_id: 42,
                        fee_msat: fee,
                        amt_to_forward_msat: query.amt_msat,
                        ..Default::default()
                    },
                    crate::lightning::lnrpc::Hop {
                        pub_key: query.pub_key,
                        amt_to_forward_msat: if query.amt_msat == 9_506 {
                            9_501
                        } else {
                            query.amt_msat
                        },
                        ..Default::default()
                    },
                ],
            };
            Ok(tonic::Response::new(crate::lightning::lnrpc::QueryRoutesResponse {
                routes: vec![route],
            }))
        }

        async fn get_info(
            &self,
            request: tonic::Request<crate::lightning::lnrpc::GetInfoRequest>,
        ) -> Result<tonic::Response<crate::lightning::lnrpc::GetInfoResponse>, tonic::Status>
        {
            self.check_macaroon(&request)?;
            if !self.has_permission("info", "read") {
                return Err(tonic::Status::unknown("permission denied"));
            }
            Ok(tonic::Response::new(crate::lightning::lnrpc::GetInfoResponse {
                identity_pubkey:
                    "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798".to_owned(),
                synced_to_chain: self.synced_to_chain,
                chains: vec![crate::lightning::lnrpc::Chain {
                    chain: "bitcoin".to_owned(),
                    network: "regtest".to_owned(),
                }],
            }))
        }

        async fn add_invoice(
            &self,
            request: tonic::Request<crate::lightning::lnrpc::Invoice>,
        ) -> Result<tonic::Response<crate::lightning::lnrpc::AddInvoiceResponse>, tonic::Status>
        {
            self.check_macaroon(&request)?;
            let inner = request.into_inner();
            let mut invoices =
                self.invoices.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let add_index = u64::try_from(invoices.len()).unwrap() + 1;
            let mut r_hash = vec![0_u8; 32];
            r_hash[31] = u8::try_from(add_index).unwrap();
            let suffix = crate::lightning::encode_bech32_u64(add_index);
            let payment_request = format!("lnbcrt{}n1p0mck{suffix}", inner.value);
            invoices.push(crate::lightning::lnrpc::Invoice {
                memo: inner.memo,
                r_hash: r_hash.clone(),
                value: inner.value,
                payment_request: payment_request.clone(),
                expiry: inner.expiry,
                settle_index: 0,
                amt_paid_sat: 0,
                state: crate::lightning::lnrpc::invoice::InvoiceState::Open.into(),
            });
            Ok(tonic::Response::new(crate::lightning::lnrpc::AddInvoiceResponse {
                r_hash,
                payment_request,
                add_index,
            }))
        }

        async fn list_invoices(
            &self,
            request: tonic::Request<crate::lightning::lnrpc::ListInvoiceRequest>,
        ) -> Result<tonic::Response<crate::lightning::lnrpc::ListInvoiceResponse>, tonic::Status>
        {
            self.check_macaroon(&request)?;
            if let Some(delay) = self.list_delay {
                tokio::time::sleep(delay).await;
            }
            let inner = request.into_inner();
            self.list_calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((inner.index_offset, inner.reversed));
            let all = self.invoices.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let total = all.len();
            let max_count = usize::try_from(inner.num_max_invoices).unwrap();
            let (invoices, first_index_offset, last_index_offset) = if inner.reversed {
                let end = if inner.index_offset == 0 {
                    total
                } else {
                    usize::try_from(inner.index_offset.saturating_sub(self.base_add_index + 1))
                        .unwrap()
                        .min(total)
                };
                let start = end.saturating_sub(max_count);
                let page = all[start..end].to_vec();
                let first = if page.is_empty() {
                    0
                } else if self.stall_list_offset {
                    if inner.index_offset == 0 { 2 } else { inner.index_offset }
                } else {
                    self.base_add_index + u64::try_from(start).unwrap() + 1
                };
                let last = if page.is_empty() {
                    0
                } else {
                    self.base_add_index + u64::try_from(end).unwrap()
                };
                (page, first, last)
            } else {
                let effective_max = if self.ignore_max_invoices {
                    total
                } else {
                    self.forward_page_limit.map_or(max_count, |limit| limit.min(max_count))
                };
                let start = usize::try_from(inner.index_offset.saturating_sub(self.base_add_index))
                    .unwrap()
                    .min(total);
                let end = start.saturating_add(effective_max).min(total);
                let page = all[start..end].to_vec();
                let first = if page.is_empty() {
                    0
                } else {
                    self.base_add_index + u64::try_from(start).unwrap() + 1
                };
                let last = if self.stall_list_offset || page.is_empty() {
                    inner.index_offset
                } else {
                    self.base_add_index + u64::try_from(end).unwrap()
                };
                (page, first, last)
            };
            drop(all);
            Ok(tonic::Response::new(crate::lightning::lnrpc::ListInvoiceResponse {
                invoices,
                last_index_offset,
                first_index_offset,
            }))
        }

        type SubscribeInvoicesStream = std::pin::Pin<
            Box<
                dyn tokio_stream::Stream<
                        Item = Result<crate::lightning::lnrpc::Invoice, tonic::Status>,
                    > + Send,
            >,
        >;

        async fn subscribe_invoices(
            &self,
            request: tonic::Request<crate::lightning::lnrpc::InvoiceSubscription>,
        ) -> Result<tonic::Response<Self::SubscribeInvoicesStream>, tonic::Status> {
            self.check_macaroon(&request)?;
            let after = request.into_inner().settle_index;
            let mut live_receiver = self.live.subscribe();
            let mut snapshot: Vec<_> = if after == 0 {
                Vec::new()
            } else {
                self.invoices
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .iter()
                    .filter(|invoice| invoice.settle_index > after)
                    .cloned()
                    .collect()
            };
            if self.subscribe_mode == SubscribeMode::OutOfOrder {
                snapshot.sort_unstable_by_key(|invoice| std::cmp::Reverse(invoice.settle_index));
            } else {
                snapshot.sort_unstable_by_key(|invoice| invoice.settle_index);
            }
            let mode = self.subscribe_mode;
            let (sender, mut receiver) = tokio::sync::mpsc::channel(16);
            tokio::spawn(async move {
                if mode != SubscribeMode::Stall {
                    for invoice in snapshot {
                        if sender.send(Ok(invoice)).await.is_err() {
                            return;
                        }
                    }
                    if mode == SubscribeMode::CloseAfterSnapshot {
                        return;
                    }
                    while let Ok(item) = live_receiver.recv().await {
                        let message = match item {
                            Ok(invoice) => Ok(invoice),
                            Err(code) => Err(tonic::Status::new(code, "injected stream error")),
                        };
                        if sender.send(message).await.is_err() {
                            return;
                        }
                    }
                }
                std::future::pending::<()>().await;
            });
            let first = receiver.recv().await.transpose()?;
            let first = tokio_stream::iter(first.map(Ok));
            let rest = tokio_stream::wrappers::ReceiverStream::new(receiver);
            Ok(tonic::Response::new(Box::pin(tokio_stream::StreamExt::chain(first, rest))))
        }

        async fn channel_balance(
            &self,
            request: tonic::Request<crate::lightning::lnrpc::ChannelBalanceRequest>,
        ) -> Result<tonic::Response<crate::lightning::lnrpc::ChannelBalanceResponse>, tonic::Status>
        {
            let actual = request.metadata().get("macaroon").and_then(|value| value.to_str().ok());
            let is_pay = self.expected_pay_macaroon.as_deref().is_some()
                && actual == self.expected_pay_macaroon.as_deref();
            if is_pay {
                if let Some(status) = &self.pay_channel_balance_error {
                    return Err(status.clone());
                }
            } else {
                self.check_macaroon(&request)?;
            }
            if !self.has_permission("offchain", "read") {
                return Err(tonic::Status::unknown("permission denied"));
            }
            let sat = *self
                .channel_balance_satoshis
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let pending_open_sat = *self
                .channel_pending_open_satoshis
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let unsettled_sat = *self
                .channel_unsettled_satoshis
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let local_balance = sat
                .map(|sat| crate::lightning::lnrpc::Amount { sat, msat: sat.saturating_mul(1000) });
            let pending_open_local_balance = pending_open_sat
                .map(|sat| crate::lightning::lnrpc::Amount { sat, msat: sat.saturating_mul(1000) });
            let unsettled_local_balance = unsettled_sat
                .map(|sat| crate::lightning::lnrpc::Amount { sat, msat: sat.saturating_mul(1000) });
            Ok(tonic::Response::new(crate::lightning::lnrpc::ChannelBalanceResponse {
                local_balance,
                unsettled_local_balance,
                pending_open_local_balance,
            }))
        }

        async fn wallet_balance(
            &self,
            request: tonic::Request<crate::lightning::lnrpc::WalletBalanceRequest>,
        ) -> Result<tonic::Response<crate::lightning::lnrpc::WalletBalanceResponse>, tonic::Status>
        {
            self.check_macaroon(&request)?;
            if !self.has_permission("onchain", "read") {
                return Err(tonic::Status::unknown("permission denied"));
            }
            let confirmed_balance = *self
                .wallet_confirmed_balance
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let unconfirmed_balance = *self
                .wallet_unconfirmed_balance
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Ok(tonic::Response::new(crate::lightning::lnrpc::WalletBalanceResponse {
                confirmed_balance,
                unconfirmed_balance,
            }))
        }

        async fn pending_channels(
            &self,
            request: tonic::Request<super::lnrpc::PendingChannelsRequest>,
        ) -> Result<tonic::Response<super::lnrpc::PendingChannelsResponse>, tonic::Status> {
            self.check_macaroon(&request)?;
            if !self.has_permission("offchain", "read") {
                return Err(tonic::Status::unknown("permission denied"));
            }
            let total_limbo_balance = *self
                .pending_channels_limbo_balance
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Ok(tonic::Response::new(crate::lightning::lnrpc::PendingChannelsResponse {
                total_limbo_balance,
            }))
        }

        async fn check_macaroon_permissions(
            &self,
            request: tonic::Request<crate::lightning::lnrpc::CheckMacPermRequest>,
        ) -> Result<tonic::Response<crate::lightning::lnrpc::CheckMacPermResponse>, tonic::Status>
        {
            self.check_macaroon(&request)?;
            let inner = request.into_inner();
            let valid = inner
                .permissions
                .iter()
                .all(|permission| self.has_permission(&permission.entity, &permission.action));
            Ok(tonic::Response::new(crate::lightning::lnrpc::CheckMacPermResponse { valid }))
        }
    }

    #[test]
    fn config_parsers_validate_endpoint_certificate_and_macaroon() {
        assert_eq!(
            "https://127.0.0.1:10009"
                .parse::<crate::lightning::LndEndpoint>()
                .unwrap()
                .uri()
                .scheme_str(),
            Some("https")
        );
        assert_eq!(
            "https://127.0.0.1:10009/"
                .parse::<crate::lightning::LndEndpoint>()
                .unwrap()
                .uri()
                .path(),
            "/"
        );
        assert_eq!(
            "http://127.0.0.1:10009".parse::<crate::lightning::LndEndpoint>(),
            Err(crate::lightning::LndEndpointError::SchemeNotHttps)
        );
        assert_eq!(
            "ftp://127.0.0.1:10009".parse::<crate::lightning::LndEndpoint>(),
            Err(crate::lightning::LndEndpointError::SchemeNotHttps)
        );
        assert_eq!(
            "https://user:pass@127.0.0.1:10009".parse::<crate::lightning::LndEndpoint>(),
            Err(crate::lightning::LndEndpointError::ContainsCredentials)
        );
        assert_eq!(
            "https://127.0.0.1:10009/v1".parse::<crate::lightning::LndEndpoint>(),
            Err(crate::lightning::LndEndpointError::ContainsPath)
        );
        assert_eq!(
            "https://127.0.0.1:10009?x=1".parse::<crate::lightning::LndEndpoint>(),
            Err(crate::lightning::LndEndpointError::ContainsQuery)
        );

        let pem = "-----BEGIN CERTIFICATE-----\nZmFrZQ==\n-----END CERTIFICATE-----\n";
        let pem_two = "-----BEGIN CERTIFICATE-----\nbmV4dA==\n-----END CERTIFICATE-----\n";
        let pem_three = "-----BEGIN CERTIFICATE-----\ndGhpcmQ=\n-----END CERTIFICATE-----\n";
        let encoded = base64::engine::general_purpose::STANDARD.encode(pem);
        let parsed: crate::lightning::LndTlsCertificate = encoded.parse().unwrap();
        assert_eq!(parsed.certificates().len(), 1);
        assert_eq!(parsed.certificates()[0].as_ref(), b"fake");
        let two_pem = base64::engine::general_purpose::STANDARD.encode(format!("{pem}{pem_two}"));
        let two_parsed: crate::lightning::LndTlsCertificate = two_pem.parse().unwrap();
        assert_eq!(two_parsed.certificates().len(), 2);
        assert_eq!(two_parsed.certificates()[0].as_ref(), b"fake");
        assert_eq!(two_parsed.certificates()[1].as_ref(), b"next");
        assert_eq!(
            "not-base64!".parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotBase64)
        );
        assert_eq!(
            "".parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::Empty)
        );
        let not_utf8 = base64::engine::general_purpose::STANDARD.encode([0xff_u8, 0xfe]);
        assert_eq!(
            not_utf8.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotUtf8)
        );
        let not_pem = base64::engine::general_purpose::STANDARD.encode("plain text");
        assert_eq!(
            not_pem.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let inverted_pem = base64::engine::general_purpose::STANDARD
            .encode("-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\n");
        assert_eq!(
            inverted_pem.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let empty_pem_body = base64::engine::general_purpose::STANDARD
            .encode("-----BEGIN CERTIFICATE-----\n\n-----END CERTIFICATE-----\n");
        assert_eq!(
            empty_pem_body.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let bad_pem_body = base64::engine::general_purpose::STANDARD
            .encode("-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----\n");
        assert_eq!(
            bad_pem_body.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let duplicate_pem = base64::engine::general_purpose::STANDARD.encode(format!("{pem}{pem}"));
        assert_eq!(
            duplicate_pem.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::DuplicateCertificate)
        );
        let three_pem =
            base64::engine::general_purpose::STANDARD.encode(format!("{pem}{pem_two}{pem_three}"));
        assert_eq!(
            three_pem.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::TooManyCertificates)
        );
        let trailing_bad_pem = base64::engine::general_purpose::STANDARD
            .encode(format!("{pem}-----BEGIN CERTIFICATE-----\n"));
        assert_eq!(
            trailing_bad_pem.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let private_key_pem =
            "-----BEGIN EC PRIVATE KEY-----\nZmFrZQ==\n-----END EC PRIVATE KEY-----\n";
        let key_then_cert =
            base64::engine::general_purpose::STANDARD.encode(format!("{private_key_pem}{pem}"));
        assert_eq!(
            key_then_cert.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let cert_then_key =
            base64::engine::general_purpose::STANDARD.encode(format!("{pem}{private_key_pem}"));
        assert_eq!(
            cert_then_key.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let two_certs_then_key = base64::engine::general_purpose::STANDARD
            .encode(format!("{pem}{pem_two}{private_key_pem}"));
        assert_eq!(
            two_certs_then_key.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let encrypted_key_pem = "-----BEGIN ENCRYPTED PRIVATE KEY-----\nZmFrZQ==\n\
            -----END ENCRYPTED PRIVATE KEY-----\n";
        let unknown_section_pem =
            base64::engine::general_purpose::STANDARD.encode(format!("{encrypted_key_pem}{pem}"));
        assert_eq!(
            unknown_section_pem.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let dangling_begin_pem = base64::engine::general_purpose::STANDARD
            .encode(format!("-----BEGIN ENCRYPTED PRIVATE KEY-----\n{pem}"));
        assert_eq!(
            dangling_begin_pem.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let stray_end_pem = base64::engine::general_purpose::STANDARD
            .encode(format!("{pem}-----END CERTIFICATE-----\n"));
        assert_eq!(
            stray_end_pem.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );
        let crlf_pem = "-----BEGIN CERTIFICATE-----\r\nZmFrZQ==\r\n-----END CERTIFICATE-----\r\n";
        let crlf_encoded = base64::engine::general_purpose::STANDARD.encode(crlf_pem);
        let crlf_parsed: crate::lightning::LndTlsCertificate = crlf_encoded.parse().unwrap();
        assert_eq!(crlf_parsed.certificates()[0].as_ref(), b"fake");
        let header = "-----BEGIN CERTIFICATE-----\n";
        let footer = "\n-----END CERTIFICATE-----\n";
        let max_body = format!("{}\n", "A".repeat(32_768 - header.len() - footer.len() - 1));
        let max_pem = format!("{header}{max_body}{footer}");
        assert_eq!(max_pem.len(), 32_768);
        let max_encoded = base64::engine::general_purpose::STANDARD.encode(&max_pem);
        assert_eq!(max_encoded.len(), 43_692);
        assert_eq!(
            max_encoded.parse::<crate::lightning::LndTlsCertificate>().unwrap().certificates()[0]
                .len(),
            24_534
        );
        let too_large_pem = format!("{header}{max_body}A{footer}");
        let too_large_encoded = base64::engine::general_purpose::STANDARD.encode(&too_large_pem);
        assert_eq!(
            too_large_encoded.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::TooLarge)
        );
        let oversized_raw = "!".repeat(43_693);
        assert_eq!(
            oversized_raw.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::TooLarge)
        );

        let macaroon: crate::lightning::LndMacaroon = "020103AbCd".parse().unwrap();
        assert_eq!(format!("{macaroon:?}"), "LndMacaroon(..)");
        let metadata = macaroon.metadata_value();
        assert!(metadata.is_sensitive());
        assert!(!format!("{metadata:?}").contains("020103abcd"));
        assert!("a".repeat(8192).parse::<crate::lightning::LndMacaroon>().is_ok());
        assert_eq!(
            "a".repeat(8194).parse::<crate::lightning::LndMacaroon>().unwrap_err(),
            crate::lightning::LndMacaroonError::TooLong
        );
        assert_eq!(
            "".parse::<crate::lightning::LndMacaroon>().unwrap_err(),
            crate::lightning::LndMacaroonError::Empty
        );
        assert_eq!(
            "abc".parse::<crate::lightning::LndMacaroon>().unwrap_err(),
            crate::lightning::LndMacaroonError::NotHexadecimal
        );
        assert_eq!(
            "zzzz".parse::<crate::lightning::LndMacaroon>().unwrap_err(),
            crate::lightning::LndMacaroonError::NotHexadecimal
        );

        let overflow_invoice = crate::lightning::lnrpc::Invoice {
            r_hash: vec![0xaa; 32],
            settle_index: u64::MAX,
            amt_paid_sat: 10,
            state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
            ..Default::default()
        };
        assert!(crate::lightning::parse_settled_invoice(&overflow_invoice, 0).is_err());

        let zero_index_invoice = crate::lightning::lnrpc::Invoice {
            r_hash: vec![0xaa; 32],
            settle_index: 0,
            amt_paid_sat: 10,
            state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
            ..Default::default()
        };
        assert!(crate::lightning::parse_settled_invoice(&zero_index_invoice, 0).is_err());

        let unknown_state_invoice = crate::lightning::lnrpc::Invoice {
            r_hash: vec![0xaa; 32],
            settle_index: 1,
            amt_paid_sat: 10,
            state: 99,
            ..Default::default()
        };
        assert!(crate::lightning::parse_settled_invoice(&unknown_state_invoice, 0).is_err());
    }

    #[tokio::test]
    async fn lnd_client_speaks_add_list_and_subscribe_with_macaroon() {
        let invoices = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mock = MockLnd::new(std::sync::Arc::clone(&invoices));
        let (client, server) = start_mock_lnd(mock).await;

        let expires_at = crate::clock::now_utc() + time::Duration::minutes(10);
        let crate::lightning::AddInvoiceOutcome::Created(first) = client
            .add_invoice(crate::lightning::InvoiceRequest {
                amount_satoshis: database::types::PositiveBigint::try_from(50).unwrap(),
                memo: Some(
                    database::queries::mint_quotes::QuoteDescription::new("one".to_owned())
                        .unwrap(),
                ),
                expires_at,
            })
            .await
            .unwrap()
        else {
            panic!("expected created invoice");
        };
        let crate::lightning::AddInvoiceOutcome::Created(second) = client
            .add_invoice(crate::lightning::InvoiceRequest {
                amount_satoshis: database::types::PositiveBigint::try_from(75).unwrap(),
                memo: Some(
                    database::queries::mint_quotes::QuoteDescription::new("two".to_owned())
                        .unwrap(),
                ),
                expires_at,
            })
            .await
            .unwrap()
        else {
            panic!("expected created invoice");
        };
        let lnd_now = crate::clock::now_utc().unix_timestamp();
        assert_eq!(first.request.as_str(), "lnbcrt50n1p0mckp");
        assert_eq!(second.request.as_str(), "lnbcrt75n1p0mckz");
        {
            let guard = invoices.lock().unwrap();
            assert_eq!(guard[0].memo, "one");
            assert_eq!(guard[0].value, 50);
            assert!(guard[0].expiry > 0);
            assert!(lnd_now + guard[0].expiry <= expires_at.unix_timestamp());
            assert_eq!(guard[1].memo, "two");
            assert_eq!(guard[1].value, 75);
            assert!(guard[1].expiry > 0);
            assert!(lnd_now + guard[1].expiry <= expires_at.unix_timestamp());
        }

        assert_eq!(
            client.settled_invoices_after(0).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: true }
        );

        {
            let mut guard = invoices.lock().unwrap();
            guard[0].state = crate::lightning::lnrpc::invoice::InvoiceState::Settled.into();
            guard[0].settle_index = 1;
            guard[0].amt_paid_sat = 50;
        }
        let batch_one = client.settled_invoices_after(0).await.unwrap();
        assert_eq!(
            batch_one,
            crate::lightning::SettledInvoices {
                invoices: vec![features::mint::SettledInvoice {
                    payment_hash: first.payment_hash,
                    amount_paid_satoshis: database::types::NonNegativeBigint::try_from(50).unwrap(),
                    settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
                }],
                caught_up: true,
            }
        );

        {
            let mut guard = invoices.lock().unwrap();
            guard[1].state = crate::lightning::lnrpc::invoice::InvoiceState::Settled.into();
            guard[1].settle_index = 2;
            guard[1].amt_paid_sat = 75;
        }
        let batch_two = client.settled_invoices_after(1).await.unwrap();
        assert_eq!(
            batch_two,
            crate::lightning::SettledInvoices {
                invoices: vec![features::mint::SettledInvoice {
                    payment_hash: second.payment_hash,
                    amount_paid_satoshis: database::types::NonNegativeBigint::try_from(75).unwrap(),
                    settle_index: database::types::PositiveBigint::try_from(2).unwrap(),
                }],
                caught_up: true,
            }
        );

        server.abort();
    }

    #[tokio::test]
    async fn reserve_balances_preserve_channel_when_wallet_access_is_denied() {
        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        mock.granted_permissions.retain(|(entity, _)| entity != "onchain");
        let (client, server) = start_mock_lnd(mock).await;
        client.probe().await.unwrap();
        let error =
            features::solvency::ReserveBalance::reserve_balances(&client).await.unwrap_err();
        assert!(matches!(
            error,
            features::solvency::ReserveBalanceError::WalletUnavailable {
                channel_local_satoshis: 123_456,
                ..
            }
        ));
        assert!(error.to_string().contains("onchain:read"), "{error}");
        server.abort();
    }

    #[tokio::test]
    async fn reserve_balances_aggregates_channel_and_wallet_balances_and_validates_responses() {
        let invoices = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mock = MockLnd::new(invoices);
        let local = std::sync::Arc::clone(&mock.channel_balance_satoshis);
        let pending_open = std::sync::Arc::clone(&mock.channel_pending_open_satoshis);
        let unsettled = std::sync::Arc::clone(&mock.channel_unsettled_satoshis);
        let limbo = std::sync::Arc::clone(&mock.pending_channels_limbo_balance);
        let confirmed = std::sync::Arc::clone(&mock.wallet_confirmed_balance);
        let unconfirmed = std::sync::Arc::clone(&mock.wallet_unconfirmed_balance);
        *local.lock().unwrap() = Some(100_000);
        *pending_open.lock().unwrap() = Some(25_000);
        *unsettled.lock().unwrap() = Some(5_000);
        *limbo.lock().unwrap() = 15_000;
        *confirmed.lock().unwrap() = 40_000;
        *unconfirmed.lock().unwrap() = 10_000;

        let (client, server) = start_mock_lnd(mock).await;

        let balances = features::solvency::ReserveBalance::reserve_balances(&client).await.unwrap();
        assert_eq!(
            balances,
            features::solvency::LndBalances {
                channel_local_satoshis: 100_000,
                channel_pending_open_satoshis: Some(25_000),
                channel_unsettled_satoshis: Some(5_000),
                channel_limbo_satoshis: 15_000,
                onchain_confirmed_satoshis: 40_000,
                onchain_unconfirmed_satoshis: 10_000,
            }
        );
        *pending_open.lock().unwrap() = None;
        *unsettled.lock().unwrap() = None;
        let optional_absent =
            features::solvency::ReserveBalance::reserve_balances(&client).await.unwrap();
        assert_eq!(optional_absent.channel_pending_open_satoshis, None);
        assert_eq!(optional_absent.channel_unsettled_satoshis, None);

        *limbo.lock().unwrap() = -1;
        assert!(matches!(
            features::solvency::ReserveBalance::reserve_balances(&client).await,
            Err(features::solvency::ReserveBalanceError::Unavailable(_))
        ));
        *limbo.lock().unwrap() = 0;

        *confirmed.lock().unwrap() = -1;
        assert!(matches!(
            features::solvency::ReserveBalance::reserve_balances(&client).await,
            Err(features::solvency::ReserveBalanceError::WalletUnavailable { .. })
        ));
        *confirmed.lock().unwrap() = 0;

        *unconfirmed.lock().unwrap() = -5;
        assert!(matches!(
            features::solvency::ReserveBalance::reserve_balances(&client).await,
            Err(features::solvency::ReserveBalanceError::WalletUnavailable { .. })
        ));
        *unconfirmed.lock().unwrap() = 0;

        *local.lock().unwrap() = None;
        assert!(matches!(
            features::solvency::ReserveBalance::reserve_balances(&client).await,
            Err(features::solvency::ReserveBalanceError::Unavailable(_))
        ));

        server.abort();
    }

    #[tokio::test]
    async fn settled_from_start_paginates_so_settle_index_one_in_middle_is_never_skipped() {
        let mut seeded = Vec::with_capacity(250);
        for index in 1_u32..=250 {
            let mut r_hash = vec![0_u8; 32];
            r_hash[28..32].copy_from_slice(&index.to_be_bytes());
            let (state, settle_index, amt_paid_sat) = match index {
                150 => (crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(), 1, 21),
                151 => (crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(), 2, 42),
                _ => (crate::lightning::lnrpc::invoice::InvoiceState::Open.into(), 0, 0),
            };
            let suffix = crate::lightning::encode_bech32_u64(u64::from(index));
            seeded.push(crate::lightning::lnrpc::Invoice {
                memo: String::new(),
                r_hash,
                value: 21,
                payment_request: format!("lnbcrt210n1p0seed{suffix}"),
                expiry: 600,
                settle_index,
                amt_paid_sat,
                state,
            });
        }
        let hash_150: [u8; 32] = seeded[149].r_hash.clone().try_into().unwrap();
        let hash_151: [u8; 32] = seeded[150].r_hash.clone().try_into().unwrap();

        let (client, server) =
            start_mock_lnd(MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(seeded)))).await;

        let batch = client.settled_invoices_after(0).await.unwrap();
        assert!(batch.caught_up);
        assert_eq!(
            batch.invoices,
            vec![
                features::mint::SettledInvoice {
                    payment_hash: database::queries::mint_quotes::PaymentHash::new(hash_150),
                    amount_paid_satoshis: database::types::NonNegativeBigint::try_from(21).unwrap(),
                    settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
                },
                features::mint::SettledInvoice {
                    payment_hash: database::queries::mint_quotes::PaymentHash::new(hash_151),
                    amount_paid_satoshis: database::types::NonNegativeBigint::try_from(42).unwrap(),
                    settle_index: database::types::PositiveBigint::try_from(2).unwrap(),
                },
            ]
        );

        server.abort();
    }

    #[tokio::test]
    async fn settled_from_start_finds_settle_index_one_past_ten_thousand_open_invoices() {
        let count = 10_002_u32;
        let mut seeded = Vec::with_capacity(usize::try_from(count).unwrap());
        for index in 1_u32..=count {
            let mut r_hash = vec![0_u8; 32];
            r_hash[28..32].copy_from_slice(&index.to_be_bytes());
            let (state, settle_index, amt_paid_sat) = if index == count {
                (crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(), 1, 55)
            } else {
                (crate::lightning::lnrpc::invoice::InvoiceState::Open.into(), 0, 0)
            };
            seeded.push(crate::lightning::lnrpc::Invoice {
                memo: String::new(),
                r_hash,
                value: 55,
                payment_request: "lnbcrt55n1p0spam".to_owned(),
                expiry: 600,
                settle_index,
                amt_paid_sat,
                state,
            });
        }
        let expected_hash: [u8; 32] = seeded.last().unwrap().r_hash.clone().try_into().unwrap();
        let (client, server) =
            start_mock_lnd(MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(seeded)))).await;
        let batch = client.settled_invoices_after(0).await.unwrap();
        assert!(!batch.caught_up);
        assert_eq!(
            batch.invoices,
            vec![features::mint::SettledInvoice {
                payment_hash: database::queries::mint_quotes::PaymentHash::new(expected_hash),
                amount_paid_satoshis: database::types::NonNegativeBigint::try_from(55).unwrap(),
                settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
            }]
        );
        server.abort();

        let count_old = 5_200_u32;
        let mut old_first = Vec::with_capacity(usize::try_from(count_old).unwrap());
        for index in 1_u32..=count_old {
            let mut r_hash = vec![0_u8; 32];
            r_hash[28..32].copy_from_slice(&index.to_be_bytes());
            let (state, settle_index, amt_paid_sat) = if index == 1 {
                (crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(), 1, 33)
            } else {
                (crate::lightning::lnrpc::invoice::InvoiceState::Open.into(), 0, 0)
            };
            old_first.push(crate::lightning::lnrpc::Invoice {
                memo: String::new(),
                r_hash,
                value: 33,
                payment_request: "lnbcrt33n1p0early".to_owned(),
                expiry: 600,
                settle_index,
                amt_paid_sat,
                state,
            });
        }
        let first_hash: [u8; 32] = old_first[0].r_hash.clone().try_into().unwrap();
        let (client, server) =
            start_mock_lnd(MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(old_first))))
                .await;
        let batch = client.settled_invoices_after(0).await.unwrap();
        assert!(batch.caught_up);
        assert_eq!(
            batch.invoices,
            vec![features::mint::SettledInvoice {
                payment_hash: database::queries::mint_quotes::PaymentHash::new(first_hash),
                amount_paid_satoshis: database::types::NonNegativeBigint::try_from(33).unwrap(),
                settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
            }]
        );
        server.abort();
    }

    async fn start_mock_lnd(
        mock: MockLnd,
    ) -> (crate::lightning::LndClient, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = tokio_stream::StreamExt::map(
            tokio_stream::wrappers::TcpListenerStream::new(listener),
            |accepted| {
                accepted.inspect(|stream| {
                    stream.set_nodelay(true).unwrap();
                })
            },
        );
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(crate::lightning::lnrpc::lightning_server::LightningServer::new(mock))
                .serve_with_incoming(incoming)
                .await
                .unwrap();
        });
        let macaroon: crate::lightning::LndMacaroon = "DEADBEEF".parse().unwrap();
        let client = crate::lightning::LndClient::connect_insecure_for_test(address, macaroon);
        (client, server)
    }

    #[tokio::test]
    async fn settled_from_start_never_skips_gaps_when_subscribe_stalls_or_first_is_missing() {
        let hash_one = [0x11_u8; 32];
        let hash_high = [0x22_u8; 32];
        let out_of_order = vec![
            crate::lightning::lnrpc::Invoice {
                r_hash: hash_high.to_vec(),
                value: 100,
                payment_request: "lnbcrt100n1p0hgh".to_owned(),
                expiry: 600,
                settle_index: 500,
                amt_paid_sat: 100,
                state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
                ..Default::default()
            },
            crate::lightning::lnrpc::Invoice {
                r_hash: hash_one.to_vec(),
                value: 21,
                payment_request: "lnbcrt21n1p0frst".to_owned(),
                expiry: 600,
                settle_index: 1,
                amt_paid_sat: 21,
                state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
                ..Default::default()
            },
        ];
        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(out_of_order)));
        mock.subscribe_mode = SubscribeMode::Stall;
        let (client, server) = start_mock_lnd(mock).await;
        let batch = client.settled_invoices_after(0).await.unwrap();
        assert_eq!(
            batch.invoices,
            vec![features::mint::SettledInvoice {
                payment_hash: database::queries::mint_quotes::PaymentHash::new(hash_one),
                amount_paid_satoshis: database::types::NonNegativeBigint::try_from(21).unwrap(),
                settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
            }]
        );
        server.abort();

        let missing_first = vec![crate::lightning::lnrpc::Invoice {
            r_hash: hash_high.to_vec(),
            value: 100,
            payment_request: "lnbcrt100n1p0scnd".to_owned(),
            expiry: 600,
            settle_index: 2,
            amt_paid_sat: 100,
            state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
            ..Default::default()
        }];
        let (client, server) =
            start_mock_lnd(MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(missing_first))))
                .await;
        let error = client.settled_invoices_after(0).await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::Rpc(_)), "{error:?}");
        server.abort();

        let full_page: Vec<_> = (0_u32..100)
            .map(|index| crate::lightning::lnrpc::Invoice {
                r_hash: vec![0xaa; 32],
                value: 10,
                payment_request: format!(
                    "lnbcrt10n1p0pen{}",
                    crate::lightning::encode_bech32_u64(u64::from(index))
                ),
                expiry: 600,
                settle_index: 0,
                amt_paid_sat: 0,
                state: crate::lightning::lnrpc::invoice::InvoiceState::Open.into(),
                ..Default::default()
            })
            .collect();
        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(full_page)));
        mock.stall_list_offset = true;
        let (client, server) = start_mock_lnd(mock).await;
        let error = client.settled_invoices_after(0).await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::InvalidResponse(_)), "{error:?}");
        server.abort();

        let non_monotonic = vec![
            crate::lightning::lnrpc::Invoice {
                r_hash: hash_one.to_vec(),
                value: 21,
                payment_request: "lnbcrt21n1p0frst".to_owned(),
                expiry: 600,
                settle_index: 2,
                amt_paid_sat: 21,
                state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
                ..Default::default()
            },
            crate::lightning::lnrpc::Invoice {
                r_hash: hash_high.to_vec(),
                value: 100,
                payment_request: "lnbcrt100n1p0hgh".to_owned(),
                expiry: 600,
                settle_index: 3,
                amt_paid_sat: 100,
                state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
                ..Default::default()
            },
        ];
        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(non_monotonic)));
        mock.subscribe_mode = SubscribeMode::OutOfOrder;
        let (client, server) = start_mock_lnd(mock).await;
        let error = client.settled_invoices_after(1).await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::InvalidResponse(_)), "{error:?}");
        server.abort();

        let over_batch: Vec<_> = (1_u64..=101)
            .map(|index| {
                let mut r_hash = vec![0_u8; 32];
                r_hash[24..32].copy_from_slice(&index.to_be_bytes());
                crate::lightning::lnrpc::Invoice {
                    r_hash,
                    value: 10,
                    payment_request: "lnbcrt10n1p0cap".to_owned(),
                    expiry: 600,
                    settle_index: index,
                    amt_paid_sat: 10,
                    state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
                    ..Default::default()
                }
            })
            .collect();
        let (client, server) =
            start_mock_lnd(MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(over_batch))))
                .await;
        let capped = client.settled_invoices_after(0).await.unwrap();
        assert!(!capped.caught_up);
        assert_eq!(capped.invoices.len(), features::mint::SETTLED_BATCH_MAX);
        assert_eq!(*capped.invoices[0].settle_index, 1);
        assert_eq!(
            *capped.invoices[features::mint::SETTLED_BATCH_MAX - 1].settle_index,
            i64::try_from(features::mint::SETTLED_BATCH_MAX).unwrap()
        );
        server.abort();
    }

    fn make_open_invoices(count: u32) -> Vec<crate::lightning::lnrpc::Invoice> {
        (1_u32..=count)
            .map(|index| {
                let mut r_hash = vec![0_u8; 32];
                r_hash[28..32].copy_from_slice(&index.to_be_bytes());
                crate::lightning::lnrpc::Invoice {
                    r_hash,
                    value: 10,
                    payment_request: "lnbcrt10n1p0pen".to_owned(),
                    expiry: 600,
                    settle_index: 0,
                    amt_paid_sat: 0,
                    state: crate::lightning::lnrpc::invoice::InvoiceState::Open.into(),
                    ..Default::default()
                }
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn list_invoices_stops_at_the_deadline_without_requesting_a_page() {
        let mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        let list_calls = std::sync::Arc::clone(&mock.list_calls);
        let (client, server) = start_mock_lnd(mock).await;
        let deadline = tokio::time::Instant::now();
        let page = client.list_invoices_page_before_deadline(0, true, deadline).await.unwrap();
        assert!(page.is_none());
        assert!(list_calls.lock().unwrap().is_empty());
        server.abort();
    }

    #[tokio::test]
    async fn settled_from_start_stops_at_page_boundaries_and_paginates_forward() {
        let exact_page = make_open_invoices(100);
        let mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(exact_page)));
        let list_calls = std::sync::Arc::clone(&mock.list_calls);
        let (client, server) = start_mock_lnd(mock).await;
        assert_eq!(
            client.settled_invoices_after(0).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: true }
        );
        assert_eq!(*list_calls.lock().unwrap(), vec![(0, true)]);
        server.abort();

        let short_shifted = make_open_invoices(2);
        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(short_shifted)));
        mock.base_add_index = 5;
        let list_calls = std::sync::Arc::clone(&mock.list_calls);
        let (client, server) = start_mock_lnd(mock).await;
        assert_eq!(
            client.settled_invoices_after(0).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: true }
        );
        assert_eq!(*list_calls.lock().unwrap(), vec![(0, true)]);
        server.abort();

        let mut second_forward_page = make_open_invoices(5_200);
        second_forward_page[149].state =
            crate::lightning::lnrpc::invoice::InvoiceState::Settled.into();
        second_forward_page[149].settle_index = 1;
        second_forward_page[149].amt_paid_sat = 33;
        let expected_hash: [u8; 32] = second_forward_page[149].r_hash.clone().try_into().unwrap();
        let (client, server) = start_mock_lnd(MockLnd::new(std::sync::Arc::new(
            std::sync::Mutex::new(second_forward_page),
        )))
        .await;
        let batch = client.settled_invoices_after(0).await.unwrap();
        assert!(batch.caught_up);
        assert_eq!(
            batch.invoices,
            vec![features::mint::SettledInvoice {
                payment_hash: database::queries::mint_quotes::PaymentHash::new(expected_hash),
                amount_paid_satoshis: database::types::NonNegativeBigint::try_from(33).unwrap(),
                settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
            }]
        );
        server.abort();

        let empty_forward = make_open_invoices(5_200);
        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(empty_forward)));
        mock.forward_page_limit = Some(0);
        let list_calls = std::sync::Arc::clone(&mock.list_calls);
        let (client, server) = start_mock_lnd(mock).await;
        assert_eq!(
            client.settled_invoices_after(0).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: true }
        );
        let forward_calls: Vec<_> =
            list_calls.lock().unwrap().iter().copied().filter(|(_, reversed)| !reversed).collect();
        assert_eq!(forward_calls, vec![(0, false)]);
        server.abort();

        let all_open_overlap = make_open_invoices(5_200);
        let mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(all_open_overlap)));
        let list_calls = std::sync::Arc::clone(&mock.list_calls);
        let (client, server) = start_mock_lnd(mock).await;
        assert_eq!(
            client.settled_invoices_after(0).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: true }
        );
        let forward_calls: Vec<_> =
            list_calls.lock().unwrap().iter().copied().filter(|(_, reversed)| !reversed).collect();
        assert!(forward_calls.starts_with(&[(0, false), (100, false), (200, false)]));
        assert!(forward_calls.len() < crate::lightning::LIST_PAGES_PER_DIRECTION_MAX);
        server.abort();
    }

    #[derive(Clone)]
    enum MockTrackOutcome {
        OpenErr(tonic::Status),
        StreamItem(Result<crate::lightning::lnrpc::Payment, tonic::Status>),
    }

    #[derive(Clone)]
    enum MockPayOutcome {
        OpenErr(tonic::Status),
        OpenStall,
        StreamItem(Result<crate::lightning::lnrpc::Payment, tonic::Status>),
        StreamItems(Vec<Result<crate::lightning::lnrpc::Payment, tonic::Status>>),
        InFlightThenStall(crate::lightning::lnrpc::payment::PaymentStatus),
        Stall,
    }

    type TrackResponses = std::collections::HashMap<Vec<u8>, MockTrackOutcome>;

    type PayResponses = std::collections::HashMap<String, MockPayOutcome>;

    type RecordedPayRequest = (String, i64, i64, bool);

    struct MockRouter {
        expected_macaroon: String,
        track_responses: std::sync::Arc<std::sync::Mutex<TrackResponses>>,
        pay_responses: std::sync::Arc<std::sync::Mutex<PayResponses>>,
        pay_requests: std::sync::Arc<std::sync::Mutex<Vec<RecordedPayRequest>>>,
    }

    #[tonic::async_trait]
    impl crate::lightning::routerrpc::router_server::Router for MockRouter {
        type SendPaymentV2Stream = tokio_stream::wrappers::ReceiverStream<
            Result<crate::lightning::lnrpc::Payment, tonic::Status>,
        >;
        type TrackPaymentV2Stream = tokio_stream::wrappers::ReceiverStream<
            Result<crate::lightning::lnrpc::Payment, tonic::Status>,
        >;

        async fn send_to_route_v2(
            &self,
            request: tonic::Request<crate::lightning::routerrpc::SendToRouteRequest>,
        ) -> Result<tonic::Response<crate::lightning::lnrpc::HtlcAttempt>, tonic::Status> {
            assert_eq!(
                request.metadata().get("macaroon").unwrap(),
                self.expected_macaroon.as_str()
            );
            let body = request.into_inner();
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x77; 32]);
            assert_eq!(body.payment_hash, preimage.payment_hash().as_bytes());
            let route = body.route.unwrap();
            assert_eq!(route.hops[0].chan_id, 42);
            assert!(route.hops[0].mpp_record.is_none());
            let last = route.hops.last().unwrap();
            let record = last.mpp_record.as_ref().unwrap();
            assert_eq!(record.payment_addr, [0x66; 32]);
            assert_eq!(record.total_amt_msat, 100_000);
            assert!(last.tlv_payload);
            let status = match last.amt_to_forward_msat {
                9_501 => crate::lightning::lnrpc::htlc_attempt::HtlcStatus::Succeeded.into(),
                9_502 => 99,
                9_503 => return Err(tonic::Status::unavailable("connection lost")),
                9_505 => crate::lightning::lnrpc::htlc_attempt::HtlcStatus::Failed.into(),
                9_507 => return Err(tonic::Status::already_exists("payment in progress")),
                9_508 => return Err(tonic::Status::unknown("account balance insufficient")),
                9_509 => {
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    return Err(tonic::Status::deadline_exceeded("send to route stalled"));
                },
                _ => panic!("unexpected share"),
            };
            Ok(tonic::Response::new(crate::lightning::lnrpc::HtlcAttempt {
                status,
                preimage: preimage.as_bytes().to_vec(),
            }))
        }

        async fn send_payment_v2(
            &self,
            request: tonic::Request<crate::lightning::routerrpc::SendPaymentRequest>,
        ) -> Result<tonic::Response<Self::SendPaymentV2Stream>, tonic::Status> {
            let actual = request.metadata().get("macaroon").and_then(|value| value.to_str().ok());
            if actual != Some(self.expected_macaroon.as_str()) {
                return Err(tonic::Status::unauthenticated("wrong macaroon"));
            }
            let body = request.into_inner();
            self.pay_requests.lock().unwrap().push((
                body.payment_request.clone(),
                body.amt_msat,
                body.fee_limit_msat,
                body.no_inflight_updates,
            ));
            let outcome = self.pay_responses.lock().unwrap().get(&body.payment_request).cloned();
            let (sender, receiver) = tokio::sync::mpsc::channel(4);
            match outcome {
                Some(MockPayOutcome::OpenStall) => {
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    return Err(tonic::Status::deadline_exceeded("open stalled"));
                },
                Some(MockPayOutcome::StreamItem(item)) => {
                    sender.send(item).await.unwrap();
                },
                Some(MockPayOutcome::StreamItems(items)) => {
                    for item in items {
                        sender.send(item).await.unwrap();
                    }
                },
                Some(MockPayOutcome::InFlightThenStall(status)) => {
                    sender
                        .send(Ok(crate::lightning::lnrpc::Payment {
                            status: status.into(),
                            ..Default::default()
                        }))
                        .await
                        .unwrap();
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        drop(sender);
                    });
                },
                Some(MockPayOutcome::Stall) => {
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        drop(sender);
                    });
                },
                Some(MockPayOutcome::OpenErr(status)) => return Err(status),
                None => return Err(tonic::Status::unavailable("unscripted payment")),
            }
            Ok(tonic::Response::new(tokio_stream::wrappers::ReceiverStream::new(receiver)))
        }

        async fn track_payment_v2(
            &self,
            request: tonic::Request<crate::lightning::routerrpc::TrackPaymentRequest>,
        ) -> Result<tonic::Response<Self::TrackPaymentV2Stream>, tonic::Status> {
            let actual = request.metadata().get("macaroon").and_then(|value| value.to_str().ok());
            if actual != Some(self.expected_macaroon.as_str()) {
                return Err(tonic::Status::unauthenticated("wrong macaroon"));
            }
            let body = request.into_inner();
            let outcome = self.track_responses.lock().unwrap().get(&body.payment_hash).cloned();
            let (sender, receiver) = tokio::sync::mpsc::channel(4);
            match outcome {
                Some(MockTrackOutcome::StreamItem(item)) => {
                    sender.send(item).await.unwrap();
                },
                Some(MockTrackOutcome::OpenErr(status)) => return Err(status),
                None => return Err(tonic::Status::not_found("payment isn't initiated")),
            }
            Ok(tonic::Response::new(tokio_stream::wrappers::ReceiverStream::new(receiver)))
        }
    }

    #[tokio::test]
    async fn lnd_client_tracks_and_pays_invoices_preserving_unknown_is_not_failed() {
        let macaroon_hex = "cafebabe".to_owned();
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x77; 32]);
        let hash_ok = preimage.payment_hash();
        let hash_fail = database::queries::mint_quotes::PaymentHash::new([0x22; 32]);
        let hash_fail_timed = database::queries::mint_quotes::PaymentHash::new([0x23; 32]);
        let hash_flight = database::queries::mint_quotes::PaymentHash::new([0x33; 32]);
        let hash_not_found = database::queries::mint_quotes::PaymentHash::new([0x44; 32]);
        let hash_unknown = database::queries::mint_quotes::PaymentHash::new([0x48; 32]);
        let hash_open_err = database::queries::mint_quotes::PaymentHash::new([0x45; 32]);
        let hash_stream_not_found = database::queries::mint_quotes::PaymentHash::new([0x46; 32]);
        let hash_stream_err = database::queries::mint_quotes::PaymentHash::new([0x47; 32]);

        let failed_created_ns: i64 = 1_900_000_000_000_000_000;
        let expected_failed_at =
            time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(failed_created_ns)).unwrap();

        let mut track_map = std::collections::HashMap::new();
        drop(track_map.insert(
            hash_ok.as_bytes().to_vec(),
            MockTrackOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
                payment_preimage: preimage.to_hex(),
                status: crate::lightning::lnrpc::payment::PaymentStatus::Succeeded.into(),
                fee_sat: 1,
                fee_msat: 1_500,
                ..Default::default()
            })),
        ));
        drop(track_map.insert(
            hash_fail.as_bytes().to_vec(),
            MockTrackOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
                status: crate::lightning::lnrpc::payment::PaymentStatus::Failed.into(),
                ..Default::default()
            })),
        ));
        drop(track_map.insert(
            hash_fail_timed.as_bytes().to_vec(),
            MockTrackOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
                status: crate::lightning::lnrpc::payment::PaymentStatus::Failed.into(),
                creation_time_ns: failed_created_ns,
                ..Default::default()
            })),
        ));
        drop(track_map.insert(
            hash_flight.as_bytes().to_vec(),
            MockTrackOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
                status: crate::lightning::lnrpc::payment::PaymentStatus::InFlight.into(),
                ..Default::default()
            })),
        ));
        drop(track_map.insert(
            hash_unknown.as_bytes().to_vec(),
            MockTrackOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
                status: crate::lightning::lnrpc::payment::PaymentStatus::Unknown.into(),
                ..Default::default()
            })),
        ));
        drop(track_map.insert(
            hash_open_err.as_bytes().to_vec(),
            MockTrackOutcome::OpenErr(tonic::Status::unavailable("router offline")),
        ));
        drop(track_map.insert(
            hash_stream_not_found.as_bytes().to_vec(),
            MockTrackOutcome::StreamItem(Err(tonic::Status::not_found("payment not found"))),
        ));
        drop(track_map.insert(
            hash_stream_err.as_bytes().to_vec(),
            MockTrackOutcome::StreamItem(Err(tonic::Status::unavailable("stream broke"))),
        ));

        let mut pay_map = std::collections::HashMap::new();
        drop(pay_map.insert(
            "lnbc100n1p0succeed".to_owned(),
            MockPayOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
                payment_preimage: preimage.to_hex(),
                status: crate::lightning::lnrpc::payment::PaymentStatus::Succeeded.into(),
                fee_sat: 0,
                fee_msat: 500,
                ..Default::default()
            })),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0faled".to_owned(),
            MockPayOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
                status: crate::lightning::lnrpc::payment::PaymentStatus::Failed.into(),
                ..Default::default()
            })),
        ));
        drop(pay_map.insert("lnbc100n1p0stall".to_owned(), MockPayOutcome::Stall));
        drop(pay_map.insert("lnbc100n1p0penstall".to_owned(), MockPayOutcome::OpenStall));
        drop(
            pay_map.insert("lnbc100n1p0empty".to_owned(), MockPayOutcome::StreamItems(Vec::new())),
        );
        drop(pay_map.insert(
            "lnbc100n1p0ntstall".to_owned(),
            MockPayOutcome::InFlightThenStall(
                crate::lightning::lnrpc::payment::PaymentStatus::Initiated,
            ),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0flghtstall".to_owned(),
            MockPayOutcome::InFlightThenStall(
                crate::lightning::lnrpc::payment::PaymentStatus::InFlight,
            ),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0flghtef".to_owned(),
            MockPayOutcome::StreamItems(vec![Ok(crate::lightning::lnrpc::Payment {
                status: crate::lightning::lnrpc::payment::PaymentStatus::InFlight.into(),
                ..Default::default()
            })]),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0dup".to_owned(),
            MockPayOutcome::OpenErr(tonic::Status::already_exists("payment is in transition")),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0dupstream".to_owned(),
            MockPayOutcome::StreamItem(Err(tonic::Status::already_exists(
                "payment already in flight",
            ))),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0errstream".to_owned(),
            MockPayOutcome::StreamItem(Err(tonic::Status::unavailable("router stream failed"))),
        ));
        drop(pay_map.insert(
            "lnbc1p0amtless".to_owned(),
            MockPayOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
                payment_preimage: preimage.to_hex(),
                status: crate::lightning::lnrpc::payment::PaymentStatus::Succeeded.into(),
                fee_sat: 0,
                fee_msat: 0,
                ..Default::default()
            })),
        ));

        let pay_requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mock = MockRouter {
            expected_macaroon: macaroon_hex.clone(),
            track_responses: std::sync::Arc::new(std::sync::Mutex::new(track_map)),
            pay_responses: std::sync::Arc::new(std::sync::Mutex::new(pay_map)),
            pay_requests: std::sync::Arc::clone(&pay_requests),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(crate::lightning::routerrpc::router_server::RouterServer::new(mock))
                .serve_with_incoming(incoming)
                .await
                .unwrap();
        });

        let macaroon: crate::lightning::LndMacaroon = macaroon_hex.parse().unwrap();
        let client = crate::lightning::LndClient::connect_insecure_for_test(address, macaroon);

        assert_eq!(
            client.track_payment(hash_ok).await.unwrap(),
            crate::lightning::PaymentState::Succeeded { preimage, fee_paid_satoshis: 2 }
        );
        assert_eq!(
            client.track_payment(hash_fail).await.unwrap(),
            crate::lightning::PaymentState::Failed { created_at: None }
        );
        assert_eq!(
            client.track_payment(hash_fail_timed).await.unwrap(),
            crate::lightning::PaymentState::Failed { created_at: Some(expected_failed_at) }
        );
        assert_eq!(
            client.track_payment(hash_flight).await.unwrap(),
            crate::lightning::PaymentState::InFlight
        );
        assert_eq!(
            client.track_payment(hash_unknown).await.unwrap(),
            crate::lightning::PaymentState::InFlight
        );
        assert_eq!(
            client.track_payment(hash_not_found).await.unwrap(),
            crate::lightning::PaymentState::NotFound
        );
        assert!(client.track_payment(hash_open_err).await.is_err());
        assert_eq!(
            client.track_payment(hash_stream_not_found).await.unwrap(),
            crate::lightning::PaymentState::NotFound
        );
        assert!(client.track_payment(hash_stream_err).await.is_err());

        let fixed_request = |raw: &str| {
            let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice) =
                database::queries::mint_quotes::Bolt11Invoice::new(raw.to_owned())
                    .unwrap()
                    .into_kind()
            else {
                panic!("expected fixed bolt11: {raw}");
            };
            database::queries::melt_quotes::MeltRequest::Fixed(invoice)
        };
        let amountless_request = |raw: &str, amount_milli_satoshis: i64| {
            let database::queries::mint_quotes::Bolt11InvoiceKind::Amountless(invoice) =
                database::queries::mint_quotes::Bolt11Invoice::new(raw.to_owned())
                    .unwrap()
                    .into_kind()
            else {
                panic!("expected amountless bolt11: {raw}");
            };
            database::queries::melt_quotes::MeltRequest::Amountless {
                invoice,
                amount_milli_satoshis: database::types::PositiveBigint::try_from(
                    amount_milli_satoshis,
                )
                .unwrap(),
            }
        };

        assert_eq!(
            client
                .pay_invoice(crate::lightning::PayInvoiceRequest {
                    request: fixed_request("lnbc100n1p0succeed"),
                    payment_hash: hash_ok,
                    fee_limit_satoshis: 2,
                    timeout: std::time::Duration::from_secs(2),
                })
                .await
                .unwrap(),
            crate::lightning::PaymentOutcome::Succeeded { preimage, fee_paid_satoshis: 1 }
        );
        assert_eq!(
            client
                .pay_invoice(crate::lightning::PayInvoiceRequest {
                    request: amountless_request("lnbc1p0amtless", 25_000),
                    payment_hash: hash_ok,
                    fee_limit_satoshis: 2,
                    timeout: std::time::Duration::from_secs(2),
                })
                .await
                .unwrap(),
            crate::lightning::PaymentOutcome::Succeeded { preimage, fee_paid_satoshis: 0 }
        );
        assert_eq!(
            *pay_requests.lock().unwrap(),
            vec![
                ("lnbc100n1p0succeed".to_owned(), 0, 2_000, false),
                ("lnbc1p0amtless".to_owned(), 25_000, 2_000, false),
            ]
        );
        assert_eq!(
            client
                .pay_invoice(crate::lightning::PayInvoiceRequest {
                    request: fixed_request("lnbc100n1p0faled"),
                    payment_hash: hash_fail,
                    fee_limit_satoshis: 2,
                    timeout: std::time::Duration::from_secs(2),
                })
                .await
                .unwrap(),
            crate::lightning::PaymentOutcome::Failed
        );
        for unconfirmed in ["lnbc100n1p0stall", "lnbc100n1p0penstall", "lnbc100n1p0empty"] {
            assert!(
                matches!(
                    client
                        .pay_invoice(crate::lightning::PayInvoiceRequest {
                            request: fixed_request(unconfirmed),
                            payment_hash: hash_flight,
                            fee_limit_satoshis: 2,
                            timeout: std::time::Duration::from_millis(200),
                        })
                        .await,
                    Err(crate::lightning::LightningError::Rpc(_))
                ),
                "expected Rpc error for {unconfirmed}"
            );
        }
        for confirmed in ["lnbc100n1p0ntstall", "lnbc100n1p0flghtstall", "lnbc100n1p0flghtef"] {
            assert_eq!(
                client
                    .pay_invoice(crate::lightning::PayInvoiceRequest {
                        request: fixed_request(confirmed),
                        payment_hash: hash_flight,
                        fee_limit_satoshis: 2,
                        timeout: std::time::Duration::from_millis(200),
                    })
                    .await
                    .unwrap(),
                crate::lightning::PaymentOutcome::InFlight,
                "expected InFlight for {confirmed}"
            );
        }
        assert_eq!(
            client
                .pay_invoice(crate::lightning::PayInvoiceRequest {
                    request: fixed_request("lnbc100n1p0dup"),
                    payment_hash: hash_flight,
                    fee_limit_satoshis: 2,
                    timeout: std::time::Duration::from_secs(2),
                })
                .await
                .unwrap(),
            crate::lightning::PaymentOutcome::InFlight
        );
        assert_eq!(
            client
                .pay_invoice(crate::lightning::PayInvoiceRequest {
                    request: fixed_request("lnbc100n1p0dupstream"),
                    payment_hash: hash_flight,
                    fee_limit_satoshis: 2,
                    timeout: std::time::Duration::from_secs(2),
                })
                .await
                .unwrap(),
            crate::lightning::PaymentOutcome::InFlight
        );
        assert!(
            client
                .pay_invoice(crate::lightning::PayInvoiceRequest {
                    request: fixed_request("lnbc100n1p0errstream"),
                    payment_hash: hash_unknown,
                    fee_limit_satoshis: 2,
                    timeout: std::time::Duration::from_secs(2),
                })
                .await
                .is_err()
        );
        assert!(
            client
                .pay_invoice(crate::lightning::PayInvoiceRequest {
                    request: fixed_request("lnbc100n1p0unscrpted"),
                    payment_hash: hash_unknown,
                    fee_limit_satoshis: 2,
                    timeout: std::time::Duration::from_secs(2),
                })
                .await
                .is_err()
        );

        let fake = crate::lightning::FakeLightning::new();
        fake.set_payment_behavior(
            hash_ok,
            crate::lightning::FakePaymentBehavior::Succeed { preimage, fee_paid_satoshis: 1 },
        );
        assert_eq!(fake.payment_attempts(hash_ok), 0);
        assert_eq!(fake.last_payment(hash_ok), None);
        let expected_request = amountless_request("lnbc1p0amtless", 10_000);
        assert_eq!(
            fake.pay_invoice(crate::lightning::PayInvoiceRequest {
                request: expected_request.clone(),
                payment_hash: hash_ok,
                fee_limit_satoshis: 2,
                timeout: std::time::Duration::from_secs(1),
            })
            .await
            .unwrap(),
            crate::lightning::PaymentOutcome::Succeeded { preimage, fee_paid_satoshis: 1 }
        );
        assert_eq!(fake.payment_attempts(hash_ok), 1);
        assert_eq!(
            fake.last_payment(hash_ok),
            Some(crate::lightning::FakePaymentAttempt {
                request: expected_request,
                fee_limit_satoshis: 2,
            })
        );

        server.abort();
    }

    fn answered_stream(
        messages: impl futures_util::Stream<
            Item = Result<crate::lightning::lnrpc::Invoice, tonic::Status>,
        > + Send
        + 'static,
    ) -> crate::lightning::InvoiceStream {
        let body = tonic::codec::EncodeBody::new_server(
            tonic_prost::ProstEncoder::default(),
            messages,
            None,
            tonic::codec::SingleMessageCompressionOverride::Inherit,
            None,
        );
        crate::lightning::InvoiceStream::Answered(Box::new(tonic::Streaming::new_response(
            tonic_prost::ProstDecoder::default(),
            body,
            axum::http::StatusCode::OK,
            None,
            None,
        )))
    }

    #[tokio::test]
    async fn try_next_bounds_ready_lnd_messages_and_ends_on_a_duplicate() {
        let open = std::iter::repeat_n(
            crate::lightning::lnrpc::Invoice::default(),
            crate::lightning::STREAM_MESSAGES_MAX,
        );
        let settled = [2, 1, 3, 3, 4].map(|index| crate::lightning::lnrpc::Invoice {
            state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
            settle_index: u64::from(index),
            r_hash: vec![index; 32],
            amt_paid_sat: 50,
            ..Default::default()
        });
        let tail = answered_stream(futures_util::stream::iter(open.chain(settled).map(Ok)));
        let mut stream = crate::lightning::SettledStream::lnd_after(tail, 1);

        assert!(stream.try_next().is_none());
        assert_eq!(stream.last_settle_index(), 1);
        for expected in [2_u8, 3] {
            let invoice = stream.try_next().unwrap().unwrap();
            assert_eq!(*invoice.settle_index, i64::from(expected));
            assert_eq!(invoice.payment_hash.as_bytes(), &[expected; 32]);
            assert_eq!(stream.last_settle_index(), u64::from(expected));
        }
        assert!(matches!(
            stream.try_next(),
            Some(Err(crate::lightning::StreamEnded::InvalidResponse(_)))
        ));
        assert_eq!(stream.last_settle_index(), 3);
        assert_eq!(stream.try_next(), Some(Err(crate::lightning::StreamEnded::Closed)));
        assert_eq!(stream.next().await, Err(crate::lightning::StreamEnded::Closed));
    }

    #[tokio::test]
    async fn lnd_client_subscribe_settled_streams_live_replays_and_rejects_out_of_order() {
        let invoices = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mock = MockLnd::new(std::sync::Arc::clone(&invoices));
        let live = mock.live.clone();
        let (client, server) = start_mock_lnd(mock).await;

        let mut stream = client.subscribe_settled(0).await.unwrap();
        assert!(stream.try_next().is_none());

        let open = crate::lightning::lnrpc::Invoice {
            r_hash: vec![0x01; 32],
            value: 10,
            payment_request: "lnbcrt10n1p0open".to_owned(),
            expiry: 600,
            settle_index: 0,
            amt_paid_sat: 0,
            state: crate::lightning::lnrpc::invoice::InvoiceState::Open.into(),
            ..Default::default()
        };
        let first_hash = [0x11_u8; 32];
        let first_settled = crate::lightning::lnrpc::Invoice {
            r_hash: first_hash.to_vec(),
            value: 50,
            payment_request: "lnbcrt50n1p0one".to_owned(),
            expiry: 600,
            settle_index: 1,
            amt_paid_sat: 50,
            state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
            ..Default::default()
        };
        let second_hash = [0x22_u8; 32];
        let second_settled = crate::lightning::lnrpc::Invoice {
            r_hash: second_hash.to_vec(),
            value: 75,
            payment_request: "lnbcrt75n1p0two".to_owned(),
            expiry: 600,
            settle_index: 2,
            amt_paid_sat: 75,
            state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
            ..Default::default()
        };
        invoices.lock().unwrap().push(first_settled.clone());
        invoices.lock().unwrap().push(second_settled.clone());
        drop(live.send(Ok(open)));
        drop(live.send(Ok(first_settled.clone())));
        drop(live.send(Ok(second_settled.clone())));

        let received_one = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            received_one,
            features::mint::SettledInvoice {
                payment_hash: database::queries::mint_quotes::PaymentHash::new(first_hash),
                amount_paid_satoshis: database::types::NonNegativeBigint::try_from(50).unwrap(),
                settle_index: database::types::PositiveBigint::try_from(1).unwrap(),
            }
        );
        let received_two = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            received_two,
            features::mint::SettledInvoice {
                payment_hash: database::queries::mint_quotes::PaymentHash::new(second_hash),
                amount_paid_satoshis: database::types::NonNegativeBigint::try_from(75).unwrap(),
                settle_index: database::types::PositiveBigint::try_from(2).unwrap(),
            }
        );

        let mut from_start = client.subscribe_settled(0).await.unwrap();
        let first_replay = from_start.try_next().unwrap().unwrap();
        assert_eq!(*first_replay.settle_index, 1);
        let second_replay =
            tokio::time::timeout(std::time::Duration::from_secs(2), from_start.next())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(*second_replay.settle_index, 2);

        let third_hash = [0x33_u8; 32];
        let third_settled = crate::lightning::lnrpc::Invoice {
            r_hash: third_hash.to_vec(),
            value: 90,
            payment_request: "lnbcrt90n1p0thr".to_owned(),
            expiry: 600,
            settle_index: 3,
            amt_paid_sat: 90,
            state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
            ..Default::default()
        };
        drop(live.send(Ok(third_settled)));
        let live_third = tokio::time::timeout(std::time::Duration::from_secs(2), from_start.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*live_third.settle_index, 3);

        drop(live.send(Err(tonic::Code::Unavailable)));
        let rpc_error = tokio::time::timeout(std::time::Duration::from_secs(2), from_start.next())
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(rpc_error, crate::lightning::StreamEnded::Rpc(_)), "{rpc_error:?}");
        assert_eq!(from_start.next().await, Err(crate::lightning::StreamEnded::Closed));
        assert_eq!(from_start.try_next(), Some(Err(crate::lightning::StreamEnded::Closed)));
        server.abort();

        let mut out_of_order = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(vec![
            first_settled.clone(),
            second_settled.clone(),
            crate::lightning::lnrpc::Invoice {
                r_hash: third_hash.to_vec(),
                value: 90,
                payment_request: "lnbcrt90n1p0thr".to_owned(),
                expiry: 600,
                settle_index: 3,
                amt_paid_sat: 90,
                state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
                ..Default::default()
            },
        ])));
        out_of_order.subscribe_mode = SubscribeMode::OutOfOrder;
        let (client, server) = start_mock_lnd(out_of_order).await;
        let mut bad_stream = client.subscribe_settled(1).await.unwrap();
        let first_seen = bad_stream.next().await.unwrap();
        assert_eq!(*first_seen.settle_index, 3);
        let bad_next = bad_stream.next().await.unwrap_err();
        assert!(
            matches!(bad_next, crate::lightning::StreamEnded::InvalidResponse(_)),
            "{bad_next:?}"
        );
        assert_eq!(bad_stream.next().await, Err(crate::lightning::StreamEnded::Closed));
        assert_eq!(bad_stream.try_next(), Some(Err(crate::lightning::StreamEnded::Closed)));
        server.abort();

        let mut closing = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(vec![
            first_settled,
            second_settled,
        ])));
        closing.subscribe_mode = SubscribeMode::CloseAfterSnapshot;
        let (client, server) = start_mock_lnd(closing).await;
        let mut closed_stream = client.subscribe_settled(1).await.unwrap();
        assert_eq!(*closed_stream.next().await.unwrap().settle_index, 2);
        let closed = closed_stream.next().await.unwrap_err();
        assert_eq!(closed, crate::lightning::StreamEnded::Closed);
        assert_eq!(closed.to_string(), "LND SubscribeInvoices stream closed");
        let ended_rpc = crate::lightning::StreamEnded::Rpc("boom".to_owned());
        assert_eq!(ended_rpc.to_string(), "LND RPC error: boom");
        let ended_invalid = crate::lightning::StreamEnded::InvalidResponse("bad".to_owned());
        assert_eq!(ended_invalid.to_string(), "invalid LND response: bad");
        server.abort();

        let fake = crate::lightning::FakeLightning::new();
        let mut stream_one = fake.subscribe_settled(0).await.unwrap();
        let mut stream_two = fake.subscribe_settled(0).await.unwrap();
        assert_eq!(fake.subscriber_count(), 2);
        let hash = database::queries::mint_quotes::PaymentHash::new([0x55; 32]);
        assert_eq!(fake.settle_with_amount(hash, 12), 1);
        assert_eq!(*stream_one.next().await.unwrap().settle_index, 1);
        assert_eq!(*stream_two.next().await.unwrap().settle_index, 1);
        drop(stream_one);
        assert_eq!(fake.subscriber_count(), 1);
        let stream_three = fake.subscribe_settled(1).await.unwrap();
        assert_eq!(fake.subscriber_count(), 2);
        drop(stream_two);
        drop(stream_three);
        assert_eq!(fake.subscriber_count(), 0);
    }

    #[test]
    fn invoice_expiry_seconds_keeps_lnd_expiry_at_or_before_quote_deadline() {
        let timeout = std::time::Duration::from_secs(3);
        let expires_at = time::OffsetDateTime::from_unix_timestamp(1_000).unwrap();

        let exact = crate::lightning::invoice_expiry_seconds(
            expires_at,
            time::OffsetDateTime::from_unix_timestamp(400).unwrap(),
            timeout,
        )
        .unwrap();
        assert_eq!(*exact, 597);

        let subsecond = crate::lightning::invoice_expiry_seconds(
            expires_at + time::Duration::milliseconds(200),
            time::OffsetDateTime::from_unix_timestamp(400).unwrap()
                + time::Duration::milliseconds(900),
            timeout,
        )
        .unwrap();
        assert_eq!(*subsecond, 596);
        assert!(403 + *subsecond <= expires_at.unix_timestamp());

        let one_second_left = crate::lightning::invoice_expiry_seconds(
            expires_at,
            time::OffsetDateTime::from_unix_timestamp(996).unwrap(),
            timeout,
        )
        .unwrap();
        assert_eq!(*one_second_left, 1);

        assert!(
            crate::lightning::invoice_expiry_seconds(
                expires_at,
                time::OffsetDateTime::from_unix_timestamp(996).unwrap()
                    + time::Duration::milliseconds(100),
                timeout,
            )
            .is_none()
        );
        assert!(
            crate::lightning::invoice_expiry_seconds(
                expires_at,
                time::OffsetDateTime::from_unix_timestamp(997).unwrap(),
                timeout,
            )
            .is_none()
        );
        assert!(
            crate::lightning::invoice_expiry_seconds(
                expires_at,
                time::OffsetDateTime::from_unix_timestamp(1_005).unwrap(),
                timeout,
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn lnd_add_invoice_caps_expiry_and_refuses_expired_deadlines_without_calling_lnd() {
        let invoices = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mock = MockLnd::new(std::sync::Arc::clone(&invoices));
        let (client, server) = start_mock_lnd(mock).await;

        let amount = database::types::PositiveBigint::try_from(21).unwrap();
        let too_soon = crate::clock::now_utc() + time::Duration::seconds(2);
        assert_eq!(
            client
                .add_invoice(crate::lightning::InvoiceRequest {
                    amount_satoshis: amount,
                    memo: None,
                    expires_at: too_soon,
                })
                .await
                .unwrap(),
            crate::lightning::AddInvoiceOutcome::Expired
        );
        assert!(invoices.lock().unwrap().is_empty());

        let already_past = crate::clock::now_utc() - time::Duration::seconds(10);
        assert_eq!(
            client
                .add_invoice(crate::lightning::InvoiceRequest {
                    amount_satoshis: amount,
                    memo: None,
                    expires_at: already_past,
                })
                .await
                .unwrap(),
            crate::lightning::AddInvoiceOutcome::Expired
        );
        assert!(invoices.lock().unwrap().is_empty());

        let deadline = crate::clock::now_utc() + time::Duration::seconds(60);
        let crate::lightning::AddInvoiceOutcome::Created(created) = client
            .add_invoice(crate::lightning::InvoiceRequest {
                amount_satoshis: amount,
                memo: None,
                expires_at: deadline,
            })
            .await
            .unwrap()
        else {
            panic!("expected created invoice");
        };
        let after = crate::clock::now_utc();
        assert_ne!(created.request.as_str(), "");
        {
            let recorded = invoices.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert!(recorded[0].expiry > 0);
            assert!(recorded[0].expiry <= 57, "got {}", recorded[0].expiry);
            assert!(after.unix_timestamp() + recorded[0].expiry <= deadline.unix_timestamp());
        }

        server.abort();

        let mut closing = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(vec![
            crate::lightning::lnrpc::Invoice {
                r_hash: vec![0x44; 32],
                value: 10,
                payment_request: "lnbcrt10n1p0cls".to_owned(),
                expiry: 600,
                settle_index: 2,
                amt_paid_sat: 10,
                state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
                ..Default::default()
            },
        ])));
        closing.subscribe_mode = SubscribeMode::CloseAfterSnapshot;
        let (client, server) = start_mock_lnd(closing).await;
        let sync = client.settled_invoices_after(1).await.unwrap();
        assert_eq!(sync.invoices.len(), 1);
        assert!(!sync.caught_up);
        server.abort();
    }

    fn settled_invoice(settle_index: u8) -> crate::lightning::lnrpc::Invoice {
        crate::lightning::lnrpc::Invoice {
            r_hash: vec![settle_index; 32],
            value: 10,
            payment_request: format!("lnbcrt10n1p0set{settle_index}"),
            expiry: 600,
            settle_index: settle_index.into(),
            amt_paid_sat: 10,
            state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn a_silent_subscription_listens_and_delivers_what_settles_next() {
        let invoices = std::sync::Arc::new(std::sync::Mutex::new(vec![settled_invoice(1)]));
        let mock = MockLnd::new(std::sync::Arc::clone(&invoices));
        let live = mock.live.clone();
        let (client, server) = start_mock_lnd(mock).await;

        assert_eq!(
            client.settled_invoices_after(1).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: true }
        );

        let mut stream = client.subscribe_settled(1).await.unwrap();
        assert_eq!(stream.last_settle_index(), 1);
        assert!(stream.try_next().is_none());
        let idle = tokio::time::timeout(std::time::Duration::from_millis(50), stream.next()).await;
        assert!(idle.is_err());
        live.send(Ok(settled_invoice(2))).unwrap();
        let delivered = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*delivered.settle_index, 2);
        assert_eq!(stream.last_settle_index(), 2);

        invoices.lock().unwrap().push(settled_invoice(2));
        let mut refused = client.subscribe_settled(2).await.unwrap();
        live.send(Err(tonic::Code::Unavailable)).unwrap();
        let ended =
            tokio::time::timeout(std::time::Duration::from_secs(2), refused.next()).await.unwrap();
        assert!(matches!(ended, Err(crate::lightning::StreamEnded::Rpc(_))), "{ended:?}");
        assert_eq!(refused.next().await, Err(crate::lightning::StreamEnded::Closed));
        server.abort();
    }

    #[tokio::test]
    async fn a_silent_subscription_is_not_caught_up_while_lnd_lists_later_invoices() {
        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(vec![
            settled_invoice(1),
            settled_invoice(2),
        ])));
        mock.subscribe_mode = SubscribeMode::Stall;
        let (client, server) = start_mock_lnd(mock).await;

        assert_eq!(
            client.settled_invoices_after(1).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: false }
        );
        let Err(error) = client.subscribe_settled(1).await else {
            panic!("expected a silent stream that lags to be refused");
        };
        assert!(error.to_string().contains("silent about the invoices settled after 1"), "{error}");
        assert!(client.settled_invoices_after(2).await.unwrap().caught_up);
        server.abort();
    }

    fn open_invoice(index: usize) -> crate::lightning::lnrpc::Invoice {
        let index_u64 = u64::try_from(index).unwrap();
        let mut r_hash = vec![0_u8; 32];
        r_hash[24..].copy_from_slice(&index_u64.to_be_bytes());
        crate::lightning::lnrpc::Invoice {
            r_hash,
            value: 10,
            payment_request: format!(
                "lnbcrt10n1p0opn{}",
                crate::lightning::encode_bech32_u64(index_u64)
            ),
            expiry: 600,
            settle_index: 0,
            amt_paid_sat: 0,
            state: crate::lightning::lnrpc::invoice::InvoiceState::Open.into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn silent_stream_detects_older_settled_invoice_beyond_first_page() {
        let mut invoices = vec![settled_invoice(1), settled_invoice(2)];
        invoices.extend((0..150).map(open_invoice));
        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(invoices)));
        mock.subscribe_mode = SubscribeMode::Stall;
        let (client, server) = start_mock_lnd(mock).await;

        assert_eq!(
            client.settled_invoices_after(1).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: false }
        );
        let Err(error) = client.subscribe_settled(1).await else {
            panic!("expected silent stream lagging past 100 newer open invoices to be refused");
        };
        assert!(error.to_string().contains("silent about the invoices settled after 1"), "{error}");
        assert!(client.settled_invoices_after(2).await.unwrap().caught_up);
        let silent_stream = client.subscribe_settled(2).await.unwrap();
        assert!(!silent_stream.is_answered());
        server.abort();

        let live_mock =
            MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(vec![settled_invoice(1)])));
        let live = live_mock.live.clone();
        let (live_client, live_server) = start_mock_lnd(live_mock).await;
        let mut stream = live_client.subscribe_settled(1).await.unwrap();
        assert!(!stream.is_answered());
        live.send(Ok(settled_invoice(2))).unwrap();
        let delivered = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*delivered.settle_index, 2);
        assert!(stream.is_answered());
        live.send(Err(tonic::Code::Unavailable)).unwrap();
        let ended =
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next()).await.unwrap();
        assert!(matches!(ended, Err(crate::lightning::StreamEnded::Rpc(_))), "{ended:?}");
        assert!(!stream.is_answered());
        live_server.abort();

        let forward_count = crate::lightning::LIST_PAGES_PER_DIRECTION_MAX
            * crate::lightning::LIST_PAGE_SIZE_USIZE
            + 50;
        let mut deep_invoices = Vec::with_capacity(2 + forward_count);
        deep_invoices.push(settled_invoice(1));
        deep_invoices.push(settled_invoice(2));
        deep_invoices.extend((0..forward_count).map(open_invoice));
        let mut deep_mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(deep_invoices)));
        let list_calls = std::sync::Arc::clone(&deep_mock.list_calls);
        deep_mock.subscribe_mode = SubscribeMode::Stall;
        let (deep_client, deep_server) = start_mock_lnd(deep_mock).await;

        assert_eq!(
            deep_client.settled_invoices_after(1).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: false }
        );
        let calls = list_calls.lock().unwrap().clone();
        assert!(calls.iter().any(|&(_, reversed)| reversed));
        assert!(calls.iter().any(|&(_, reversed)| !reversed));
        let Err(deep_error) = deep_client.subscribe_settled(1).await else {
            panic!("expected silent stream lagging past reversed budget to be refused");
        };
        assert!(
            deep_error.to_string().contains("silent about the invoices settled after 1"),
            "{deep_error}"
        );
        deep_server.abort();
    }

    #[tokio::test]
    async fn silent_stream_fails_closed_when_open_invoices_exceed_scan_bound() {
        let open_count =
            crate::lightning::LIST_PAGES_MAX * crate::lightning::LIST_PAGE_SIZE_USIZE + 1;
        let mut invoices = Vec::with_capacity(1 + open_count);
        invoices.push(settled_invoice(1));
        invoices.extend((0..open_count).map(open_invoice));
        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(invoices)));
        mock.subscribe_mode = SubscribeMode::Stall;
        let (client, server) = start_mock_lnd(mock).await;

        assert_eq!(
            client.settled_invoices_after(1).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: false }
        );
        let Err(error) = client.subscribe_settled(1).await else {
            panic!("expected silent stream over scan bound to fail closed");
        };
        assert!(error.to_string().contains("silent about the invoices settled after 1"), "{error}");
        assert!(error.to_string().contains("reached bound"), "{error}");
        server.abort();
    }

    #[tokio::test]
    async fn silent_stream_rolls_over_reverse_budget_to_forward_scan() {
        let mut invoices = vec![settled_invoice(1), settled_invoice(2)];
        invoices.extend((0..3_000).map(open_invoice));
        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(invoices)));
        let list_calls = std::sync::Arc::clone(&mock.list_calls);
        mock.subscribe_mode = SubscribeMode::Stall;
        mock.list_delay = Some(std::time::Duration::from_millis(90));
        let (client, server) = start_mock_lnd(mock).await;

        assert_eq!(
            client.settled_invoices_after(1).await.unwrap(),
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: false }
        );
        let calls = list_calls.lock().unwrap().clone();
        assert!(calls.iter().any(|&(_, reversed)| reversed));
        assert!(calls.iter().any(|&(_, reversed)| !reversed));
        let Err(error) = client.subscribe_settled(1).await else {
            panic!("expected silent stream lagging past reverse time budget to be refused");
        };
        assert!(error.to_string().contains("silent about the invoices settled after 1"), "{error}");
        assert!(!error.to_string().contains("reached bound"), "{error}");
        server.abort();
    }

    #[tokio::test]
    async fn the_silence_check_stops_waiting_for_a_connection_that_never_opens() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let endpoint: crate::lightning::LndEndpoint = format!("https://{address}").parse().unwrap();
        let certificate: crate::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(PINNED_CERT_PEM).parse().unwrap();
        let macaroon: crate::lightning::LndMacaroon = "deadbeef".parse().unwrap();
        let client =
            crate::lightning::LndClient::connect_lazy(&endpoint, &certificate, macaroon).unwrap();

        let (synced, subscribed) =
            tokio::join!(client.settled_invoices_after(1), client.subscribe_settled(1));
        let timed_out = crate::lightning::LightningError::Rpc(
            "ListInvoices timed out checking a silent stream".to_owned(),
        );
        assert_eq!(synced.unwrap_err(), timed_out);
        assert_eq!(subscribed.err(), Some(timed_out));
        drop(listener);
    }

    #[tokio::test]
    async fn a_live_stream_from_the_start_refuses_to_skip_the_first_settled_invoice() {
        let mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        let live = mock.live.clone();
        let (client, server) = start_mock_lnd(mock).await;
        let mut stream = client.subscribe_settled(0).await.unwrap();
        live.send(Ok(settled_invoice(2))).unwrap();
        let ended =
            tokio::time::timeout(std::time::Duration::from_secs(2), stream.next()).await.unwrap();
        assert!(
            matches!(ended, Err(crate::lightning::StreamEnded::InvalidResponse(_))),
            "{ended:?}"
        );
        assert_eq!(stream.last_settle_index(), 0);
        server.abort();
    }

    #[tokio::test]
    async fn continuous_open_invoices_do_not_starve_settled_sync_caught_up() {
        let mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        let live = mock.live.clone();
        let (client, server) = start_mock_lnd(mock).await;

        let spam = tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_millis(25));
            for index in 1_u64..=100 {
                interval.tick().await;
                let mut hash = vec![0_u8; 32];
                hash[24..32].copy_from_slice(&index.to_be_bytes());
                let _ = live.send(Ok(crate::lightning::lnrpc::Invoice {
                    r_hash: hash,
                    value: 10,
                    payment_request: format!("lnbcrt10n1p0open{index}"),
                    expiry: 600,
                    settle_index: 0,
                    amt_paid_sat: 0,
                    state: crate::lightning::lnrpc::invoice::InvoiceState::Open.into(),
                    ..Default::default()
                }));
            }
        });

        let started = tokio::time::Instant::now();
        let sync = client.settled_invoices_after(1).await.unwrap();
        let elapsed = started.elapsed();

        spam.abort();
        server.abort();

        assert_eq!(
            sync,
            crate::lightning::SettledInvoices { invoices: Vec::new(), caught_up: true }
        );
        assert!(
            elapsed < crate::lightning::STREAM_TOTAL_TIMEOUT,
            "expected idle catch-up before STREAM_TOTAL_TIMEOUT, took {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn node_info_parses_get_info_and_pay_invoice_classifies_permanent_rejections() {
        const VALID_PUBKEY_EVEN: &str =
            "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
        const VALID_PUBKEY_ODD: &str =
            "0379be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";

        let mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        let (lnd_client, lnd_server) = start_mock_lnd(mock).await;
        let info = lnd_client.node_info().await.unwrap();
        assert_eq!(info.network, features::melt::LightningNetwork::Regtest);
        assert_eq!(
            info.identity_pubkey,
            features::melt::NodePubkey::from_hex(VALID_PUBKEY_EVEN).unwrap()
        );
        let liveness = lnd_client.node_liveness().await.unwrap();
        assert_eq!(
            liveness,
            crate::lightning::NodeLiveness {
                info,
                chain_sync: crate::lightning::ChainSync::Synced
            }
        );
        lnd_server.abort();

        let mut unsynced_mock =
            MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        unsynced_mock.synced_to_chain = false;
        let (unsynced_client, unsynced_server) = start_mock_lnd(unsynced_mock).await;
        assert!(matches!(
            unsynced_client.probe().await,
            Err(crate::lightning::LightningError::Rpc(message))
                if message.contains("not synced to chain")
        ));
        assert!(matches!(
            unsynced_client.node_info().await,
            Err(crate::lightning::LightningError::Rpc(message))
                if message.contains("not synced to chain")
        ));
        let unsynced_liveness = unsynced_client.node_liveness().await.unwrap();
        assert_eq!(
            unsynced_liveness,
            crate::lightning::NodeLiveness {
                info,
                chain_sync: crate::lightning::ChainSync::Lagging,
            }
        );
        unsynced_server.abort();

        let bad_pubkey = crate::lightning::lnrpc::GetInfoResponse {
            identity_pubkey: "not-a-pubkey".to_owned(),
            synced_to_chain: true,
            chains: vec![crate::lightning::lnrpc::Chain {
                chain: "bitcoin".to_owned(),
                network: "regtest".to_owned(),
            }],
        };
        assert!(crate::lightning::parse_node_info(&bad_pubkey).is_err());
        assert!(crate::lightning::parse_node_liveness(&bad_pubkey).is_err());

        let missing_chain = crate::lightning::lnrpc::GetInfoResponse {
            identity_pubkey: VALID_PUBKEY_EVEN.to_owned(),
            synced_to_chain: true,
            chains: Vec::new(),
        };
        assert!(crate::lightning::parse_node_info(&missing_chain).is_err());
        assert!(crate::lightning::parse_node_liveness(&missing_chain).is_err());

        let unknown_network = crate::lightning::lnrpc::GetInfoResponse {
            identity_pubkey: VALID_PUBKEY_EVEN.to_owned(),
            synced_to_chain: true,
            chains: vec![crate::lightning::lnrpc::Chain {
                chain: "bitcoin".to_owned(),
                network: "mutinynet".to_owned(),
            }],
        };
        assert!(crate::lightning::parse_node_info(&unknown_network).is_err());
        assert!(crate::lightning::parse_node_liveness(&unknown_network).is_err());

        let multiple_bitcoin_chains = crate::lightning::lnrpc::GetInfoResponse {
            identity_pubkey: VALID_PUBKEY_EVEN.to_owned(),
            synced_to_chain: true,
            chains: vec![
                crate::lightning::lnrpc::Chain {
                    chain: "bitcoin".to_owned(),
                    network: "mainnet".to_owned(),
                },
                crate::lightning::lnrpc::Chain {
                    chain: "bitcoin".to_owned(),
                    network: "testnet".to_owned(),
                },
            ],
        };
        assert!(crate::lightning::parse_node_info(&multiple_bitcoin_chains).is_err());
        assert!(crate::lightning::parse_node_liveness(&multiple_bitcoin_chains).is_err());

        let unsynced = crate::lightning::lnrpc::GetInfoResponse {
            identity_pubkey: VALID_PUBKEY_EVEN.to_owned(),
            synced_to_chain: false,
            chains: vec![crate::lightning::lnrpc::Chain {
                chain: "bitcoin".to_owned(),
                network: "regtest".to_owned(),
            }],
        };
        assert!(matches!(
            crate::lightning::parse_node_info(&unsynced),
            Err(crate::lightning::LightningError::Rpc(message))
                if message.contains("not synced to chain")
        ));
        let parsed_unsynced = crate::lightning::parse_node_liveness(&unsynced).unwrap();
        assert_eq!(parsed_unsynced.info, info);
        assert_eq!(parsed_unsynced.chain_sync, crate::lightning::ChainSync::Lagging);

        let mut at_max_chains = vec![
            crate::lightning::lnrpc::Chain {
                chain: "litecoin".to_owned(),
                network: "mainnet".to_owned(),
            };
            crate::lightning::NODE_CHAINS_MAX - 1
        ];
        at_max_chains.push(crate::lightning::lnrpc::Chain {
            chain: "bitcoin".to_owned(),
            network: "regtest".to_owned(),
        });
        let at_max_chains = crate::lightning::lnrpc::GetInfoResponse {
            identity_pubkey: VALID_PUBKEY_EVEN.to_owned(),
            synced_to_chain: true,
            chains: at_max_chains,
        };
        assert_eq!(
            crate::lightning::parse_node_info(&at_max_chains).unwrap().network,
            features::melt::LightningNetwork::Regtest
        );

        let mut too_many_chains = vec![
            crate::lightning::lnrpc::Chain {
                chain: "litecoin".to_owned(),
                network: "mainnet".to_owned(),
            };
            crate::lightning::NODE_CHAINS_MAX
        ];
        too_many_chains.push(crate::lightning::lnrpc::Chain {
            chain: "bitcoin".to_owned(),
            network: "regtest".to_owned(),
        });
        let too_many_chains = crate::lightning::lnrpc::GetInfoResponse {
            identity_pubkey: VALID_PUBKEY_EVEN.to_owned(),
            synced_to_chain: true,
            chains: too_many_chains,
        };
        assert!(matches!(
            crate::lightning::parse_node_info(&too_many_chains),
            Err(crate::lightning::LightningError::InvalidResponse(message))
                if message.contains("exceeding limit")
        ));
        assert!(matches!(
            crate::lightning::parse_node_liveness(&too_many_chains),
            Err(crate::lightning::LightningError::InvalidResponse(message))
                if message.contains("exceeding limit")
        ));

        let with_non_bitcoin_chain = crate::lightning::lnrpc::GetInfoResponse {
            identity_pubkey: VALID_PUBKEY_EVEN.to_owned(),
            synced_to_chain: true,
            chains: vec![
                crate::lightning::lnrpc::Chain {
                    chain: "litecoin".to_owned(),
                    network: "mainnet".to_owned(),
                },
                crate::lightning::lnrpc::Chain {
                    chain: "bitcoin".to_owned(),
                    network: "regtest".to_owned(),
                },
            ],
        };
        assert_eq!(
            crate::lightning::parse_node_info(&with_non_bitcoin_chain).unwrap().network,
            features::melt::LightningNetwork::Regtest
        );

        for (network_name, expected) in [
            ("mainnet", features::melt::LightningNetwork::Mainnet),
            ("testnet", features::melt::LightningNetwork::Testnet),
            ("testnet4", features::melt::LightningNetwork::Testnet),
            ("regtest", features::melt::LightningNetwork::Regtest),
            ("simnet", features::melt::LightningNetwork::Simnet),
            ("signet", features::melt::LightningNetwork::Signet),
        ] {
            let parsed =
                crate::lightning::parse_node_info(&crate::lightning::lnrpc::GetInfoResponse {
                    identity_pubkey: VALID_PUBKEY_ODD.to_owned(),
                    synced_to_chain: true,
                    chains: vec![crate::lightning::lnrpc::Chain {
                        chain: "bitcoin".to_owned(),
                        network: network_name.to_owned(),
                    }],
                })
                .unwrap();
            assert_eq!(parsed.network, expected);
        }

        let macaroon_hex = "0102030405060708".to_owned();
        let mut pay_map: PayResponses = std::collections::HashMap::new();
        drop(pay_map.insert(
            "lnbc100n1p0qqqqqq02".to_owned(),
            MockPayOutcome::OpenErr(tonic::Status::invalid_argument("wrong network")),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0qqqqqq03".to_owned(),
            MockPayOutcome::OpenErr(tonic::Status::failed_precondition("wallet locked")),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0qqqqqq04".to_owned(),
            MockPayOutcome::StreamItem(Err(tonic::Status::invalid_argument("invoice expired"))),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0qqqqqq05".to_owned(),
            MockPayOutcome::StreamItem(Err(tonic::Status::failed_precondition("not synced"))),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0qqqqqq06".to_owned(),
            MockPayOutcome::OpenErr(tonic::Status::unavailable("lnd restarting")),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0qqqqqq07".to_owned(),
            MockPayOutcome::OpenErr(tonic::Status::deadline_exceeded("timeout")),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0qqqqqq08".to_owned(),
            MockPayOutcome::OpenErr(tonic::Status::internal("db busy")),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0qqqqqq09".to_owned(),
            MockPayOutcome::StreamItem(Err(tonic::Status::unavailable("stream reset"))),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0qqqqqq0a".to_owned(),
            MockPayOutcome::StreamItems(vec![
                Ok(crate::lightning::lnrpc::Payment {
                    status: crate::lightning::lnrpc::payment::PaymentStatus::InFlight.into(),
                    ..Default::default()
                }),
                Err(tonic::Status::invalid_argument("late error after payment update")),
            ]),
        ));

        let mock_router = MockRouter {
            expected_macaroon: macaroon_hex.clone(),
            track_responses: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            pay_responses: std::sync::Arc::new(std::sync::Mutex::new(pay_map)),
            pay_requests: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let router_server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(crate::lightning::routerrpc::router_server::RouterServer::new(
                    mock_router,
                ))
                .serve_with_incoming(incoming)
                .await
                .unwrap();
        });

        let macaroon: crate::lightning::LndMacaroon = macaroon_hex.parse().unwrap();
        let client = crate::lightning::LndClient::connect_insecure_for_test(address, macaroon);
        let hash = database::queries::mint_quotes::PaymentHash::new([0x5a; 32]);
        let make_req = |raw: &str| {
            let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice) =
                database::queries::mint_quotes::Bolt11Invoice::new(raw.to_owned())
                    .unwrap()
                    .into_kind()
            else {
                panic!("expected fixed bolt11");
            };
            crate::lightning::PayInvoiceRequest {
                request: database::queries::melt_quotes::MeltRequest::Fixed(invoice),
                payment_hash: hash,
                fee_limit_satoshis: 2,
                timeout: std::time::Duration::from_secs(2),
            }
        };

        for permanent in ["lnbc100n1p0qqqqqq02", "lnbc100n1p0qqqqqq04"] {
            assert_eq!(
                client.pay_invoice(make_req(permanent)).await.unwrap(),
                crate::lightning::PaymentOutcome::Failed,
                "expected Failed for {permanent}"
            );
        }
        for transient in [
            "lnbc100n1p0qqqqqq03",
            "lnbc100n1p0qqqqqq05",
            "lnbc100n1p0qqqqqq06",
            "lnbc100n1p0qqqqqq07",
            "lnbc100n1p0qqqqqq08",
            "lnbc100n1p0qqqqqq09",
            "lnbc100n1p0qqqqqq0a",
        ] {
            assert!(
                matches!(
                    client.pay_invoice(make_req(transient)).await,
                    Err(crate::lightning::LightningError::Rpc(_))
                ),
                "expected Rpc error for {transient}"
            );
        }

        router_server.abort();
    }

    #[tokio::test]
    async fn the_paying_macaroon_sends_payments_alone_and_its_empty_account_is_unavailable() {
        let refused = |message: &str| tonic::Status::unknown(message);
        let insufficient = "error validating account balance: account balance insufficient";
        let unregistered = "cannot accept macaroon with custom caveat 'account', \
                            no middleware registered to handle it";
        let in_flight = || {
            Ok(crate::lightning::lnrpc::Payment {
                status: crate::lightning::lnrpc::payment::PaymentStatus::InFlight.into(),
                ..Default::default()
            })
        };
        let unavailable = Some(crate::lightning::PaymentOutcome::Unavailable);
        let cases = [
            (MockPayOutcome::OpenErr(refused(insufficient)), unavailable),
            (MockPayOutcome::OpenErr(refused(unregistered)), unavailable),
            (MockPayOutcome::StreamItem(Err(refused(insufficient))), unavailable),
            (MockPayOutcome::StreamItems(vec![in_flight(), Err(refused(insufficient))]), None),
            (MockPayOutcome::OpenErr(refused("account has expired")), None),
            (MockPayOutcome::OpenErr(tonic::Status::internal(insufficient)), None),
        ];
        let hash = database::queries::mint_quotes::PaymentHash::new([0x5b; 32]);
        for (outcome, expected) in cases {
            let case = format!("expected {expected:?}");
            let pay_map = std::collections::HashMap::from([("lnbc100n1p0qq".to_owned(), outcome)]);
            let router = |macaroon: &str, pay_map: PayResponses| MockRouter {
                expected_macaroon: macaroon.to_owned(),
                track_responses: std::sync::Arc::default(),
                pay_responses: std::sync::Arc::new(std::sync::Mutex::new(pay_map)),
                pay_requests: std::sync::Arc::default(),
            };
            let paying = start_mock_router(router("0a0b0c0d", pay_map)).await;
            let tracking = start_mock_router(router("cafebabe", PayResponses::new())).await;
            let client = |address| {
                crate::lightning::LndClient::connect_insecure_for_test(
                    address,
                    "cafebabe".parse().unwrap(),
                )
                .with_pay_macaroon(Some("0a0b0c0d".parse().unwrap()))
            };
            let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice) =
                database::queries::mint_quotes::Bolt11Invoice::new("lnbc100n1p0qq".to_owned())
                    .unwrap()
                    .into_kind()
            else {
                panic!("expected fixed bolt11");
            };
            let request = crate::lightning::PayInvoiceRequest {
                request: database::queries::melt_quotes::MeltRequest::Fixed(invoice),
                payment_hash: hash,
                fee_limit_satoshis: 2,
                timeout: std::time::Duration::from_secs(2),
            };
            let paid = client(paying.0).pay_invoice(request).await;
            assert_eq!(paid.ok(), expected, "{case}");
            assert_eq!(
                client(tracking.0).track_payment(hash).await.unwrap(),
                crate::lightning::PaymentState::NotFound
            );
            paying.1.abort();
            tracking.1.abort();
        }
    }

    #[tokio::test]
    async fn mpp_routes_the_share_with_the_invoice_total_and_preserves_uncertain_outcomes() {
        use bitcoin::hashes::Hash as _;

        let router = MockRouter {
            expected_macaroon: "cafebabe".to_owned(),
            track_responses: std::sync::Arc::default(),
            pay_responses: std::sync::Arc::default(),
            pay_requests: std::sync::Arc::default(),
        };
        let (address, server) = start_mock_router(router).await;
        let client = crate::lightning::LndClient::connect_insecure_for_test(
            address,
            "deadbeef".parse().unwrap(),
        )
        .with_pay_macaroon(Some("cafebabe".parse().unwrap()));
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x77; 32]);
        let payment_hash = preimage.payment_hash();
        let secp = bitcoin::secp256k1::Secp256k1::new();
        let key = bitcoin::secp256k1::SecretKey::from_slice(&[0x44; 32]).unwrap();
        let signed = |timestamp| {
            let raw = lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Regtest)
                .description("MPP".to_owned())
                .amount_milli_satoshis(100_000)
                .payment_hash(
                    bitcoin::hashes::sha256::Hash::from_slice(payment_hash.as_bytes()).unwrap(),
                )
                .payment_secret(lightning_invoice::PaymentSecret([0x66; 32]))
                .basic_mpp()
                .duration_since_epoch(std::time::Duration::from_secs(timestamp))
                .min_final_cltv_expiry_delta(144)
                .build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &key))
                .unwrap()
                .to_string();
            let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice) =
                database::queries::mint_quotes::Bolt11Invoice::new(raw).unwrap().into_kind()
            else {
                panic!("expected fixed invoice");
            };
            invoice
        };
        let invoice = signed(2_000_000_000);
        let request = |amount: i64| crate::lightning::PayInvoiceRequest {
            request: database::queries::melt_quotes::MeltRequest::Mpp {
                invoice: invoice.clone(),
                amount_milli_satoshis: database::types::PositiveBigint::try_from(amount).unwrap(),
            },
            payment_hash,
            fee_limit_satoshis: 2,
            timeout: std::time::Duration::from_secs(2),
        };
        let mut mismatched = request(9_501);
        mismatched.payment_hash = database::queries::mint_quotes::PaymentHash::new([0x11; 32]);
        assert!(matches!(
            client.pay_invoice(mismatched).await,
            Err(crate::lightning::LightningError::InvalidConfiguration(_))
        ));
        let mut expired = request(9_501);
        expired.request = database::queries::melt_quotes::MeltRequest::Mpp {
            invoice: signed(1),
            amount_milli_satoshis: database::types::PositiveBigint::try_from(9_501).unwrap(),
        };
        assert_eq!(
            client.pay_invoice(expired).await.unwrap(),
            crate::lightning::PaymentOutcome::Failed
        );
        let pay = |amount| client.pay_invoice(request(amount));
        assert_eq!(
            pay(9_501).await.unwrap(),
            crate::lightning::PaymentOutcome::Succeeded { preimage, fee_paid_satoshis: 2 }
        );
        assert_eq!(pay(9_502).await.unwrap(), crate::lightning::PaymentOutcome::InFlight);
        let Err(crate::lightning::LightningError::Rpc(message)) = pay(9_503).await else {
            panic!("expected uncertain dispatch");
        };
        assert!(message.contains("SendToRouteV2"));
        assert!(!message.contains("connection lost"));
        assert_eq!(pay(9_504).await.unwrap(), crate::lightning::PaymentOutcome::Failed);
        assert_eq!(pay(9_505).await.unwrap(), crate::lightning::PaymentOutcome::Failed);
        assert_eq!(pay(9_506).await.unwrap(), crate::lightning::PaymentOutcome::Failed);
        assert_eq!(pay(9_507).await.unwrap(), crate::lightning::PaymentOutcome::InFlight);
        assert_eq!(pay(9_508).await.unwrap(), crate::lightning::PaymentOutcome::Unavailable);
        server.abort();
    }

    #[tokio::test]
    async fn mpp_timeout_confirms_payment_state_via_track_payment_and_guards_query_routes() {
        use bitcoin::hashes::Hash as _;

        let track_responses = std::sync::Arc::new(std::sync::Mutex::new(TrackResponses::new()));
        let router = MockRouter {
            expected_macaroon: "deadbeef".to_owned(),
            track_responses: std::sync::Arc::clone(&track_responses),
            pay_responses: std::sync::Arc::default(),
            pay_requests: std::sync::Arc::default(),
        };
        let (address, server) = start_mock_router(router).await;
        let client = crate::lightning::LndClient::connect_insecure_for_test(
            address,
            "deadbeef".parse().unwrap(),
        );
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x77; 32]);
        let payment_hash = preimage.payment_hash();
        let secp = bitcoin::secp256k1::Secp256k1::new();
        let key = bitcoin::secp256k1::SecretKey::from_slice(&[0x44; 32]).unwrap();
        let raw = lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Regtest)
            .description("MPP timeout".to_owned())
            .amount_milli_satoshis(100_000)
            .payment_hash(
                bitcoin::hashes::sha256::Hash::from_slice(payment_hash.as_bytes()).unwrap(),
            )
            .payment_secret(lightning_invoice::PaymentSecret([0x66; 32]))
            .basic_mpp()
            .duration_since_epoch(std::time::Duration::from_secs(2_000_000_000))
            .min_final_cltv_expiry_delta(144)
            .build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &key))
            .unwrap()
            .to_string();
        let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice) =
            database::queries::mint_quotes::Bolt11Invoice::new(raw).unwrap().into_kind()
        else {
            panic!("expected fixed invoice");
        };
        let request = |amount: i64| crate::lightning::PayInvoiceRequest {
            request: database::queries::melt_quotes::MeltRequest::Mpp {
                invoice: invoice.clone(),
                amount_milli_satoshis: database::types::PositiveBigint::try_from(amount).unwrap(),
            },
            payment_hash,
            fee_limit_satoshis: 2,
            timeout: std::time::Duration::from_millis(200),
        };
        let set_track = |outcome: MockTrackOutcome| {
            track_responses.lock().unwrap().insert(payment_hash.as_bytes().to_vec(), outcome);
        };

        set_track(MockTrackOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
            status: crate::lightning::lnrpc::payment::PaymentStatus::InFlight.into(),
            ..Default::default()
        })));
        assert_eq!(
            client.pay_invoice(request(9_509)).await.unwrap(),
            crate::lightning::PaymentOutcome::InFlight
        );
        assert!(matches!(
            client.pay_invoice(request(9_510)).await,
            Err(crate::lightning::LightningError::Rpc(_))
        ));
        assert!(matches!(
            client.pay_invoice(request(9_511)).await,
            Err(crate::lightning::LightningError::Rpc(_))
        ));
        assert!(matches!(
            client.pay_invoice(request(9_512)).await,
            Err(crate::lightning::LightningError::InvalidConfiguration(_))
        ));
        assert_eq!(
            client.pay_invoice(request(9_513)).await.unwrap(),
            crate::lightning::PaymentOutcome::Failed
        );

        set_track(MockTrackOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
            status: crate::lightning::lnrpc::payment::PaymentStatus::Succeeded.into(),
            payment_preimage: preimage.to_hex(),
            fee_sat: 3,
            ..Default::default()
        })));
        assert_eq!(
            client.pay_invoice(request(9_509)).await.unwrap(),
            crate::lightning::PaymentOutcome::Succeeded { preimage, fee_paid_satoshis: 3 }
        );

        set_track(MockTrackOutcome::StreamItem(Ok(crate::lightning::lnrpc::Payment {
            status: crate::lightning::lnrpc::payment::PaymentStatus::Failed.into(),
            ..Default::default()
        })));
        assert!(matches!(
            client.pay_invoice(request(9_509)).await,
            Err(crate::lightning::LightningError::Rpc(_))
        ));

        track_responses.lock().unwrap().remove(payment_hash.as_bytes().as_slice());
        assert!(matches!(
            client.pay_invoice(request(9_509)).await,
            Err(crate::lightning::LightningError::Rpc(_))
        ));

        set_track(MockTrackOutcome::OpenErr(tonic::Status::unavailable("lnd down")));
        assert!(matches!(
            client.pay_invoice(request(9_509)).await,
            Err(crate::lightning::LightningError::Rpc(_))
        ));

        server.abort();
    }

    #[test]
    fn classify_failed_payment_fails_closed_on_missing_or_pre_pending_timestamps() {
        let pending_at = time::OffsetDateTime::from_unix_timestamp(1_762_700_000).unwrap();
        let one_ns_before = pending_at - time::Duration::nanoseconds(1);
        assert_eq!(
            crate::lightning::classify_failed_payment(Some(one_ns_before), pending_at),
            crate::lightning::FailedPaymentOrigin::PredatesAttempt { created_at: one_ns_before }
        );
        let one_sec_before = pending_at - time::Duration::seconds(1);
        assert_eq!(
            crate::lightning::classify_failed_payment(Some(one_sec_before), pending_at),
            crate::lightning::FailedPaymentOrigin::PredatesAttempt { created_at: one_sec_before }
        );
        assert_eq!(
            crate::lightning::classify_failed_payment(Some(pending_at), pending_at),
            crate::lightning::FailedPaymentOrigin::CurrentAttempt { created_at: pending_at }
        );
        let one_sec_after = pending_at + time::Duration::seconds(1);
        assert_eq!(
            crate::lightning::classify_failed_payment(Some(one_sec_after), pending_at),
            crate::lightning::FailedPaymentOrigin::CurrentAttempt { created_at: one_sec_after }
        );
        assert_eq!(
            crate::lightning::classify_failed_payment(None, pending_at),
            crate::lightning::FailedPaymentOrigin::MissingTimestamp
        );
        let max_time = time::PrimitiveDateTime::MAX.assume_utc();
        assert_eq!(
            crate::lightning::classify_failed_payment(Some(max_time), pending_at),
            crate::lightning::FailedPaymentOrigin::CurrentAttempt { created_at: max_time }
        );
        let min_time = time::PrimitiveDateTime::MIN.assume_utc();
        assert_eq!(
            crate::lightning::classify_failed_payment(Some(min_time), pending_at),
            crate::lightning::FailedPaymentOrigin::PredatesAttempt { created_at: min_time }
        );
    }

    async fn start_mock_router(
        router: MockRouter,
    ) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let service = crate::lightning::routerrpc::router_server::RouterServer::new(router);
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(crate::lightning::lnrpc::lightning_server::LightningServer::new(
                    MockLnd::new(std::sync::Arc::default()),
                ))
                .add_service(service)
                .serve_with_incoming(incoming)
                .await
                .unwrap();
        });
        (address, server)
    }

    #[tokio::test]
    async fn the_paying_account_s_balance_is_the_one_lnd_answers_its_own_macaroon() {
        let paying = |expected_macaroon: &str| {
            let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
            mock.expected_macaroon = expected_macaroon.to_owned();
            *mock.channel_balance_satoshis.lock().unwrap() = Some(4_321);
            mock
        };
        let status = async |client: &crate::lightning::LndClient| {
            let account = client.paying_account();
            let account = account
                .as_ref()
                .map(|account| -> &dyn features::solvency::PayingAccount { account });
            features::solvency::paying_account_status(account).await
        };

        let (client, server) = start_mock_lnd(paying("0a0b0c0d")).await;
        assert_eq!(status(&client).await, features::solvency::PayingAccountStatus::Unset);
        let client = client.with_pay_macaroon(Some("0a0b0c0d".parse().unwrap()));
        let available = features::solvency::PayingAccountStatus::Available { satoshis: 4_321 };
        assert_eq!(status(&client).await, available);
        server.abort();

        let (client, server) = start_mock_lnd(paying("deadbeef")).await;
        let client = client.with_pay_macaroon(Some("0a0b0c0d".parse().unwrap()));
        assert_eq!(status(&client).await, features::solvency::PayingAccountStatus::Unavailable);
        server.abort();

        let mut unreadable = paying("0a0b0c0d");
        unreadable.granted_permissions.clear();
        let (client, server) = start_mock_lnd(unreadable).await;
        let client = client.with_pay_macaroon(Some("0a0b0c0d".parse().unwrap()));
        assert_eq!(status(&client).await, features::solvency::PayingAccountStatus::Unavailable);
        server.abort();
    }

    #[tokio::test]
    async fn a_paying_macaroon_moves_the_payment_scope_off_the_other_one() {
        let mock = || MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        let mut unpaying = mock();
        unpaying.granted_permissions.retain(|(_, action)| action != "write");
        unpaying.granted_permissions.push(("invoices".to_owned(), "write".to_owned()));
        let (client, server) = start_mock_lnd(unpaying).await;
        let error = client.probe().await.unwrap_err().to_string();
        assert!(error.contains("offchain:write"), "{error}");
        client.probe_pay_macaroon().await.unwrap();

        let client = client.with_pay_macaroon(Some("0a0b0c0d".parse().unwrap()));
        client.probe().await.unwrap();
        let error = client.probe_pay_macaroon().await.unwrap_err();
        assert!(
            matches!(error, crate::lightning::LightningError::InvalidConfiguration(_)),
            "{error}"
        );
        assert!(error.to_string().contains("LND_PAY_MACAROON"), "{error}");
        server.abort();

        let mut paying_mock = mock();
        paying_mock.expected_pay_macaroon = Some("0a0b0c0d".to_owned());
        let (client, server) = start_mock_lnd(paying_mock).await;
        let client = client.with_pay_macaroon(Some("0a0b0c0d".parse().unwrap()));
        client.probe_pay_macaroon().await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn probe_pay_macaroon_checks_both_scopes_and_live_channel_balance() {
        const PAY_MACAROON_HEX: &str = "0a0b0c0d";
        const SECRET_CAVEAT_ID: &str = "acct-secret-id-998877";
        let mock = || {
            let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
            mock.expected_pay_macaroon = Some(PAY_MACAROON_HEX.to_owned());
            mock
        };

        let mut no_write = mock();
        no_write
            .granted_permissions
            .retain(|(entity, action)| !(entity == "offchain" && action == "write"));
        let (client, server) = start_mock_lnd(no_write).await;
        let client = client.with_pay_macaroon(Some(PAY_MACAROON_HEX.parse().unwrap()));
        let error = client.probe_pay_macaroon().await.unwrap_err();
        assert!(
            matches!(error, crate::lightning::LightningError::InvalidConfiguration(_)),
            "{error}"
        );
        let text = error.to_string();
        assert!(text.contains("LND_PAY_MACAROON"), "{text}");
        assert!(text.contains("offchain:write"), "{text}");
        assert!(text.contains("so melts can't be paid"), "{text}");
        assert!(!text.contains("offchain:read"), "{text}");
        assert!(!text.contains(PAY_MACAROON_HEX), "{text}");
        server.abort();

        let mut no_read = mock();
        no_read
            .granted_permissions
            .retain(|(entity, action)| !(entity == "offchain" && action == "read"));
        let (client, server) = start_mock_lnd(no_read).await;
        let client = client.with_pay_macaroon(Some(PAY_MACAROON_HEX.parse().unwrap()));
        let error = client.probe_pay_macaroon().await.unwrap_err();
        assert!(
            matches!(error, crate::lightning::LightningError::InvalidConfiguration(_)),
            "{error}"
        );
        let text = error.to_string();
        assert!(text.contains("LND_PAY_MACAROON"), "{text}");
        assert!(text.contains("offchain:read"), "{text}");
        assert!(text.contains("so paying-account balance checks can't run"), "{text}");
        assert!(!text.contains("offchain:write"), "{text}");
        assert!(!text.contains(PAY_MACAROON_HEX), "{text}");
        server.abort();

        let mut neither = mock();
        neither.granted_permissions.retain(|(entity, _)| entity != "offchain");
        let (client, server) = start_mock_lnd(neither).await;
        let client = client.with_pay_macaroon(Some(PAY_MACAROON_HEX.parse().unwrap()));
        let error = client.probe_pay_macaroon().await.unwrap_err();
        assert!(
            matches!(error, crate::lightning::LightningError::InvalidConfiguration(_)),
            "{error}"
        );
        let text = error.to_string();
        assert!(text.contains("offchain:write"), "{text}");
        assert!(text.contains("offchain:read"), "{text}");
        assert!(text.contains("so melts and paying-account balance checks can't run"), "{text}");
        server.abort();

        let mut caveat_rejected = mock();
        caveat_rejected.pay_channel_balance_error = Some(tonic::Status::unknown(format!(
            "cannot accept macaroon with custom caveat 'account' ({SECRET_CAVEAT_ID}), \
             no middleware registered to handle it"
        )));
        let (client, server) = start_mock_lnd(caveat_rejected).await;
        let client = client.with_pay_macaroon(Some(PAY_MACAROON_HEX.parse().unwrap()));
        let error = client.probe_pay_macaroon().await.unwrap_err();
        assert!(
            matches!(error, crate::lightning::LightningError::InvalidConfiguration(_)),
            "{error}"
        );
        let text = error.to_string();
        assert!(text.contains("LND_PAY_MACAROON"), "{text}");
        assert!(text.contains("ChannelBalance"), "{text}");
        assert!(text.contains("custom caveat"), "{text}");
        assert!(text.contains("litd"), "{text}");
        assert!(!text.contains(SECRET_CAVEAT_ID), "{text}");
        assert!(!text.contains(PAY_MACAROON_HEX), "{text}");
        let paying_account = client.paying_account().unwrap();
        let balance_error = features::solvency::PayingAccount::balance_satoshis(&paying_account)
            .await
            .unwrap_err()
            .to_string();
        assert!(balance_error.contains("custom caveat"), "{balance_error}");
        assert!(!balance_error.contains(SECRET_CAVEAT_ID), "{balance_error}");
        server.abort();

        let mut non_unknown_caveat = mock();
        non_unknown_caveat.pay_channel_balance_error =
            Some(tonic::Status::internal("cannot accept macaroon with custom caveat"));
        let (client, server) = start_mock_lnd(non_unknown_caveat).await;
        let client = client.with_pay_macaroon(Some(PAY_MACAROON_HEX.parse().unwrap()));
        let error = client.probe_pay_macaroon().await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::Rpc(_)), "{error}");
        let text = error.to_string();
        assert!(text.contains("LND_PAY_MACAROON"), "{text}");
        assert!(text.contains("ChannelBalance"), "{text}");
        server.abort();

        let mut other_unknown = mock();
        other_unknown.pay_channel_balance_error = Some(tonic::Status::unknown("account expired"));
        let (client, server) = start_mock_lnd(other_unknown).await;
        let client = client.with_pay_macaroon(Some(PAY_MACAROON_HEX.parse().unwrap()));
        let error = client.probe_pay_macaroon().await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::Rpc(_)), "{error}");
        let text = error.to_string();
        assert!(text.contains("LND_PAY_MACAROON"), "{text}");
        assert!(text.contains("account expired"), "{text}");
        server.abort();

        let mut live_denied = mock();
        live_denied.pay_channel_balance_error =
            Some(tonic::Status::permission_denied(SECRET_CAVEAT_ID));
        let (client, server) = start_mock_lnd(live_denied).await;
        let client = client.with_pay_macaroon(Some(PAY_MACAROON_HEX.parse().unwrap()));
        let error = client.probe_pay_macaroon().await.unwrap_err();
        assert!(
            matches!(error, crate::lightning::LightningError::InvalidConfiguration(_)),
            "{error}"
        );
        let text = error.to_string();
        assert!(text.contains("LND_PAY_MACAROON"), "{text}");
        assert!(text.contains("ChannelBalance"), "{text}");
        assert!(text.contains("offchain:read"), "{text}");
        assert!(!text.contains(SECRET_CAVEAT_ID), "{text}");
        server.abort();

        let missing_local = mock();
        *missing_local.channel_balance_satoshis.lock().unwrap() = None;
        let (client, server) = start_mock_lnd(missing_local).await;
        let client = client.with_pay_macaroon(Some(PAY_MACAROON_HEX.parse().unwrap()));
        let error = client.probe_pay_macaroon().await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::InvalidResponse(_)), "{error}");
        let text = error.to_string();
        assert!(text.contains("LND_PAY_MACAROON"), "{text}");
        assert!(text.contains("local_balance"), "{text}");
        server.abort();

        let mut transient_rpc = mock();
        transient_rpc.pay_channel_balance_error = Some(tonic::Status::unavailable("litd offline"));
        let (client, server) = start_mock_lnd(transient_rpc).await;
        let client = client.with_pay_macaroon(Some(PAY_MACAROON_HEX.parse().unwrap()));
        let error = client.probe_pay_macaroon().await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::Rpc(_)), "{error}");
        let text = error.to_string();
        assert!(text.contains("LND_PAY_MACAROON"), "{text}");
        assert!(text.contains("ChannelBalance"), "{text}");
        server.abort();

        let (client, server) = start_mock_lnd(mock()).await;
        let client = client.with_pay_macaroon(Some(PAY_MACAROON_HEX.parse().unwrap()));
        client.probe_pay_macaroon().await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn probe_succeeds_with_valid_macaroon_and_fails_on_auth_or_unreachable() {
        let mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        let calls = std::sync::Arc::clone(&mock.list_calls);
        let (client, server) = start_mock_lnd(mock).await;
        client.probe().await.unwrap();
        assert_eq!(calls.lock().unwrap().as_slice(), &[(0, false)]);
        server.abort();

        let one_invoice = std::sync::Arc::new(std::sync::Mutex::new(vec![
            crate::lightning::lnrpc::Invoice::default(),
        ]));
        let (client, server) = start_mock_lnd(MockLnd::new(one_invoice)).await;
        client.probe().await.unwrap();
        server.abort();

        let two_invoices = std::sync::Arc::new(std::sync::Mutex::new(vec![
            crate::lightning::lnrpc::Invoice::default(),
            crate::lightning::lnrpc::Invoice::default(),
        ]));
        let mut oversized_mock = MockLnd::new(two_invoices);
        oversized_mock.ignore_max_invoices = true;
        let (client, server) = start_mock_lnd(oversized_mock).await;
        let error = client.probe().await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::InvalidResponse(_)), "{error}");
        server.abort();

        let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        mock.expected_macaroon = "cafebabe".to_owned();
        let (client, server) = start_mock_lnd(mock).await;
        let error = client.probe().await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::Rpc(_)), "{error}");
        server.abort();

        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = closed.local_addr().unwrap();
        drop(closed);
        let macaroon: crate::lightning::LndMacaroon = "deadbeef".parse().unwrap();
        let unreachable = crate::lightning::LndClient::connect_insecure_for_test(address, macaroon);
        let error = unreachable.probe().await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::Rpc(_)), "{error}");
    }

    fn run_tls_handshake(
        version: &'static rustls::SupportedProtocolVersion,
        server_cert_der: rustls::pki_types::CertificateDer<'static>,
        server_key_pem: &str,
        pinned_cert: &crate::lightning::LndTlsCertificate,
    ) -> Result<(), rustls::Error> {
        #[derive(Debug)]
        struct FixedResolver(std::sync::Arc<rustls::sign::CertifiedKey>);

        impl rustls::server::ResolvesServerCert for FixedResolver {
            fn resolve(
                &self,
                _client_hello: rustls::server::ClientHello<'_>,
            ) -> Option<std::sync::Arc<rustls::sign::CertifiedKey>> {
                Some(std::sync::Arc::clone(&self.0))
            }
        }

        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let private_key =
            rustls::pki_types::PrivateKeyDer::from_pem_slice(server_key_pem.as_bytes()).unwrap();
        let signing_key = provider.key_provider.load_private_key(private_key).unwrap();
        let certified = std::sync::Arc::new(rustls::sign::CertifiedKey::new(
            vec![server_cert_der],
            signing_key,
        ));
        let server_config = std::sync::Arc::new(
            rustls::ServerConfig::builder_with_provider(std::sync::Arc::clone(&provider))
                .with_protocol_versions(&[version])
                .unwrap()
                .with_no_client_auth()
                .with_cert_resolver(std::sync::Arc::new(FixedResolver(certified))),
        );
        let verifier = std::sync::Arc::new(crate::lightning::PinnedCertificateVerifier::new(
            pinned_cert.clone(),
        ));
        let client_config = std::sync::Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_protocol_versions(&[version])
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(verifier)
                .with_no_client_auth(),
        );
        let server_name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let mut client = rustls::ClientConnection::new(client_config, server_name).unwrap();
        let mut server = rustls::ServerConnection::new(server_config).unwrap();
        let mut client_to_server = Vec::new();
        let mut server_to_client = Vec::new();
        for _ in 0..16 {
            client.write_tls(&mut client_to_server).unwrap();
            if !client_to_server.is_empty() {
                let mut slice = client_to_server.as_slice();
                server.read_tls(&mut slice).unwrap();
                assert_eq!(slice, b"");
                client_to_server.clear();
                server.process_new_packets().unwrap();
            }
            server.write_tls(&mut server_to_client).unwrap();
            if !server_to_client.is_empty() {
                let mut slice = server_to_client.as_slice();
                client.read_tls(&mut slice).unwrap();
                assert_eq!(slice, b"");
                server_to_client.clear();
                client.process_new_packets()?;
            }
            if !client.is_handshaking() && !server.is_handshaking() {
                return Ok(());
            }
        }
        panic!("TLS handshake did not complete within 16 rounds");
    }

    #[tokio::test]
    async fn connect_lazy_pins_ca_self_signed_cert_and_verifies_handshake_signatures() {
        const PINNED_KEY_PEM: &str = "\
-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIKLlG/moMBNvNGitjljORnm7WJlyjB5RCcEkw2HaFWgDoAoGCCqGSM49
AwEHoUQDQgAEEiqpBTqMukHZhK54E1GMMT5DtdXUM0iO2RPekVFeNT3qwqLHhol8
Jj7ET2L6d+zaCptXiYiRzG2t5NeoSh4xIQ==
-----END EC PRIVATE KEY-----
";

        const OTHER_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIB2DCCAX6gAwIBAgICEAIwCgYIKoZIzj0EAwIwRTEfMB0GA1UECgwWbG5kIGF1
dG9nZW5lcmF0ZWQgY2VydDEiMCAGA1UEAwwZc2VyaWFsbWludC10ZXN0LWxuZC1v
dGhlcjAeFw0yMDAxMDEwMDAwMDBaFw00OTEyMzEyMzU5NTlaMEUxHzAdBgNVBAoM
FmxuZCBhdXRvZ2VuZXJhdGVkIGNlcnQxIjAgBgNVBAMMGXNlcmlhbG1pbnQtdGVz
dC1sbmQtb3RoZXIwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAAR2iI0kg7DIHUkr
bD+Fzhbvk+/1V/lhYSYkzaN47DirUvA/yJ8JA1rTsjEHEqDymVoUGmMplE6hvHyU
h058ZxkUo14wXDAPBgNVHRMBAf8EBTADAQH/MA4GA1UdDwEB/wQEAwICpDAaBgNV
HREEEzARgglsb2NhbGhvc3SHBH8AAAEwHQYDVR0OBBYEFNVaJLBaYCokP7Ou9fMz
tuEGZ6r1MAoGCCqGSM49BAMCA0gAMEUCIHqE0BJaWTYJNbNU/1wJUcH26HWzacCG
oEMSXSq2FTBnAiEAhgeJK/RCQiQ7K9rS3erCVhah3n8W1KvsLtfbNQY//Yo=
-----END CERTIFICATE-----
";

        const OTHER_KEY_PEM: &str = "\
-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIDeS29uPv6ThByEsBssrx8d7G7uMLS/fCzmrrIx4ebvaoAoGCCqGSM49
AwEHoUQDQgAEdoiNJIOwyB1JK2w/hc4W75Pv9Vf5YWEmJM2jeOw4q1LwP8ifCQNa
07IxBxKg8plaFBpjKZROobx8lIdOfGcZFA==
-----END EC PRIVATE KEY-----
";

        let pinned_cert: crate::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(PINNED_CERT_PEM).parse().unwrap();
        let other_cert: crate::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(OTHER_CERT_PEM).parse().unwrap();
        let third_cert: crate::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(THIRD_CERT_PEM).parse().unwrap();
        let dual_cert: crate::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD
                .encode(format!("{PINNED_CERT_PEM}{OTHER_CERT_PEM}"))
                .parse()
                .unwrap();

        let invalid_der_cert: crate::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD
                .encode("-----BEGIN CERTIFICATE-----\nZmFrZQ==\n-----END CERTIFICATE-----\n")
                .parse()
                .unwrap();
        let invalid_der_verifier =
            crate::lightning::PinnedCertificateVerifier::new(invalid_der_cert.clone());
        let server_name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let bad_encoding = invalid_der_verifier
            .verify_server_cert(
                &invalid_der_cert.certificates()[0],
                &[],
                &server_name,
                &[],
                rustls::pki_types::UnixTime::since_unix_epoch(std::time::Duration::from_secs(
                    1_700_000_000,
                )),
            )
            .unwrap_err();
        assert_eq!(
            bad_encoding,
            rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding)
        );

        for version in [&rustls::version::TLS13, &rustls::version::TLS12] {
            run_tls_handshake(
                version,
                pinned_cert.certificates()[0].clone(),
                PINNED_KEY_PEM,
                &pinned_cert,
            )
            .unwrap();

            let wrong_cert = run_tls_handshake(
                version,
                other_cert.certificates()[0].clone(),
                OTHER_KEY_PEM,
                &pinned_cert,
            )
            .unwrap_err();
            assert_eq!(
                wrong_cert,
                rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)
            );

            let forged_sig = run_tls_handshake(
                version,
                pinned_cert.certificates()[0].clone(),
                OTHER_KEY_PEM,
                &pinned_cert,
            )
            .unwrap_err();
            assert_eq!(
                forged_sig,
                rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature)
            );

            run_tls_handshake(
                version,
                pinned_cert.certificates()[0].clone(),
                PINNED_KEY_PEM,
                &dual_cert,
            )
            .unwrap();
            run_tls_handshake(
                version,
                other_cert.certificates()[0].clone(),
                OTHER_KEY_PEM,
                &dual_cert,
            )
            .unwrap();
            let dual_forged = run_tls_handshake(
                version,
                other_cert.certificates()[0].clone(),
                PINNED_KEY_PEM,
                &dual_cert,
            )
            .unwrap_err();
            assert_eq!(
                dual_forged,
                rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature)
            );
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let identity = tonic::transport::Identity::from_pem(PINNED_CERT_PEM, PINNED_KEY_PEM);
        let server_tls = tonic::transport::ServerTlsConfig::new().identity(identity);
        let mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let _served = tonic::transport::Server::builder()
                .tls_config(server_tls)
                .unwrap()
                .add_service(crate::lightning::lnrpc::lightning_server::LightningServer::new(mock))
                .serve_with_incoming_shutdown(incoming, async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });

        let endpoint: crate::lightning::LndEndpoint = format!("https://{address}").parse().unwrap();

        let ca_only_tls = tonic::transport::ClientTlsConfig::new()
            .ca_certificate(tonic::transport::Certificate::from_pem(PINNED_CERT_PEM));
        let ca_only_channel = tonic::transport::Endpoint::from(endpoint.uri().clone())
            .connect_timeout(crate::lightning::CONNECT_TIMEOUT)
            .tls_config(ca_only_tls)
            .unwrap()
            .connect_lazy();
        let mut ca_only_client =
            crate::lightning::lnrpc::lightning_client::LightningClient::new(ca_only_channel);
        let ca_only_error = ca_only_client
            .list_invoices(crate::lightning::lnrpc::ListInvoiceRequest {
                pending_only: false,
                index_offset: 0,
                num_max_invoices: 1,
                reversed: false,
            })
            .await
            .unwrap_err();
        let ca_only_debug = format!("{ca_only_error:?}");
        assert!(ca_only_debug.contains("CaUsedAsEndEntity"), "{ca_only_debug}");

        let macaroon: crate::lightning::LndMacaroon = "deadbeef".parse().unwrap();
        let pinned_client =
            crate::lightning::LndClient::connect_lazy(&endpoint, &pinned_cert, macaroon).unwrap();
        pinned_client.probe().await.unwrap();

        let dual_macaroon: crate::lightning::LndMacaroon = "deadbeef".parse().unwrap();
        let dual_client =
            crate::lightning::LndClient::connect_lazy(&endpoint, &dual_cert, dual_macaroon)
                .unwrap();
        dual_client.probe().await.unwrap();

        let other_macaroon: crate::lightning::LndMacaroon = "deadbeef".parse().unwrap();
        let wrong_client =
            crate::lightning::LndClient::connect_lazy(&endpoint, &other_cert, other_macaroon)
                .unwrap();
        let error = wrong_client.probe().await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::Rpc(_)), "{error}");

        let _ = shutdown_tx.send(());
        server.await.unwrap();

        let rotated_listener = tokio::net::TcpListener::bind(address).await.unwrap();
        let rotated_incoming = tokio_stream::wrappers::TcpListenerStream::new(rotated_listener);
        let rotated_identity = tonic::transport::Identity::from_pem(OTHER_CERT_PEM, OTHER_KEY_PEM);
        let rotated_tls = tonic::transport::ServerTlsConfig::new().identity(rotated_identity);
        let rotated_mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        let rotated_server = tokio::spawn(async move {
            let _served = tonic::transport::Server::builder()
                .tls_config(rotated_tls)
                .unwrap()
                .add_service(crate::lightning::lnrpc::lightning_server::LightningServer::new(
                    rotated_mock,
                ))
                .serve_with_incoming(rotated_incoming)
                .await;
        });

        dual_client.probe().await.unwrap();
        let stale_error = pinned_client.probe().await.unwrap_err();
        assert!(matches!(stale_error, crate::lightning::LightningError::Rpc(_)), "{stale_error}");
        rotated_server.abort();

        let validities = pinned_cert.validities().unwrap();
        assert_eq!(validities.len(), 1);
        let validity = validities[0];
        assert_eq!(validity.not_before.year(), 2020);
        assert_eq!(validity.not_after.year(), 2049);

        let pinned_verifier = crate::lightning::PinnedCertificateVerifier::new(pinned_cert.clone());
        let at_start =
            rustls::pki_types::UnixTime::since_unix_epoch(std::time::Duration::from_secs(
                u64::try_from(validity.not_before.unix_timestamp()).unwrap(),
            ));
        pinned_verifier
            .verify_server_cert(&pinned_cert.certificates()[0], &[], &server_name, &[], at_start)
            .unwrap();
        let at_end = rustls::pki_types::UnixTime::since_unix_epoch(std::time::Duration::from_secs(
            u64::try_from(validity.not_after.unix_timestamp()).unwrap(),
        ));
        pinned_verifier
            .verify_server_cert(&pinned_cert.certificates()[0], &[], &server_name, &[], at_end)
            .unwrap();
        let before_valid =
            rustls::pki_types::UnixTime::since_unix_epoch(std::time::Duration::from_secs(
                u64::try_from(validity.not_before.unix_timestamp()).unwrap() - 1,
            ));
        assert_eq!(
            pinned_verifier
                .verify_server_cert(
                    &pinned_cert.certificates()[0],
                    &[],
                    &server_name,
                    &[],
                    before_valid,
                )
                .unwrap_err(),
            rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidYet)
        );
        let after_valid =
            rustls::pki_types::UnixTime::since_unix_epoch(std::time::Duration::from_secs(
                u64::try_from(validity.not_after.unix_timestamp()).unwrap() + 1,
            ));
        assert_eq!(
            pinned_verifier
                .verify_server_cert(
                    &pinned_cert.certificates()[0],
                    &[],
                    &server_name,
                    &[],
                    after_valid,
                )
                .unwrap_err(),
            rustls::Error::InvalidCertificate(rustls::CertificateError::Expired)
        );

        for beyond_dates in [i64::MAX.cast_unsigned(), u64::MAX] {
            let beyond_dates = rustls::pki_types::UnixTime::since_unix_epoch(
                std::time::Duration::from_secs(beyond_dates),
            );
            assert_eq!(
                pinned_verifier
                    .verify_server_cert(
                        &pinned_cert.certificates()[0],
                        &[],
                        &server_name,
                        &[],
                        beyond_dates,
                    )
                    .unwrap_err(),
                rustls::Error::InvalidCertificate(rustls::CertificateError::Expired)
            );
        }

        let staggered_bundle: crate::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD
                .encode(format!("{PINNED_CERT_PEM}{THIRD_CERT_PEM}"))
                .parse()
                .unwrap();
        let staggered_verifier =
            crate::lightning::PinnedCertificateVerifier::new(staggered_bundle.clone());
        let third_validity = third_cert.validities().unwrap()[0];
        let before_third =
            rustls::pki_types::UnixTime::since_unix_epoch(std::time::Duration::from_secs(
                u64::try_from(third_validity.not_before.unix_timestamp()).unwrap() - 1,
            ));
        staggered_verifier
            .verify_server_cert(
                &pinned_cert.certificates()[0],
                &[],
                &server_name,
                &[],
                before_third,
            )
            .unwrap();
        assert_eq!(
            staggered_verifier
                .verify_server_cert(
                    &third_cert.certificates()[0],
                    &[],
                    &server_name,
                    &[],
                    before_third,
                )
                .unwrap_err(),
            rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidYet)
        );
        let after_third =
            rustls::pki_types::UnixTime::since_unix_epoch(std::time::Duration::from_secs(
                u64::try_from(third_validity.not_after.unix_timestamp()).unwrap() + 1,
            ));
        staggered_verifier
            .verify_server_cert(&pinned_cert.certificates()[0], &[], &server_name, &[], after_third)
            .unwrap();
        assert_eq!(
            staggered_verifier
                .verify_server_cert(
                    &third_cert.certificates()[0],
                    &[],
                    &server_name,
                    &[],
                    after_third,
                )
                .unwrap_err(),
            rustls::Error::InvalidCertificate(rustls::CertificateError::Expired)
        );
        assert_eq!(
            staggered_verifier
                .verify_server_cert(
                    &other_cert.certificates()[0],
                    &[],
                    &server_name,
                    &[],
                    at_start,
                )
                .unwrap_err(),
            rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer)
        );
    }

    #[test]
    fn macaroon_decodes_mixed_case_hex() {
        let mac: crate::lightning::LndMacaroon = "0123456789abcdefABCDEF".parse().unwrap();
        assert_eq!(
            mac.to_bytes().as_slice(),
            &[0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xab, 0xcd, 0xef]
        );
    }

    #[test]
    fn lnd_rejects_incomplete_certificate_even_with_parseable_validity() {
        fn short_der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
            assert!(content.len() < 0x80);
            let mut out = vec![tag, u8::try_from(content.len()).unwrap()];
            out.extend_from_slice(content);
            out
        }

        let validity = short_der_tlv(
            0x30,
            &[short_der_tlv(0x17, b"250101000000Z"), short_der_tlv(0x18, b"20250101000000Z")]
                .concat(),
        );
        let tbs = short_der_tlv(
            0x30,
            &[
                short_der_tlv(0x02, &[0x01]),
                short_der_tlv(0x30, &[]),
                short_der_tlv(0x30, &[]),
                validity,
            ]
            .concat(),
        );
        let v1_equal = short_der_tlv(0x30, &tbs);
        let parsed = database_runtime::parse_certificate_validity(&v1_equal).unwrap();
        assert_eq!(parsed.not_before, parsed.not_after);

        let incomplete = crate::lightning::LndTlsCertificate {
            certificates: crate::lightning::PinnedCertificates::One([v1_equal.into()]),
        };
        assert_eq!(
            incomplete.validities(),
            Err(crate::lightning::CertificateValidityError::InvalidDer)
        );
        assert_eq!(
            incomplete.assess_validity(parsed.not_before),
            Err(crate::lightning::CertificateValidityError::InvalidDer)
        );
    }

    #[test]
    fn tls_bundle_validity_covers_all_single_and_dual_states_symmetrically() {
        let parse = |pem: String| -> crate::lightning::LndTlsCertificate {
            base64::engine::general_purpose::STANDARD.encode(pem).parse().unwrap()
        };
        let window = |pem: &str| parse(pem.to_owned()).validities().unwrap()[0];
        let long = window(PINNED_CERT_PEM);
        let late = window(THIRD_CERT_PEM);
        let old = window(EXPIRED_2021_CERT_PEM);
        let second = time::Duration::seconds(1);

        let count = |count: usize| std::num::NonZeroUsize::new(count).unwrap();
        let active = |total: usize, soonest: time::OffsetDateTime, now: time::OffsetDateTime| {
            database_runtime::ActiveCertificates {
                count: count(total),
                soonest: crate::lightning::ActiveCertificate {
                    not_after: soonest,
                    remaining_seconds: u64::try_from((soonest - now).whole_seconds()).unwrap(),
                },
                latest_not_after: soonest,
            }
        };
        let expired = |total: usize, latest_not_after: time::OffsetDateTime| {
            database_runtime::ExpiredCertificates { count: count(total), latest_not_after }
        };
        let not_yet_valid = |total: usize, earliest_not_before: time::OffsetDateTime| {
            database_runtime::NotYetValidCertificates { count: count(total), earliest_not_before }
        };

        let single = parse(PINNED_CERT_PEM.to_owned());
        for now in [long.not_before, late.not_before, long.not_after] {
            assert_eq!(
                single.assess_validity(now),
                Ok(crate::lightning::TlsBundleValidity::Active {
                    active: active(1, long.not_after, now),
                    expired: None,
                    not_yet_valid: None,
                })
            );
        }
        assert_eq!(
            single.assess_validity(long.not_after + second),
            Ok(crate::lightning::TlsBundleValidity::Expired(expired(1, long.not_after)))
        );
        assert_eq!(
            single.assess_validity(long.not_before - second),
            Ok(crate::lightning::TlsBundleValidity::NotYetValid(not_yet_valid(1, long.not_before)))
        );

        let after_late = late.not_after + second;
        let before_late = late.not_before - second;
        for dual in [
            parse(format!("{PINNED_CERT_PEM}{THIRD_CERT_PEM}")),
            parse(format!("{THIRD_CERT_PEM}{PINNED_CERT_PEM}")),
        ] {
            assert_eq!(
                dual.assess_validity(late.not_before),
                Ok(crate::lightning::TlsBundleValidity::Active {
                    active: database_runtime::ActiveCertificates {
                        latest_not_after: long.not_after,
                        ..active(2, late.not_after, late.not_before)
                    },
                    expired: None,
                    not_yet_valid: None,
                })
            );
            assert_eq!(
                dual.assess_validity(after_late),
                Ok(crate::lightning::TlsBundleValidity::Active {
                    active: active(1, long.not_after, after_late),
                    expired: Some(expired(1, late.not_after)),
                    not_yet_valid: None,
                })
            );
            assert_eq!(
                dual.assess_validity(before_late),
                Ok(crate::lightning::TlsBundleValidity::Active {
                    active: active(1, long.not_after, before_late),
                    expired: None,
                    not_yet_valid: Some(not_yet_valid(1, late.not_before)),
                })
            );
            assert_eq!(
                dual.assess_validity(long.not_after + second),
                Ok(crate::lightning::TlsBundleValidity::Expired(expired(2, long.not_after)))
            );
            assert_eq!(
                dual.assess_validity(long.not_before - second),
                Ok(crate::lightning::TlsBundleValidity::NotYetValid(not_yet_valid(
                    2,
                    long.not_before
                )))
            );
        }

        for gapped in [
            parse(format!("{EXPIRED_2021_CERT_PEM}{THIRD_CERT_PEM}")),
            parse(format!("{THIRD_CERT_PEM}{EXPIRED_2021_CERT_PEM}")),
        ] {
            assert_eq!(
                gapped.assess_validity(before_late),
                Ok(crate::lightning::TlsBundleValidity::ExpiredAndNotYetValid {
                    expired: expired(1, old.not_after),
                    not_yet_valid: not_yet_valid(1, late.not_before),
                })
            );
        }
    }

    #[test]
    fn lnd_rpc_errors_name_the_scope_of_a_denial_and_the_detail_of_any_other_failure() {
        let format = |status: &tonic::Status, detail| {
            crate::lightning::lnd_rpc_error("GetInfo", "info:read", status, detail)
        };

        for status in [
            tonic::Status::permission_denied("echoed deadbeef"),
            tonic::Status::unknown("permission denied"),
        ] {
            for detail in
                [crate::lightning::ErrorDetail::Include, crate::lightning::ErrorDetail::Redact]
            {
                assert_eq!(
                    format(&status, detail),
                    crate::lightning::LightningError::InvalidConfiguration(format!(
                        "GetInfo failed ({}, requires info:read)",
                        tonic::Code::PermissionDenied
                    ))
                );
            }
        }

        for (code, message, shown) in [
            (tonic::Code::Unknown, "  echoed deadbeef  ", ": echoed deadbeef"),
            (
                tonic::Code::Unknown,
                "open tls.key: permission denied",
                ": open tls.key: permission denied",
            ),
            (tonic::Code::Unavailable, "permission denied", ": permission denied"),
            (tonic::Code::Cancelled, "echoed deadbeef", ": echoed deadbeef"),
            (tonic::Code::Unavailable, "", ""),
            (tonic::Code::Unavailable, "   \t\n ", ""),
        ] {
            let status = tonic::Status::new(code, message);
            assert_eq!(
                format(&status, crate::lightning::ErrorDetail::Include),
                crate::lightning::LightningError::Rpc(format!("GetInfo failed ({code}{shown})"))
            );
            assert_eq!(
                format(&status, crate::lightning::ErrorDetail::Redact),
                crate::lightning::LightningError::Rpc(format!("GetInfo failed ({code})"))
            );
        }
    }

    #[tokio::test]
    async fn probe_rejects_readonly_and_invoice_macaroons_naming_missing_scopes() {
        let balance_error = crate::lightning::balance_rpc::<()>(
            "WalletBalance",
            "onchain:read",
            std::future::ready(Err(tonic::Status::unavailable("backend restarting"))),
        )
        .await
        .unwrap_err();
        assert_eq!(
            balance_error,
            crate::lightning::LightningError::Rpc(format!(
                "WalletBalance failed ({}: backend restarting)",
                tonic::Code::Unavailable
            ))
        );

        let mut unauthenticated_mock =
            MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        unauthenticated_mock.expected_macaroon = "other".to_owned();
        let (client, server) = start_mock_lnd(unauthenticated_mock).await;
        let probe_error = client.probe().await.unwrap_err();
        assert_eq!(
            probe_error,
            crate::lightning::LightningError::Rpc(format!(
                "ListInvoices failed ({}: wrong macaroon)",
                tonic::Code::Unauthenticated
            ))
        );
        let node_info_error = client.node_info().await.unwrap_err();
        assert_eq!(
            node_info_error,
            crate::lightning::LightningError::Rpc(format!(
                "GetInfo failed ({}: wrong macaroon)",
                tonic::Code::Unauthenticated
            ))
        );
        let mut rpc_client =
            crate::lightning::lnrpc::lightning_client::LightningClient::new(client.channel.clone());
        let permissions_error = client
            .check_permissions(&mut rpc_client, b"secret", &[("info", "read")])
            .await
            .unwrap_err();
        assert_eq!(
            permissions_error,
            crate::lightning::LightningError::Rpc(format!(
                "CheckMacaroonPermissions failed ({})",
                tonic::Code::Unauthenticated
            ))
        );
        server.abort();
        let mut readonly_mock =
            MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        readonly_mock.granted_permissions = vec![
            ("info".to_owned(), "read".to_owned()),
            ("invoices".to_owned(), "read".to_owned()),
            ("offchain".to_owned(), "read".to_owned()),
        ];
        let (client, server) = start_mock_lnd(readonly_mock).await;
        let error = client.probe().await.unwrap_err();
        assert!(
            matches!(error, crate::lightning::LightningError::InvalidConfiguration(_)),
            "{error}"
        );
        let text = error.to_string();
        assert!(text.contains("invoices:write"), "{text}");
        assert!(text.contains("offchain:write"), "{text}");
        server.abort();

        let mut invoice_mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        invoice_mock.granted_permissions = vec![
            ("invoices".to_owned(), "read".to_owned()),
            ("invoices".to_owned(), "write".to_owned()),
        ];
        let (client, server) = start_mock_lnd(invoice_mock).await;
        let error = client.probe().await.unwrap_err();
        assert!(
            matches!(error, crate::lightning::LightningError::InvalidConfiguration(_)),
            "{error}"
        );
        let text = error.to_string();
        assert!(text.contains("info:read"), "{text}");
        server.abort();

        let missing_balance_mock =
            MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        *missing_balance_mock.channel_balance_satoshis.lock().unwrap() = None;
        let (client, server) = start_mock_lnd(missing_balance_mock).await;
        let error = client.probe().await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::InvalidResponse(_)), "{error}");
        server.abort();
    }

    #[tokio::test]
    async fn discover_settled_tip_reaches_tip_beyond_ten_thousand_invoices() {
        let mut records = Vec::with_capacity(10_500);
        for index in 1_u64..=10_500 {
            let mut hash = [0_u8; 32];
            hash[..8].copy_from_slice(&index.to_be_bytes());
            let (state, settle_index, amt_paid_sat) = if index == 5_200 {
                (crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(), 1, 100)
            } else if index == 5_201 {
                (crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(), 5_060, 100)
            } else if index >= 10_450 {
                (
                    crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
                    5_000 + (index - 10_450),
                    100,
                )
            } else {
                (crate::lightning::lnrpc::invoice::InvoiceState::Open.into(), 0, 0)
            };
            records.push(crate::lightning::lnrpc::Invoice {
                r_hash: hash.to_vec(),
                payment_request: format!("lnbcrt100n1p0tip{index}"),
                value: 100,
                amt_paid_sat,
                state,
                settle_index,
                ..Default::default()
            });
        }
        let invoices = std::sync::Arc::new(std::sync::Mutex::new(records));
        let (client, server) = start_mock_lnd(MockLnd::new(invoices)).await;

        assert!(client.check_first_settled().await.is_err());
        let tip = client.discover_settled_tip().await.unwrap().unwrap();
        assert_eq!(*tip, 5_060);
        server.abort();
    }

    #[tokio::test]
    async fn discover_settled_tip_handles_empty_history_silent_tip_and_errors() {
        let empty = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (client, server) = start_mock_lnd(MockLnd::new(empty)).await;
        client.check_first_settled().await.unwrap();
        assert_eq!(client.discover_settled_tip().await.unwrap(), None);
        server.abort();

        let with_first =
            std::sync::Arc::new(std::sync::Mutex::new(vec![crate::lightning::lnrpc::Invoice {
                r_hash: vec![0x21; 32],
                payment_request: "lnbcrt100n1p0first".to_owned(),
                value: 100,
                amt_paid_sat: 100,
                state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
                settle_index: 1,
                ..Default::default()
            }]));
        let (client, server) = start_mock_lnd(MockLnd::new(with_first)).await;
        client.check_first_settled().await.unwrap();
        server.abort();

        let silent_at_tip =
            std::sync::Arc::new(std::sync::Mutex::new(vec![crate::lightning::lnrpc::Invoice {
                r_hash: vec![0x22; 32],
                payment_request: "lnbcrt100n1p0silenttip".to_owned(),
                value: 100,
                amt_paid_sat: 100,
                state: crate::lightning::lnrpc::invoice::InvoiceState::Settled.into(),
                settle_index: 42,
                ..Default::default()
            }]));
        let (client, server) = start_mock_lnd(MockLnd::new(silent_at_tip)).await;
        assert_eq!(*client.discover_settled_tip().await.unwrap().unwrap(), 42);
        server.abort();

        let many_open: Vec<_> = (1_u64..=10_100)
            .map(|index| {
                let mut hash = [0_u8; 32];
                hash[..8].copy_from_slice(&index.to_be_bytes());
                crate::lightning::lnrpc::Invoice {
                    r_hash: hash.to_vec(),
                    payment_request: format!("lnbcrt100n1p0open{index}"),
                    value: 100,
                    state: crate::lightning::lnrpc::invoice::InvoiceState::Open.into(),
                    ..Default::default()
                }
            })
            .collect();
        let (client, server) =
            start_mock_lnd(MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(many_open))))
                .await;
        let error = client.discover_settled_tip().await.unwrap_err();
        assert!(matches!(error, crate::lightning::LightningError::Rpc(_)), "{error}");
        assert!(error.to_string().contains("reached bound"), "{error}");
        server.abort();
    }

    #[tokio::test]
    async fn drain_settled_tip_says_why_it_stopped_short_of_the_tip() {
        let out_of_order = crate::lightning::LightningError::InvalidResponse(
            "SubscribeInvoices delivered non-monotonic settle_index 11 after 12".to_owned(),
        );
        let closed = crate::lightning::LightningError::Rpc(
            "SubscribeInvoices stream closed before reaching settled tip".to_owned(),
        );
        let silent = crate::lightning::LightningError::Rpc(
            "SubscribeInvoices is silent about the invoices settled after 10".to_owned(),
        );
        for (subscribe_mode, expected) in [
            (SubscribeMode::OutOfOrder, out_of_order),
            (SubscribeMode::CloseAfterSnapshot, closed),
            (SubscribeMode::Stall, silent),
        ] {
            let invoices = [10, 12, 11].map(settled_invoice).to_vec();
            let mut mock = MockLnd::new(std::sync::Arc::new(std::sync::Mutex::new(invoices)));
            mock.subscribe_mode = subscribe_mode;
            let (client, server) = start_mock_lnd(mock).await;
            let start_tip = database::types::PositiveBigint::try_from(10).unwrap();
            assert_eq!(client.drain_settled_tip(start_tip).await, Err(expected.clone()));
            if subscribe_mode == SubscribeMode::OutOfOrder {
                assert_eq!(client.settled_invoices_after(10).await, Err(expected));
            }
            server.abort();
        }
    }

    fn every_50_milliseconds(
        invoices: impl Iterator<Item = crate::lightning::lnrpc::Invoice> + Send + 'static,
    ) -> crate::lightning::InvoiceStream {
        let paced =
            futures_util::StreamExt::then(futures_util::stream::iter(invoices), async |invoice| {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                Ok(invoice)
            });
        answered_stream(futures_util::StreamExt::chain(paced, futures_util::stream::pending()))
    }

    async fn drain_for_a_second(
        stream: &mut crate::lightning::InvoiceStream,
        messages_max: usize,
        settled_max: usize,
    ) -> (
        Result<crate::lightning::BoundedInvoiceDrain, crate::lightning::LightningError>,
        usize,
        u128,
    ) {
        let start = tokio::time::Instant::now();
        let mut settled = 0;
        let stop = crate::lightning::LndClient::drain_settled_stream(
            stream,
            1,
            std::time::Duration::from_secs(1),
            messages_max,
            |_| {
                settled += 1;
                if settled < settled_max {
                    std::ops::ControlFlow::Continue(())
                } else {
                    std::ops::ControlFlow::Break(())
                }
            },
        )
        .await;
        (stop, settled, start.elapsed().as_millis())
    }

    #[tokio::test(start_paused = true)]
    async fn a_settled_drain_ends_at_the_first_bound_it_reaches() {
        type Stop = crate::lightning::BoundedInvoiceDrain;
        let open = |count| std::iter::repeat_n(crate::lightning::lnrpc::Invoice::default(), count);
        let settled = |count| (2..).take(count).map(settled_invoice);

        let mut stream = every_50_milliseconds(open(20));
        assert_eq!(drain_for_a_second(&mut stream, 20, 20).await, (Ok(Stop::Idle), 0, 150));
        let mut stream = every_50_milliseconds(settled(17));
        assert_eq!(drain_for_a_second(&mut stream, 20, 20).await, (Ok(Stop::Idle), 17, 1000));
        let mut stream = every_50_milliseconds(settled(18));
        assert_eq!(drain_for_a_second(&mut stream, 20, 20).await, (Ok(Stop::Deadline), 18, 1000));

        let mut stream = every_50_milliseconds(open(1).chain(settled(3)));
        let bounded = drain_for_a_second(&mut stream, 3, 20).await;
        assert_eq!(bounded, (Ok(Stop::MessageBound), 2, 150));
        let mut stream = every_50_milliseconds(settled(4));
        let stopped = drain_for_a_second(&mut stream, 20, 3).await;
        assert_eq!(stopped, (Ok(Stop::Stopped), 3, 150));
        assert_eq!(stream.message().await.unwrap().unwrap().settle_index, 5);
    }

    #[tokio::test(start_paused = true)]
    async fn a_settled_drain_ends_with_its_stream_or_on_a_repeated_settle_index() {
        let after = |settle_indexes: &[u8], last| {
            let invoices: Vec<_> =
                settle_indexes.iter().map(|&index| Ok(settled_invoice(index))).collect();
            answered_stream(futures_util::stream::iter(invoices.into_iter().chain(last)))
        };
        let closed = drain_for_a_second(&mut after(&[1, 2, 3], None), 20, 20).await;
        assert_eq!(closed, (Ok(crate::lightning::BoundedInvoiceDrain::StreamClosed), 2, 0));

        let status = tonic::Status::unavailable("LND is restarting");
        let failed = drain_for_a_second(&mut after(&[2], Some(Err(status.clone()))), 20, 20).await;
        let error = crate::lightning::LightningError::Rpc(status.to_string());
        assert_eq!(failed, (Err(error), 1, 0));

        let repeated = drain_for_a_second(&mut after(&[2, 3, 3], None), 20, 20).await;
        let error = crate::lightning::LightningError::InvalidResponse(
            "SubscribeInvoices delivered non-monotonic settle_index 3 after 3".to_owned(),
        );
        assert_eq!(repeated, (Err(error), 2, 0));
    }

    #[test]
    fn scan_page_for_highest_settled_picks_maximum_regardless_of_order() {
        let invoice = |byte: u8, state: crate::lightning::lnrpc::invoice::InvoiceState, settle| {
            crate::lightning::lnrpc::Invoice {
                r_hash: vec![byte; 32],
                payment_request: format!("lnbcrt100n1p0scan{byte}"),
                value: 100,
                amt_paid_sat: 100,
                state: state.into(),
                settle_index: settle,
                ..Default::default()
            }
        };
        let settled = crate::lightning::lnrpc::invoice::InvoiceState::Settled;
        let open = crate::lightning::lnrpc::invoice::InvoiceState::Open;

        let empty = crate::lightning::scan_page_for_highest_settled(&[]).unwrap();
        assert_eq!(empty, None);

        let page = vec![
            invoice(0x01, open, 0),
            invoice(0x02, settled, 10),
            invoice(0x03, settled, 40),
            invoice(0x04, settled, 25),
            invoice(0x05, open, 0),
        ];
        let highest = crate::lightning::scan_page_for_highest_settled(&page).unwrap().unwrap();
        assert_eq!(*highest, 40);
    }
}
