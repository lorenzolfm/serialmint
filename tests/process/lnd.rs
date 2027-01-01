use base64::Engine as _;
use bitcoin::hex::DisplayHex as _;

#[expect(
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    clippy::as_conversions,
    clippy::pedantic,
    dead_code,
    reason = "generated protobuf server for mock LND in process tests"
)]
mod lnrpc {
    tonic::include_proto!("lnrpc");
}

const SELF_SIGNED_CERT_PEM: &str = "\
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

const SELF_SIGNED_KEY_PEM: &str = "\
-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIKLlG/moMBNvNGitjljORnm7WJlyjB5RCcEkw2HaFWgDoAoGCCqGSM49
AwEHoUQDQgAEEiqpBTqMukHZhK54E1GMMT5DtdXUM0iO2RPekVFeNT3qwqLHhol8
Jj7ET2L6d+zaCptXiYiRzG2t5NeoSh4xIQ==
-----END EC PRIVATE KEY-----
";

const UNTRUSTED_CERT_PEM: &str = "\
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

const DEFAULT_IDENTITY_PUBKEY: &str =
    "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";

const EXPIRED_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIB2zCCAYGgAwIBAgIBATAKBggqhkjOPQQDAjBHMR8wHQYDVQQKDBZsbmQgYXV0
b2dlbmVyYXRlZCBjZXJ0MSQwIgYDVQQDDBtzZXJpYWxtaW50LXRlc3QtbG5kLWV4
cGlyZWQwHhcNMjAwMTAxMDAwMDAwWhcNMjAwMTAyMDAwMDAwWjBHMR8wHQYDVQQK
DBZsbmQgYXV0b2dlbmVyYXRlZCBjZXJ0MSQwIgYDVQQDDBtzZXJpYWxtaW50LXRl
c3QtbG5kLWV4cGlyZWQwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAATb1ZyzAFnX
QJ/7PnuA0NL7LcUcXU20vAhnULGhhpbOEQtifg33ayZ/oTfquOGS4ITnJSAwIAfa
vuoq5Muv5f/2o14wXDAPBgNVHRMBAf8EBTADAQH/MA4GA1UdDwEB/wQEAwIChDAa
BgNVHREEEzARgglsb2NhbGhvc3SHBH8AAAEwHQYDVR0OBBYEFPp2zp2Uk+nseeUu
ZB4WaOIWQHqxMAoGCCqGSM49BAMCA0gAMEUCIQD97l2Fq0HLfatIIvKBt1aKC17Q
kenTrsqboCWICrdkzAIgH4z4ro+fJEbOo2V+IPRPl4Gcj+cp74FP1SfkeW2wAsA=
-----END CERTIFICATE-----
";

const EXPIRED_KEY_PEM: &str = "\
-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIDrQedh5FgohPUvtD5LyQTmBFAr48VbjEBvhDTp7l/0MoAoGCCqGSM49
AwEHoUQDQgAE29WcswBZ10Cf+z57gNDS+y3FHF1NtLwIZ1CxoYaWzhELYn4N92sm
f6E36rjhkuCE5yUgMCAH2r7qKuTLr+X/9g==
-----END EC PRIVATE KEY-----
";

const ALL_PERMISSIONS: &[(&str, &str)] = &[
    ("macaroon", "read"),
    ("info", "read"),
    ("invoices", "read"),
    ("invoices", "write"),
    ("offchain", "read"),
    ("offchain", "write"),
    ("onchain", "read"),
];

#[derive(Clone, Copy)]
enum Subscription {
    Silent,
    Refused,
}

#[derive(Clone, Copy)]
struct SettledTip {
    settle_index: u64,
    subscription: Subscription,
}

struct Service {
    expected_macaroon: String,
    identity_pubkey: String,
    synced_to_chain: bool,
    subscribe_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    granted_permissions: Vec<(String, String)>,
    settled_tip: Option<SettledTip>,
}

impl Service {
    fn check_auth<T>(
        &self,
        request: &tonic::Request<T>,
        entity: &str,
        action: &str,
    ) -> Result<(), tonic::Status> {
        let actual = request.metadata().get("macaroon").and_then(|value| value.to_str().ok());
        if actual != Some(self.expected_macaroon.as_str()) {
            return Err(tonic::Status::unauthenticated("invalid macaroon"));
        }
        if !self.has_permission(entity, action) {
            return Err(tonic::Status::permission_denied(format!(
                "permission denied for {entity}:{action}"
            )));
        }
        Ok(())
    }

    fn has_permission(&self, entity: &str, action: &str) -> bool {
        self.granted_permissions.iter().any(|(e, a)| e == entity && a == action)
    }
}

#[tonic::async_trait]
impl lnrpc::lightning_server::Lightning for Service {
    async fn query_routes(
        &self,
        _request: tonic::Request<lnrpc::QueryRoutesRequest>,
    ) -> Result<tonic::Response<lnrpc::QueryRoutesResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("no routes"))
    }

    async fn get_info(
        &self,
        request: tonic::Request<lnrpc::GetInfoRequest>,
    ) -> Result<tonic::Response<lnrpc::GetInfoResponse>, tonic::Status> {
        self.check_auth(&request, "info", "read")?;
        Ok(tonic::Response::new(lnrpc::GetInfoResponse {
            identity_pubkey: self.identity_pubkey.clone(),
            synced_to_chain: self.synced_to_chain,
            chains: vec![lnrpc::Chain {
                chain: "bitcoin".to_owned(),
                network: "regtest".to_owned(),
            }],
        }))
    }

    async fn add_invoice(
        &self,
        _request: tonic::Request<lnrpc::Invoice>,
    ) -> Result<tonic::Response<lnrpc::AddInvoiceResponse>, tonic::Status> {
        Err(tonic::Status::unimplemented("not used in process tests"))
    }

    async fn list_invoices(
        &self,
        request: tonic::Request<lnrpc::ListInvoiceRequest>,
    ) -> Result<tonic::Response<lnrpc::ListInvoiceResponse>, tonic::Status> {
        self.check_auth(&request, "invoices", "read")?;
        let Some(tip) = self.settled_tip else {
            return Ok(tonic::Response::new(lnrpc::ListInvoiceResponse::default()));
        };
        Ok(tonic::Response::new(lnrpc::ListInvoiceResponse {
            invoices: vec![lnrpc::Invoice {
                r_hash: vec![0xaa; 32],
                payment_request: "lnbcrt100n1p0mocktip".to_owned(),
                value: 100,
                amt_paid_sat: 100,
                state: lnrpc::invoice::InvoiceState::Settled.into(),
                settle_index: tip.settle_index,
                ..Default::default()
            }],
            last_index_offset: 1,
            first_index_offset: 1,
        }))
    }

    type SubscribeInvoicesStream =
        tokio_stream::wrappers::ReceiverStream<Result<lnrpc::Invoice, tonic::Status>>;

    async fn subscribe_invoices(
        &self,
        request: tonic::Request<lnrpc::InvoiceSubscription>,
    ) -> Result<tonic::Response<Self::SubscribeInvoicesStream>, tonic::Status> {
        self.subscribe_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.check_auth(&request, "invoices", "read")?;
        match self.settled_tip.map(|tip| tip.subscription) {
            Some(Subscription::Refused) => {
                Err(tonic::Status::unavailable("mock LND refuses SubscribeInvoices"))
            },
            Some(Subscription::Silent) | None => std::future::pending().await,
        }
    }

    async fn channel_balance(
        &self,
        request: tonic::Request<lnrpc::ChannelBalanceRequest>,
    ) -> Result<tonic::Response<lnrpc::ChannelBalanceResponse>, tonic::Status> {
        self.check_auth(&request, "offchain", "read")?;
        Ok(tonic::Response::new(lnrpc::ChannelBalanceResponse {
            local_balance: Some(lnrpc::Amount { sat: 0, msat: 0 }),
            unsettled_local_balance: Some(lnrpc::Amount { sat: 0, msat: 0 }),
            pending_open_local_balance: Some(lnrpc::Amount { sat: 0, msat: 0 }),
        }))
    }

    async fn wallet_balance(
        &self,
        request: tonic::Request<lnrpc::WalletBalanceRequest>,
    ) -> Result<tonic::Response<lnrpc::WalletBalanceResponse>, tonic::Status> {
        self.check_auth(&request, "onchain", "read")?;
        Ok(tonic::Response::new(lnrpc::WalletBalanceResponse {
            confirmed_balance: 0,
            unconfirmed_balance: 0,
        }))
    }

    async fn pending_channels(
        &self,
        request: tonic::Request<lnrpc::PendingChannelsRequest>,
    ) -> Result<tonic::Response<lnrpc::PendingChannelsResponse>, tonic::Status> {
        self.check_auth(&request, "offchain", "read")?;
        Ok(tonic::Response::new(lnrpc::PendingChannelsResponse { total_limbo_balance: 0 }))
    }

    async fn check_macaroon_permissions(
        &self,
        request: tonic::Request<lnrpc::CheckMacPermRequest>,
    ) -> Result<tonic::Response<lnrpc::CheckMacPermResponse>, tonic::Status> {
        self.check_auth(&request, "macaroon", "read")?;
        let inner = request.into_inner();
        if inner.macaroon.as_slice().to_lower_hex_string() != self.expected_macaroon {
            return Err(tonic::Status::invalid_argument("wrong macaroon body"));
        }
        if !inner.permissions.iter().all(|perm| self.has_permission(&perm.entity, &perm.action)) {
            return Err(tonic::Status::invalid_argument("permission denied"));
        }
        Ok(tonic::Response::new(lnrpc::CheckMacPermResponse { valid: true }))
    }
}

pub struct MockLnd {
    endpoint: String,
    tls_cert_base64: String,
    subscribe_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl MockLnd {
    pub async fn start(expected_macaroon: &str) -> Self {
        Self::start_with_config(
            expected_macaroon,
            DEFAULT_IDENTITY_PUBKEY,
            true,
            ALL_PERMISSIONS,
            SELF_SIGNED_CERT_PEM,
            SELF_SIGNED_KEY_PEM,
            None,
        )
        .await
    }

    pub async fn start_unsynced(expected_macaroon: &str) -> Self {
        Self::start_with_config(
            expected_macaroon,
            DEFAULT_IDENTITY_PUBKEY,
            false,
            ALL_PERMISSIONS,
            SELF_SIGNED_CERT_PEM,
            SELF_SIGNED_KEY_PEM,
            None,
        )
        .await
    }

    pub async fn start_with_pubkey(expected_macaroon: &str, identity_pubkey: &str) -> Self {
        Self::start_with_config(
            expected_macaroon,
            identity_pubkey,
            true,
            ALL_PERMISSIONS,
            SELF_SIGNED_CERT_PEM,
            SELF_SIGNED_KEY_PEM,
            None,
        )
        .await
    }

    pub async fn start_with_permissions(
        expected_macaroon: &str,
        permissions: &[(&str, &str)],
    ) -> Self {
        Self::start_with_config(
            expected_macaroon,
            DEFAULT_IDENTITY_PUBKEY,
            true,
            permissions,
            SELF_SIGNED_CERT_PEM,
            SELF_SIGNED_KEY_PEM,
            None,
        )
        .await
    }

    pub async fn start_with_settled_tip(expected_macaroon: &str, tip_settle_index: u64) -> Self {
        Self::start_with_config(
            expected_macaroon,
            DEFAULT_IDENTITY_PUBKEY,
            true,
            ALL_PERMISSIONS,
            SELF_SIGNED_CERT_PEM,
            SELF_SIGNED_KEY_PEM,
            Some(SettledTip { settle_index: tip_settle_index, subscription: Subscription::Silent }),
        )
        .await
    }

    pub async fn start_with_undiscoverable_tip(expected_macaroon: &str) -> Self {
        Self::start_with_config(
            expected_macaroon,
            DEFAULT_IDENTITY_PUBKEY,
            true,
            ALL_PERMISSIONS,
            SELF_SIGNED_CERT_PEM,
            SELF_SIGNED_KEY_PEM,
            Some(SettledTip { settle_index: 1, subscription: Subscription::Refused }),
        )
        .await
    }

    pub async fn start_expired(expected_macaroon: &str) -> Self {
        Self::start_with_config(
            expected_macaroon,
            DEFAULT_IDENTITY_PUBKEY,
            true,
            ALL_PERMISSIONS,
            EXPIRED_CERT_PEM,
            EXPIRED_KEY_PEM,
            None,
        )
        .await
    }

    async fn start_with_config(
        expected_macaroon: &str,
        identity_pubkey: &str,
        synced_to_chain: bool,
        permissions: &[(&str, &str)],
        cert_pem: &'static str,
        key_pem: &'static str,
        settled_tip: Option<SettledTip>,
    ) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let identity = tonic::transport::Identity::from_pem(cert_pem, key_pem);
        let tls = tonic::transport::ServerTlsConfig::new().identity(identity);
        let subscribe_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let service = Service {
            expected_macaroon: expected_macaroon.to_owned(),
            identity_pubkey: identity_pubkey.to_owned(),
            synced_to_chain,
            subscribe_calls: std::sync::Arc::clone(&subscribe_calls),
            granted_permissions: permissions
                .iter()
                .map(|(entity, action)| ((*entity).to_owned(), (*action).to_owned()))
                .collect(),
            settled_tip,
        };
        let task = tokio::spawn(async move {
            let _served = tonic::transport::Server::builder()
                .tls_config(tls)
                .unwrap()
                .add_service(lnrpc::lightning_server::LightningServer::new(service))
                .serve_with_incoming(incoming)
                .await;
        });
        Self {
            endpoint: format!("https://{address}"),
            tls_cert_base64: base64::engine::general_purpose::STANDARD.encode(cert_pem),
            subscribe_calls,
            task,
        }
    }

    pub fn subscribe_calls(&self) -> usize {
        self.subscribe_calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn tls_cert_base64(&self) -> &str {
        &self.tls_cert_base64
    }

    pub fn untrusted_cert_base64() -> String {
        base64::engine::general_purpose::STANDARD.encode(UNTRUSTED_CERT_PEM)
    }
}

impl Drop for MockLnd {
    fn drop(&mut self) {
        self.task.abort();
    }
}
