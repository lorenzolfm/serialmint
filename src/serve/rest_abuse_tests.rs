use tower::ServiceExt as _;

const ATTACKER: &str = "203.0.113.66";

const NEIGHBOR: &str = "198.51.100.7";

const ORIGIN: &str = "https://wallet.example.com";

const MINT_QUOTE: &str = "/v1/mint/quote/bolt11";

const MELT_QUOTE: &str = "/v1/melt/quote/bolt11";

const MELT: &str = "/v1/melt/bolt11";

const PUBLIC_URL: &str = "https://mint.lorenzo.sh";

const TAILNET_URL: &str = "https://mint.example.ts.net";

struct Proof {
    json: serde_json::Value,
    hashed_secret: String,
}

struct Answer {
    status: axum::http::StatusCode,
    headers: axum::http::HeaderMap,
    body: serde_json::Value,
}

struct Mint {
    served: crate::testing::Served,
    lightning: std::sync::Arc<serialmint::lightning::FakeLightning>,
    router: handlers::rest::Served<crate::serve::idle::Serving>,
    keyset: serde_json::Value,
}

fn limits(per_ip: u32, global: u32) -> handlers::rest::EndpointQuoteLimits {
    let refill = std::time::Duration::from_hours(1);
    let bucket = |burst| {
        handlers::rest::BucketConfig::new(std::num::NonZeroU32::new(burst).unwrap(), refill)
    };
    handlers::rest::EndpointQuoteLimits::new(
        bucket(per_ip),
        bucket(global),
        handlers::rest::PerIpEntriesMax::new(std::num::NonZeroUsize::new(8).unwrap()),
    )
}

fn loose() -> handlers::rest::QuoteLimits {
    let loose = limits(1_000, 1_000);
    handlers::rest::QuoteLimits { mint: loose, melt: loose, melt_payment: loose, requests: loose }
}

fn capped_at(liabilities_max: u64) -> features::mint::MintLimits {
    features::mint::MintLimits::DEFAULT
        .with_liabilities_max(std::num::NonZeroU64::new(liabilities_max))
}

impl Mint {
    async fn start(
        quote_limits: handlers::rest::QuoteLimits,
        change: impl FnOnce(handlers::state::AppState) -> handlers::state::AppState,
    ) -> Self {
        let lightning = std::sync::Arc::new(serialmint::lightning::FakeLightning::new());
        let served = crate::testing::Served::start_with_lightning(lightning.clone()).await.unwrap();
        let (state, draining) = served.state();
        let router = handlers::rest::router_with(change(state), draining, quote_limits);
        let (_, keys) = crate::serve::rest_keysets_tests::get_json(&served, "/v1/keys").await;
        Self { served, lightning, router, keyset: keys["keysets"][0].clone() }
    }

    async fn send(
        &self,
        address: &str,
        request: axum::http::Request<axum::body::Body>,
    ) -> axum::response::Response {
        let serving = crate::serve::idle::Serving::default();
        let connection = self.router.for_connection(serving, address.parse().unwrap());
        connection.oneshot(request).await.unwrap()
    }

    async fn answer(
        &self,
        address: &str,
        request: axum::http::Request<axum::body::Body>,
    ) -> Answer {
        let response = self.send(address, request).await;
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        let body = serde_json::from_slice(&bytes).unwrap();
        Answer { status: parts.status, headers: parts.headers, body }
    }

    async fn get(&self, address: &str, path: &str) -> Answer {
        let request = axum::http::Request::get(path)
            .header(axum::http::header::ORIGIN, ORIGIN)
            .body(axum::body::Body::empty())
            .unwrap();
        self.answer(address, request).await
    }

    async fn post(&self, address: &str, path: &str, body: &serde_json::Value) -> Answer {
        let request = axum::http::Request::post(path)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        self.answer(address, request).await
    }

    async fn quote_mint(&self, address: &str, amount: u64) -> Answer {
        self.post(address, MINT_QUOTE, &serde_json::json!({ "amount": amount, "unit": "sat" }))
            .await
    }

    async fn paid_quote(&self, amount: u64) -> String {
        let quoted = self.quote_mint(NEIGHBOR, amount).await;
        assert_eq!(quoted.status, axum::http::StatusCode::OK, "{}", quoted.body);
        let (payment_hash, _, _) = self.lightning.last_invoice().unwrap();
        assert!(self.lightning.settle(payment_hash) > 0);
        assert_eq!(self.served.settle_mint_invoices().await.unwrap().credited, 1);
        quoted.body["quote"].as_str().unwrap().to_owned()
    }

    async fn issue(&self, quote: &str, amounts: &[u64], label: &str) -> Vec<Proof> {
        let keyset_id = &self.keyset["id"];
        let blinds: Vec<_> = (0..amounts.len())
            .map(|index| {
                crate::serve::rest_melt_tests::blind_output(&format!("{index}-abuse-{label}"))
            })
            .collect();
        let outputs: Vec<_> = amounts
            .iter()
            .zip(&blinds)
            .map(|(amount, (_, _, blinded))| {
                serde_json::json!({ "amount": amount, "id": keyset_id, "B_": blinded.to_hex() })
            })
            .collect();
        let body = serde_json::json!({ "quote": quote, "outputs": outputs });
        let minted = self.post(NEIGHBOR, "/v1/mint/bolt11", &body).await;
        assert_eq!(minted.status, axum::http::StatusCode::OK, "{}", minted.body);
        let signatures = minted.body["signatures"].as_array().unwrap();
        assert_eq!(signatures.len(), amounts.len());
        let point =
            |value: &serde_json::Value| cashu::Point::from_hex(value.as_str().unwrap()).unwrap();
        amounts
            .iter()
            .zip(signatures)
            .zip(blinds)
            .map(|((amount, signature), (secret, blinding, _))| {
                let key = point(&self.keyset["keys"][amount.to_string()]);
                let unblinded = cashu::unblind(&point(&signature["C_"]), &blinding, &key).unwrap();
                let hashed_secret = cashu::hash_to_curve(secret.as_bytes()).unwrap().to_hex();
                let json = serde_json::json!({
                    "amount": amount,
                    "id": keyset_id,
                    "secret": secret,
                    "C": unblinded.to_hex(),
                });
                Proof { json, hashed_secret }
            })
            .collect()
    }

    async fn mint_one(&self, amount: u64, label: &str) -> Proof {
        let quote = self.paid_quote(amount).await;
        self.issue(&quote, &[amount], label).await.pop().unwrap()
    }

    async fn melt_body(
        &self,
        proof: &Proof,
        preimage: u8,
        behavior: serialmint::lightning::FakePaymentBehavior,
    ) -> serde_json::Value {
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([preimage; 32]);
        self.lightning.set_payment_behavior(preimage.payment_hash(), behavior);
        let invoice = crate::serve::rest_melt_tests::signed_invoice(10, preimage);
        let ask = serde_json::json!({ "request": invoice, "unit": "sat" });
        let quoted = self.post(NEIGHBOR, MELT_QUOTE, &ask).await;
        assert_eq!(quoted.status, axum::http::StatusCode::OK, "{}", quoted.body);
        serde_json::json!({ "quote": quoted.body["quote"], "inputs": [proof.json] })
    }

    async fn state_of(&self, proof: &Proof) -> serde_json::Value {
        let ask = serde_json::json!({ "Ys": [proof.hashed_secret] });
        let checked = self.post(NEIGHBOR, "/v1/checkstate", &ask).await;
        checked.body["states"][0]["state"].clone()
    }
}

fn succeeds(preimage: u8) -> serialmint::lightning::FakePaymentBehavior {
    serialmint::lightning::FakePaymentBehavior::Succeed {
        preimage: database::queries::melt_quotes::PaymentPreimage::new([preimage; 32]),
        fee_paid_satoshis: 0,
    }
}

fn assert_limited(answer: &Answer, detail: &str) {
    assert_eq!(answer.status, axum::http::StatusCode::TOO_MANY_REQUESTS, "{}", answer.body);
    assert_eq!(answer.body, serde_json::json!({ "detail": detail, "code": 0 }));
    assert!(answer.headers.contains_key(axum::http::header::RETRY_AFTER));
    assert!(answer.headers.contains_key(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN));
}

#[tokio::test]
async fn an_address_that_floods_quotes_is_refused_while_another_still_gets_one() {
    let quote_limits =
        handlers::rest::QuoteLimits { mint: limits(3, 5), melt: limits(3, 5), ..loose() };
    let mint = Mint::start(quote_limits, |state| state).await;
    for _ in 0..3 {
        let quoted = mint.quote_mint(ATTACKER, 8).await;
        assert_eq!(quoted.status, axum::http::StatusCode::OK, "{}", quoted.body);
    }
    for _ in 0..20 {
        let refused = mint.quote_mint(ATTACKER, 8).await;
        assert_limited(&refused, "too many mint quote requests from this address, try again");
    }
    let quoted = mint.quote_mint(NEIGHBOR, 8).await;
    assert_eq!(quoted.status, axum::http::StatusCode::OK, "{}", quoted.body);

    let ask = |byte| {
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([byte; 32]);
        let invoice = crate::serve::rest_melt_tests::signed_invoice(10, preimage);
        serde_json::json!({ "request": invoice, "unit": "sat" })
    };
    for byte in 1..=3 {
        let quoted = mint.post(ATTACKER, MELT_QUOTE, &ask(byte)).await;
        assert_eq!(quoted.status, axum::http::StatusCode::OK, "{}", quoted.body);
    }
    let refused = mint.post(ATTACKER, MELT_QUOTE, &ask(4)).await;
    assert_limited(&refused, "too many melt quote requests from this address, try again");
    let quoted = mint.post(NEIGHBOR, MELT_QUOTE, &ask(5)).await;
    assert_eq!(quoted.status, axum::http::StatusCode::OK, "{}", quoted.body);
}

#[tokio::test]
async fn hopping_within_one_ipv6_network_doesn_t_escape_the_limit() {
    let quote_limits = handlers::rest::QuoteLimits { requests: limits(2, 10), ..loose() };
    let mint = Mint::start(quote_limits, |state| state).await;
    for host in ["2001:db8:0:1::1", "2001:db8:0:1:ffff::2"] {
        assert_eq!(mint.get(host, "/v1/keysets").await.status, axum::http::StatusCode::OK);
    }
    let refused = mint.get("2001:db8:0:1:abcd::3", "/v1/keysets").await;
    assert_limited(&refused, "too many requests from this address, try again");
    let neighbor = mint.get("2001:db8:0:2::1", "/v1/keysets").await;
    assert_eq!(neighbor.status, axum::http::StatusCode::OK);
}

#[tokio::test]
async fn a_flood_of_any_request_is_refused_before_its_body_is_read_and_spares_probes() {
    let quote_limits = handlers::rest::QuoteLimits { requests: limits(3, 5), ..loose() };
    let mint = Mint::start(quote_limits, |state| state).await;
    for path in ["/v1/keys", "/v1/info", "/v1/nothing"] {
        let answer = mint.get(ATTACKER, path).await;
        assert_ne!(answer.status, axum::http::StatusCode::TOO_MANY_REQUESTS, "{path}");
    }
    let read = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let read_by_body = std::sync::Arc::clone(&read);
    let body = axum::body::Body::from_stream(tokio_stream::iter(std::iter::once_with(move || {
        read_by_body.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok::<_, std::convert::Infallible>("{}")
    })));
    let request = axum::http::Request::post("/v1/swap")
        .header(axum::http::header::ORIGIN, ORIGIN)
        .body(body)
        .unwrap();
    let refused = mint.answer(ATTACKER, request).await;
    assert_limited(&refused, "too many requests from this address, try again");
    assert!(!read.load(std::sync::atomic::Ordering::SeqCst));

    for _ in 0..10 {
        for path in ["/healthz", "/readyz"] {
            let probe = axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap();
            assert!(mint.send(ATTACKER, probe).await.status().is_success(), "{path}");
        }
    }
    for _ in 0..2 {
        let answer = mint.get(NEIGHBOR, "/v1/keys").await;
        assert_eq!(answer.status, axum::http::StatusCode::OK);
    }
    assert_limited(&mint.get("192.0.2.1", "/v1/keys").await, "too many requests, try again");
}

#[tokio::test]
async fn an_oversized_request_is_refused_and_the_next_client_is_served() {
    let mint = Mint::start(loose(), |state| state).await;
    for (path, body_max) in
        [(MINT_QUOTE, 64 * 1024), (MELT_QUOTE, 64 * 1024), ("/v1/swap", 512 * 1024)]
    {
        let request = axum::http::Request::post(path)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(vec![b' '; body_max + 1]))
            .unwrap();
        let refused = mint.answer(ATTACKER, request).await;
        assert_eq!(refused.status, axum::http::StatusCode::PAYLOAD_TOO_LARGE, "{path}");
    }
    let quoted = mint.quote_mint(NEIGHBOR, 8).await;
    assert_eq!(quoted.status, axum::http::StatusCode::OK, "{}", quoted.body);
}

#[tokio::test]
async fn a_hundred_small_proofs_swap_in_one_request_and_one_more_is_refused() {
    let mint = Mint::start(loose(), |state| state).await;
    let quote = mint.paid_quote(100).await;
    let mut inputs: Vec<_> = mint.issue(&quote, &[1; 100], "dust").await;
    let extra = mint.mint_one(1, "extra").await;
    let output = |amount: u64| {
        let label = format!("{amount}-consolidated");
        let (_, _, blinded) = crate::serve::rest_melt_tests::blind_output(&label);
        serde_json::json!({ "amount": amount, "id": mint.keyset["id"], "B_": blinded.to_hex() })
    };
    let swap = |inputs: &[Proof], amounts: &[u64]| {
        serde_json::json!({
            "inputs": inputs.iter().map(|proof| proof.json.clone()).collect::<Vec<_>>(),
            "outputs": amounts.iter().map(|&amount| output(amount)).collect::<Vec<_>>(),
        })
    };
    inputs.push(extra);
    let refused = mint.post(ATTACKER, "/v1/swap", &swap(&inputs, &[64, 32, 4, 1])).await;
    assert_eq!(refused.status, axum::http::StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.body["code"], 11014);
    assert_eq!(mint.state_of(&inputs[0]).await, "UNSPENT");

    let extra = inputs.pop().unwrap();
    let swapped = mint.post(ATTACKER, "/v1/swap", &swap(&inputs, &[64, 32, 4])).await;
    assert_eq!(swapped.status, axum::http::StatusCode::OK, "{}", swapped.body);
    assert_eq!(mint.state_of(&inputs[99]).await, "SPENT");
    assert_eq!(mint.state_of(&extra).await, "UNSPENT");
}

#[tokio::test]
async fn an_address_that_repeats_failed_melts_is_refused_and_keeps_its_proof() {
    let quote_limits = handlers::rest::QuoteLimits { melt_payment: limits(2, 4), ..loose() };
    let mint = Mint::start(quote_limits, |state| state).await;
    let proof = mint.mint_one(16, "attacker").await;
    let neighbor_proof = mint.mint_one(16, "neighbor").await;
    let fail = serialmint::lightning::FakePaymentBehavior::Fail;
    let body = mint.melt_body(&proof, 0x31, fail).await;
    for _ in 0..2 {
        let failed = mint.post(ATTACKER, MELT, &body).await;
        assert_eq!(failed.status, axum::http::StatusCode::BAD_REQUEST, "{}", failed.body);
        assert_eq!(failed.body["code"], 20004);
    }
    for _ in 0..5 {
        let refused = mint.post(ATTACKER, MELT, &body).await;
        assert_limited(&refused, "too many melt requests from this address, try again");
    }
    let payment_hash =
        database::queries::melt_quotes::PaymentPreimage::new([0x31; 32]).payment_hash();
    assert_eq!(mint.lightning.payment_attempts(payment_hash), 2);
    assert_eq!(mint.state_of(&proof).await, "UNSPENT");

    let body = mint.melt_body(&neighbor_proof, 0x32, succeeds(0x32)).await;
    let melted = mint.post(NEIGHBOR, MELT, &body).await;
    assert_eq!(melted.status, axum::http::StatusCode::OK, "{}", melted.body);
    assert_eq!(melted.body["state"], "PAID");
}

#[tokio::test]
async fn a_melt_that_the_paying_account_can_t_cover_is_unavailable_and_mints_go_on() {
    let mint = Mint::start(loose(), |state| state).await;
    let proof = mint.mint_one(16, "low-balance").await;
    let unavailable = serialmint::lightning::FakePaymentBehavior::Unavailable;
    let body = mint.melt_body(&proof, 0x41, unavailable).await;
    let refused = mint.post(NEIGHBOR, MELT, &body).await;
    assert_eq!(refused.status, axum::http::StatusCode::SERVICE_UNAVAILABLE, "{}", refused.body);
    let detail = "lightning payments are temporarily unavailable, try again later";
    assert_eq!(refused.body, serde_json::json!({ "detail": detail, "code": 0 }));
    assert!(refused.headers.contains_key(axum::http::header::RETRY_AFTER));
    assert_eq!(mint.state_of(&proof).await, "UNSPENT");
    let quote_path = format!("{MELT_QUOTE}/{}", body["quote"].as_str().unwrap());
    assert_eq!(mint.get(NEIGHBOR, &quote_path).await.body["state"], "UNPAID");

    drop(mint.mint_one(4, "minted-meanwhile").await);

    let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x41; 32]);
    let fail = serialmint::lightning::FakePaymentBehavior::Fail;
    mint.lightning.set_payment_behavior(preimage.payment_hash(), fail);
    let failed = mint.post(NEIGHBOR, MELT, &body).await;
    assert_eq!(failed.body["code"], 20004, "{}", failed.body);

    mint.lightning.set_payment_behavior(preimage.payment_hash(), succeeds(0x41));
    let melted = mint.post(NEIGHBOR, MELT, &body).await;
    assert_eq!(melted.status, axum::http::StatusCode::OK, "{}", melted.body);
    assert_eq!(melted.body["state"], "PAID");
    assert_eq!(mint.state_of(&proof).await, "SPENT");
}

#[tokio::test]
async fn mints_past_the_liabilities_cap_are_refused_while_paid_quotes_and_melts_go_on() {
    let mint_limits = capped_at(20);
    let change = |state| handlers::state::AppState { mint_limits, ..state };
    let mint = Mint::start(loose(), change).await;
    let too_big = mint.quote_mint(NEIGHBOR, 21).await;
    assert_eq!(too_big.status, axum::http::StatusCode::BAD_REQUEST, "{}", too_big.body);
    let refusal = serde_json::json!({
        "detail": "minting this amount would pass the mint's limit on outstanding ecash",
        "code": 20003,
    });
    assert_eq!(too_big.body, refusal);

    let paid = mint.paid_quote(16).await;
    assert_eq!(mint.quote_mint(NEIGHBOR, 5).await.body, refusal);
    let proof = mint.issue(&paid, &[16], "capped").await.pop().unwrap();
    assert_eq!(mint.quote_mint(NEIGHBOR, 5).await.body, refusal);
    for _ in 0..3 {
        let unpaid = mint.quote_mint(ATTACKER, 4).await;
        assert_eq!(unpaid.status, axum::http::StatusCode::OK, "{}", unpaid.body);
    }

    let body = mint.melt_body(&proof, 0x51, succeeds(0x51)).await;
    let melted = mint.post(NEIGHBOR, MELT, &body).await;
    assert_eq!(melted.body["state"], "PAID", "{}", melted.body);
    let quoted = mint.quote_mint(NEIGHBOR, 20).await;
    assert_eq!(quoted.status, axum::http::StatusCode::OK, "{}", quoted.body);
}

#[tokio::test]
async fn the_info_names_the_public_url_first_and_every_url_is_served() {
    let operator_info = features::info::OperatorInfo {
        urls: Some(format!("{PUBLIC_URL},{TAILNET_URL}").parse().unwrap()),
        ..Default::default()
    };
    let operator_info = std::sync::Arc::new(operator_info);
    let change = |state| handlers::state::AppState { operator_info, ..state };
    let mint = Mint::start(loose(), change).await;
    for url in [PUBLIC_URL, TAILNET_URL] {
        let host = url.strip_prefix("https://").unwrap();
        let request = axum::http::Request::get("/v1/info")
            .header(axum::http::header::HOST, host)
            .body(axum::body::Body::empty())
            .unwrap();
        let info = mint.answer(NEIGHBOR, request).await;
        assert_eq!(info.status, axum::http::StatusCode::OK, "{host}");
        assert_eq!(info.body["urls"], serde_json::json!([PUBLIC_URL, TAILNET_URL]), "{host}");
    }
}
