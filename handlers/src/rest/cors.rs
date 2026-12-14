const ALLOW_ORIGIN: axum::http::HeaderValue = axum::http::HeaderValue::from_static("*");
const ALLOW_METHODS: axum::http::HeaderValue =
    axum::http::HeaderValue::from_static("GET, POST, OPTIONS");
const ALLOW_HEADERS: axum::http::HeaderValue = axum::http::HeaderValue::from_static("Content-Type");
const MAX_AGE: axum::http::HeaderValue = axum::http::HeaderValue::from_static("86400");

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

pub(super) type CorsFuture<E> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<axum::response::Response, E>> + Send>,
>;

impl<S, B> tower::Service<axum::http::Request<B>> for CorsService<S>
where
    S: tower::Service<axum::http::Request<B>, Response = axum::response::Response>,
    S::Future: Send + 'static,
{
    type Response = axum::response::Response;
    type Error = S::Error;
    type Future = CorsFuture<S::Error>;

    fn poll_ready(
        &mut self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, request: axum::http::Request<B>) -> Self::Future {
        if is_preflight(&request) {
            return Box::pin(async { Ok(preflight_response()) });
        }
        let has_origin = request.headers().contains_key(axum::http::header::ORIGIN);
        let future = self.inner.call(request);
        Box::pin(async move {
            let mut response = future.await?;
            if has_origin {
                drop(
                    response
                        .headers_mut()
                        .insert(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, ALLOW_ORIGIN),
                );
            }
            Ok(response)
        })
    }
}

fn is_preflight<B>(request: &axum::http::Request<B>) -> bool {
    request.method() == axum::http::Method::OPTIONS
        && request.headers().contains_key(axum::http::header::ORIGIN)
        && request.headers().contains_key(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD)
}

fn preflight_response() -> axum::response::Response {
    let mut response = axum::response::Response::new(axum::body::Body::empty());
    *response.status_mut() = axum::http::StatusCode::NO_CONTENT;
    let headers = response.headers_mut();
    drop(headers.insert(axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, ALLOW_ORIGIN));
    drop(headers.insert(axum::http::header::ACCESS_CONTROL_ALLOW_METHODS, ALLOW_METHODS));
    drop(headers.insert(axum::http::header::ACCESS_CONTROL_ALLOW_HEADERS, ALLOW_HEADERS));
    drop(headers.insert(axum::http::header::ACCESS_CONTROL_MAX_AGE, MAX_AGE));
    response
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
            unix_seconds_now: || 0,
            mint_quote_watch: features::watch::Hub::stopped(),
            melt_quote_watch: features::watch::Hub::stopped(),
            proof_state_watch: features::watch::Hub::stopped(),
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
            Some(&axum::http::HeaderValue::from_static("Content-Type"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_MAX_AGE),
            Some(&axum::http::HeaderValue::from_static("86400"))
        );
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_CREDENTIALS),
            None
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
        assert_eq!(
            response.headers().get(axum::http::header::ACCESS_CONTROL_ALLOW_CREDENTIALS),
            None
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
        let served = crate::rest::router_with::<DummyConnection>(test_state(), draining);
        let request = axum::http::Request::builder()
            .method(axum::http::Method::OPTIONS)
            .uri("/v1/swap")
            .header(axum::http::header::ORIGIN, ORIGIN)
            .header(axum::http::header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .body(axum::body::Body::empty())
            .unwrap();

        let response = served.for_connection(DummyConnection).oneshot(request).await.unwrap();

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
