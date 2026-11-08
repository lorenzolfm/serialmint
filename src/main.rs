//! The process: config, servers, shutdown.

mod grpc;
mod proto;

use std::{env, error::Error, num::NonZeroUsize, time::Duration};

use db::{Db, WaitTimeout};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
};

/// The connections that the pool holds at most, out of the server's `max_connections`, which is 100
/// by default.
const CONNECTIONS_MAX: NonZeroUsize = NonZeroUsize::new(10).unwrap();

/// How long each step of taking a connection may wait, as `Db::build` says, before the request
/// fails.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(5)).unwrap();

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;

    // Not printed, as it can hold a password. `Db::build` reaches no server, so a database that is
    // down fails each request and not the start.
    let url = env::var("DATABASE_URL").map_err(|error| format!("DATABASE_URL: {error}"))?;
    let db = Db::build(&url, CONNECTIONS_MAX, CONNECTION_WAIT_MAX)
        .map_err(|error| format!("DATABASE_URL: {error}"))?;

    let address = env::var("GRPC_SOCKET").map_err(|error| format!("GRPC_SOCKET: {error}"))?;
    let listener = TcpListener::bind(&address)
        .await
        .map_err(|error| format!("GRPC_SOCKET {address}: {error}"))?;
    println!("gRPC on {address}");

    grpc::serve(listener, db, async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
    .await
}
