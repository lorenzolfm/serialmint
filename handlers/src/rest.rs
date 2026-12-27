use axum::extract::FromRequest as _;
use axum::handler::Handler as _;
use axum::response::IntoResponse as _;

mod cashu;
mod cors;
mod keysets;
mod melt;
mod mint;
mod quote_limit;
mod swap;
mod ws;

pub const WS_CONNECTIONS_MAX: std::num::NonZeroUsize = ws::CONNECTIONS_MAX;

pub use crate::rest::quote_limit::BucketConfig;
pub use crate::rest::quote_limit::BucketConfigError;
pub use crate::rest::quote_limit::EndpointQuoteLimits;
pub use crate::rest::quote_limit::EndpointQuoteLimitsError;
pub use crate::rest::quote_limit::PER_IP_ENTRIES_LIMIT_MAX;
pub use crate::rest::quote_limit::PerIpEntriesError;
pub use crate::rest::quote_limit::PerIpEntriesMax;
pub use crate::rest::quote_limit::QuoteLimits;
pub use crate::rest::quote_limit::RATE_LIMITED_METRIC;
pub use crate::rest::ws::WsLimits;

pub(crate) const BODY_MAX: std::num::NonZeroUsize = std::num::NonZeroUsize::new(64 * 1024).unwrap();

const PROOF_BATCH_BODY_MAX: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(512 * 1024).unwrap();

const _: () = assert!(PROOF_BATCH_BODY_MAX.get() > BODY_MAX.get());

pub(crate) const PROBE_PATHS: [&str; 2] = ["/healthz", "/readyz"];

pub(crate) const NO_ROUTE_MESSAGE: &str = "no route has that path";

pub(crate) const NO_METHOD_MESSAGE: &str = "the route doesn't take that method";

pub trait InService: Send + Sync + 'static {
    type Guard: Send;

    fn enter(&self) -> Self::Guard;
}

#[derive(Clone)]
struct Tracked<C>(C);

#[derive(Clone)]
pub(super) struct UpgradeHold(std::sync::Arc<dyn Fn() -> Box<dyn Send> + Send + Sync>);

impl UpgradeHold {
    fn new<C: InService + Clone>(connection: C) -> Self {
        Self(std::sync::Arc::new(move || Box::new(connection.enter())))
    }

    pub(super) fn enter(&self) -> Box<dyn Send> {
        (self.0)()
    }
}

pub mod budgeted {
    struct Group<S> {
        budget: database::Budget,
        body_max: std::num::NonZeroUsize,
        routes: axum::Router<S>,
    }

    #[must_use]
    pub struct BudgetedRouter<S>(Vec<Group<S>>);

    impl<S: Clone + Send + Sync + 'static> BudgetedRouter<S> {
        pub fn new(budget: database::Budget, routes: axum::Router<S>) -> Self {
            Self::with_body_limit(budget, crate::rest::BODY_MAX, routes)
        }

        pub(crate) fn with_body_limit(
            budget: database::Budget,
            body_max: std::num::NonZeroUsize,
            routes: axum::Router<S>,
        ) -> Self {
            assert!(body_max.get() <= crate::rest::PROOF_BATCH_BODY_MAX.get());
            Self(vec![Group { budget, body_max, routes }])
        }

        pub fn merge(mut self, mut other: Self) -> Self {
            self.0.append(&mut other.0);
            self
        }

        pub(super) fn into_router(
            self,
            wrap: impl Fn(axum::Router<S>) -> axum::Router<S>,
        ) -> axum::Router<S> {
            assert!(!self.0.is_empty());
            let mut merged = axum::Router::new();
            for group in self.0 {
                let budgeted = group
                    .routes
                    .layer(axum::middleware::from_fn_with_state(group.budget, within_budget));
                let bounded = wrap(budgeted)
                    .layer(axum::extract::DefaultBodyLimit::max(group.body_max.get()));
                merged = merged.merge(bounded);
            }
            merged
        }
    }

    async fn within_budget(
        axum::extract::State(transactions): axum::extract::State<database::Budget>,
        request: axum::extract::Request,
        next: axum::middleware::Next,
    ) -> axum::response::Response {
        database::within(transactions, next.run(request)).await
    }
}

#[derive(Clone, Copy)]
struct PeerAddress(std::net::IpAddr);

#[derive(Clone)]
pub struct Connection<C> {
    router: axum::Router,
    tracked: Tracked<C>,
    upgrade_hold: UpgradeHold,
    peer: PeerAddress,
}

impl<C: InService + Clone> tower::Service<axum::http::Request<axum::body::Body>> for Connection<C> {
    type Response = axum::response::Response;
    type Error = std::convert::Infallible;
    type Future = axum::routing::future::RouteFuture<std::convert::Infallible>;

    fn poll_ready(
        &mut self,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        tower::Service::<axum::http::Request<axum::body::Body>>::poll_ready(
            &mut self.router,
            context,
        )
    }

    fn call(&mut self, mut request: axum::http::Request<axum::body::Body>) -> Self::Future {
        request.extensions_mut().insert(self.tracked.clone());
        request.extensions_mut().insert(self.upgrade_hold.clone());
        request.extensions_mut().insert(self.peer);
        tower::Service::call(&mut self.router, request)
    }
}

#[must_use]
pub struct Served<C: InService, S = ()> {
    router: axum::Router<S>,
    _connection: std::marker::PhantomData<fn(C)>,
}

impl<C: InService, S: Clone + Send + Sync + 'static> Served<C, S> {
    pub fn with_state<S2>(self, state: S) -> Served<C, S2> {
        Served { router: self.router.with_state(state), _connection: std::marker::PhantomData }
    }
}

impl<C: InService + Clone> Served<C> {
    #[must_use]
    pub fn for_connection(&self, connection: C, peer: std::net::IpAddr) -> Connection<C> {
        let upgrade_hold = UpgradeHold::new(connection.clone());
        Connection {
            router: self.router.clone(),
            tracked: Tracked(connection),
            upgrade_hold,
            peer: PeerAddress(peer),
        }
    }
}

fn app_routes(
    draining: stop::Draining,
    ws_limits: ws::WsLimits,
    quote_limits: quote_limit::QuoteLimits,
    trusted_proxies: &std::sync::Arc<features::forwarded::TrustedProxies>,
) -> budgeted::BudgetedRouter<crate::state::AppState> {
    let ws_draining = draining.clone();
    let mint_quote_limiter = quote_limit::QuoteLimiter::new(
        telemetry::QuoteEndpoint::MintQuote,
        quote_limits.mint,
        std::sync::Arc::clone(trusted_proxies),
    );
    let melt_quote_limiter = quote_limit::QuoteLimiter::new(
        telemetry::QuoteEndpoint::MeltQuote,
        quote_limits.melt,
        std::sync::Arc::clone(trusted_proxies),
    );
    let melt_limiter = quote_limit::QuoteLimiter::new(
        telemetry::QuoteEndpoint::Melt,
        quote_limits.melt_payment,
        std::sync::Arc::clone(trusted_proxies),
    );
    let readyz = move || {
        std::future::ready(if draining.has_begun() {
            Err(Refusal::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, "the server is stopping"))
        } else {
            Ok(axum::http::StatusCode::OK)
        })
    };
    let probes = budgeted::BudgetedRouter::new(
        database::Budget::of(0),
        axum::Router::new()
            .route("/healthz", axum::routing::get(healthz))
            .route("/readyz", axum::routing::get(readyz)),
    );
    probes
        .merge(keysets::routes())
        .merge(swap::routes())
        .merge(mint::routes(mint_quote_limiter))
        .merge(melt::routes(melt_quote_limiter, melt_limiter))
        .merge(ws::routes(ws_draining, ws_limits))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ErrorBoundary {
    Cashu,
    Plain,
}

impl ErrorBoundary {
    fn for_path(path: &str) -> Self {
        if path == "/v1" || path.starts_with("/v1/") { Self::Cashu } else { Self::Plain }
    }

    fn not_found(self) -> axum::response::Response {
        match self {
            Self::Cashu => cashu::CashuRefusal::not_found().into_response(),
            Self::Plain => no_route().into_response(),
        }
    }

    fn method_not_allowed(self) -> axum::response::Response {
        match self {
            Self::Cashu => cashu::CashuRefusal::method_not_allowed().into_response(),
            Self::Plain => no_method().into_response(),
        }
    }

    fn internal(self) -> axum::response::Response {
        match self {
            Self::Cashu => cashu::CashuRefusal::internal().into_response(),
            Self::Plain => Refusal::internal().into_response(),
        }
    }

    fn bytes_rejection(
        self,
        rejection: axum::extract::rejection::BytesRejection,
    ) -> axum::response::Response {
        match self {
            Self::Cashu => cashu::CashuRefusal::from(rejection).into_response(),
            Self::Plain => Refusal::from(rejection).into_response(),
        }
    }
}

async fn fallback_no_route(uri: axum::http::Uri) -> axum::response::Response {
    let boundary = ErrorBoundary::for_path(uri.path());
    database::within(database::Budget::of(0), std::future::ready(boundary.not_found())).await
}

async fn fallback_no_method(uri: axum::http::Uri) -> axum::response::Response {
    let boundary = ErrorBoundary::for_path(uri.path());
    database::within(database::Budget::of(0), std::future::ready(boundary.method_not_allowed()))
        .await
}

fn with_body_layer<S, F, Fut>(routes: budgeted::BudgetedRouter<S>, middleware: F) -> axum::Router<S>
where
    S: Clone + Send + Sync + 'static,
    F: Fn(axum::extract::Request, axum::middleware::Next) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = axum::response::Response> + Send + 'static,
{
    let body = axum::middleware::from_fn(middleware);
    routes
        .into_router(|group| group.layer(body.clone()))
        .fallback(
            fallback_no_route
                .layer(body.clone())
                .layer(axum::extract::DefaultBodyLimit::max(BODY_MAX.get())),
        )
        .method_not_allowed_fallback(
            fallback_no_method
                .layer(body)
                .layer(axum::extract::DefaultBodyLimit::max(BODY_MAX.get())),
        )
}

fn limited<S: Clone + Send + Sync + 'static>(
    routes: axum::Router<S>,
    limits: quote_limit::EndpointQuoteLimits,
    trusted_proxies: &std::sync::Arc<features::forwarded::TrustedProxies>,
) -> axum::Router<S> {
    let limiter = quote_limit::QuoteLimiter::new(
        telemetry::QuoteEndpoint::AnyRequest,
        limits,
        std::sync::Arc::clone(trusted_proxies),
    );
    routes.layer(axum::middleware::from_fn_with_state(limiter, quote_limit::enforce_beside_probes))
}

fn outer_layers<S: Clone + Send + Sync + 'static>(routes: axum::Router<S>) -> axum::Router<S> {
    routes.layer(cors::Cors).layer(telemetry::Requests::http(&telemetry::meter(), matched_route))
}

#[cfg(feature = "testing")]
pub fn router(state: crate::state::AppState, draining: stop::Draining) -> axum::Router {
    let limits = quote_limit::QuoteLimits::DEFAULT;
    let routes = with_body_layer(
        app_routes(draining, ws::WsLimits::DEFAULT, limits, &state.trusted_proxies),
        read_body,
    );
    outer_layers(
        limited(routes, limits.requests, &state.trusted_proxies)
            .layer(axum::middleware::from_fn(from_loopback)),
    )
    .with_state(state)
}

pub fn router_with<C: InService + Clone>(
    state: crate::state::AppState,
    draining: stop::Draining,
    quote_limits: quote_limit::QuoteLimits,
) -> Served<C> {
    served_within(state, draining, ws::WsLimits::DEFAULT, quote_limits)
}

#[cfg(feature = "testing")]
pub fn router_with_ws_limits<C: InService + Clone>(
    state: crate::state::AppState,
    draining: stop::Draining,
    ws_limits: ws::WsLimits,
) -> Served<C> {
    served_within(state, draining, ws_limits, quote_limit::QuoteLimits::DEFAULT)
}

fn served_within<C: InService + Clone>(
    state: crate::state::AppState,
    draining: stop::Draining,
    ws_limits: ws::WsLimits,
    limits: quote_limit::QuoteLimits,
) -> Served<C> {
    let in_service = with_body_layer(
        app_routes(draining, ws_limits, limits, &state.trusted_proxies),
        in_service::<C>,
    );
    let router = outer_layers(limited(in_service, limits.requests, &state.trusted_proxies));
    Served { router: router.with_state(state), _connection: std::marker::PhantomData }
}

#[cfg(feature = "testing")]
pub fn served<S: Clone + Send + Sync + 'static, C: InService + Clone>(
    routes: budgeted::BudgetedRouter<S>,
) -> Served<C, S> {
    Served {
        router: outer_layers(with_body_layer(routes, in_service::<C>)),
        _connection: std::marker::PhantomData,
    }
}

pub(crate) fn served_unread<S: Clone + Send + Sync + 'static, C: InService + Clone>(
    routes: budgeted::BudgetedRouter<S>,
    outermost: impl FnOnce(axum::Router<S>) -> axum::Router<S>,
) -> Served<C, S> {
    let inner = routes
        .into_router(std::convert::identity)
        .fallback(fallback_no_route)
        .method_not_allowed_fallback(fallback_no_method);
    let requests = telemetry::Requests::http(&telemetry::meter(), matched_route);
    Served { router: outermost(inner).layer(requests), _connection: std::marker::PhantomData }
}

fn matched_route(extensions: &axum::http::Extensions) -> Option<&str> {
    extensions.get::<axum::extract::MatchedPath>().map(axum::extract::MatchedPath::as_str)
}

async fn buffer_request(
    request: axum::extract::Request,
) -> Result<(axum::extract::Request, ErrorBoundary), axum::response::Response> {
    let (parts, body) = request.into_parts();
    let boundary = ErrorBoundary::for_path(parts.uri.path());
    let whole = axum::body::Bytes::from_request(
        axum::extract::Request::from_parts(parts.clone(), body),
        &(),
    )
    .await
    .map_err(|rejection| boundary.bytes_rejection(rejection))?;
    assert!(whole.len() <= PROOF_BATCH_BODY_MAX.get());
    Ok((axum::extract::Request::from_parts(parts, axum::body::Body::from(whole)), boundary))
}

#[cfg(feature = "testing")]
async fn from_loopback(
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if request.extensions().get::<PeerAddress>().is_none() {
        let loopback = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
        request.extensions_mut().insert(PeerAddress(loopback));
    }
    next.run(request).await
}

#[cfg(feature = "testing")]
async fn read_body(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let (request, _) = match buffer_request(request).await {
        Ok(buffered) => buffered,
        Err(response) => return response,
    };
    next.run(request).await
}

pub(crate) fn enter<C: InService + Clone>(extensions: &axum::http::Extensions) -> Option<C::Guard> {
    let Some(Tracked(serving)) = extensions.get::<Tracked<C>>() else {
        tracing::error!("a request arrived with no InService tracker");
        return None;
    };
    Some(serving.enter())
}

async fn in_service<C: InService + Clone>(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let (request, boundary) = match buffer_request(request).await {
        Ok(buffered) => buffered,
        Err(response) => return response,
    };
    let Some(in_service) = enter::<C>(request.extensions()) else {
        return boundary.internal();
    };
    assert!(request.extensions().get::<UpgradeHold>().is_some());
    assert!(request.extensions().get::<PeerAddress>().is_some());
    let response = next.run(request).await;
    drop(in_service);
    response
}

fn no_route() -> Refusal {
    Refusal::new(axum::http::StatusCode::NOT_FOUND, NO_ROUTE_MESSAGE)
}

fn no_method() -> Refusal {
    Refusal::new(axum::http::StatusCode::METHOD_NOT_ALLOWED, NO_METHOD_MESSAGE)
}

async fn healthz() -> axum::http::StatusCode {
    axum::http::StatusCode::NO_CONTENT
}

pub(crate) struct Refusal {
    status: axum::http::StatusCode,
    message: String,
}

impl Refusal {
    pub(crate) fn new(status: axum::http::StatusCode, message: impl Into<String>) -> Self {
        let message = message.into();
        assert!(status.is_client_error() || status.is_server_error());
        assert_ne!(message, "");
        Self { status, message }
    }

    pub(crate) fn internal() -> Self {
        Self::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, crate::failure::INTERNAL)
    }
}

#[derive(serde::Serialize)]
struct RefusalBody {
    message: String,
}

impl axum::response::IntoResponse for Refusal {
    fn into_response(self) -> axum::response::Response {
        (self.status, axum::Json(RefusalBody { message: self.message })).into_response()
    }
}

impl From<axum::extract::rejection::BytesRejection> for Refusal {
    fn from(rejection: axum::extract::rejection::BytesRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse as _;
    use tower::ServiceExt as _;

    const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

    fn refused(kind: diesel::result::DatabaseErrorKind) -> diesel::result::Error {
        diesel::result::Error::DatabaseError(kind, Box::new("refused on table proofs".to_owned()))
    }

    #[tokio::test]
    async fn a_database_error_on_cashu_is_a_nut00_status_and_says_no_more() {
        let unavailable = (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "service is temporarily unavailable, try again",
        );
        let conflicted = (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "the request conflicted with others, try again",
        );
        let unknown = (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "the change may or may not have been made",
        );
        let internal = (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "internal error");
        let cases = [
            (
                database::Error::Pool(database::PoolError::Timeout(
                    deadpool::managed::TimeoutType::Wait,
                )),
                unavailable,
            ),
            (
                database::Error::Query(refused(
                    diesel::result::DatabaseErrorKind::SerializationFailure,
                )),
                conflicted,
            ),
            (
                database::Error::Aborted(diesel::result::DatabaseErrorKind::SerializationFailure),
                conflicted,
            ),
            (
                database::Error::CommitUnknown(refused(
                    diesel::result::DatabaseErrorKind::UniqueViolation,
                )),
                unknown,
            ),
            (
                database::Error::Query(refused(diesel::result::DatabaseErrorKind::UniqueViolation)),
                internal,
            ),
            (
                database::Error::Aborted(diesel::result::DatabaseErrorKind::UniqueViolation),
                internal,
            ),
            (
                database::Error::RowCount { expected: 1..=1, found: database::Found::Exactly(0) },
                internal,
            ),
            (
                database::Error::RowCount { expected: 0..=1, found: database::Found::PastMax },
                internal,
            ),
        ];

        for (error, (status, detail)) in cases {
            let response = crate::rest::cashu::CashuRefusal::database(&error).into_response();

            assert_eq!(response.status(), status, "{error}");
            let expected_retry_after = (status == axum::http::StatusCode::SERVICE_UNAVAILABLE)
                .then_some(axum::http::HeaderValue::from_static("5"));
            assert_eq!(
                response.headers().get(axum::http::header::RETRY_AFTER),
                expected_retry_after.as_ref(),
                "{error}"
            );
            let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                body,
                serde_json::json!({
                    "detail": detail,
                    "code": crate::rest::cashu::GENERIC_ERROR_CODE,
                }),
                "{error}"
            );
            assert!(
                !body["detail"].as_str().unwrap().to_ascii_lowercase().contains("database"),
                "{error}: {body}"
            );
        }
    }

    #[tokio::test]
    async fn readyz_is_200_until_the_signal_and_503_from_then() {
        let tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let router = crate::rest::router(test_app_state(), draining);
        let readyz =
            || axum::http::Request::get("/readyz").body(axum::body::Body::empty()).unwrap();

        let response = router.clone().oneshot(readyz()).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert!(axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap().is_empty());

        drop(drain);
        let response = router.oneshot(readyz()).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response_json(response).await,
            serde_json::json!({ "message": "the server is stopping" })
        );
    }

    #[derive(Clone)]
    struct Dummy;

    impl crate::rest::InService for Dummy {
        type Guard = ();

        fn enter(&self) -> Self::Guard {}
    }

    #[tokio::test]
    async fn served_without_tracker_fails_loudly_with_internal_error() {
        let served = crate::rest::served::<(), Dummy>(crate::rest::budgeted::BudgetedRouter::new(
            database::Budget::of(0),
            axum::Router::new()
                .route("/ping", axum::routing::get(|| async { "ok" }))
                .route("/v1/ping", axum::routing::get(|| async { "ok" })),
        ));
        let request = || axum::http::Request::get("/ping").body(axum::body::Body::empty()).unwrap();

        let response = served.router.clone().oneshot(request()).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body, serde_json::json!({ "message": "internal error" }));

        let cashu_request =
            || axum::http::Request::get("/v1/ping").body(axum::body::Body::empty()).unwrap();
        let response = served.router.clone().oneshot(cashu_request()).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "detail": "internal error",
                "code": crate::rest::cashu::GENERIC_ERROR_CODE,
            })
        );

        let peer = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
        let response = served.for_connection(Dummy, peer).oneshot(request()).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);

        let oversized = vec![b'a'; crate::rest::BODY_MAX.get() + 1];
        let oversized_plain = axum::http::Request::post("/ping")
            .body(axum::body::Body::from(oversized.clone()))
            .unwrap();
        let response = served.for_connection(Dummy, peer).oneshot(oversized_plain).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::PAYLOAD_TOO_LARGE);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(body.get("message").is_some(), "{body}");
        assert!(body.get("detail").is_none(), "{body}");

        let oversized_cashu =
            axum::http::Request::post("/v1/ping").body(axum::body::Body::from(oversized)).unwrap();
        let response = served.for_connection(Dummy, peer).oneshot(oversized_cashu).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::PAYLOAD_TOO_LARGE);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "detail": "request body is too large",
                "code": crate::rest::cashu::GENERIC_ERROR_CODE,
            })
        );
    }

    #[test]
    fn error_boundary_classifies_only_v1_segment_as_cashu() {
        for cashu_path in ["/v1", "/v1/", "/v1/info", "/v1/keys/abc"] {
            assert_eq!(
                super::ErrorBoundary::for_path(cashu_path),
                super::ErrorBoundary::Cashu,
                "{cashu_path}"
            );
        }
        for plain_path in ["/", "/healthz", "/readyz", "/v10", "/v10/info", "/v1foo", "/v2/info"] {
            assert_eq!(
                super::ErrorBoundary::for_path(plain_path),
                super::ErrorBoundary::Plain,
                "{plain_path}"
            );
        }
    }

    fn test_app_state() -> crate::state::AppState {
        let wait = database::WaitTimeout::new(WAIT_MAX).unwrap();
        let database = database::testing::pool(
            "postgres://serialmint@127.0.0.1:1/serialmint",
            std::num::NonZeroU16::MIN,
            wait,
        );
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        crate::state::AppState {
            database: database.unwrap(),
            mint_keys,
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

    async fn response_json(response: axum::response::Response) -> serde_json::Value {
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    #[tokio::test]
    async fn router_and_served_match_on_404_405_and_oversized_body_rejections() {
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let test_router = crate::rest::router(test_app_state(), draining.clone());
        let peer = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
        let app_connection = crate::rest::router_with::<Dummy>(
            test_app_state(),
            draining,
            crate::rest::QuoteLimits::DEFAULT,
        )
        .for_connection(Dummy, peer);
        let served = crate::rest::served::<(), Dummy>(crate::rest::budgeted::BudgetedRouter::new(
            database::Budget::of(0),
            axum::Router::new()
                .route("/healthz", axum::routing::get(|| async { axum::http::StatusCode::OK }))
                .route("/v1/info", axum::routing::get(|| async { axum::http::StatusCode::OK })),
        ));
        let connection = served.for_connection(Dummy, peer);

        let fallback_cases = [
            (
                axum::http::Method::GET,
                "/missing",
                false,
                axum::http::StatusCode::NOT_FOUND,
                serde_json::json!({ "message": crate::rest::NO_ROUTE_MESSAGE }),
            ),
            (
                axum::http::Method::GET,
                "/v1/missing",
                true,
                axum::http::StatusCode::NOT_FOUND,
                serde_json::json!({
                    "detail": crate::rest::NO_ROUTE_MESSAGE,
                    "code": crate::rest::cashu::GENERIC_ERROR_CODE,
                }),
            ),
            (
                axum::http::Method::POST,
                "/healthz",
                false,
                axum::http::StatusCode::METHOD_NOT_ALLOWED,
                serde_json::json!({ "message": crate::rest::NO_METHOD_MESSAGE }),
            ),
            (
                axum::http::Method::POST,
                "/v1/info",
                true,
                axum::http::StatusCode::METHOD_NOT_ALLOWED,
                serde_json::json!({
                    "detail": crate::rest::NO_METHOD_MESSAGE,
                    "code": crate::rest::cashu::GENERIC_ERROR_CODE,
                }),
            ),
        ];

        for (method, path, is_cashu, expected_status, expected_body) in fallback_cases {
            let make_request = || {
                axum::http::Request::builder()
                    .method(method.clone())
                    .uri(path)
                    .body(axum::body::Body::empty())
                    .unwrap()
            };

            let router_response = test_router.clone().oneshot(make_request()).await.unwrap();
            assert_eq!(router_response.status(), expected_status, "router {method} {path}");
            assert_eq!(
                response_json(router_response).await,
                expected_body,
                "router {method} {path}"
            );

            let app_response = app_connection.clone().oneshot(make_request()).await.unwrap();
            assert_eq!(app_response.status(), expected_status, "router_with {method} {path}");
            assert_eq!(
                response_json(app_response).await,
                expected_body,
                "router_with {method} {path}"
            );

            let served_response = connection.clone().oneshot(make_request()).await.unwrap();
            assert_eq!(served_response.status(), expected_status, "served {method} {path}");
            assert_eq!(
                response_json(served_response).await,
                expected_body,
                "served {method} {path}"
            );

            let untracked_response = served.router.clone().oneshot(make_request()).await.unwrap();
            assert_eq!(
                untracked_response.status(),
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "untracked served {method} {path}"
            );
            let expected_internal = if is_cashu {
                serde_json::json!({
                    "detail": crate::failure::INTERNAL,
                    "code": crate::rest::cashu::GENERIC_ERROR_CODE,
                })
            } else {
                serde_json::json!({ "message": crate::failure::INTERNAL })
            };
            assert_eq!(
                response_json(untracked_response).await,
                expected_internal,
                "untracked served {method} {path}"
            );
        }

        let oversized = vec![b'a'; crate::rest::BODY_MAX.get() + 1];
        for (path, is_cashu) in
            [("/missing", false), ("/v1/missing", true), ("/healthz", false), ("/v1/info", true)]
        {
            let make_request = || {
                axum::http::Request::post(path)
                    .body(axum::body::Body::from(oversized.clone()))
                    .unwrap()
            };

            let router_response = test_router.clone().oneshot(make_request()).await.unwrap();
            assert_eq!(
                router_response.status(),
                axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                "router POST {path}"
            );
            let router_body = response_json(router_response).await;

            let app_response = app_connection.clone().oneshot(make_request()).await.unwrap();
            assert_eq!(
                app_response.status(),
                axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                "router_with POST {path}"
            );
            assert_eq!(response_json(app_response).await, router_body, "router_with POST {path}");

            let served_response = connection.clone().oneshot(make_request()).await.unwrap();
            assert_eq!(
                served_response.status(),
                axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                "served POST {path}"
            );
            let served_body = response_json(served_response).await;

            assert_eq!(router_body, served_body, "POST {path}");
            if is_cashu {
                assert_eq!(
                    router_body,
                    serde_json::json!({
                        "detail": "request body is too large",
                        "code": crate::rest::cashu::GENERIC_ERROR_CODE,
                    }),
                    "POST {path}"
                );
            } else {
                assert!(router_body.get("message").is_some(), "POST {path}: {router_body}");
                assert!(router_body.get("detail").is_none(), "POST {path}: {router_body}");
            }

            let untracked_response = served.router.clone().oneshot(make_request()).await.unwrap();
            assert_eq!(
                untracked_response.status(),
                axum::http::StatusCode::PAYLOAD_TOO_LARGE,
                "untracked served POST {path}"
            );
            assert_eq!(
                response_json(untracked_response).await,
                served_body,
                "untracked served POST {path}"
            );
        }
    }
}
