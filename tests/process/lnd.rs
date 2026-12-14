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

const CA_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBgDCCASWgAwIBAgICEAAwCgYIKoZIzj0EAwIwJTEjMCEGA1UEAwwac2VyaWFs
bWludC10ZXN0LXRydXN0ZWQtY2EwHhcNMjAwMTAxMDAwMDAwWhcNNDkxMjMxMjM1
OTU5WjAlMSMwIQYDVQQDDBpzZXJpYWxtaW50LXRlc3QtdHJ1c3RlZC1jYTBZMBMG
ByqGSM49AgEGCCqGSM49AwEHA0IABKZgYCxbFa45BzOVbqj7pf+ZNwQDjcF4tAKd
18+WaWWxZIy+mtKER9SddxM2qyTcvS4A8TtbwpwdiFJaOyiYpuajRTBDMBIGA1Ud
EwEB/wQIMAYBAf8CAQAwDgYDVR0PAQH/BAQDAgEGMB0GA1UdDgQWBBRZ0uBQyyuh
rZ+JhMxbKkhh/c3Q7zAKBggqhkjOPQQDAgNJADBGAiEAu6gnjR4ayzzwfeDxW6AK
91AyZ1aYhNhmYhj/+FDXPSwCIQCVqN22tmbbQY4q4KIl8VXbNzQt7YSJplLYUC1E
GYK/LQ==
-----END CERTIFICATE-----
";

const SERVER_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBvDCCAWKgAwIBAgICEAEwCgYIKoZIzj0EAwIwJTEjMCEGA1UEAwwac2VyaWFs
bWludC10ZXN0LXRydXN0ZWQtY2EwHhcNMjAwMTAxMDAwMDAwWhcNNDkxMjMxMjM1
OTU5WjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwWTATBgcqhkjOPQIBBggqhkjOPQMB
BwNCAAQ9IHnZof7mA0f+ZuCpYMiTJuUP9P8/ovjO/+Ki3ubxFkiNWUAHbT/g1RI4
upP5b8jdMfLfTqLM34RbD4S79wGro4GSMIGPMAwGA1UdEwEB/wQCMAAwDgYDVR0P
AQH/BAQDAgeAMBMGA1UdJQQMMAoGCCsGAQUFBwMBMBoGA1UdEQQTMBGHBH8AAAGC
CWxvY2FsaG9zdDAdBgNVHQ4EFgQUSTlLsz+i2csafw9jQPlJHUQS5m4wHwYDVR0j
BBgwFoAUWdLgUMsroa2fiYTMWypIYf3N0O8wCgYIKoZIzj0EAwIDSAAwRQIgK9dT
aqcPJW7hAumcUMG9fcIdG2GbgUPv5VjEBbQnZccCIQCxF5FvPDeClkT2D8ZmvryJ
JRT4qVyOit23tcK+YN/OOw==
-----END CERTIFICATE-----
";

const SERVER_KEY_PEM: &str = "\
-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIGzJjjGiO0YVNU/vEIFvTWeom5coEG2oIRkB1EWzumO2oAoGCCqGSM49
AwEHoUQDQgAEPSB52aH+5gNH/mbgqWDIkyblD/T/P6L4zv/iot7m8RZIjVlAB20/
4NUSOLqT+W/I3THy306izN+EWw+Eu/cBqw==
-----END EC PRIVATE KEY-----
";

const UNTRUSTED_CA_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIBgzCCASmgAwIBAgICEAAwCgYIKoZIzj0EAwIwJzElMCMGA1UEAwwcc2VyaWFs
bWludC10ZXN0LXVudHJ1c3RlZC1jYTAeFw0yMDAxMDEwMDAwMDBaFw00OTEyMzEy
MzU5NTlaMCcxJTAjBgNVBAMMHHNlcmlhbG1pbnQtdGVzdC11bnRydXN0ZWQtY2Ew
WTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAARFEYSFo0Ud7CCaJtE6/j2tw7v2mN1c
yeTCTv1sTU89N/ZERDMAg5Zs6t9ke1uUYVpVcee4uVtnYXuTelj0k84Ko0UwQzAS
BgNVHRMBAf8ECDAGAQH/AgEAMA4GA1UdDwEB/wQEAwIBBjAdBgNVHQ4EFgQUmiLe
/2paRBtui7nvcAH75ScMwzowCgYIKoZIzj0EAwIDSAAwRQIgGbN5sF5a0ygIr2Ru
F+y2jK8gqf5JJTpVVDdQ/tMcvdACIQCPg3sBE/+PeFg6UJ6j+zQXU6J47elnrnEI
TIj02CqOcg==
-----END CERTIFICATE-----
";

struct Service {
    expected_macaroon: String,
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
            identity_pubkey: "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
                .to_owned(),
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
    task: tokio::task::JoinHandle<()>,
}

impl MockLnd {
    pub async fn start(expected_macaroon: &str) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        let identity = tonic::transport::Identity::from_pem(SERVER_CERT_PEM, SERVER_KEY_PEM);
        let tls = tonic::transport::ServerTlsConfig::new().identity(identity);
        let service = Service { expected_macaroon: expected_macaroon.to_owned() };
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
            tls_cert_base64: base64::engine::general_purpose::STANDARD.encode(CA_CERT_PEM),
            task,
        }
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn tls_cert_base64(&self) -> &str {
        &self.tls_cert_base64
    }

    pub fn untrusted_cert_base64() -> String {
        base64::engine::general_purpose::STANDARD.encode(UNTRUSTED_CA_CERT_PEM)
    }
}

impl Drop for MockLnd {
    fn drop(&mut self) {
        self.task.abort();
    }
}
