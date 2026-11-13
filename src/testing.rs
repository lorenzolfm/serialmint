//! Both servers over one database of a test's own, as the process serves them, with the cipher on
//! the testing keys and the indexes on the testing key.

use std::{error::Error, future, net::SocketAddr, num::NonZeroUsize, sync::Arc, time::Duration};

use axum::{Router, body::Body, http::Request, response::Response};
use database::{Database, WaitTimeout, testing::TestDatabase};
use scaffold::watch::{self, Watches};
use stop::{Drain, Draining, Tasks};
use tokio::net::TcpListener;
use tokio_postgres::{Client, NoTls};
use tower::ServiceExt;

use crate::state::AppState;

/// Far more than a test waits for a connection.
const WAIT_MAX: Duration = Duration::from_secs(10);

/// The watches that the servers hold open at once, few, so that a test reaches the most.
pub(crate) const STREAMS_MAX: NonZeroUsize = NonZeroUsize::new(4).unwrap();

/// How long a watch may go without a value, short, so that a test sees one end.
pub(crate) const IDLE_MAX: Duration = Duration::from_secs(2);

/// gRPC on loopback, as a client reaches it, and the REST router, over the same state, and the
/// watches' listener, at most [`STREAMS_MAX`] watches open, each for [`IDLE_MAX`] without a value.
pub(crate) struct Served {
    /// Holds the database for as long as the test does.
    pub(crate) test_database: TestDatabase,
    pub(crate) grpc_url: String,
    router: Router,
    /// Not draining for as long as the test runs.
    _drain: Drain,
    /// A set of the watches' listener alone, whose stop would begin the drain too, and doesn't
    /// come while the test runs.
    _tasks: Tasks,
}

impl Served {
    pub(crate) async fn start() -> Result<Self, Box<dyn Error>> {
        let test_database = database::testing::test_database().await;
        let wait = WaitTimeout::new(WAIT_MAX).ok_or("a wait of zero")?;
        let database = Database::build(test_database.url(), NonZeroUsize::MIN, wait)?;
        let cipher = Arc::new(seal::testing::cipher());
        let mut watches = Watches::bounded(STREAMS_MAX, IDLE_MAX);
        let sample_watch = watches.hub();
        let indexes = Arc::new(blind_index::testing::indexes());
        let state = AppState { database: database.clone(), cipher, indexes, sample_watch };

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address: SocketAddr = listener.local_addr()?;
        let mut tasks = Tasks::new();
        tasks.spawn("watch", |stop| watch::run(watches, database, stop));
        let (draining, drain) = Draining::within(&tasks);
        // A server that fails leaves the test's client nothing to connect to.
        let serve =
            crate::grpc::serve(listener, state.clone(), draining.clone(), future::pending());
        tokio::spawn(serve);

        let router = crate::rest::router(state, draining);
        let grpc_url = format!("http://{address}");
        Ok(Self { test_database, grpc_url, router, _drain: drain, _tasks: tasks })
    }

    /// The REST server's response to `request`, through the router that it serves.
    pub(crate) async fn rest(&self, request: Request<Body>) -> Response {
        let response = self.router.clone().oneshot(request).await;
        match response {
            Ok(response) => response,
            Err(infallible) => match infallible {},
        }
    }

    /// A client to the database under the servers, which looks at it from outside, at what has
    /// committed. In READ COMMITTED, as it takes no part in what the servers serialize, and the
    /// cluster's SERIALIZABLE would keep each of its statements in the SSI bookkeeping that every
    /// test's database shares, as long as any test holds a transaction open.
    pub(crate) async fn look(&self) -> Result<Client, tokio_postgres::Error> {
        let (client, connection) = tokio_postgres::connect(self.test_database.url(), NoTls).await?;
        tokio::spawn(connection);
        client.batch_execute("SET default_transaction_isolation = 'read committed'").await?;
        Ok(client)
    }
}
