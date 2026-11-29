use base64::Engine as _;

const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

const UNARY_RPC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

const STREAM_OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

const STREAM_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(150);

const STREAM_TOTAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

const STREAM_MESSAGES_MAX: usize = 1000;

const LIST_PAGE_SIZE: u64 = 100;

const TLS_CERTIFICATE_BYTES_MAX: usize = 32 * 1024;

const MACAROON_HEX_MAX: usize = 8192;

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
            Self::ContainsQuery => formatter.write_str("must not contain a query string"),
        }
    }
}

impl std::error::Error for LndEndpointError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LndEndpoint(tonic::transport::Uri);

impl LndEndpoint {
    #[must_use]
    pub fn is_tls(&self) -> bool {
        self.0.scheme_str() == Some("https")
    }

    #[must_use]
    pub const fn uri(&self) -> &tonic::transport::Uri {
        &self.0
    }

    #[cfg(test)]
    fn insecure_http_for_test(address: std::net::SocketAddr) -> Self {
        let uri: tonic::transport::Uri = format!("http://{address}").parse().unwrap();
        Self(uri)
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
        if authority.as_str().contains('@') {
            return Err(LndEndpointError::ContainsCredentials);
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
                formatter.write_str("decoded certificate is not a PEM CERTIFICATE block")
            },
        }
    }
}

impl std::error::Error for LndTlsCertificateError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LndTlsCertificate(Vec<u8>);

impl LndTlsCertificate {
    #[must_use]
    pub fn pem_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::str::FromStr for LndTlsCertificate {
    type Err = LndTlsCertificateError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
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
        if !pem.contains("-----BEGIN CERTIFICATE-----")
            || !pem.contains("-----END CERTIFICATE-----")
        {
            return Err(LndTlsCertificateError::NotPemCertificate);
        }
        Ok(Self(bytes))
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

pub struct LndMacaroon(zeroize::Zeroizing<String>);

impl zeroize::ZeroizeOnDrop for LndMacaroon {}

impl std::fmt::Debug for LndMacaroon {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LndMacaroon(..)")
    }
}

impl LndMacaroon {
    fn metadata_value(
        &self,
    ) -> Result<tonic::metadata::MetadataValue<tonic::metadata::Ascii>, LightningError> {
        self.0.as_str().parse().map_err(|_| {
            LightningError::InvalidConfiguration("macaroon is not valid ASCII metadata".to_owned())
        })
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceRequest {
    pub amount_satoshis: u64,
    pub memo: String,
    pub expiry_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedInvoice {
    pub request: database::queries::mint_quotes::Bolt11Invoice,
    pub payment_hash: database::queries::mint_quotes::PaymentHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayInvoiceRequest {
    pub request: String,
    pub payment_hash: database::queries::mint_quotes::PaymentHash,
    pub fee_limit_satoshis: u64,
    pub timeout: std::time::Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum PaymentState {
    Unknown,
    InFlight,
    Succeeded { preimage: database::queries::melt_quotes::PaymentPreimage, fee_paid_satoshis: u64 },
    Failed { created_at: Option<time::OffsetDateTime> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum PaymentOutcome {
    Succeeded { preimage: database::queries::melt_quotes::PaymentPreimage, fee_paid_satoshis: u64 },
    Failed,
    InFlight,
}

pub trait Lightning: Send + Sync + 'static {
    fn add_invoice<'client>(
        &'client self,
        request: InvoiceRequest,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<CreatedInvoice, LightningError>> + Send + 'client>,
    >;

    fn settled_invoices_after<'client>(
        &'client self,
        settle_index: u64,
    ) -> std::pin::Pin<
        Box<
            dyn Future<Output = Result<Vec<features::mint::SettledInvoice>, LightningError>>
                + Send
                + 'client,
        >,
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

    fn channel_balance_satoshis<'client>(
        &'client self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<u64, LightningError>> + Send + 'client>>;
}

pub struct LndClient {
    channel: tonic::transport::Channel,
    macaroon: LndMacaroon,
}

impl LndClient {
    pub fn connect_lazy(
        endpoint: &LndEndpoint,
        tls_certificate: &LndTlsCertificate,
        macaroon: LndMacaroon,
    ) -> Result<Self, LightningError> {
        let mut builder = tonic::transport::Endpoint::from(endpoint.uri().clone())
            .connect_timeout(CONNECT_TIMEOUT);
        if endpoint.is_tls() {
            let certificate_authority =
                tonic::transport::Certificate::from_pem(tls_certificate.pem_bytes());
            let tls =
                tonic::transport::ClientTlsConfig::new().ca_certificate(certificate_authority);
            builder = builder
                .tls_config(tls)
                .map_err(|error| LightningError::InvalidConfiguration(error.to_string()))?;
        }
        let channel = builder.connect_lazy();
        Ok(Self { channel, macaroon })
    }

    fn unary_request<T>(&self, message: T) -> Result<tonic::Request<T>, LightningError> {
        let mut request = tonic::Request::new(message);
        request.set_timeout(UNARY_RPC_TIMEOUT);
        request.metadata_mut().insert("macaroon", self.macaroon.metadata_value()?);
        Ok(request)
    }

    fn streaming_request<T>(&self, message: T) -> Result<tonic::Request<T>, LightningError> {
        let mut request = tonic::Request::new(message);
        request.metadata_mut().insert("macaroon", self.macaroon.metadata_value()?);
        Ok(request)
    }

    async fn list_settled_window(
        &self,
        reversed: bool,
    ) -> Result<Vec<features::mint::SettledInvoice>, LightningError> {
        let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
        let request = self.unary_request(lnrpc::ListInvoiceRequest {
            pending_only: false,
            index_offset: 0,
            num_max_invoices: LIST_PAGE_SIZE,
            reversed,
        })?;
        let response = client
            .list_invoices(request)
            .await
            .map_err(|status| LightningError::Rpc(status.to_string()))?
            .into_inner();
        let mut settled = Vec::new();
        for invoice in response.invoices {
            if let Some(parsed) = parse_settled_invoice(&invoice, 0)? {
                settled.push(parsed);
            }
        }
        Ok(settled)
    }

    async fn settled_from_start(
        &self,
    ) -> Result<Vec<features::mint::SettledInvoice>, LightningError> {
        let mut by_index = std::collections::BTreeMap::new();
        by_index.extend(
            self.subscribe_settled_after(1)
                .await?
                .into_iter()
                .map(|invoice| (*invoice.settle_index, invoice)),
        );
        if !by_index.contains_key(&1) {
            by_index.extend(
                self.list_settled_window(true)
                    .await?
                    .into_iter()
                    .map(|invoice| (*invoice.settle_index, invoice)),
            );
        }
        if !by_index.contains_key(&1) {
            by_index.extend(
                self.list_settled_window(false)
                    .await?
                    .into_iter()
                    .map(|invoice| (*invoice.settle_index, invoice)),
            );
        }
        Ok(by_index.into_values().take(features::mint::SETTLED_BATCH_MAX).collect())
    }

    async fn subscribe_settled_after(
        &self,
        after_settle_index: u64,
    ) -> Result<Vec<features::mint::SettledInvoice>, LightningError> {
        assert!(after_settle_index > 0);
        let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
        let request = self.streaming_request(lnrpc::InvoiceSubscription {
            add_index: 0,
            settle_index: after_settle_index,
        })?;
        let response =
            tokio::time::timeout(STREAM_OPEN_TIMEOUT, client.subscribe_invoices(request))
                .await
                .map_err(|_| {
                    LightningError::Rpc("SubscribeInvoices timed out opening stream".to_owned())
                })?
                .map_err(|status| LightningError::Rpc(status.to_string()))?;
        let mut stream = response.into_inner();
        let deadline = tokio::time::Instant::now() + STREAM_TOTAL_TIMEOUT;
        let mut settled = Vec::new();
        for _ in 0..STREAM_MESSAGES_MAX {
            if settled.len() >= features::mint::SETTLED_BATCH_MAX {
                break;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            let wait = STREAM_IDLE_TIMEOUT.min(deadline.saturating_duration_since(now));
            match tokio::time::timeout(wait, stream.message()).await {
                Ok(Ok(Some(invoice))) => {
                    if let Some(parsed) = parse_settled_invoice(&invoice, after_settle_index)? {
                        settled.push(parsed);
                    }
                },
                Ok(Ok(None)) | Err(_) => break,
                Ok(Err(status)) => return Err(LightningError::Rpc(status.to_string())),
            }
        }
        settled.sort_unstable_by_key(|invoice| *invoice.settle_index);
        Ok(settled)
    }
}

fn parse_settled_invoice(
    invoice: &lnrpc::Invoice,
    after_settle_index: u64,
) -> Result<Option<features::mint::SettledInvoice>, LightningError> {
    if invoice.state() != lnrpc::invoice::InvoiceState::Settled
        || invoice.settle_index <= after_settle_index
    {
        return Ok(None);
    }
    let hash_bytes: [u8; 32] = invoice.r_hash.as_slice().try_into().map_err(|_| {
        LightningError::InvalidResponse(format!(
            "settled invoice r_hash is {} bytes, expected 32",
            invoice.r_hash.len()
        ))
    })?;
    let amount_paid_satoshis = u64::try_from(invoice.amt_paid_sat).map_err(|_| {
        LightningError::InvalidResponse(format!(
            "settled invoice amt_paid_sat is negative: {}",
            invoice.amt_paid_sat
        ))
    })?;
    let settle_index_i64 = i64::try_from(invoice.settle_index).map_err(|_| {
        LightningError::InvalidResponse(format!(
            "settled invoice settle_index exceeds i64: {}",
            invoice.settle_index
        ))
    })?;
    let settle_index =
        database::types::NonNegativeBigint::try_from(settle_index_i64).map_err(|_| {
            LightningError::InvalidResponse("settled invoice settle_index is negative".to_owned())
        })?;
    Ok(Some(features::mint::SettledInvoice {
        payment_hash: database::queries::mint_quotes::PaymentHash::new(hash_bytes),
        amount_paid_satoshis,
        settle_index,
    }))
}

impl Lightning for LndClient {
    fn add_invoice<'client>(
        &'client self,
        request: InvoiceRequest,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<CreatedInvoice, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let value = i64::try_from(request.amount_satoshis).map_err(|_| {
                LightningError::InvalidConfiguration("amount_satoshis exceeds i64".to_owned())
            })?;
            let expiry = i64::try_from(request.expiry_seconds).map_err(|_| {
                LightningError::InvalidConfiguration("expiry_seconds exceeds i64".to_owned())
            })?;
            let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
            let rpc_request = self.unary_request(lnrpc::Invoice {
                memo: request.memo,
                value,
                expiry,
                ..Default::default()
            })?;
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
            Ok(CreatedInvoice {
                request: bolt11,
                payment_hash: database::queries::mint_quotes::PaymentHash::new(hash_bytes),
            })
        })
    }

    fn settled_invoices_after<'client>(
        &'client self,
        settle_index: u64,
    ) -> std::pin::Pin<
        Box<
            dyn Future<Output = Result<Vec<features::mint::SettledInvoice>, LightningError>>
                + Send
                + 'client,
        >,
    > {
        Box::pin(async move {
            if settle_index == 0 {
                self.settled_from_start().await
            } else {
                self.subscribe_settled_after(settle_index).await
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
            })?;
            let opened =
                tokio::time::timeout(STREAM_OPEN_TIMEOUT, client.track_payment_v2(request))
                    .await
                    .map_err(|_| {
                    LightningError::Rpc("TrackPaymentV2 timed out opening stream".to_owned())
                })?;
            let mut stream = match opened {
                Ok(response) => response.into_inner(),
                Err(status) if status.code() == tonic::Code::NotFound => {
                    return Ok(PaymentState::Unknown);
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
                Err(status) if status.code() == tonic::Code::NotFound => Ok(PaymentState::Unknown),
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
            let fee_limit_milli_satoshis = request
                .fee_limit_satoshis
                .checked_mul(1000)
                .and_then(|value| i64::try_from(value).ok())
                .ok_or_else(|| {
                    LightningError::InvalidConfiguration(
                        "fee_limit_satoshis exceeds i64 millisatoshis".to_owned(),
                    )
                })?;
            let timeout_seconds = i32::try_from(request.timeout.as_secs().clamp(1, 300))
                .unwrap_or_else(|_| unreachable!("clamped timeout fits in i32"));
            let mut client = routerrpc::router_client::RouterClient::new(self.channel.clone());
            let rpc_request = self.streaming_request(routerrpc::SendPaymentRequest {
                payment_request: request.request,
                timeout_seconds,
                fee_limit_sat: 0,
                fee_limit_msat: fee_limit_milli_satoshis,
                no_inflight_updates: true,
            })?;
            let deadline = tokio::time::Instant::now() + request.timeout;
            let opened =
                match tokio::time::timeout(request.timeout, client.send_payment_v2(rpc_request))
                    .await
                {
                    Ok(Ok(response)) => response.into_inner(),
                    Ok(Err(status)) if status.code() == tonic::Code::AlreadyExists => {
                        return Ok(PaymentOutcome::InFlight);
                    },
                    Ok(Err(status)) => return Err(LightningError::Rpc(status.to_string())),
                    Err(_) => return Ok(PaymentOutcome::InFlight),
                };
            let mut stream = opened;
            for _ in 0..STREAM_MESSAGES_MAX {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return Ok(PaymentOutcome::InFlight);
                }
                let remaining = deadline.saturating_duration_since(now);
                match tokio::time::timeout(remaining, stream.message()).await {
                    Ok(Ok(Some(payment))) => match parse_payment_state(&payment)? {
                        PaymentState::Succeeded { preimage, fee_paid_satoshis } => {
                            return Ok(PaymentOutcome::Succeeded { preimage, fee_paid_satoshis });
                        },
                        PaymentState::Failed { .. } => return Ok(PaymentOutcome::Failed),
                        PaymentState::InFlight | PaymentState::Unknown => {},
                    },
                    Ok(Ok(None)) | Err(_) => return Ok(PaymentOutcome::InFlight),
                    Ok(Err(status)) if status.code() == tonic::Code::AlreadyExists => {
                        return Ok(PaymentOutcome::InFlight);
                    },
                    Ok(Err(status)) => return Err(LightningError::Rpc(status.to_string())),
                }
            }
            Ok(PaymentOutcome::InFlight)
        })
    }

    fn channel_balance_satoshis<'client>(
        &'client self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<u64, LightningError>> + Send + 'client>> {
        Box::pin(async move {
            let mut client = lnrpc::lightning_client::LightningClient::new(self.channel.clone());
            let request = self.unary_request(lnrpc::ChannelBalanceRequest {})?;
            let response = client
                .channel_balance(request)
                .await
                .map_err(|status| LightningError::Rpc(status.to_string()))?
                .into_inner();
            Ok(response.local_balance.map_or(0, |amount| amount.sat))
        })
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

#[derive(Clone)]
pub enum FakePaymentBehavior {
    Succeed { preimage: database::queries::melt_quotes::PaymentPreimage, fee_paid_satoshis: u64 },
    Fail,
    HangInFlight,
    Error(String),
}

#[derive(Default)]
struct FakeState {
    next_id: u64,
    next_settle_index: i64,
    fail_with: Option<String>,
    invoices: Vec<FakeInvoice>,
    payment_behaviors:
        std::collections::HashMap<database::queries::mint_quotes::PaymentHash, FakePaymentBehavior>,
    tracked_payments:
        std::collections::HashMap<database::queries::mint_quotes::PaymentHash, PaymentState>,
    payment_attempts: std::collections::HashMap<database::queries::mint_quotes::PaymentHash, u32>,
    track_errors: std::collections::HashMap<database::queries::mint_quotes::PaymentHash, String>,
    channel_balance_satoshis: u64,
}

struct FakeInvoice {
    payment_hash: database::queries::mint_quotes::PaymentHash,
    amount_satoshis: u64,
    memo: String,
    settled: Option<(database::types::NonNegativeBigint, u64)>,
}

pub struct FakeLightning {
    state: std::sync::Mutex<FakeState>,
}

impl Default for FakeLightning {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeLightning {
    #[must_use]
    pub fn new() -> Self {
        Self { state: std::sync::Mutex::new(FakeState::default()) }
    }

    #[must_use]
    pub fn failing(message: impl Into<String>) -> Self {
        let state = FakeState { fail_with: Some(message.into()), ..FakeState::default() };
        Self { state: std::sync::Mutex::new(state) }
    }

    pub fn settle(&self, payment_hash: database::queries::mint_quotes::PaymentHash) -> u64 {
        let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        state.next_settle_index += 1;
        let settle_index = database::types::NonNegativeBigint::try_from(state.next_settle_index)
            .unwrap_or_else(|_| unreachable!("settle_index is positive"));
        let invoice =
            state.invoices.iter_mut().find(|invoice| invoice.payment_hash == payment_hash);
        if let Some(invoice) = invoice {
            invoice.settled = Some((settle_index, amount_paid_satoshis));
        } else {
            state.invoices.push(FakeInvoice {
                payment_hash,
                amount_satoshis: amount_paid_satoshis,
                memo: String::new(),
                settled: Some((settle_index, amount_paid_satoshis)),
            });
        }
        u64::try_from(*settle_index).unwrap_or_else(|_| unreachable!("positive i64 fits in u64"))
    }

    #[must_use]
    pub fn last_invoice(
        &self,
    ) -> Option<(database::queries::mint_quotes::PaymentHash, u64, String)> {
        let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .invoices
            .last()
            .map(|invoice| (invoice.payment_hash, invoice.amount_satoshis, invoice.memo.clone()))
    }

    pub fn set_payment_behavior(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
        behavior: FakePaymentBehavior,
    ) {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        drop(state.payment_behaviors.insert(payment_hash, behavior));
    }

    pub fn set_channel_balance_satoshis(&self, satoshis: u64) {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        state.channel_balance_satoshis = satoshis;
    }

    pub fn set_tracked_payment(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
        payment_state: PaymentState,
    ) {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        drop(state.track_errors.remove(&payment_hash));
        state.tracked_payments.extend([(payment_hash, payment_state)]);
    }

    pub fn set_track_error(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
        error: Option<String>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match error {
            Some(message) => drop(state.track_errors.insert(payment_hash, message)),
            None => drop(state.track_errors.remove(&payment_hash)),
        }
    }

    #[must_use]
    pub fn payment_attempts(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
    ) -> u32 {
        let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        state.payment_attempts.get(&payment_hash).copied().unwrap_or(0)
    }
}

impl Lightning for FakeLightning {
    fn add_invoice<'client>(
        &'client self,
        request: InvoiceRequest,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<CreatedInvoice, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(message) = &state.fail_with {
                return Err(LightningError::Rpc(message.clone()));
            }
            state.next_id += 1;
            let id = state.next_id;
            let mut hash_bytes = [0_u8; 32];
            hash_bytes[24..32].copy_from_slice(&id.to_be_bytes());
            let payment_hash = database::queries::mint_quotes::PaymentHash::new(hash_bytes);
            let raw = format!("lnbcrt{}n1p0fake{id}", request.amount_satoshis);
            let bolt11 = database::queries::mint_quotes::Bolt11Invoice::new(raw)
                .unwrap_or_else(|error| unreachable!("fake invoice is valid bolt11: {error}"));
            state.invoices.push(FakeInvoice {
                payment_hash,
                amount_satoshis: request.amount_satoshis,
                memo: request.memo,
                settled: None,
            });
            Ok(CreatedInvoice { request: bolt11, payment_hash })
        })
    }

    fn settled_invoices_after<'client>(
        &'client self,
        settle_index: u64,
    ) -> std::pin::Pin<
        Box<
            dyn Future<Output = Result<Vec<features::mint::SettledInvoice>, LightningError>>
                + Send
                + 'client,
        >,
    > {
        Box::pin(async move {
            let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(message) = &state.fail_with {
                return Err(LightningError::Rpc(message.clone()));
            }
            let mut settled: Vec<_> = state
                .invoices
                .iter()
                .filter_map(|invoice| {
                    let (index, amount_paid_satoshis) = invoice.settled?;
                    let index_u64 = u64::try_from(*index)
                        .unwrap_or_else(|_| unreachable!("non_negative_bigint fits in u64"));
                    (index_u64 > settle_index).then_some(features::mint::SettledInvoice {
                        payment_hash: invoice.payment_hash,
                        amount_paid_satoshis,
                        settle_index: index,
                    })
                })
                .collect();
            settled.sort_unstable_by_key(|invoice| *invoice.settle_index);
            settled.truncate(features::mint::SETTLED_BATCH_MAX);
            Ok(settled)
        })
    }

    fn track_payment<'client>(
        &'client self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<PaymentState, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(message) = &state.fail_with {
                return Err(LightningError::Rpc(message.clone()));
            }
            if let Some(message) = state.track_errors.get(&payment_hash) {
                return Err(LightningError::Rpc(message.clone()));
            }
            Ok(state.tracked_payments.get(&payment_hash).copied().unwrap_or(PaymentState::Unknown))
        })
    }

    fn pay_invoice<'client>(
        &'client self,
        request: PayInvoiceRequest,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = Result<PaymentOutcome, LightningError>> + Send + 'client>,
    > {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(message) = &state.fail_with {
                return Err(LightningError::Rpc(message.clone()));
            }
            let attempts = state.payment_attempts.entry(request.payment_hash).or_insert(0);
            *attempts += 1;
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
                    state.tracked_payments.extend([(
                        request.payment_hash,
                        PaymentState::Failed { created_at: None },
                    )]);
                    Ok(PaymentOutcome::Failed)
                },
                FakePaymentBehavior::HangInFlight => {
                    state.tracked_payments.extend([(request.payment_hash, PaymentState::InFlight)]);
                    Ok(PaymentOutcome::InFlight)
                },
                FakePaymentBehavior::Error(message) => Err(LightningError::Rpc(message)),
            }
        })
    }

    fn channel_balance_satoshis<'client>(
        &'client self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<u64, LightningError>> + Send + 'client>> {
        Box::pin(async move {
            let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(message) = &state.fail_with {
                return Err(LightningError::Rpc(message.clone()));
            }
            Ok(state.channel_balance_satoshis)
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::lightning::Lightning as _;
    use base64::Engine as _;

    struct MockLnd {
        expected_macaroon: String,
        invoices: std::sync::Arc<std::sync::Mutex<Vec<crate::lightning::lnrpc::Invoice>>>,
    }

    impl MockLnd {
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
            let payment_request = format!("lnbcrt{}n1p0mock{add_index}", inner.value);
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
            let reversed = request.into_inner().reversed;
            let mut invoices =
                self.invoices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            if reversed {
                invoices.reverse();
            }
            let last_index_offset = u64::try_from(invoices.len()).unwrap();
            Ok(tonic::Response::new(crate::lightning::lnrpc::ListInvoiceResponse {
                invoices,
                last_index_offset,
                first_index_offset: 1,
            }))
        }

        type SubscribeInvoicesStream = tokio_stream::wrappers::ReceiverStream<
            Result<crate::lightning::lnrpc::Invoice, tonic::Status>,
        >;

        async fn subscribe_invoices(
            &self,
            request: tonic::Request<crate::lightning::lnrpc::InvoiceSubscription>,
        ) -> Result<tonic::Response<Self::SubscribeInvoicesStream>, tonic::Status> {
            self.check_macaroon(&request)?;
            let after = request.into_inner().settle_index;
            let snapshot: Vec<_> = self
                .invoices
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .filter(|invoice| invoice.settle_index > after)
                .cloned()
                .collect();
            let (sender, receiver) = tokio::sync::mpsc::channel(16);
            tokio::spawn(async move {
                for invoice in snapshot {
                    if sender.send(Ok(invoice)).await.is_err() {
                        break;
                    }
                }
                std::future::pending::<()>().await;
            });
            Ok(tonic::Response::new(tokio_stream::wrappers::ReceiverStream::new(receiver)))
        }

        async fn channel_balance(
            &self,
            request: tonic::Request<crate::lightning::lnrpc::ChannelBalanceRequest>,
        ) -> Result<tonic::Response<crate::lightning::lnrpc::ChannelBalanceResponse>, tonic::Status>
        {
            self.check_macaroon(&request)?;
            Ok(tonic::Response::new(crate::lightning::lnrpc::ChannelBalanceResponse {
                local_balance: Some(crate::lightning::lnrpc::Amount {
                    sat: 123_456,
                    msat: 123_456_000,
                }),
            }))
        }
    }

    #[test]
    fn config_parsers_validate_endpoint_certificate_and_macaroon() {
        assert!(
            "https://127.0.0.1:10009".parse::<crate::lightning::LndEndpoint>().unwrap().is_tls()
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
            "https://127.0.0.1:10009?x=1".parse::<crate::lightning::LndEndpoint>(),
            Err(crate::lightning::LndEndpointError::ContainsQuery)
        );

        let pem = "-----BEGIN CERTIFICATE-----\nZmFrZQ==\n-----END CERTIFICATE-----\n";
        let encoded = base64::engine::general_purpose::STANDARD.encode(pem);
        let parsed: crate::lightning::LndTlsCertificate = encoded.parse().unwrap();
        assert_eq!(parsed.pem_bytes(), pem.as_bytes());
        assert_eq!(
            "not-base64!".parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotBase64)
        );
        let not_pem = base64::engine::general_purpose::STANDARD.encode("plain text");
        assert_eq!(
            not_pem.parse::<crate::lightning::LndTlsCertificate>(),
            Err(crate::lightning::LndTlsCertificateError::NotPemCertificate)
        );

        let macaroon: crate::lightning::LndMacaroon = "020103AbCd".parse().unwrap();
        assert_eq!(format!("{macaroon:?}"), "LndMacaroon(..)");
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
        assert!(matches!(
            crate::lightning::parse_settled_invoice(&overflow_invoice, 0),
            Err(crate::lightning::LightningError::InvalidResponse(_))
        ));
    }

    #[tokio::test]
    async fn lnd_client_speaks_add_list_and_subscribe_with_macaroon() {
        let invoices = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mock = MockLnd {
            expected_macaroon: "deadbeef".to_owned(),
            invoices: std::sync::Arc::clone(&invoices),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(crate::lightning::lnrpc::lightning_server::LightningServer::new(mock))
                .serve_with_incoming(incoming)
                .await
                .unwrap();
        });

        let endpoint = crate::lightning::LndEndpoint::insecure_http_for_test(address);
        let pem = "-----BEGIN CERTIFICATE-----\nZmFrZQ==\n-----END CERTIFICATE-----\n";
        let certificate: crate::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(pem).parse().unwrap();
        let macaroon: crate::lightning::LndMacaroon = "DEADBEEF".parse().unwrap();
        let client =
            crate::lightning::LndClient::connect_lazy(&endpoint, &certificate, macaroon).unwrap();

        let first = client
            .add_invoice(crate::lightning::InvoiceRequest {
                amount_satoshis: 50,
                memo: "one".to_owned(),
                expiry_seconds: 600,
            })
            .await
            .unwrap();
        let second = client
            .add_invoice(crate::lightning::InvoiceRequest {
                amount_satoshis: 75,
                memo: "two".to_owned(),
                expiry_seconds: 600,
            })
            .await
            .unwrap();
        assert_eq!(first.request.as_str(), "lnbcrt50n1p0mock1");
        assert_eq!(second.request.as_str(), "lnbcrt75n1p0mock2");

        assert_eq!(client.settled_invoices_after(0).await.unwrap(), Vec::new());

        {
            let mut guard = invoices.lock().unwrap();
            guard[0].state = crate::lightning::lnrpc::invoice::InvoiceState::Settled.into();
            guard[0].settle_index = 1;
            guard[0].amt_paid_sat = 50;
        }
        let batch_one = client.settled_invoices_after(0).await.unwrap();
        assert_eq!(
            batch_one,
            vec![features::mint::SettledInvoice {
                payment_hash: first.payment_hash,
                amount_paid_satoshis: 50,
                settle_index: database::types::NonNegativeBigint::try_from(1).unwrap(),
            }]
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
            vec![features::mint::SettledInvoice {
                payment_hash: second.payment_hash,
                amount_paid_satoshis: 75,
                settle_index: database::types::NonNegativeBigint::try_from(2).unwrap(),
            }]
        );

        assert_eq!(client.channel_balance_satoshis().await.unwrap(), 123_456);
        server.abort();
    }

    type TrackResponses =
        std::collections::HashMap<Vec<u8>, Result<crate::lightning::lnrpc::Payment, tonic::Status>>;

    type PayResponses = std::collections::HashMap<
        String,
        Result<Option<crate::lightning::lnrpc::Payment>, tonic::Status>,
    >;

    struct MockRouter {
        expected_macaroon: String,
        track_responses: std::sync::Arc<std::sync::Mutex<TrackResponses>>,
        pay_responses: std::sync::Arc<std::sync::Mutex<PayResponses>>,
    }

    #[tonic::async_trait]
    impl crate::lightning::routerrpc::router_server::Router for MockRouter {
        type SendPaymentV2Stream = tokio_stream::wrappers::ReceiverStream<
            Result<crate::lightning::lnrpc::Payment, tonic::Status>,
        >;
        type TrackPaymentV2Stream = tokio_stream::wrappers::ReceiverStream<
            Result<crate::lightning::lnrpc::Payment, tonic::Status>,
        >;

        async fn send_payment_v2(
            &self,
            request: tonic::Request<crate::lightning::routerrpc::SendPaymentRequest>,
        ) -> Result<tonic::Response<Self::SendPaymentV2Stream>, tonic::Status> {
            let actual = request.metadata().get("macaroon").and_then(|value| value.to_str().ok());
            if actual != Some(self.expected_macaroon.as_str()) {
                return Err(tonic::Status::unauthenticated("wrong macaroon"));
            }
            let body = request.into_inner();
            let outcome = self.pay_responses.lock().unwrap().get(&body.payment_request).cloned();
            let (sender, receiver) = tokio::sync::mpsc::channel(4);
            match outcome {
                Some(Ok(Some(payment))) => {
                    sender.send(Ok(payment)).await.unwrap();
                },
                Some(Ok(None)) => {
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        drop(sender);
                    });
                },
                Some(Err(status)) => return Err(status),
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
                Some(Ok(payment)) => {
                    sender.send(Ok(payment)).await.unwrap();
                },
                Some(Err(status)) => return Err(status),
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
        let hash_flight = database::queries::mint_quotes::PaymentHash::new([0x33; 32]);
        let hash_unknown = database::queries::mint_quotes::PaymentHash::new([0x44; 32]);

        let mut track_map = std::collections::HashMap::new();
        drop(track_map.insert(
            hash_ok.as_bytes().to_vec(),
            Ok(crate::lightning::lnrpc::Payment {
                payment_preimage: preimage.to_hex(),
                status: crate::lightning::lnrpc::payment::PaymentStatus::Succeeded.into(),
                fee_sat: 1,
                fee_msat: 1_500,
                ..Default::default()
            }),
        ));
        drop(track_map.insert(
            hash_fail.as_bytes().to_vec(),
            Ok(crate::lightning::lnrpc::Payment {
                status: crate::lightning::lnrpc::payment::PaymentStatus::Failed.into(),
                ..Default::default()
            }),
        ));
        drop(track_map.insert(
            hash_flight.as_bytes().to_vec(),
            Ok(crate::lightning::lnrpc::Payment {
                status: crate::lightning::lnrpc::payment::PaymentStatus::InFlight.into(),
                ..Default::default()
            }),
        ));

        let mut pay_map = std::collections::HashMap::new();
        drop(pay_map.insert(
            "lnbc100n1p0succeed".to_owned(),
            Ok(Some(crate::lightning::lnrpc::Payment {
                payment_preimage: preimage.to_hex(),
                status: crate::lightning::lnrpc::payment::PaymentStatus::Succeeded.into(),
                fee_sat: 0,
                fee_msat: 500,
                ..Default::default()
            })),
        ));
        drop(pay_map.insert(
            "lnbc100n1p0fail".to_owned(),
            Ok(Some(crate::lightning::lnrpc::Payment {
                status: crate::lightning::lnrpc::payment::PaymentStatus::Failed.into(),
                ..Default::default()
            })),
        ));
        drop(pay_map.insert("lnbc100n1p0slow".to_owned(), Ok(None)));
        drop(pay_map.insert(
            "lnbc100n1p0dup".to_owned(),
            Err(tonic::Status::already_exists("payment is in transition")),
        ));

        let mock = MockRouter {
            expected_macaroon: macaroon_hex.clone(),
            track_responses: std::sync::Arc::new(std::sync::Mutex::new(track_map)),
            pay_responses: std::sync::Arc::new(std::sync::Mutex::new(pay_map)),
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

        let endpoint = crate::lightning::LndEndpoint::insecure_http_for_test(address);
        let certificate_base64 = base64::engine::general_purpose::STANDARD
            .encode("-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n");
        let certificate: crate::lightning::LndTlsCertificate = certificate_base64.parse().unwrap();
        let macaroon: crate::lightning::LndMacaroon = macaroon_hex.parse().unwrap();
        let client =
            crate::lightning::LndClient::connect_lazy(&endpoint, &certificate, macaroon).unwrap();

        assert_eq!(
            client.track_payment(hash_ok).await.unwrap(),
            crate::lightning::PaymentState::Succeeded { preimage, fee_paid_satoshis: 2 }
        );
        assert_eq!(
            client.track_payment(hash_fail).await.unwrap(),
            crate::lightning::PaymentState::Failed { created_at: None }
        );
        assert_eq!(
            client.track_payment(hash_flight).await.unwrap(),
            crate::lightning::PaymentState::InFlight
        );
        assert_eq!(
            client.track_payment(hash_unknown).await.unwrap(),
            crate::lightning::PaymentState::Unknown
        );

        assert_eq!(
            client
                .pay_invoice(crate::lightning::PayInvoiceRequest {
                    request: "lnbc100n1p0succeed".to_owned(),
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
                    request: "lnbc100n1p0fail".to_owned(),
                    payment_hash: hash_fail,
                    fee_limit_satoshis: 2,
                    timeout: std::time::Duration::from_secs(2),
                })
                .await
                .unwrap(),
            crate::lightning::PaymentOutcome::Failed
        );
        assert_eq!(
            client
                .pay_invoice(crate::lightning::PayInvoiceRequest {
                    request: "lnbc100n1p0slow".to_owned(),
                    payment_hash: hash_flight,
                    fee_limit_satoshis: 2,
                    timeout: std::time::Duration::from_millis(200),
                })
                .await
                .unwrap(),
            crate::lightning::PaymentOutcome::InFlight
        );
        assert_eq!(
            client
                .pay_invoice(crate::lightning::PayInvoiceRequest {
                    request: "lnbc100n1p0dup".to_owned(),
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
                    request: "lnbc100n1p0unscripted".to_owned(),
                    payment_hash: hash_unknown,
                    fee_limit_satoshis: 2,
                    timeout: std::time::Duration::from_secs(2),
                })
                .await
                .is_err()
        );

        server.abort();
    }
}
