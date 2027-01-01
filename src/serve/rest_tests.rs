use futures_util::SinkExt as _;
use futures_util::StreamExt as _;
use tokio::io::AsyncReadExt as _;
use tokio::io::AsyncWriteExt as _;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

#[tokio::test]
async fn answers_a_real_client_over_loopback() {
    let served = crate::testing::Served::start().await.unwrap();

    let mut client = crate::proto::serialmint_service_client::SerialmintServiceClient::connect(
        served.grpc_url.clone(),
    )
    .await
    .unwrap();
    let response = client.ping(crate::proto::PingRequest {}).await.unwrap().into_inner();

    assert_eq!(response.message, "pong");
}

#[tokio::test]
async fn answers_healthz_with_no_content() {
    let served = crate::testing::Served::start().await.unwrap();

    let request = axum::http::Request::get("/healthz").body(axum::body::Body::empty()).unwrap();
    let response = served.rest(request).await;

    assert_eq!(response.status(), axum::http::StatusCode::NO_CONTENT);
    assert!(axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_path_or_a_method_that_no_route_takes_is_a_refusal() {
    let served = crate::testing::Served::start().await.unwrap();
    let quote = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
    let no_route = (axum::http::StatusCode::NOT_FOUND, "no route has that path");
    let no_method =
        (axum::http::StatusCode::METHOD_NOT_ALLOWED, "the route doesn't take that method");
    let cases = [
        (axum::http::Method::GET, "/nope".to_owned(), no_route, None),
        (axum::http::Method::GET, "/v1".to_owned(), no_route, None),
        (axum::http::Method::GET, "/v10".to_owned(), no_route, None),
        (axum::http::Method::GET, "/v1/keysets/".to_owned(), no_route, None),
        (axum::http::Method::POST, "/healthz/".to_owned(), no_route, None),
        (axum::http::Method::POST, "/healthz".to_owned(), no_method, Some(vec!["GET", "HEAD"])),
        (axum::http::Method::PUT, "/v1/keysets".to_owned(), no_method, Some(vec!["GET", "HEAD"])),
        (
            axum::http::Method::DELETE,
            format!("/v1/mint/quote/bolt11/{quote}"),
            no_method,
            Some(vec!["GET", "HEAD"]),
        ),
        (
            axum::http::Method::GET,
            "/v1/mint/quote/bolt11".to_owned(),
            no_method,
            Some(vec!["POST"]),
        ),
    ];

    for (method, uri, (status, message), allowed) in cases {
        let request = axum::http::Request::builder()
            .method(&method)
            .uri(&uri)
            .body(axum::body::Body::empty());
        let response = served.rest(request.unwrap()).await;

        assert_eq!(response.status(), status, "{method} {uri}");
        let allow = response.headers().get(axum::http::header::ALLOW).map(|allow| {
            let mut allowed: Vec<_> =
                allow.to_str().unwrap().split(',').map(str::to_owned).collect();
            allowed.sort_unstable();
            allowed
        });
        let allowed = allowed.map(|allowed| allowed.into_iter().map(str::to_owned).collect());
        assert_eq!(allow, allowed, "{method} {uri}");
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let expected = if uri == "/v1" || uri.starts_with("/v1/") {
            serde_json::json!({ "detail": message, "code": 0 })
        } else {
            serde_json::json!({ "message": message })
        };
        assert_eq!(body, expected, "{method} {uri}");
    }

    let plain_ws_request =
        axum::http::Request::get("/v1/ws").body(axum::body::Body::empty()).unwrap();
    let plain_ws_response = served.rest(plain_ws_request).await;
    assert_eq!(plain_ws_response.status(), axum::http::StatusCode::BAD_REQUEST);
    let plain_ws_bytes =
        axum::body::to_bytes(plain_ws_response.into_body(), usize::MAX).await.unwrap();
    let plain_ws_body: serde_json::Value = serde_json::from_slice(&plain_ws_bytes).unwrap();
    assert_eq!(
        plain_ws_body,
        serde_json::json!({ "detail": "invalid websocket upgrade request", "code": 0 })
    );
}

#[tokio::test]
async fn a_connection_waits_on_its_client_and_not_on_the_service() {
    const CLIENT_WAIT: std::time::Duration = std::time::Duration::from_millis(500);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let slow = async || {
        tokio::time::sleep(CLIENT_WAIT * 3).await;
        axum::http::StatusCode::NO_CONTENT
    };
    let router = handlers::rest::served::<_, crate::serve::idle::Serving>(
        handlers::rest::budgeted::BudgetedRouter::new(
            database::Budget::of(0),
            axum::Router::new().route("/slow", axum::routing::any(slow)),
        ),
    );
    let listener = crate::serve::limit::Limited::new(
        listener,
        telemetry::Listener::Rest,
        2,
        std::num::NonZeroUsize::new(2).unwrap(),
        CLIENT_WAIT,
        WAIT_MAX,
        std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        &telemetry::meter(),
    );
    tokio::spawn(crate::serve::serve_on(listener, router, std::future::pending()));

    let started = tokio::time::Instant::now();
    let mut slow = tokio::net::TcpStream::connect(address).await.unwrap();
    slow.write_all(b"GET /slow HTTP/1.1\r\nHost: serialmint\r\n\r\n").await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(WAIT_MAX, slow.read_to_end(&mut response)).await.unwrap().unwrap();
    let response = String::from_utf8(response).unwrap();
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
    assert!(response.ends_with("\r\n\r\n"), "{response}");
    assert!(started.elapsed() >= CLIENT_WAIT * 4, "{:?}", started.elapsed());

    let mut stalled = tokio::net::TcpStream::connect(address).await.unwrap();
    let head = b"POST /slow HTTP/1.1\r\nHost: serialmint\r\nContent-Length: 1\r\n\r\n";
    stalled.write_all(head).await.unwrap();
    let mut response = Vec::new();
    drop(tokio::time::timeout(WAIT_MAX, stalled.read_to_end(&mut response)).await.unwrap());
    assert_eq!(String::from_utf8_lossy(&response), "");
}

#[tokio::test]
async fn a_response_still_being_sent_outlives_the_connection_lifetime() {
    const CLIENT_WAIT: std::time::Duration = std::time::Duration::from_millis(400);
    const LIFETIME: std::time::Duration = std::time::Duration::from_millis(400);
    const LENGTH: usize = 64 << 20;
    const BURST: usize = 8 << 20;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = handlers::rest::served::<_, crate::serve::idle::Serving>(
        handlers::rest::budgeted::BudgetedRouter::new(
            database::Budget::of(0),
            axum::Router::new().route("/long", axum::routing::get(async || vec![b'a'; LENGTH])),
        ),
    );
    let listener = crate::serve::limit::Limited::new(
        listener,
        telemetry::Listener::Rest,
        1,
        std::num::NonZeroUsize::new(1).unwrap(),
        CLIENT_WAIT,
        LIFETIME,
        std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        &telemetry::meter(),
    );
    tokio::spawn(crate::serve::serve_on(listener, router, std::future::pending()));

    let started = tokio::time::Instant::now();
    let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
    client.write_all(b"GET /long HTTP/1.1\r\nHost: serialmint\r\n\r\n").await.unwrap();
    let mut response = Vec::with_capacity(LENGTH + BURST);
    loop {
        tokio::time::sleep(CLIENT_WAIT / 4).await;
        let mut burst = (&mut client).take(u64::try_from(BURST).unwrap());
        let read = burst.read_to_end(&mut response);
        if tokio::time::timeout(WAIT_MAX, read).await.unwrap().unwrap() < BURST {
            break;
        }
    }
    let head_end = response.windows(4).position(|window| window == b"\r\n\r\n").unwrap() + 4;
    assert_eq!(response.len() - head_end, LENGTH);
    assert!(started.elapsed() > LIFETIME, "{:?}", started.elapsed());
}

#[tokio::test]
async fn a_websocket_connection_stays_alive_past_client_wait_max_and_releases_permit() {
    const CLIENT_WAIT: std::time::Duration = std::time::Duration::from_millis(250);
    let state = ws_test_state(features::forwarded::TrustedProxies::none());
    let tasks = stop::Tasks::new();
    let (draining, _drain) = stop::Draining::within(&tasks);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = handlers::rest::router_with::<crate::serve::idle::Serving>(
        state,
        draining,
        handlers::rest::QuoteLimits::DEFAULT,
    );
    let listener = crate::serve::limit::Limited::new(
        listener,
        telemetry::Listener::Rest,
        1,
        std::num::NonZeroUsize::new(1).unwrap(),
        CLIENT_WAIT,
        WAIT_MAX,
        std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        &telemetry::meter(),
    );
    tokio::spawn(crate::serve::serve_on(listener, router, std::future::pending()));

    let url = format!("ws://{address}/v1/ws");
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    tokio::time::sleep(CLIENT_WAIT * 3).await;

    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "none" },
                "id": 1,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let frame = tokio::time::timeout(WAIT_MAX, socket.next()).await.unwrap().unwrap().unwrap();
    let tokio_tungstenite::tungstenite::Message::Text(text) = frame else {
        panic!("expected JSON-RPC text reply after quiet window, got {frame:?}");
    };
    let reply: serde_json::Value = serde_json::from_str(text.as_str()).unwrap();
    assert_eq!(reply["id"], 1);
    assert_eq!(reply["error"]["code"], -32602);
    assert_eq!(reply["error"]["message"], "unknown subId");

    socket.close(None).await.unwrap();
    drop(socket);

    let (mut second_socket, _) =
        tokio::time::timeout(WAIT_MAX, tokio_tungstenite::connect_async(&url))
            .await
            .unwrap()
            .unwrap();
    second_socket.close(None).await.unwrap();
}

fn ws_test_state(
    trusted_proxies: features::forwarded::TrustedProxies,
) -> handlers::state::AppState {
    let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
    let database = database::testing::pool(
        "postgres://serialmint@127.0.0.1:1/serialmint",
        std::num::NonZeroU16::MIN,
        wait,
    )
    .unwrap();
    handlers::state::AppState {
        database,
        mint_keys: std::sync::Arc::new(
            features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
        ),
        mint_version: env!("CARGO_PKG_VERSION"),
        operator_info: std::sync::Arc::default(),
        operational_controls: features::operational_controls::ControlsCache::default(),
        mint_limits: features::mint::MintLimits::default(),
        melt_limits: features::melt::MeltLimits::default(),
        unix_seconds_now: || 0,
        mint_quote_watch: features::watch::Hub::stopped(),
        melt_quote_watch: features::watch::Hub::stopped(),
        proof_state_watch: features::watch::Hub::stopped(),
        lightning_node_info: features::melt::LightningNodeInfo {
            network: features::melt::LightningNetwork::Regtest,
            identity_pubkey: features::melt::NodePubkey::from_hex(
                "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
            )
            .unwrap(),
        },
        trusted_proxies: std::sync::Arc::new(trusted_proxies),
    }
}

async fn http_get_raw(address: std::net::SocketAddr, path: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: serialmint\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(WAIT_MAX, stream.read_to_end(&mut response)).await.unwrap().unwrap();
    String::from_utf8(response).unwrap()
}

fn ws_request(
    url: &str,
    forwarded_for: Option<&str>,
) -> tokio_tungstenite::tungstenite::http::Request<()> {
    let mut request = url.into_client_request().unwrap();
    if let Some(forwarded) = forwarded_for {
        request.headers_mut().insert("x-forwarded-for", forwarded.parse().unwrap());
    }
    request
}

#[tokio::test]
async fn ws_global_cap_rejects_excess_with_503_while_probes_and_info_succeed() {
    let state = ws_test_state("127.0.0.1/32".parse().unwrap());
    let tasks = stop::Tasks::new();
    let (draining, _drain) = stop::Draining::within(&tasks);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let ws_limits = handlers::rest::WsLimits::new(
        std::num::NonZeroUsize::new(2).unwrap(),
        std::num::NonZeroUsize::new(2).unwrap(),
    );
    let trusted_proxies = std::sync::Arc::clone(&state.trusted_proxies);
    let router = handlers::rest::router_with_ws_limits::<crate::serve::idle::Serving>(
        state, draining, ws_limits,
    );
    let listener = crate::serve::limit::Limited::new(
        listener,
        telemetry::Listener::Rest,
        4,
        std::num::NonZeroUsize::new(4).unwrap(),
        std::time::Duration::from_secs(5),
        WAIT_MAX,
        trusted_proxies,
        &telemetry::meter(),
    );
    tokio::spawn(crate::serve::serve_on(listener, router, std::future::pending()));

    let url = format!("ws://{address}/v1/ws");
    let (mut first, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let (mut second, _) = tokio_tungstenite::connect_async(&url).await.unwrap();

    let Err(tokio_tungstenite::tungstenite::Error::Http(response)) =
        tokio_tungstenite::connect_async(ws_request(&url, Some("198.51.100.1"))).await
    else {
        panic!("expected HTTP 503 when global WebSocket cap is exhausted");
    };
    assert_eq!(response.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        response.headers().get(axum::http::header::RETRY_AFTER).and_then(|v| v.to_str().ok()),
        Some("5")
    );
    let body: serde_json::Value =
        serde_json::from_slice(response.body().as_deref().unwrap()).unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "detail": "too many websocket connections, try again",
            "code": 0,
        })
    );

    let healthz = http_get_raw(address, "/healthz").await;
    assert!(healthz.starts_with("HTTP/1.1 204 No Content\r\n"), "{healthz}");
    let readyz = http_get_raw(address, "/readyz").await;
    assert!(readyz.starts_with("HTTP/1.1 200 OK\r\n"), "{readyz}");
    let info = http_get_raw(address, "/v1/info").await;
    assert!(info.starts_with("HTTP/1.1 200 OK\r\n"), "{info}");

    first.close(None).await.unwrap();
    drop(first);

    let mut third = tokio::time::timeout(WAIT_MAX, async {
        loop {
            let request = ws_request(&url, Some("198.51.100.1"));
            match tokio_tungstenite::connect_async(request).await {
                Ok((socket, _)) => break socket,
                Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
                    assert_eq!(response.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                },
                Err(error) => panic!("unexpected WebSocket connect failure: {error}"),
            }
        }
    })
    .await
    .unwrap();
    third.close(None).await.unwrap();
    second.close(None).await.unwrap();
}

#[tokio::test]
async fn ws_per_ip_cap_rejects_single_source_with_429_and_honors_trusted_proxies() {
    let trusted_proxies: features::forwarded::TrustedProxies = "127.0.0.1/32".parse().unwrap();
    let state = ws_test_state(trusted_proxies);
    let tasks = stop::Tasks::new();
    let (draining, _drain) = stop::Draining::within(&tasks);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let ws_limits = handlers::rest::WsLimits::new(
        std::num::NonZeroUsize::new(3).unwrap(),
        std::num::NonZeroUsize::new(2).unwrap(),
    );
    let trusted_proxies = std::sync::Arc::clone(&state.trusted_proxies);
    let router = handlers::rest::router_with_ws_limits::<crate::serve::idle::Serving>(
        state, draining, ws_limits,
    );
    let listener = crate::serve::limit::Limited::new(
        listener,
        telemetry::Listener::Rest,
        6,
        std::num::NonZeroUsize::new(6).unwrap(),
        std::time::Duration::from_secs(5),
        WAIT_MAX,
        trusted_proxies,
        &telemetry::meter(),
    );
    tokio::spawn(crate::serve::serve_on(listener, router, std::future::pending()));

    let url = format!("ws://{address}/v1/ws");
    let (mut alice_first, _) =
        tokio_tungstenite::connect_async(ws_request(&url, Some("198.51.100.1"))).await.unwrap();
    let (mut alice_second, _) =
        tokio_tungstenite::connect_async(ws_request(&url, Some("198.51.100.1"))).await.unwrap();

    let Err(tokio_tungstenite::tungstenite::Error::Http(response)) =
        tokio_tungstenite::connect_async(ws_request(&url, Some("198.51.100.1"))).await
    else {
        panic!("expected HTTP 429 when per-IP WebSocket cap is exhausted");
    };
    assert_eq!(response.status(), axum::http::StatusCode::TOO_MANY_REQUESTS);
    let body: serde_json::Value =
        serde_json::from_slice(response.body().as_deref().unwrap()).unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "detail": "too many websocket connections from this address",
            "code": 0,
        })
    );

    let (mut bob_first, _) =
        tokio_tungstenite::connect_async(ws_request(&url, Some("198.51.100.2"))).await.unwrap();

    let Err(tokio_tungstenite::tungstenite::Error::Http(response)) =
        tokio_tungstenite::connect_async(ws_request(&url, Some("198.51.100.3"))).await
    else {
        panic!("expected HTTP 503 when global cap is reached across IPs");
    };
    assert_eq!(response.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);

    alice_first.close(None).await.unwrap();
    alice_second.close(None).await.unwrap();
    bob_first.close(None).await.unwrap();
}

async fn http_post_json_raw(
    address: std::net::SocketAddr,
    path: &str,
    body: &str,
    forwarded_for: Option<&str>,
) -> String {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let forwarded =
        forwarded_for.map_or_else(String::new, |ip| format!("X-Forwarded-For: {ip}\r\n"));
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: serialmint\r\nContent-Type: application/json\r\n\
         {forwarded}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len(),
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(WAIT_MAX, stream.read_to_end(&mut response)).await.unwrap().unwrap();
    String::from_utf8(response).unwrap()
}

fn parse_http_json_response(raw: &str) -> (&str, serde_json::Value) {
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    (head, serde_json::from_str(body).unwrap())
}

#[tokio::test]
async fn quote_rate_limits_enforce_per_ip_and_global_budgets_and_honor_trusted_proxies() {
    let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
    let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
    let meters =
        opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
    opentelemetry::global::set_meter_provider(meters.clone());

    let trusted_proxies: features::forwarded::TrustedProxies = "127.0.0.1/32".parse().unwrap();
    let state = ws_test_state(trusted_proxies);
    let tasks = stop::Tasks::new();
    let (draining, _drain) = stop::Draining::within(&tasks);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let endpoint = handlers::rest::EndpointQuoteLimits::new(
        handlers::rest::BucketConfig::new(
            std::num::NonZeroU32::new(1).unwrap(),
            std::time::Duration::from_secs(30),
        ),
        handlers::rest::BucketConfig::new(
            std::num::NonZeroU32::new(2).unwrap(),
            std::time::Duration::from_secs(30),
        ),
        handlers::rest::PerIpEntriesMax::new(std::num::NonZeroUsize::new(8).unwrap()),
    );
    let quote_limits = handlers::rest::QuoteLimits {
        mint: endpoint,
        melt: endpoint,
        ..handlers::rest::QuoteLimits::DEFAULT
    };
    let trusted_proxies = std::sync::Arc::clone(&state.trusted_proxies);
    let router =
        handlers::rest::router_with::<crate::serve::idle::Serving>(state, draining, quote_limits);
    let listener = crate::serve::limit::Limited::new(
        listener,
        telemetry::Listener::Rest,
        16,
        std::num::NonZeroUsize::new(16).unwrap(),
        std::time::Duration::from_secs(5),
        WAIT_MAX,
        trusted_proxies,
        &telemetry::meter(),
    );
    tokio::spawn(crate::serve::serve_on(listener, router, std::future::pending()));

    for (path, payload, per_ip_detail, global_detail) in [
        (
            "/v1/mint/quote/bolt11",
            r#"{"amount":10,"unit":"usd"}"#,
            "too many mint quote requests from this address, try again",
            "too many mint quote requests, try again",
        ),
        (
            "/v1/melt/quote/bolt11",
            r#"{"request":"lnbc1","unit":"usd"}"#,
            "too many melt quote requests from this address, try again",
            "too many melt quote requests, try again",
        ),
    ] {
        let wrong_method = http_get_raw(address, path).await;
        assert!(wrong_method.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"), "{wrong_method}");

        let first = http_post_json_raw(address, path, payload, Some("198.51.100.10")).await;
        let (head, _) = parse_http_json_response(&first);
        assert!(head.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{first}");

        let per_ip_limited =
            http_post_json_raw(address, path, "{not-json", Some("198.51.100.10")).await;
        let (head, body) = parse_http_json_response(&per_ip_limited);
        assert!(head.starts_with("HTTP/1.1 429 Too Many Requests\r\n"), "{per_ip_limited}");
        assert!(head.to_ascii_lowercase().contains("retry-after:"), "{per_ip_limited}");
        assert_eq!(body, serde_json::json!({ "detail": per_ip_detail, "code": 0 }));

        let second_ip = http_post_json_raw(address, path, payload, Some("198.51.100.11")).await;
        let (head, _) = parse_http_json_response(&second_ip);
        assert!(head.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{second_ip}");

        let global_limited =
            http_post_json_raw(address, path, payload, Some("198.51.100.12")).await;
        let (head, body) = parse_http_json_response(&global_limited);
        assert!(head.starts_with("HTTP/1.1 429 Too Many Requests\r\n"), "{global_limited}");
        assert!(head.to_ascii_lowercase().contains("retry-after:"), "{global_limited}");
        assert_eq!(body, serde_json::json!({ "detail": global_detail, "code": 0 }));
    }

    meters.force_flush().unwrap();
    let finished = exporter.get_finished_metrics().unwrap();
    let mut counts = std::collections::BTreeMap::new();
    for resource in &finished {
        for scope in resource.scope_metrics() {
            for metric in scope.metrics() {
                if metric.name() != telemetry::QUOTE_RATE_LIMITED_METRIC {
                    continue;
                }
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                    opentelemetry_sdk::metrics::data::MetricData::Sum(sum),
                ) = metric.data()
                else {
                    panic!("quote rate-limit metric must be a u64 counter sum");
                };
                for point in sum.data_points() {
                    let mut endpoint = String::new();
                    let mut scope_label = String::new();
                    for kv in point.attributes() {
                        if kv.key.as_str() == "endpoint" {
                            endpoint = kv.value.as_str().into_owned();
                        } else if kv.key.as_str() == "scope" {
                            scope_label = kv.value.as_str().into_owned();
                        }
                    }
                    counts.insert((endpoint, scope_label), point.value());
                }
            }
        }
    }
    assert!(
        counts.get(&("mint_quote".to_owned(), "per_ip".to_owned())).copied().unwrap_or(0) >= 1,
        "{counts:?}"
    );
    assert!(
        counts.get(&("mint_quote".to_owned(), "global".to_owned())).copied().unwrap_or(0) >= 1,
        "{counts:?}"
    );
    assert!(
        counts.get(&("melt_quote".to_owned(), "per_ip".to_owned())).copied().unwrap_or(0) >= 1,
        "{counts:?}"
    );
    assert!(
        counts.get(&("melt_quote".to_owned(), "global".to_owned())).copied().unwrap_or(0) >= 1,
        "{counts:?}"
    );

    let healthz = http_get_raw(address, "/healthz").await;
    assert!(healthz.starts_with("HTTP/1.1 204 No Content\r\n"), "{healthz}");
    let readyz = http_get_raw(address, "/readyz").await;
    assert!(readyz.starts_with("HTTP/1.1 200 OK\r\n"), "{readyz}");
    let mint_lookup = http_get_raw(address, "/v1/mint/quote/bolt11/not-a-uuid").await;
    assert!(mint_lookup.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{mint_lookup}");
    let melt_lookup = http_get_raw(address, "/v1/melt/quote/bolt11/not-a-uuid").await;
    assert!(melt_lookup.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{melt_lookup}");
}

#[tokio::test]
async fn quote_rate_limits_ignore_untrusted_forwarded_for_header() {
    let state = ws_test_state(features::forwarded::TrustedProxies::none());
    let tasks = stop::Tasks::new();
    let (draining, _drain) = stop::Draining::within(&tasks);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let endpoint = handlers::rest::EndpointQuoteLimits::new(
        handlers::rest::BucketConfig::new(
            std::num::NonZeroU32::new(1).unwrap(),
            std::time::Duration::from_secs(30),
        ),
        handlers::rest::BucketConfig::new(
            std::num::NonZeroU32::new(10).unwrap(),
            std::time::Duration::from_secs(30),
        ),
        handlers::rest::PerIpEntriesMax::new(std::num::NonZeroUsize::new(8).unwrap()),
    );
    let quote_limits = handlers::rest::QuoteLimits {
        mint: endpoint,
        melt: endpoint,
        ..handlers::rest::QuoteLimits::DEFAULT
    };
    let trusted_proxies = std::sync::Arc::clone(&state.trusted_proxies);
    let router =
        handlers::rest::router_with::<crate::serve::idle::Serving>(state, draining, quote_limits);
    let listener = crate::serve::limit::Limited::new(
        listener,
        telemetry::Listener::Rest,
        8,
        std::num::NonZeroUsize::new(8).unwrap(),
        std::time::Duration::from_secs(5),
        WAIT_MAX,
        trusted_proxies,
        &telemetry::meter(),
    );
    tokio::spawn(crate::serve::serve_on(listener, router, std::future::pending()));

    let payload = r#"{"amount":10,"unit":"usd"}"#;
    let first =
        http_post_json_raw(address, "/v1/mint/quote/bolt11", payload, Some("203.0.113.1")).await;
    let (head, _) = parse_http_json_response(&first);
    assert!(head.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{first}");

    let spoofed =
        http_post_json_raw(address, "/v1/mint/quote/bolt11", payload, Some("203.0.113.2")).await;
    let (head, body) = parse_http_json_response(&spoofed);
    assert!(head.starts_with("HTTP/1.1 429 Too Many Requests\r\n"), "{spoofed}");
    assert_eq!(
        body,
        serde_json::json!({
            "detail": "too many mint quote requests from this address, try again",
            "code": 0,
        })
    );
}

#[tokio::test]
async fn a_cached_pause_refuses_quotes_without_the_database_or_the_invoice() {
    let paused = features::operational_controls::ControlsCache::new(
        features::operational_controls::VersionedSnapshot {
            state_version: 1,
            snapshot: features::operational_controls::Snapshot {
                mint_disabled: true,
                melt_disabled: true,
                motd: None,
            },
        },
    );
    let tasks = stop::Tasks::new();
    let (draining, _drain) = stop::Draining::within(&tasks);
    let router_with = |operational_controls| {
        let state = ws_test_state(features::forwarded::TrustedProxies::none());
        let state = handlers::state::AppState { operational_controls, ..state };
        handlers::rest::router(state, draining.clone())
    };
    let running = router_with(features::operational_controls::ControlsCache::default());
    let paused = router_with(paused);
    let post = async |router: &axum::Router, path: &str, body: &serde_json::Value| {
        let request = axum::http::Request::post(path)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let response = tower::ServiceExt::oneshot(router.clone(), request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        (status, body["code"].as_u64().unwrap())
    };

    let mint = "/v1/mint/quote/bolt11";
    let melt = "/v1/melt/quote/bolt11";
    let mint_body = serde_json::json!({ "amount": 8, "unit": "sat" });
    let melt_body = serde_json::json!({ "request": "not an invoice", "unit": "sat" });
    let bad_request = axum::http::StatusCode::BAD_REQUEST;
    assert_eq!(post(&paused, mint, &mint_body).await, (bad_request, 20003));
    assert_eq!(post(&paused, melt, &melt_body).await, (bad_request, 20010));

    let unavailable = axum::http::StatusCode::SERVICE_UNAVAILABLE;
    let unprocessable = axum::http::StatusCode::UNPROCESSABLE_ENTITY;
    assert_eq!(post(&running, mint, &mint_body).await, (unavailable, 0));
    assert_eq!(post(&running, melt, &melt_body).await, (unprocessable, 0));

    let mint_in_dollars = serde_json::json!({ "amount": 8, "unit": "usd" });
    let melt_in_dollars = serde_json::json!({ "request": "not an invoice", "unit": "usd" });
    assert_eq!(post(&paused, mint, &mint_in_dollars).await, (bad_request, 11013));
    assert_eq!(post(&paused, melt, &melt_in_dollars).await, (bad_request, 11013));
}
