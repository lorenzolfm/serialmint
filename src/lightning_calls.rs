const DURATION_BUCKETS: [f64; 14] =
    [0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0];

pub struct Measured<L> {
    inner: L,
    duration: opentelemetry::metrics::Histogram<f64>,
}

impl<L> Measured<L> {
    pub fn new(inner: L, meter: &opentelemetry::metrics::Meter) -> Self {
        let duration = meter
            .f64_histogram("serialmint.lightning.call.duration")
            .with_description("How long each call to the Lightning node took, by what it asked for")
            .with_unit("s")
            .with_boundaries(DURATION_BUCKETS.to_vec())
            .build();
        Self { inner, duration }
    }

    async fn measure<T, E: Failure>(
        &self,
        operation: &'static str,
        failed: fn(&T) -> Option<&'static str>,
        call: impl Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        let mut record = Record {
            operation,
            started: std::time::Instant::now(),
            duration: &self.duration,
            error: Some("cancelled"),
        };
        let answer = call.await;
        record.error = match &answer {
            Ok(answered) => failed(answered),
            Err(error) => Some(error.error_type()),
        };
        answer
    }
}

struct Record<'measured> {
    operation: &'static str,
    started: std::time::Instant,
    duration: &'measured opentelemetry::metrics::Histogram<f64>,
    error: Option<&'static str>,
}

impl Drop for Record<'_> {
    fn drop(&mut self) {
        let mut attributes =
            vec![opentelemetry::KeyValue::new("lightning.operation", self.operation)];
        attributes
            .extend(self.error.map(|error| opentelemetry::KeyValue::new("error.type", error)));
        self.duration.record(self.started.elapsed().as_secs_f64(), &attributes);
    }
}

trait Failure {
    fn error_type(&self) -> &'static str;
}

impl Failure for crate::lightning::LightningError {
    fn error_type(&self) -> &'static str {
        match self {
            Self::InvalidConfiguration(_) => "invalid_configuration",
            Self::Rpc(_) => "rpc",
            Self::InvalidResponse(_) => "invalid_response",
        }
    }
}

impl Failure for features::solvency::ReserveBalanceError {
    fn error_type(&self) -> &'static str {
        match self {
            Self::Unavailable(_) => "unavailable",
            Self::WalletUnavailable { .. } => "wallet_unavailable",
        }
    }
}

const fn never<T>(_answered: &T) -> Option<&'static str> {
    None
}

const fn payment_failed(outcome: &crate::lightning::PaymentOutcome) -> Option<&'static str> {
    match outcome {
        crate::lightning::PaymentOutcome::Failed => Some("payment_failed"),
        crate::lightning::PaymentOutcome::Unavailable => Some("payment_unavailable"),
        crate::lightning::PaymentOutcome::Succeeded { .. }
        | crate::lightning::PaymentOutcome::InFlight => None,
    }
}

type Call<'client, T> = std::pin::Pin<
    Box<dyn Future<Output = Result<T, crate::lightning::LightningError>> + Send + 'client>,
>;

impl<L: crate::lightning::Lightning> crate::lightning::Lightning for Measured<L> {
    fn add_invoice(
        &self,
        request: crate::lightning::InvoiceRequest,
    ) -> Call<'_, crate::lightning::AddInvoiceOutcome> {
        Box::pin(self.measure("add_invoice", never, self.inner.add_invoice(request)))
    }

    fn settled_invoices_after(
        &self,
        settle_index: u64,
    ) -> Call<'_, crate::lightning::SettledInvoices> {
        let call = self.inner.settled_invoices_after(settle_index);
        Box::pin(self.measure("settled_invoices_after", never, call))
    }

    fn track_payment(
        &self,
        payment_hash: database::queries::mint_quotes::PaymentHash,
    ) -> Call<'_, crate::lightning::PaymentState> {
        Box::pin(self.measure("track_payment", never, self.inner.track_payment(payment_hash)))
    }

    fn pay_invoice(
        &self,
        request: crate::lightning::PayInvoiceRequest,
    ) -> Call<'_, crate::lightning::PaymentOutcome> {
        Box::pin(self.measure("pay_invoice", payment_failed, self.inner.pay_invoice(request)))
    }

    fn subscribe_settled(&self, settle_index: u64) -> Call<'_, crate::lightning::SettledStream> {
        let call = self.inner.subscribe_settled(settle_index);
        Box::pin(self.measure("subscribe_settled", never, call))
    }

    fn node_info(&self) -> Call<'_, features::melt::LightningNodeInfo> {
        Box::pin(self.measure("node_info", never, self.inner.node_info()))
    }

    fn node_liveness(&self) -> Call<'_, crate::lightning::NodeLiveness> {
        Box::pin(self.measure("node_liveness", never, self.inner.node_liveness()))
    }
}

impl<L: features::solvency::ReserveBalance> features::solvency::ReserveBalance for Measured<L> {
    fn reserve_balances(&self) -> features::solvency::ReserveBalanceFuture<'_> {
        Box::pin(self.measure("reserve_balances", never, self.inner.reserve_balances()))
    }
}

impl Measured<crate::lightning::LndClient> {
    #[must_use]
    pub fn paying_account(&self) -> Option<Measured<crate::lightning::PayingAccountClient>> {
        self.inner
            .paying_account()
            .map(|account| Measured { inner: account, duration: self.duration.clone() })
    }
}

impl<L: features::solvency::PayingAccount> features::solvency::PayingAccount for Measured<L> {
    fn balance_satoshis(&self) -> features::solvency::PayingAccountFuture<'_> {
        Box::pin(self.measure("paying_account_balance", never, self.inner.balance_satoshis()))
    }
}

#[cfg(test)]
mod tests {
    use crate::lightning::Lightning as _;
    use features::solvency::PayingAccount as _;
    use features::solvency::ReserveBalance as _;
    use opentelemetry::metrics::MeterProvider as _;

    struct Recorded {
        exporter: opentelemetry_sdk::metrics::InMemoryMetricExporter,
        meters: opentelemetry_sdk::metrics::SdkMeterProvider,
    }

    impl Recorded {
        fn calls(&self) -> std::collections::BTreeMap<(String, Option<String>), u64> {
            self.meters.force_flush().unwrap();
            let finished = self.exporter.get_finished_metrics().unwrap();
            let last = finished.last().into_iter();
            let metrics = last
                .flat_map(opentelemetry_sdk::metrics::data::ResourceMetrics::scope_metrics)
                .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics);
            let mut calls = std::collections::BTreeMap::new();
            for metric in metrics {
                assert_eq!(metric.name(), "serialmint.lightning.call.duration");
                assert_eq!(metric.unit(), "s");
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::F64(
                    opentelemetry_sdk::metrics::data::MetricData::Histogram(histogram),
                ) = metric.data()
                else {
                    panic!("{metric:?}");
                };
                for point in histogram.data_points() {
                    let attribute = |key: &str| {
                        let found = point.attributes().find(|found| found.key.as_str() == key);
                        found.map(|found| found.value.to_string())
                    };
                    let named =
                        (attribute("lightning.operation").unwrap(), attribute("error.type"));
                    assert_eq!(point.attributes().count(), 1 + usize::from(named.1.is_some()));
                    assert_eq!(calls.insert(named, point.count()), None);
                }
            }
            calls
        }
    }

    fn measured_with<L>(inner: L) -> (crate::lightning_calls::Measured<L>, Recorded) {
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        let measured = crate::lightning_calls::Measured::new(inner, &meters.meter("test"));
        (measured, Recorded { exporter, meters })
    }

    fn measured() -> (crate::lightning_calls::Measured<crate::lightning::FakeLightning>, Recorded) {
        measured_with(crate::lightning::FakeLightning::new())
    }

    fn invoice_request() -> crate::lightning::InvoiceRequest {
        crate::lightning::InvoiceRequest {
            amount_satoshis: database::types::PositiveBigint::try_from(21).unwrap(),
            memo: None,
            expires_at: crate::clock::now_utc() + time::Duration::minutes(10),
        }
    }

    const PAYMENT_HASH: database::queries::mint_quotes::PaymentHash =
        database::queries::mint_quotes::PaymentHash::new([0x11; 32]);

    fn pay_request() -> crate::lightning::PayInvoiceRequest {
        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc100n1p0testmelt".to_owned())
                .unwrap();
        let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(fixed) = invoice.into_kind()
        else {
            panic!("expected fixed invoice");
        };
        crate::lightning::PayInvoiceRequest {
            request: database::queries::melt_quotes::MeltRequest::Fixed(fixed),
            payment_hash: PAYMENT_HASH,
            fee_limit_satoshis: 1,
            timeout: std::time::Duration::from_secs(1),
        }
    }

    async fn call_each(
        lightning: &crate::lightning_calls::Measured<crate::lightning::FakeLightning>,
    ) -> [bool; 8] {
        [
            lightning.add_invoice(invoice_request()).await.is_ok(),
            lightning.settled_invoices_after(0).await.is_ok(),
            lightning.track_payment(PAYMENT_HASH).await.is_ok(),
            lightning.pay_invoice(pay_request()).await.is_ok(),
            lightning.subscribe_settled(0).await.is_ok(),
            lightning.node_info().await.is_ok(),
            lightning.node_liveness().await.is_ok(),
            lightning.reserve_balances().await.is_ok(),
        ]
    }

    const OPERATIONS: [(&str, &str); 8] = [
        ("add_invoice", "rpc"),
        ("settled_invoices_after", "rpc"),
        ("track_payment", "rpc"),
        ("pay_invoice", "rpc"),
        ("subscribe_settled", "rpc"),
        ("node_info", "rpc"),
        ("node_liveness", "rpc"),
        ("reserve_balances", "unavailable"),
    ];

    #[tokio::test]
    async fn each_call_is_counted_once_under_its_operation_and_its_error() {
        let (lightning, recorded) = measured();
        assert_eq!(call_each(&lightning).await, [true; 8]);
        let mut expected: std::collections::BTreeMap<_, _> =
            OPERATIONS.map(|(operation, _)| ((operation.to_owned(), None), 1)).into();
        assert_eq!(recorded.calls(), expected);

        lightning.inner.set_failure("LND is down");
        assert_eq!(call_each(&lightning).await, [false; 8]);
        expected.extend(
            OPERATIONS
                .map(|(operation, error)| ((operation.to_owned(), Some(error.to_owned())), 1)),
        );
        assert_eq!(recorded.calls(), expected);
    }

    #[tokio::test]
    async fn unsynced_node_liveness_is_not_recorded_as_an_rpc_error() {
        let (lightning, recorded) = measured();
        lightning.inner.set_chain_sync(crate::lightning::ChainSync::Lagging);
        let liveness = lightning.node_liveness().await.unwrap();
        assert_eq!(liveness.chain_sync, crate::lightning::ChainSync::Lagging);
        assert!(lightning.node_info().await.is_err());
        assert_eq!(
            recorded.calls(),
            std::collections::BTreeMap::from([
                (("node_info".to_owned(), Some("rpc".to_owned())), 1),
                (("node_liveness".to_owned(), None), 1),
            ])
        );
    }

    #[tokio::test]
    async fn a_payment_that_the_node_gave_up_on_is_an_error_though_the_call_was_answered() {
        let (lightning, recorded) = measured();
        lightning
            .inner
            .set_payment_behavior(PAYMENT_HASH, crate::lightning::FakePaymentBehavior::Fail);
        let outcome = lightning.pay_invoice(pay_request()).await.unwrap();
        assert_eq!(outcome, crate::lightning::PaymentOutcome::Failed);
        let failed = ("pay_invoice".to_owned(), Some("payment_failed".to_owned()));
        assert_eq!(recorded.calls(), std::collections::BTreeMap::from([(failed.clone(), 1)]));

        lightning
            .inner
            .set_payment_behavior(PAYMENT_HASH, crate::lightning::FakePaymentBehavior::Unavailable);
        let outcome = lightning.pay_invoice(pay_request()).await.unwrap();
        assert_eq!(outcome, crate::lightning::PaymentOutcome::Unavailable);
        let unavailable = ("pay_invoice".to_owned(), Some("payment_unavailable".to_owned()));
        assert_eq!(
            recorded.calls(),
            std::collections::BTreeMap::from([(failed, 1), (unavailable, 1)])
        );
    }

    #[tokio::test]
    async fn a_call_that_its_caller_gave_up_on_is_cancelled() {
        let (lightning, recorded) = measured();
        lightning.inner.stall_next_subscribe();
        let waited = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            lightning.subscribe_settled(0),
        )
        .await;
        assert!(waited.is_err());
        let cancelled = ("subscribe_settled".to_owned(), Some("cancelled".to_owned()));
        assert_eq!(recorded.calls(), std::collections::BTreeMap::from([(cancelled, 1)]));
    }

    #[tokio::test]
    async fn paying_account_balance_is_recorded_on_success_and_failure() {
        let (lightning, recorded) = measured();
        lightning.inner.set_paying_account_satoshis(Some(42_000));
        assert_eq!(lightning.balance_satoshis().await.unwrap(), 42_000);
        let ok = ("paying_account_balance".to_owned(), None);
        assert_eq!(recorded.calls(), std::collections::BTreeMap::from([(ok.clone(), 1)]));

        lightning.inner.set_paying_account_satoshis(None);
        assert!(lightning.balance_satoshis().await.is_err());
        let unavailable = ("paying_account_balance".to_owned(), Some("unavailable".to_owned()));
        assert_eq!(recorded.calls(), std::collections::BTreeMap::from([(ok, 1), (unavailable, 1)]));
    }

    #[tokio::test]
    async fn a_paying_account_balance_call_that_its_caller_gave_up_on_is_cancelled() {
        struct PendingPayingAccount;

        impl features::solvency::PayingAccount for PendingPayingAccount {
            fn balance_satoshis(&self) -> features::solvency::PayingAccountFuture<'_> {
                Box::pin(std::future::pending())
            }
        }

        let (account, recorded) = measured_with(PendingPayingAccount);
        let waited =
            tokio::time::timeout(std::time::Duration::from_millis(20), account.balance_satoshis())
                .await;
        assert!(waited.is_err());
        let cancelled = ("paying_account_balance".to_owned(), Some("cancelled".to_owned()));
        assert_eq!(recorded.calls(), std::collections::BTreeMap::from([(cancelled, 1)]));
    }

    #[tokio::test]
    async fn paying_account_derived_from_measured_lnd_client_shares_its_histogram() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let endpoint: crate::lightning::LndEndpoint = format!("https://{address}").parse().unwrap();
        let certificate: crate::lightning::LndTlsCertificate =
            "LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tClptRnJaUT09Ci0tLS0tRU5EIENFUlRJRklDQVRFLS0tLS0K"
                .parse()
                .unwrap();
        let macaroon: crate::lightning::LndMacaroon = "deadbeef".parse().unwrap();
        let client =
            crate::lightning::LndClient::connect_lazy(&endpoint, &certificate, macaroon).unwrap();
        let (unconfigured, _recorded) = measured_with(client);
        assert!(unconfigured.paying_account().is_none());

        let macaroon: crate::lightning::LndMacaroon = "deadbeef".parse().unwrap();
        let pay_macaroon: crate::lightning::LndMacaroon = "0f0e0d0c".parse().unwrap();
        let client = crate::lightning::LndClient::connect_lazy(&endpoint, &certificate, macaroon)
            .unwrap()
            .with_pay_macaroon(Some(pay_macaroon));
        let (lnd, recorded) = measured_with(client);
        let account = lnd.paying_account().expect("paying account configured");

        assert!(account.balance_satoshis().await.is_err());
        assert!(lnd.node_liveness().await.is_err());
        assert_eq!(
            recorded.calls(),
            std::collections::BTreeMap::from([
                (("node_liveness".to_owned(), Some("rpc".to_owned())), 1),
                (("paying_account_balance".to_owned(), Some("unavailable".to_owned())), 1),
            ]),
        );
    }

    #[test]
    fn each_error_has_a_type_of_its_own() {
        use crate::lightning_calls::Failure as _;

        let message = || "message".to_owned();
        let calls = [
            crate::lightning::LightningError::InvalidConfiguration(message()),
            crate::lightning::LightningError::Rpc(message()),
            crate::lightning::LightningError::InvalidResponse(message()),
        ];
        assert_eq!(
            calls.map(|error| error.error_type()),
            ["invalid_configuration", "rpc", "invalid_response"]
        );
        let balances = [
            features::solvency::ReserveBalanceError::Unavailable(message()),
            features::solvency::ReserveBalanceError::WalletUnavailable {
                channel_local_satoshis: 1,
                message: message(),
            },
        ];
        assert_eq!(balances.map(|error| error.error_type()), ["unavailable", "wallet_unavailable"]);
    }
}
