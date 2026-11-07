//! The process: config, servers, shutdown.

mod grpc;
mod proto;

use std::{env, error::Error};

use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;

    let address = env::var("GRPC_SOCKET").map_err(|error| format!("GRPC_SOCKET: {error}"))?;
    let listener = TcpListener::bind(&address)
        .await
        .map_err(|error| format!("GRPC_SOCKET {address}: {error}"))?;
    println!("gRPC on {address}");

    grpc::serve(listener, async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
    .await
}
