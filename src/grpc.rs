//! The server wiring.

mod ping;

use std::error::Error;

use tokio::net::TcpListener;
use tonic::{
    Request, Response, Status,
    transport::{self, server::TcpIncoming},
};

use crate::proto::{
    self,
    scaffold_server::{Scaffold, ScaffoldServer},
};

struct ScaffoldService;

#[tonic::async_trait]
impl Scaffold for ScaffoldService {
    async fn ping(&self, _: Request<()>) -> Result<Response<proto::PingResponse>, Status> {
        Ok(Response::new(ping::ping()))
    }
}

/// Serves until `shutdown` resolves, then finishes what is in flight.
pub async fn serve(
    listener: TcpListener,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Box<dyn Error>> {
    let (health_reporter, health_service) = tonic_health::server::health_reporter();
    health_reporter.set_serving::<ScaffoldServer<ScaffoldService>>().await;

    let reflection = tonic_reflection::server::Builder::configure()
        .register_encoded_file_descriptor_set(proto::FILE_DESCRIPTOR_SET)
        .register_encoded_file_descriptor_set(tonic_health::pb::FILE_DESCRIPTOR_SET)
        .build_v1()?;

    // tonic's default, which it applies only to a socket that it binds itself.
    let incoming = TcpIncoming::from(listener).with_nodelay(Some(true));

    transport::Server::builder()
        .add_service(health_service)
        .add_service(reflection)
        .add_service(ScaffoldServer::new(ScaffoldService))
        .serve_with_incoming_shutdown(incoming, shutdown)
        .await?;

    Ok(())
}
