use std::{error::Error, future, net::SocketAddr, num::NonZeroUsize, sync::Arc, time::Duration};

use axum::{Router, body::Body, http::Request, response::Response};
use database::{Database, WaitTimeout, testing::TestDatabase};
use scaffold::watch::{self, Watches};
use stop::{Drain, Draining, Tasks};
use tokio::net::TcpListener;
use tokio_postgres::{Client, NoTls};
use tower::ServiceExt;

use crate::state::AppState;

const WAIT_MAX: Duration = Duration::from_secs(10);

pub(crate) const STREAMS_MAX: NonZeroUsize = NonZeroUsize::new(4).unwrap();

pub(crate) const IDLE_MAX: Duration = Duration::from_secs(2);

pub(crate) struct Served {
    pub(crate) test_database: TestDatabase,
    pub(crate) grpc_url: String,
    router: Router,
    _drain: Drain,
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
        let serve =
            crate::grpc::serve(listener, state.clone(), draining.clone(), future::pending());
        tokio::spawn(serve);

        let router = crate::rest::router(state, draining);
        let grpc_url = format!("http://{address}");
        Ok(Self { test_database, grpc_url, router, _drain: drain, _tasks: tasks })
    }

    pub(crate) async fn rest(&self, request: Request<Body>) -> Response {
        let response = self.router.clone().oneshot(request).await;
        match response {
            Ok(response) => response,
            Err(infallible) => match infallible {},
        }
    }

    pub(crate) async fn look(&self) -> Result<Client, tokio_postgres::Error> {
        let (client, connection) = tokio_postgres::connect(self.test_database.url(), NoTls).await?;
        tokio::spawn(connection);
        client.batch_execute("SET default_transaction_isolation = 'read committed'").await?;
        Ok(client)
    }
}
