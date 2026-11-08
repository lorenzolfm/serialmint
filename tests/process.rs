//! The real binary, started and stopped as a deployment does. `grpc` and `proto` live in the bin,
//! so this can't name the service, and it asks through the clients of health and reflection.

use std::{net::TcpListener, time::Duration};

use tokio::{
    process::Command,
    time::{sleep, timeout},
};
use tonic::transport::Endpoint;
use tonic_health::pb::{
    HealthCheckRequest, health_check_response::ServingStatus, health_client::HealthClient,
};
use tonic_reflection::pb::v1::{
    ServerReflectionRequest, server_reflection_client::ServerReflectionClient,
    server_reflection_request::MessageRequest, server_reflection_response::MessageResponse,
};

const WAIT_MAX: Duration = Duration::from_secs(30);

#[tokio::test]
async fn serves_on_grpc_socket_until_sigterm() {
    // The binary binds what it is told and the test has to know it, so a free port and not port 0.
    let address = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    // Its own, as the variable that `dev test` sets names the template, which takes no connection.
    let database = db::testing::database().await;

    let mut server = Command::new(env!("CARGO_BIN_EXE_scaffold"))
        .env("GRPC_SOCKET", address.to_string())
        .env("DATABASE_URL", database.url())
        .kill_on_drop(true)
        .spawn()
        .unwrap();

    let endpoint = Endpoint::from_shared(format!("http://{address}")).unwrap();
    let channel = timeout(WAIT_MAX, async {
        loop {
            match endpoint.connect().await {
                Ok(channel) => return channel,
                Err(_) => sleep(Duration::from_millis(10)).await,
            }
        }
    })
    .await
    .unwrap();

    // What `grpcurl list` asks.
    let request = ServerReflectionRequest {
        host: String::new(),
        message_request: Some(MessageRequest::ListServices(String::new())),
    };
    let response = ServerReflectionClient::new(channel.clone())
        .server_reflection_info(tokio_stream::once(request))
        .await
        .unwrap()
        .into_inner()
        .message()
        .await
        .unwrap()
        .unwrap();
    let Some(MessageResponse::ListServicesResponse(list)) = response.message_response else {
        panic!("{:?}", response.message_response);
    };
    let mut services: Vec<_> = list.service.into_iter().map(|service| service.name).collect();
    services.sort_unstable();
    assert_eq!(
        services,
        [
            "grpc.health.v1.Health",
            "grpc.reflection.v1.ServerReflection",
            "scaffold.Samples",
            "scaffold.Scaffold",
        ],
    );

    // That list comes from the descriptors, so it doesn't show that health is routed.
    let health = HealthClient::new(channel)
        .check(HealthCheckRequest { service: "scaffold.Scaffold".to_owned() })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(health.status(), ServingStatus::Serving);

    let pid = server.id().unwrap().to_string();
    let kill_status = Command::new("kill").args(["-TERM", &pid]).status().await.unwrap();
    assert!(kill_status.success());

    let exit_status = timeout(WAIT_MAX, server.wait()).await.unwrap().unwrap();
    assert!(exit_status.success(), "{exit_status}");
}
