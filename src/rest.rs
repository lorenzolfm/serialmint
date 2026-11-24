use axum::extract::FromRequest as _;
mod limit;
mod samples;

const BODY_MAX: usize = 64 * 1024;

const CLIENT_CONNECTIONS_MAX: usize = 512;

const CLIENT_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

const _: () = assert!(CLIENT_WAIT_MAX.as_nanos() < crate::shutdown::WAIT_MIN.as_nanos());

pub(crate) fn router(state: crate::state::AppState, draining: stop::Draining) -> axum::Router {
    let readyz = move || std::future::ready(readyz(&draining));
    let routes = axum::Router::new()
        .route("/healthz", axum::routing::get(healthz))
        .route("/readyz", axum::routing::get(readyz))
        .merge(samples::routes());
    served(routes).with_state(state)
}

fn served<S: Clone + Send + Sync + 'static>(routes: axum::Router<S>) -> axum::Router<S> {
    routes
        .fallback(no_route)
        .method_not_allowed_fallback(no_method)
        .layer(axum::middleware::from_fn(in_service))
        .layer(axum::extract::DefaultBodyLimit::max(BODY_MAX))
        .layer(telemetry::Requests::http(&telemetry::meter(), matched_route))
}

fn matched_route(extensions: &axum::http::Extensions) -> Option<&str> {
    extensions.get::<axum::extract::MatchedPath>().map(axum::extract::MatchedPath::as_str)
}

async fn in_service(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, Refusal> {
    let (parts, body) = request.into_parts();
    let whole = axum::body::Bytes::from_request(
        axum::extract::Request::from_parts(parts.clone(), body),
        &(),
    )
    .await?;
    let serving = parts.extensions.get::<axum::extract::ConnectInfo<crate::rest::limit::Serving>>();
    let in_service = serving.map(|axum::extract::ConnectInfo(serving)| serving.enter());
    let response =
        next.run(axum::extract::Request::from_parts(parts, axum::body::Body::from(whole))).await;
    drop(in_service);
    Ok(response)
}

async fn no_route() -> Refusal {
    Refusal::new(axum::http::StatusCode::NOT_FOUND, "no route has that path")
}

async fn no_method() -> Refusal {
    Refusal::new(axum::http::StatusCode::METHOD_NOT_ALLOWED, "the route doesn't take that method")
}

async fn healthz() -> axum::http::StatusCode {
    axum::http::StatusCode::NO_CONTENT
}

fn readyz(draining: &stop::Draining) -> Result<axum::http::StatusCode, Refusal> {
    if draining.has_begun() {
        return Err(Refusal::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "the server is stopping",
        ));
    }
    Ok(axum::http::StatusCode::OK)
}

pub(crate) struct Refusal {
    status: axum::http::StatusCode,
    message: String,
}

impl Refusal {
    fn new(status: axum::http::StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    fn internal() -> Self {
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

impl From<crate::parse::FieldError> for Refusal {
    fn from(error: crate::parse::FieldError) -> Self {
        Self::new(axum::http::StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
    }
}

impl From<axum::extract::rejection::JsonRejection> for Refusal {
    fn from(rejection: axum::extract::rejection::JsonRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

impl From<axum::extract::rejection::BytesRejection> for Refusal {
    fn from(rejection: axum::extract::rejection::BytesRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

impl From<axum::extract::rejection::QueryRejection> for Refusal {
    fn from(rejection: axum::extract::rejection::QueryRejection) -> Self {
        Self::new(axum::http::StatusCode::UNPROCESSABLE_ENTITY, rejection.body_text())
    }
}

impl From<axum::extract::rejection::PathRejection> for Refusal {
    fn from(rejection: axum::extract::rejection::PathRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

fn database_refusal(error: &database::Error) -> Refusal {
    tracing::error!(%error, "database error");
    let failure = crate::failure::DatabaseFailure::classify(error);
    let status = match failure {
        crate::failure::DatabaseFailure::Unavailable
        | crate::failure::DatabaseFailure::Conflicted => {
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        },
        crate::failure::DatabaseFailure::CommitUnknown
        | crate::failure::DatabaseFailure::Internal => {
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        },
    };
    Refusal::new(status, failure.message())
}

pub(crate) async fn serve(
    listener: tokio::net::TcpListener,
    state: crate::state::AppState,
    draining: stop::Draining,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), stop::Error> {
    let listener =
        crate::rest::limit::Limited::new(listener, CLIENT_CONNECTIONS_MAX, CLIENT_WAIT_MAX);
    serve_on(listener, router(state, draining), shutdown).await
}

async fn serve_on(
    listener: crate::rest::limit::Limited,
    router: axum::Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), stop::Error> {
    let service = router.into_make_service_with_connect_info::<crate::rest::limit::Serving>();
    axum::serve(listener, service).with_graceful_shutdown(shutdown).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse as _;
    use tokio::io::AsyncReadExt as _;
    use tokio::io::AsyncWriteExt as _;
    use tower::ServiceExt as _;

    const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

    fn refused(kind: diesel::result::DatabaseErrorKind) -> diesel::result::Error {
        diesel::result::Error::DatabaseError(kind, Box::new("refused on table samples".to_owned()))
    }

    #[tokio::test]
    async fn a_database_error_is_a_status_for_what_the_client_can_do_and_says_no_more() {
        let unavailable =
            (axum::http::StatusCode::SERVICE_UNAVAILABLE, "the database is unavailable, try again");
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

        for (error, (status, message)) in cases {
            let response = crate::rest::database_refusal(&error).into_response();

            assert_eq!(response.status(), status, "{error}");
            let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body, serde_json::json!({ "message": message }), "{error}");
        }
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
    async fn readyz_is_200_until_the_signal_and_503_from_then() {
        let wait = database::WaitTimeout::new(WAIT_MAX).unwrap();
        let database = database::Database::build(
            "postgres://scaffold@127.0.0.1:1/scaffold",
            std::num::NonZeroUsize::MIN,
            wait,
        );
        let tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let (cipher, indexes) = (
            std::sync::Arc::new(seal::testing::cipher()),
            std::sync::Arc::new(blind_index::testing::indexes()),
        );
        let sample_watch = scaffold::watch::Watches::new().hub();
        let state =
            crate::state::AppState { database: database.unwrap(), cipher, indexes, sample_watch };
        let router = crate::rest::router(state, draining);
        let readyz =
            || axum::http::Request::get("/readyz").body(axum::body::Body::empty()).unwrap();

        let response = router.clone().oneshot(readyz()).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert!(axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap().is_empty());

        drop(drain);
        let response = router.oneshot(readyz()).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body, serde_json::json!({ "message": "the server is stopping" }));
    }

    #[tokio::test]
    async fn a_path_or_a_method_that_no_route_takes_is_a_refusal() {
        let served = crate::testing::Served::start().await.unwrap();
        let public_id = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
        let no_route = (axum::http::StatusCode::NOT_FOUND, "no route has that path");
        let no_method =
            (axum::http::StatusCode::METHOD_NOT_ALLOWED, "the route doesn't take that method");
        let cases = [
            (axum::http::Method::GET, "/nope".to_owned(), no_route, None),
            (axum::http::Method::GET, "/samples/".to_owned(), no_route, None),
            (axum::http::Method::POST, "/healthz/".to_owned(), no_route, None),
            (axum::http::Method::POST, "/healthz".to_owned(), no_method, Some(vec!["GET", "HEAD"])),
            (
                axum::http::Method::PUT,
                "/samples".to_owned(),
                no_method,
                Some(vec!["GET", "HEAD", "POST"]),
            ),
            (
                axum::http::Method::DELETE,
                format!("/samples/{public_id}"),
                no_method,
                Some(vec!["GET", "HEAD"]),
            ),
            (
                axum::http::Method::GET,
                format!("/samples/{public_id}/archive"),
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
            assert_eq!(body, serde_json::json!({ "message": message }), "{method} {uri}");
        }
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
        let router =
            crate::rest::served(axum::Router::new().route("/slow", axum::routing::any(slow)));
        let listener = crate::rest::limit::Limited::new(listener, 2, CLIENT_WAIT);
        tokio::spawn(crate::rest::serve_on(listener, router, std::future::pending()));

        let started = tokio::time::Instant::now();
        let mut slow = tokio::net::TcpStream::connect(address).await.unwrap();
        slow.write_all(b"GET /slow HTTP/1.1\r\nHost: scaffold\r\n\r\n").await.unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(WAIT_MAX, slow.read_to_end(&mut response)).await.unwrap().unwrap();
        let response = String::from_utf8(response).unwrap();
        assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
        assert!(response.ends_with("\r\n\r\n"), "{response}");
        assert!(started.elapsed() >= CLIENT_WAIT * 4, "{:?}", started.elapsed());

        let mut stalled = tokio::net::TcpStream::connect(address).await.unwrap();
        let head = b"POST /slow HTTP/1.1\r\nHost: scaffold\r\nContent-Length: 1\r\n\r\n";
        stalled.write_all(head).await.unwrap();
        let mut response = Vec::new();
        let _closed =
            tokio::time::timeout(WAIT_MAX, stalled.read_to_end(&mut response)).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&response), "");
    }
}
