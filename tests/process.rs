//! The real binary, started and stopped as a deployment does. `grpc`, `rest` and `proto` live in
//! the bin, so this can't name the services: it asks gRPC through the clients of health and
//! reflection, and REST what a liveness probe does.

use std::{
    net::{SocketAddr, TcpListener},
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    process::Command,
    time::{sleep, timeout},
};
use tonic::transport::{Channel, Endpoint};
use tonic_health::pb::{
    HealthCheckRequest, health_check_response::ServingStatus, health_client::HealthClient,
};
use tonic_reflection::pb::v1::{
    ServerReflectionRequest, server_reflection_client::ServerReflectionClient,
    server_reflection_request::MessageRequest, server_reflection_response::MessageResponse,
};

const WAIT_MAX: Duration = Duration::from_secs(30);

#[tokio::test]
async fn serves_on_both_sockets_until_sigterm() {
    // The binary binds what it is told and the test has to know it, so free ports and not port 0.
    // Both held at once, so that the two differ, and let go before the binary binds them.
    let free = || TcpListener::bind("127.0.0.1:0").unwrap();
    let (grpc, rest) = (free(), free());
    let (grpc_address, rest_address) = (grpc.local_addr().unwrap(), rest.local_addr().unwrap());
    drop((grpc, rest));
    // Its own, as the variable that `dev test` sets names the template, which takes no connection.
    let database = db::testing::database().await;

    let mut server = Command::new(env!("CARGO_BIN_EXE_scaffold"))
        .env("GRPC_SOCKET", grpc_address.to_string())
        .env("REST_SOCKET", rest_address.to_string())
        .env("DATABASE_URL", database.url())
        .kill_on_drop(true)
        .spawn()
        .unwrap();

    let channel = connect(grpc_address).await;
    let mut services = list_services(channel.clone()).await;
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

    // Bound before gRPC served, so it takes the connection.
    let response = get_healthz(rest_address).await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");

    let pid = server.id().unwrap().to_string();
    let kill_status = Command::new("kill").args(["-TERM", &pid]).status().await.unwrap();
    assert!(kill_status.success());

    let exit_status = timeout(WAIT_MAX, server.wait()).await.unwrap().unwrap();
    assert!(exit_status.success(), "{exit_status}");
}

/// A channel to the binary's gRPC socket, once it serves, which is some time after it starts.
async fn connect(grpc_address: SocketAddr) -> Channel {
    let endpoint = Endpoint::from_shared(format!("http://{grpc_address}")).unwrap();
    let connected = timeout(WAIT_MAX, async {
        loop {
            match endpoint.connect().await {
                Ok(channel) => return channel,
                Err(_) => sleep(Duration::from_millis(10)).await,
            }
        }
    });
    connected.await.unwrap()
}

/// The names of the services that gRPC serves, as reflection gives them: what `grpcurl list` asks.
async fn list_services(channel: Channel) -> Vec<String> {
    let request = ServerReflectionRequest {
        host: String::new(),
        message_request: Some(MessageRequest::ListServices(String::new())),
    };
    let response = ServerReflectionClient::new(channel)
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
    list.service.into_iter().map(|service| service.name).collect()
}

/// The whole response of the binary's REST socket to `GET /healthz`. By hand, as the test has no
/// HTTP client, and HTTP/1.1's `Connection: close` ends the response with the connection.
async fn get_healthz(rest_address: SocketAddr) -> String {
    let mut stream = TcpStream::connect(rest_address).await.unwrap();
    let request = b"GET /healthz HTTP/1.1\r\nHost: scaffold\r\nConnection: close\r\n\r\n";
    stream.write_all(request).await.unwrap();
    let mut response = String::new();
    timeout(WAIT_MAX, stream.read_to_string(&mut response)).await.unwrap().unwrap();
    response
}
