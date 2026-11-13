mod limit;
mod samples;

use std::{future, time::Duration};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{
        ConnectInfo, DefaultBodyLimit, FromRequest, MatchedPath, Request,
        rejection::{BytesRejection, JsonRejection, PathRejection, QueryRejection},
    },
    http::{Extensions, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use stop::Draining;
use telemetry::Requests;
use tokio::net::TcpListener;

use crate::{
    failure::{self, DatabaseFailure},
    parse::FieldError,
    rest::limit::{Limited, Serving},
    state::AppState,
};

const BODY_MAX: usize = 64 * 1024;

const CLIENT_CONNECTIONS_MAX: usize = 512;

const CLIENT_WAIT_MAX: Duration = Duration::from_secs(10);

const _: () = assert!(CLIENT_WAIT_MAX.as_nanos() < crate::shutdown::WAIT_MIN.as_nanos());

pub(crate) fn router(state: AppState, draining: Draining) -> Router {
    let readyz = move || future::ready(readyz(&draining));
    let routes = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .merge(samples::routes());
    served(routes).with_state(state)
}

fn served<S: Clone + Send + Sync + 'static>(routes: Router<S>) -> Router<S> {
    routes
        .fallback(no_route)
        .method_not_allowed_fallback(no_method)
        .layer(middleware::from_fn(in_service))
        .layer(DefaultBodyLimit::max(BODY_MAX))
        .layer(Requests::http(&telemetry::meter(), matched_route))
}

fn matched_route(extensions: &Extensions) -> Option<&str> {
    extensions.get::<MatchedPath>().map(MatchedPath::as_str)
}

async fn in_service(request: Request, next: Next) -> Result<Response, Refusal> {
    let (parts, body) = request.into_parts();
    let whole = Bytes::from_request(Request::from_parts(parts.clone(), body), &()).await?;
    let serving = parts.extensions.get::<ConnectInfo<Serving>>();
    let in_service = serving.map(|ConnectInfo(serving)| serving.enter());
    let response = next.run(Request::from_parts(parts, Body::from(whole))).await;
    drop(in_service);
    Ok(response)
}

async fn no_route() -> Refusal {
    Refusal::new(StatusCode::NOT_FOUND, "no route has that path")
}

async fn no_method() -> Refusal {
    Refusal::new(StatusCode::METHOD_NOT_ALLOWED, "the route doesn't take that method")
}

async fn healthz() -> StatusCode {
    StatusCode::NO_CONTENT
}

fn readyz(draining: &Draining) -> Result<StatusCode, Refusal> {
    if draining.has_begun() {
        return Err(Refusal::new(StatusCode::SERVICE_UNAVAILABLE, "the server is stopping"));
    }
    Ok(StatusCode::OK)
}

pub(crate) struct Refusal {
    status: StatusCode,
    message: String,
}

impl Refusal {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    fn internal() -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, failure::INTERNAL)
    }
}

#[derive(Serialize)]
struct RefusalBody {
    message: String,
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        (self.status, Json(RefusalBody { message: self.message })).into_response()
    }
}

impl From<FieldError> for Refusal {
    fn from(error: FieldError) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
    }
}

impl From<JsonRejection> for Refusal {
    fn from(rejection: JsonRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

impl From<BytesRejection> for Refusal {
    fn from(rejection: BytesRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

impl From<QueryRejection> for Refusal {
    fn from(rejection: QueryRejection) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, rejection.body_text())
    }
}

impl From<PathRejection> for Refusal {
    fn from(rejection: PathRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

fn database_refusal(error: &database::Error) -> Refusal {
    tracing::error!(%error, "database error");
    let failure = DatabaseFailure::of(error);
    let status = match failure {
        DatabaseFailure::Unavailable | DatabaseFailure::Conflicted => {
            StatusCode::SERVICE_UNAVAILABLE
        },
        DatabaseFailure::CommitUnknown | DatabaseFailure::Internal => {
            StatusCode::INTERNAL_SERVER_ERROR
        },
    };
    Refusal::new(status, failure.message())
}

pub(crate) async fn serve(
    listener: TcpListener,
    state: AppState,
    draining: Draining,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), stop::Error> {
    let listener = Limited::new(listener, CLIENT_CONNECTIONS_MAX, CLIENT_WAIT_MAX);
    serve_on(listener, router(state, draining), shutdown).await
}

async fn serve_on(
    listener: Limited,
    router: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), stop::Error> {
    let service = router.into_make_service_with_connect_info::<Serving>();
    axum::serve(listener, service).with_graceful_shutdown(shutdown).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{future, num::NonZeroUsize, sync::Arc, time::Duration};

    use axum::{
        Router,
        body::{Body, to_bytes},
        http::{Method, Request, StatusCode, header},
        response::IntoResponse,
        routing::any,
    };
    use database::{Database, Found, WaitTimeout};
    use deadpool::managed::TimeoutType;
    use diesel::result::{DatabaseErrorKind, Error as DieselError};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        time::{Instant, sleep, timeout},
    };
    use tower::ServiceExt as _;

    use super::{database_refusal, limit::Limited, router, serve_on, served};
    use stop::{Draining, Tasks};

    use crate::{state::AppState, testing::Served};

    const WAIT_MAX: Duration = Duration::from_secs(10);

    fn refused(kind: DatabaseErrorKind) -> DieselError {
        DieselError::DatabaseError(kind, Box::new("refused on table samples".to_owned()))
    }

    #[tokio::test]
    async fn a_database_error_is_a_status_for_what_the_client_can_do_and_says_no_more() {
        use DatabaseErrorKind::{SerializationFailure, UniqueViolation};
        let unavailable =
            (StatusCode::SERVICE_UNAVAILABLE, "the database is unavailable, try again");
        let conflicted =
            (StatusCode::SERVICE_UNAVAILABLE, "the request conflicted with others, try again");
        let unknown =
            (StatusCode::INTERNAL_SERVER_ERROR, "the change may or may not have been made");
        let internal = (StatusCode::INTERNAL_SERVER_ERROR, "internal error");
        let cases = [
            (database::Error::Pool(database::PoolError::Timeout(TimeoutType::Wait)), unavailable),
            (database::Error::Query(refused(SerializationFailure)), conflicted),
            (database::Error::Aborted(SerializationFailure), conflicted),
            (database::Error::CommitUnknown(refused(UniqueViolation)), unknown),
            (database::Error::Query(refused(UniqueViolation)), internal),
            (database::Error::Aborted(UniqueViolation), internal),
            (database::Error::RowCount { expected: 1..=1, found: Found::Exactly(0) }, internal),
            (database::Error::RowCount { expected: 0..=1, found: Found::PastMax }, internal),
        ];

        for (error, (status, message)) in cases {
            let response = database_refusal(&error).into_response();

            assert_eq!(response.status(), status, "{error}");
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body, serde_json::json!({ "message": message }), "{error}");
        }
    }

    #[tokio::test]
    async fn answers_healthz_with_no_content() {
        let served = Served::start().await.unwrap();

        let request = Request::get("/healthz").body(Body::empty()).unwrap();
        let response = served.rest(request).await;

        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert!(to_bytes(response.into_body(), usize::MAX).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn readyz_is_200_until_the_signal_and_503_from_then() {
        let wait = WaitTimeout::new(WAIT_MAX).unwrap();
        let database =
            Database::build("postgres://scaffold@127.0.0.1:1/scaffold", NonZeroUsize::MIN, wait);
        let tasks = Tasks::new();
        let (draining, drain) = Draining::within(&tasks);
        let (cipher, indexes) =
            (Arc::new(seal::testing::cipher()), Arc::new(blind_index::testing::indexes()));
        let sample_watch = scaffold::watch::Watches::new().hub();
        let state = AppState { database: database.unwrap(), cipher, indexes, sample_watch };
        let router = router(state, draining);
        let readyz = || Request::get("/readyz").body(Body::empty()).unwrap();

        let response = router.clone().oneshot(readyz()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(to_bytes(response.into_body(), usize::MAX).await.unwrap().is_empty());

        drop(drain);
        let response = router.oneshot(readyz()).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body, serde_json::json!({ "message": "the server is stopping" }));
    }

    #[tokio::test]
    async fn a_path_or_a_method_that_no_route_takes_is_a_refusal() {
        let served = Served::start().await.unwrap();
        let public_id = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";
        let no_route = (StatusCode::NOT_FOUND, "no route has that path");
        let no_method = (StatusCode::METHOD_NOT_ALLOWED, "the route doesn't take that method");
        let cases = [
            (Method::GET, "/nope".to_owned(), no_route, None),
            (Method::GET, "/samples/".to_owned(), no_route, None),
            (Method::POST, "/healthz/".to_owned(), no_route, None),
            (Method::POST, "/healthz".to_owned(), no_method, Some(vec!["GET", "HEAD"])),
            (Method::PUT, "/samples".to_owned(), no_method, Some(vec!["GET", "HEAD", "POST"])),
            (Method::DELETE, format!("/samples/{public_id}"), no_method, Some(vec!["GET", "HEAD"])),
            (Method::GET, format!("/samples/{public_id}/archive"), no_method, Some(vec!["POST"])),
        ];

        for (method, uri, (status, message), allowed) in cases {
            let request = Request::builder().method(&method).uri(&uri).body(Body::empty());
            let response = served.rest(request.unwrap()).await;

            assert_eq!(response.status(), status, "{method} {uri}");
            let allow = response.headers().get(header::ALLOW).map(|allow| {
                let mut allowed: Vec<_> =
                    allow.to_str().unwrap().split(',').map(str::to_owned).collect();
                allowed.sort_unstable();
                allowed
            });
            let allowed = allowed.map(|allowed| allowed.into_iter().map(str::to_owned).collect());
            assert_eq!(allow, allowed, "{method} {uri}");
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body, serde_json::json!({ "message": message }), "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn a_connection_waits_on_its_client_and_not_on_the_service() {
        const CLIENT_WAIT: Duration = Duration::from_millis(500);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let slow = async || {
            sleep(CLIENT_WAIT * 3).await;
            StatusCode::NO_CONTENT
        };
        let router = served(Router::new().route("/slow", any(slow)));
        let listener = Limited::new(listener, 2, CLIENT_WAIT);
        tokio::spawn(serve_on(listener, router, future::pending()));

        let started = Instant::now();
        let mut slow = TcpStream::connect(address).await.unwrap();
        slow.write_all(b"GET /slow HTTP/1.1\r\nHost: scaffold\r\n\r\n").await.unwrap();
        let mut response = Vec::new();
        timeout(WAIT_MAX, slow.read_to_end(&mut response)).await.unwrap().unwrap();
        let response = String::from_utf8(response).unwrap();
        assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
        assert!(response.ends_with("\r\n\r\n"), "{response}");
        assert!(started.elapsed() >= CLIENT_WAIT * 4, "{:?}", started.elapsed());

        let mut stalled = TcpStream::connect(address).await.unwrap();
        let head = b"POST /slow HTTP/1.1\r\nHost: scaffold\r\nContent-Length: 1\r\n\r\n";
        stalled.write_all(head).await.unwrap();
        let mut response = Vec::new();
        let _closed = timeout(WAIT_MAX, stalled.read_to_end(&mut response)).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&response), "");
    }
}
