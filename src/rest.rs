//! The REST server: the same features as gRPC, over HTTP and JSON, on a socket of its own.
//!
//! Every response that isn't the one asked for is a [`Refusal`]: a status and
//! `{"message": "..."}`, which says what the client can do about it and no more: a field that
//! breaks its rule, a body that isn't JSON of the right shape, a refusal of a feature, or a failure
//! of the database.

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

/// The most that a request's body holds, 64 KiB, far more than a sample takes. One that sends more
/// is refused with 413 before it is parsed, and before the rest of it is read.
const BODY_MAX: usize = 64 * 1024;

/// The connections that the server holds open at once. Each holds a task and a file descriptor,
/// so this bounds both, at half of the 1024 open files that a process gets by default. A request
/// runs on one of the pool's 10 connections to the database, so more at once would only wait.
/// Past it, a client waits in the kernel's backlog until a connection closes, which
/// [`CLIENT_WAIT_MAX`] bounds.
const CLIENT_CONNECTIONS_MAX: usize = 512;

/// How long a connection waits on its client at a stretch, outside the service: to send the whole
/// of its next request, headers and body, from when it was accepted or from when the last left the
/// service, and to take each part of a response. Past it the connection closes, so that a client
/// that sends nothing, or a byte at a time, can't hold one of [`CLIENT_CONNECTIONS_MAX`] for good.
/// An idle connection closes after it too, which a client that keeps its connections alive opens
/// again. 64 KiB in it is 52 kbit/s. The time that a request spends in the service doesn't count.
const CLIENT_WAIT_MAX: Duration = Duration::from_secs(10);

// A client that keeps a connection waiting can't keep the server from ending in its time.
const _: () = assert!(CLIENT_WAIT_MAX.as_nanos() < crate::shutdown::WAIT_MIN.as_nanos());

/// Every route, over `state`, as the server serves them, with `/readyz` ready until `draining`.
pub(crate) fn router(state: AppState, draining: Draining) -> Router {
    let readyz = move || future::ready(readyz(&draining));
    let routes = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .merge(samples::routes());
    served(routes).with_state(state)
}

/// `routes` as the server serves any of them: a refusal for a path that no route has and for a
/// method that its route doesn't take, each body read whole and at most [`BODY_MAX`] of it before
/// its request is in the service, each request in the service of its connection, and each traced,
/// from its first byte to its response's last, as gRPC's are, by the route that it matched.
fn served<S: Clone + Send + Sync + 'static>(routes: Router<S>) -> Router<S> {
    routes
        .fallback(no_route)
        .method_not_allowed_fallback(no_method)
        .layer(middleware::from_fn(in_service))
        .layer(DefaultBodyLimit::max(BODY_MAX))
        .layer(Requests::http(&telemetry::meter(), matched_route))
}

/// The template of the route that a request matched, such as `/samples/{public_id}`, which axum
/// puts in its extensions before a layer of the router runs. A request that matched none, which the
/// fallback answers, has none.
fn matched_route(extensions: &Extensions) -> Option<&str> {
    extensions.get::<MatchedPath>().map(MatchedPath::as_str)
}

/// Reads a request's whole body, then marks the request in the service of its connection until
/// its response is made. So the time that the client takes to send the body counts against how
/// long the connection waits on it, and the time that the service takes doesn't. A request with
/// no connection, as a test sends one through the router, is only read.
async fn in_service(request: Request, next: Next) -> Result<Response, Refusal> {
    let (parts, body) = request.into_parts();
    // Through [`DefaultBodyLimit`]'s, which the parts carry.
    let whole = Bytes::from_request(Request::from_parts(parts.clone(), body), &()).await?;
    let serving = parts.extensions.get::<ConnectInfo<Serving>>();
    let in_service = serving.map(|ConnectInfo(serving)| serving.enter());
    let response = next.run(Request::from_parts(parts, Body::from(whole))).await;
    drop(in_service);
    Ok(response)
}

/// A path that no route has.
async fn no_route() -> Refusal {
    Refusal::new(StatusCode::NOT_FOUND, "no route has that path")
}

/// A method that the path's route doesn't take. axum adds `Allow`, naming those that it does.
async fn no_method() -> Refusal {
    Refusal::new(StatusCode::METHOD_NOT_ALLOWED, "the route doesn't take that method")
}

/// Liveness: the process answers.
async fn healthz() -> StatusCode {
    StatusCode::NO_CONTENT
}

/// Readiness: whether the process takes new work, as gRPC's health says too. It does from the boot
/// until `draining` has begun, at the signal, and then never again, so that a load balancer stops
/// sending it requests while it still serves them. 200 and not `/healthz`'s 204, as a balancer such
/// as AWS's takes only 200 by default. Not whether the database answers, as a database that is
/// down would take every process out of the balancer at once, and a request fails fast without
/// it, with a status that says to try again.
fn readyz(draining: &Draining) -> Result<StatusCode, Refusal> {
    if draining.has_begun() {
        return Err(Refusal::new(StatusCode::SERVICE_UNAVAILABLE, "the server is stopping"));
    }
    Ok(StatusCode::OK)
}

/// A response other than the one asked for: its status, and a message for the client.
pub(crate) struct Refusal {
    status: StatusCode,
    message: String,
}

impl Refusal {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    /// A failure that the client can do nothing about, and that says no more.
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

/// A field that breaks its rule is the client's to fix, and the message names it. 422, as JSON of
/// the wrong type for a field is, and a query parameter that isn't one, so every field that the
/// server can't take is the same status, whether it is in the path, the query or the body.
impl From<FieldError> for Refusal {
    fn from(error: FieldError) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
    }
}

/// axum's own status for each: 400 for a body that isn't JSON, 415 for one that doesn't say it is
/// JSON and 422 for JSON of the wrong shape. Where a field is wrong, the message names it. A body
/// over [`BODY_MAX`] is refused before this, as [`in_service`] reads it.
impl From<JsonRejection> for Refusal {
    fn from(rejection: JsonRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

/// axum's own status for a body that can't be read whole: 413 for one over [`BODY_MAX`], whether it
/// says its length or streams it, and 400 for one that the client stopped sending.
impl From<BytesRejection> for Refusal {
    fn from(rejection: BytesRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

/// A query string that the handler can't read as its parameters, naming the one that's wrong: of
/// the wrong type, or a key that the handler doesn't take. 422 and not axum's 400, as the same
/// value in a body would be.
impl From<QueryRejection> for Refusal {
    fn from(rejection: QueryRejection) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, rejection.body_text())
    }
}

/// axum's own status: 400 for a path segment that isn't text, such as one whose percent-encoding
/// isn't UTF-8, and 500 for a route whose path doesn't hold the segment, which is the server's.
impl From<PathRejection> for Refusal {
    fn from(rejection: PathRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

/// What a client gets for a failure of the database: the status for what the client can do about
/// it, with [`DatabaseFailure`]'s message. The error itself goes to the log.
fn database_refusal(error: &database::Error) -> Refusal {
    tracing::error!(%error, "database error");
    let failure = DatabaseFailure::of(error);
    let status = match failure {
        // A conflict too, as the same request can get through. Not 409, which says that the
        // target's state refuses the request, as an archive of an archived sample does, and which
        // no retry gets through.
        DatabaseFailure::Unavailable | DatabaseFailure::Conflicted => {
            StatusCode::SERVICE_UNAVAILABLE
        },
        DatabaseFailure::CommitUnknown | DatabaseFailure::Internal => {
            StatusCode::INTERNAL_SERVER_ERROR
        },
    };
    Refusal::new(status, failure.message())
}

/// Serves, ready until `draining`, until `shutdown` resolves, then finishes what is in flight. At
/// most [`CLIENT_CONNECTIONS_MAX`] connections at once, each of which waits on its client for at
/// most [`CLIENT_WAIT_MAX`] at a stretch.
pub(crate) async fn serve(
    listener: TcpListener,
    state: AppState,
    draining: Draining,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), stop::Error> {
    let listener = Limited::new(listener, CLIENT_CONNECTIONS_MAX, CLIENT_WAIT_MAX);
    serve_on(listener, router(state, draining), shutdown).await
}

/// `router` on `listener`, each request with its connection's [`Serving`].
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

    /// Far more than a test here waits for a response.
    const WAIT_MAX: Duration = Duration::from_secs(10);

    /// The SQLSTATE of each refusal that a statement can fail with, and its text, which names a
    /// table, so that a response that carried it would show.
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

    /// Ready, with an empty body, until the signal, and from then a refusal that says why.
    #[tokio::test]
    async fn readyz_is_200_until_the_signal_and_503_from_then() {
        let wait = WaitTimeout::new(WAIT_MAX).unwrap();
        // Building the pool reaches no server, and `/readyz` asks none.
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

    /// A path that no route has, and a method that its route doesn't take, are refusals as every
    /// other is, and the method's names in `Allow` the ones that the route does take.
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

    /// Over a socket, as the server serves: a request that the service takes far longer than the
    /// wait over isn't cut off, and its connection, idle after it, closes a wait after the
    /// response. One whose body never comes is cut off with no response, as reading the body is
    /// the client's time and not the service's.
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
        // Closed, or reset, with nothing written.
        let _closed = timeout(WAIT_MAX, stalled.read_to_end(&mut response)).await.unwrap();
        assert_eq!(String::from_utf8_lossy(&response), "");
    }
}
