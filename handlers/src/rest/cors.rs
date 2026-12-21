const ALLOW_ORIGIN_VALUE: &str = "*";
const ALLOW_METHODS_VALUE: &str = "GET, POST, OPTIONS";
const ALLOW_HEADERS_VALUE: &str = "Content-Type, Prefer";
const EXPOSE_RETRY_AFTER_VALUE: &str = "Retry-After";
const MAX_AGE_SECONDS_VALUE: &str = "86400";
const VARY_ORIGIN_VALUE: &str = "Origin";
const VARY_PREFLIGHT_VALUE: &str = "Origin, Access-Control-Request-Method";

const ALLOW_ORIGIN: axum::http::HeaderValue =
    axum::http::HeaderValue::from_static(ALLOW_ORIGIN_VALUE);
const ALLOW_METHODS: axum::http::HeaderValue =
    axum::http::HeaderValue::from_static(ALLOW_METHODS_VALUE);
const ALLOW_HEADERS: axum::http::HeaderValue =
    axum::http::HeaderValue::from_static(ALLOW_HEADERS_VALUE);
const EXPOSE_RETRY_AFTER: axum::http::HeaderValue =
    axum::http::HeaderValue::from_static(EXPOSE_RETRY_AFTER_VALUE);
const MAX_AGE: axum::http::HeaderValue =
    axum::http::HeaderValue::from_static(MAX_AGE_SECONDS_VALUE);
const VARY_ORIGIN: axum::http::HeaderValue =
    axum::http::HeaderValue::from_static(VARY_ORIGIN_VALUE);
const VARY_PREFLIGHT: axum::http::HeaderValue =
    axum::http::HeaderValue::from_static(VARY_PREFLIGHT_VALUE);

const _: () = assert!(ALLOW_ORIGIN_VALUE.len() == 1);
const _: () = assert!(ALLOW_ORIGIN_VALUE.as_bytes()[0] == b'*');
const _: () = assert!(ALLOW_METHODS_VALUE.len() > "OPTIONS".len());
const _: () = assert!(ALLOW_HEADERS_VALUE.len() > "Content-Type".len());
const _: () = assert!(VARY_PREFLIGHT_VALUE.len() > VARY_ORIGIN_VALUE.len());

#[derive(Clone, Copy)]
pub(super) struct Cors;

impl<S> tower::Layer<S> for Cors {
    type Service = CorsService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        CorsService { inner }
    }
}

#[derive(Clone)]
pub(super) struct CorsService<S> {
    inner: S,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OriginHeader {
    Present,
    Absent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VaryScope {
    Origin,
    Preflight,
}

impl VaryScope {
    const fn header_value(self) -> axum::http::HeaderValue {
        match self {
            Self::Origin => VARY_ORIGIN,
            Self::Preflight => VARY_PREFLIGHT,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ForwardPolicy {
    origin: OriginHeader,
    vary: VaryScope,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CorsAction {
    Preflight,
    Forward(ForwardPolicy),
}

enum CorsFutureState<F> {
    Preflight,
    Forward { inner: F, policy: ForwardPolicy },
}

pub(super) struct CorsFuture<F>(CorsFutureState<F>);

impl<F, E> std::future::Future for CorsFuture<F>
where
    F: std::future::Future<Output = Result<axum::response::Response, E>> + Unpin,
{
    type Output = Result<axum::response::Response, E>;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        match &mut self.get_mut().0 {
            CorsFutureState::Preflight => std::task::Poll::Ready(Ok(preflight_response())),
            CorsFutureState::Forward { inner, policy } => {
                let mut response = std::task::ready!(std::pin::Pin::new(inner).poll(context))?;
                apply_forward_headers(&mut response, *policy);
                std::task::Poll::Ready(Ok(response))
            },
        }
    }
}

impl<S, B> tower::Service<axum::http::Request<B>> for CorsService<S>
where
    S: tower::Service<axum::http::Request<B>, Response = axum::response::Response>,
    S::Future: Unpin,
{
    type Response = axum::response::Response;
    type Error = S::Error;
    type Future = CorsFuture<S::Future>;

    fn poll_ready(
        &mut self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, request: axum::http::Request<B>) -> Self::Future {
        match classify_request(&request) {
            CorsAction::Preflight => CorsFuture(CorsFutureState::Preflight),
            CorsAction::Forward(policy) => {
                CorsFuture(CorsFutureState::Forward { inner: self.inner.call(request), policy })
            },
        }
    }
}

fn has_origin(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get_all(axum::http::header::ORIGIN)
        .iter()
        .any(|value| !value.as_bytes().trim_ascii().is_empty())
}

fn has_request_method(headers: &axum::http::HeaderMap) -> bool {
    let mut values = headers.get_all(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD).iter();
    let Some(value) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    axum::http::Method::from_bytes(value.as_bytes()).is_ok()
}

fn classify_request<B>(request: &axum::http::Request<B>) -> CorsAction {
    let headers = request.headers();
    let origin = if has_origin(headers) { OriginHeader::Present } else { OriginHeader::Absent };
    if request.method() == axum::http::Method::OPTIONS {
        if origin == OriginHeader::Present && has_request_method(headers) {
            CorsAction::Preflight
        } else {
            CorsAction::Forward(ForwardPolicy { origin, vary: VaryScope::Preflight })
        }
    } else {
        CorsAction::Forward(ForwardPolicy { origin, vary: VaryScope::Origin })
    }
}

fn preflight_response() -> axum::response::Response {
    let mut response = axum::response::Response::new(axum::body::Body::empty());
    *response.status_mut() = axum::http::StatusCode::NO_CONTENT;
    let headers = response.headers_mut();
    assert!(
        headers.insert(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, ALLOW_ORIGIN).is_none()
    );
    assert!(
        headers.insert(axum::http::header::ACCESS_CONTROL_ALLOW_METHODS, ALLOW_METHODS).is_none()
    );
    assert!(
        headers.insert(axum::http::header::ACCESS_CONTROL_ALLOW_HEADERS, ALLOW_HEADERS).is_none()
    );
    assert!(headers.insert(axum::http::header::ACCESS_CONTROL_MAX_AGE, MAX_AGE).is_none());
    assert!(headers.insert(axum::http::header::VARY, VARY_PREFLIGHT).is_none());
    assert!(!headers.contains_key(axum::http::header::ACCESS_CONTROL_ALLOW_CREDENTIALS));
    assert_eq!(response.status(), axum::http::StatusCode::NO_CONTENT);
    response
}

fn apply_forward_headers(response: &mut axum::response::Response, policy: ForwardPolicy) {
    let headers = response.headers_mut();
    assert!(
        !headers.contains_key(axum::http::header::ACCESS_CONTROL_ALLOW_CREDENTIALS),
        "wildcard CORS must not be paired with Access-Control-Allow-Credentials"
    );
    headers.append(axum::http::header::VARY, policy.vary.header_value());
    match policy.origin {
        OriginHeader::Present => {
            drop(headers.insert(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, ALLOW_ORIGIN));
            if headers.contains_key(axum::http::header::RETRY_AFTER) {
                drop(
                    headers.insert(
                        axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS,
                        EXPOSE_RETRY_AFTER,
                    ),
                );
                assert_eq!(
                    headers.get(axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS),
                    Some(&EXPOSE_RETRY_AFTER)
                );
            }
            assert_eq!(
                headers.get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
                Some(&ALLOW_ORIGIN)
            );
        },
        OriginHeader::Absent => {
            assert!(
                !headers.contains_key(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
                "non-CORS responses must not carry Access-Control-Allow-Origin"
            );
            assert!(
                !headers.contains_key(axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS),
                "non-CORS responses must not carry Access-Control-Expose-Headers"
            );
        },
    }
    assert!(headers.contains_key(axum::http::header::VARY));
}

#[cfg(test)]
mod tests {
    use tower::Layer as _;
    use tower::Service as _;
    use tower::ServiceExt as _;

    const ORIGIN: &str = "https://wallet.example";

    fn test_state() -> crate::state::AppState {
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::testing::pool(
            "postgres://serialmint@127.0.0.1:1/serialmint",
            std::num::NonZeroU16::MIN,
            wait,
        )
        .unwrap();
        crate::state::AppState {
            database,
            cipher: std::sync::Arc::new(seal::testing::cipher()),
            indexes: std::sync::Arc::new(blind_index::testing::indexes()),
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
            lightning_node_info: crate::state::test_node_info(),
            trusted_proxies: std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        }
    }

    fn has_any_cors_header(headers: &axum::http::HeaderMap) -> bool {
        headers.keys().any(|name| name.as_str().starts_with("access-control-"))
    }

    #[tokio::test]
    async fn preflight_options_returns_no_content_with_cors_headers() {
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let router = crate::rest::router(test_state(), draining);
        let request = axum::http::Request::builder()
            .method(axum::http::Method::OPTIONS)
            .uri("/v1/swap")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .header(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .body(axum::body::Body::empty())
            .unwrap();

        let response = router.oneshot(request).await.unwrap();

        assert_eq!(response.status(), axum::http::StatusCode::NO_CONTENT);
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
            Some(&axum::http::HeaderValue::from_static("*"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_METHODS),
            Some(&axum::http::HeaderValue::from_static("GET, POST, OPTIONS"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_HEADERS),
            Some(&axum::http::HeaderValue::from_static("Content-Type, Prefer"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_MAX_AGE),
            Some(&axum::http::HeaderValue::from_static("86400"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_CREDENTIALS),
            None
        );
        assert_eq!(
            response.headers().get(axum::http::header::VARY),
            Some(&axum::http::HeaderValue::from_static("Origin, Access-Control-Request-Method"))
        );
        assert!(axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn get_with_origin_returns_ok_with_allow_origin() {
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let router = crate::rest::router(test_state(), draining);
        let request = axum::http::Request::get("/v1/info")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .body(axum::body::Body::empty())
            .unwrap();

        let response = router.oneshot(request).await.unwrap();

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
            Some(&axum::http::HeaderValue::from_static("*"))
        );
        assert_eq!(response.headers().get(axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS), None);
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_CREDENTIALS),
            None
        );
        assert_eq!(
            response.headers().get(axum::http::header::VARY),
            Some(&axum::http::HeaderValue::from_static("Origin"))
        );
    }

    #[tokio::test]
    async fn get_with_origin_and_request_method_is_not_preflight() {
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let router = crate::rest::router(test_state(), draining);
        let request = axum::http::Request::get("/v1/info")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .header(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .body(axum::body::Body::empty())
            .unwrap();

        let response = router.oneshot(request).await.unwrap();

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
            Some(&axum::http::HeaderValue::from_static("*"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::VARY),
            Some(&axum::http::HeaderValue::from_static("Origin"))
        );
    }

    #[tokio::test]
    async fn post_cashu_error_with_origin_includes_allow_origin() {
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let router = crate::rest::router(test_state(), draining);
        let request = axum::http::Request::post("/v1/swap")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(r#"{"inputs":[],"outputs":[]}"#))
            .unwrap();

        let response = router.oneshot(request).await.unwrap();

        assert!(response.status().is_client_error(), "{}", response.status());
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
            Some(&axum::http::HeaderValue::from_static("*"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::VARY),
            Some(&axum::http::HeaderValue::from_static("Origin"))
        );
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(body.get("code").is_some(), "{body}");
        assert!(body.get("detail").is_some(), "{body}");
    }

    #[tokio::test]
    async fn server_error_with_origin_includes_allow_origin() {
        let tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let router = crate::rest::router(test_state(), draining);
        drop(drain);
        let request = axum::http::Request::get("/readyz")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .body(axum::body::Body::empty())
            .unwrap();

        let response = router.oneshot(request).await.unwrap();

        assert_eq!(response.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
            Some(&axum::http::HeaderValue::from_static("*"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::VARY),
            Some(&axum::http::HeaderValue::from_static("Origin"))
        );
    }

    #[tokio::test]
    async fn get_without_origin_omits_cors_headers() {
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let router = crate::rest::router(test_state(), draining);
        let request = axum::http::Request::get("/v1/info").body(axum::body::Body::empty()).unwrap();

        let response = router.oneshot(request).await.unwrap();

        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert!(!has_any_cors_header(response.headers()), "{:?}", response.headers());
        assert_eq!(
            response.headers().get(axum::http::header::VARY),
            Some(&axum::http::HeaderValue::from_static("Origin"))
        );
    }

    #[tokio::test]
    async fn options_without_request_method_falls_through_to_method_not_allowed() {
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let router = crate::rest::router(test_state(), draining);
        let request = axum::http::Request::builder()
            .method(axum::http::Method::OPTIONS)
            .uri("/v1/swap")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .body(axum::body::Body::empty())
            .unwrap();

        let response = router.oneshot(request).await.unwrap();

        assert_eq!(response.status(), axum::http::StatusCode::METHOD_NOT_ALLOWED);
        assert!(response.headers().contains_key(axum::http::header::ALLOW));
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
            Some(&axum::http::HeaderValue::from_static("*"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::VARY),
            Some(&axum::http::HeaderValue::from_static("Origin, Access-Control-Request-Method"))
        );
    }

    #[tokio::test]
    async fn options_without_origin_falls_through_without_cors_headers() {
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let router = crate::rest::router(test_state(), draining);
        let request = axum::http::Request::builder()
            .method(axum::http::Method::OPTIONS)
            .uri("/v1/swap")
            .header(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .body(axum::body::Body::empty())
            .unwrap();

        let response = router.oneshot(request).await.unwrap();

        assert_eq!(response.status(), axum::http::StatusCode::METHOD_NOT_ALLOWED);
        assert!(response.headers().contains_key(axum::http::header::ALLOW));
        assert!(!has_any_cors_header(response.headers()), "{:?}", response.headers());
        assert_eq!(
            response.headers().get(axum::http::header::VARY),
            Some(&axum::http::HeaderValue::from_static("Origin, Access-Control-Request-Method"))
        );
    }

    #[tokio::test]
    async fn blank_origin_is_treated_as_absent() {
        for blank in ["", "   "] {
            let tasks = stop::Tasks::new();
            let (draining, _drain) = stop::Draining::within(&tasks);
            let router = crate::rest::router(test_state(), draining);
            let get = axum::http::Request::get("/v1/info")
                .header(axum::http::header::ORIGIN, blank)
                .body(axum::body::Body::empty())
                .unwrap();
            let response = router.clone().oneshot(get).await.unwrap();
            assert_eq!(response.status(), axum::http::StatusCode::OK);
            assert!(!has_any_cors_header(response.headers()), "{:?}", response.headers());
            assert_eq!(
                response.headers().get(axum::http::header::VARY),
                Some(&axum::http::HeaderValue::from_static("Origin"))
            );

            let options = axum::http::Request::builder()
                .method(axum::http::Method::OPTIONS)
                .uri("/v1/swap")
                .header(axum::http::header::ORIGIN, blank)
                .header(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .body(axum::body::Body::empty())
                .unwrap();
            let response = router.oneshot(options).await.unwrap();
            assert_eq!(response.status(), axum::http::StatusCode::METHOD_NOT_ALLOWED);
            assert!(!has_any_cors_header(response.headers()), "{:?}", response.headers());
        }
    }

    #[tokio::test]
    async fn invalid_or_duplicate_request_method_is_not_preflight() {
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let router = crate::rest::router(test_state(), draining);

        for invalid_method in ["", "BAD METHOD"] {
            let request = axum::http::Request::builder()
                .method(axum::http::Method::OPTIONS)
                .uri("/v1/swap")
                .header(axum::http::header::ORIGIN, ORIGIN)
                .header(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD, invalid_method)
                .body(axum::body::Body::empty())
                .unwrap();

            let response = router.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), axum::http::StatusCode::METHOD_NOT_ALLOWED);
            assert_eq!(
                response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
                Some(&axum::http::HeaderValue::from_static("*"))
            );
            assert_eq!(
                response.headers().get(axum::http::header::VARY),
                Some(&axum::http::HeaderValue::from_static(
                    "Origin, Access-Control-Request-Method"
                ))
            );
        }

        let duplicate = axum::http::Request::builder()
            .method(axum::http::Method::OPTIONS)
            .uri("/v1/swap")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .header(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .body(axum::body::Body::empty())
            .unwrap();
        let response = router.oneshot(duplicate).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn retry_after_is_exposed_only_for_cross_origin_responses() {
        let service = crate::rest::cors::Cors.layer(tower::service_fn(
            |_: axum::http::Request<axum::body::Body>| {
                let mut response = axum::response::Response::new(axum::body::Body::empty());
                *response.status_mut() = axum::http::StatusCode::SERVICE_UNAVAILABLE;
                drop(
                    response
                        .headers_mut()
                        .insert(axum::http::header::RETRY_AFTER, axum::http::HeaderValue::from(5)),
                );
                std::future::ready(Ok::<_, std::convert::Infallible>(response))
            },
        ));

        let cross_origin = axum::http::Request::get("/v1/mint/quote/bolt11/abc")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .body(axum::body::Body::empty())
            .unwrap();
        let response = service.clone().oneshot(cross_origin).await.unwrap();
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
            Some(&axum::http::HeaderValue::from_static("*"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS),
            Some(&axum::http::HeaderValue::from_static("Retry-After"))
        );

        let same_origin = axum::http::Request::get("/v1/mint/quote/bolt11/abc")
            .body(axum::body::Body::empty())
            .unwrap();
        let response = service.oneshot(same_origin).await.unwrap();
        assert!(!has_any_cors_header(response.headers()), "{:?}", response.headers());
    }

    #[tokio::test]
    async fn existing_vary_header_is_preserved() {
        let service = crate::rest::cors::Cors.layer(tower::service_fn(
            |_: axum::http::Request<axum::body::Body>| {
                let mut response = axum::response::Response::new(axum::body::Body::empty());
                drop(response.headers_mut().insert(
                    axum::http::header::VARY,
                    axum::http::HeaderValue::from_static("Accept-Encoding"),
                ));
                std::future::ready(Ok::<_, std::convert::Infallible>(response))
            },
        ));

        let request = axum::http::Request::get("/v1/info")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .body(axum::body::Body::empty())
            .unwrap();
        let response = service.oneshot(request).await.unwrap();
        let vary_values: Vec<&str> = response
            .headers()
            .get_all(axum::http::header::VARY)
            .iter()
            .map(|value| value.to_str().unwrap())
            .collect();
        assert_eq!(vary_values, vec!["Accept-Encoding", "Origin"]);
    }

    #[tokio::test]
    async fn preflight_short_circuits_inner_service_and_inner_errors_propagate() {
        let short_circuit = crate::rest::cors::Cors.layer(tower::service_fn(
            |_: axum::http::Request<axum::body::Body>| -> std::future::Ready<
                Result<axum::response::Response, &'static str>,
            > {
                panic!("preflight must not invoke inner service");
            },
        ));
        let preflight = axum::http::Request::builder()
            .method(axum::http::Method::OPTIONS)
            .uri("/v1/melt/bolt11")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .header(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(axum::http::header::ACCESS_CONTROL_REQUEST_HEADERS, "Content-Type, Prefer")
            .body(axum::body::Body::empty())
            .unwrap();
        let response = short_circuit.oneshot(preflight).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::NO_CONTENT);

        let failing = crate::rest::cors::Cors.layer(tower::service_fn(
            |_: axum::http::Request<axum::body::Body>| {
                std::future::ready(Err::<axum::response::Response, _>("inner failure"))
            },
        ));
        let get = axum::http::Request::get("/v1/info")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(failing.oneshot(get).await.unwrap_err(), "inner failure");
    }

    #[derive(Clone)]
    struct DummyConnection;

    impl crate::rest::InService for DummyConnection {
        type Guard = ();

        fn enter(&self) -> Self::Guard {}
    }

    #[tokio::test]
    async fn router_with_inherits_cors_layer() {
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let served = crate::rest::router_with::<DummyConnection>(
            test_state(),
            draining,
            crate::rest::QuoteLimits::DEFAULT,
        );
        let request = axum::http::Request::builder()
            .method(axum::http::Method::OPTIONS)
            .uri("/v1/swap")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .header(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .body(axum::body::Body::empty())
            .unwrap();

        let peer = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
        let response = served.for_connection(DummyConnection, peer).oneshot(request).await.unwrap();

        assert_eq!(response.status(), axum::http::StatusCode::NO_CONTENT);
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN),
            Some(&axum::http::HeaderValue::from_static("*"))
        );
    }

    struct PendingService;

    impl tower::Service<axum::http::Request<axum::body::Body>> for PendingService {
        type Response = axum::response::Response;
        type Error = std::convert::Infallible;
        type Future = std::future::Ready<Result<Self::Response, Self::Error>>;

        fn poll_ready(
            &mut self,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Pending
        }

        fn call(&mut self, _: axum::http::Request<axum::body::Body>) -> Self::Future {
            std::future::ready(Ok(axum::response::Response::new(axum::body::Body::empty())))
        }
    }

    #[test]
    fn poll_ready_propagates_inner_readiness() {
        let mut service = crate::rest::cors::Cors.layer(PendingService);
        let waker = std::task::Waker::noop();
        let mut context = std::task::Context::from_waker(waker);

        assert!(service.poll_ready(&mut context).is_pending());
    }
}
