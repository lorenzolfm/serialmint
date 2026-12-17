use base64::Engine as _;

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

struct Service {
    expected_macaroon: String,
    identity_pubkey: String,
    subscribe_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[tonic::async_trait]
impl lnrpc::lightning_server::Lightning for Service {
    async fn get_info(
        &self,
        request: tonic::Request<lnrpc::GetInfoRequest>,
    ) -> Result<tonic::Response<lnrpc::GetInfoResponse>, tonic::Status> {
        let actual = request.metadata().get("macaroon").and_then(|value| value.to_str().ok());
        if actual != Some(self.expected_macaroon.as_str()) {
            return Err(tonic::Status::unauthenticated("invalid macaroon"));
        }
        Ok(tonic::Response::new(lnrpc::GetInfoResponse {
            identity_pubkey: self.identity_pubkey.clone(),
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
        let actual = request.metadata().get("macaroon").and_then(|value| value.to_str().ok());
        if actual != Some(self.expected_macaroon.as_str()) {
            return Err(tonic::Status::unauthenticated("invalid macaroon"));
        }
        Ok(tonic::Response::new(lnrpc::ListInvoiceResponse::default()))
    }

    type SubscribeInvoicesStream =
        tokio_stream::wrappers::ReceiverStream<Result<lnrpc::Invoice, tonic::Status>>;

    async fn subscribe_invoices(
        &self,
        request: tonic::Request<lnrpc::InvoiceSubscription>,
    ) -> Result<tonic::Response<Self::SubscribeInvoicesStream>, tonic::Status> {
        self.subscribe_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let actual = request.metadata().get("macaroon").and_then(|value| value.to_str().ok());
        if actual != Some(self.expected_macaroon.as_str()) {
            return Err(tonic::Status::unauthenticated("invalid macaroon"));
        }
        let (_sender, receiver) = tokio::sync::mpsc::channel(1);
        Ok(tonic::Response::new(tokio_stream::wrappers::ReceiverStream::new(receiver)))
    }

    async fn channel_balance(
        &self,
        request: tonic::Request<lnrpc::ChannelBalanceRequest>,
    ) -> Result<tonic::Response<lnrpc::ChannelBalanceResponse>, tonic::Status> {
        let actual = request.metadata().get("macaroon").and_then(|value| value.to_str().ok());
        if actual != Some(self.expected_macaroon.as_str()) {
            return Err(tonic::Status::unauthenticated("invalid macaroon"));
        }
        Ok(tonic::Response::new(lnrpc::ChannelBalanceResponse {
            local_balance: Some(lnrpc::Amount { sat: 0, msat: 0 }),
        }))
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
        Self::start_with_pubkey(expected_macaroon, DEFAULT_IDENTITY_PUBKEY).await
    }

    pub async fn start_with_pubkey(expected_macaroon: &str, identity_pubkey: &str) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let identity =
            tonic::transport::Identity::from_pem(SELF_SIGNED_CERT_PEM, SELF_SIGNED_KEY_PEM);
        let tls = tonic::transport::ServerTlsConfig::new().identity(identity);
        let subscribe_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let service = Service {
            expected_macaroon: expected_macaroon.to_owned(),
            identity_pubkey: identity_pubkey.to_owned(),
            subscribe_calls: std::sync::Arc::clone(&subscribe_calls),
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
            tls_cert_base64: base64::engine::general_purpose::STANDARD.encode(SELF_SIGNED_CERT_PEM),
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
