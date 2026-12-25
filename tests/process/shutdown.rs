const DRAIN: std::time::Duration = std::time::Duration::from_secs(3);

const MARGIN: std::time::Duration = std::time::Duration::from_secs(2);

const PUBLIC_SERVICES: [&str; 2] = ["", "serialmint.v1.SerialmintService"];

async fn until(what: &str, mut condition: impl AsyncFnMut() -> bool) {
    let held = tokio::time::timeout(crate::WAIT_MAX, async {
        while !condition().await {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    held.await.unwrap_or_else(|_| panic!("{what}, still not after {:?}", crate::WAIT_MAX));
}

async fn readyz(rest_address: std::net::SocketAddr) -> String {
    let response = crate::booted::rest(rest_address, "GET", "/readyz", &[], "").await;
    response.lines().next().unwrap().to_owned()
}

async fn health(
    channel: tonic::transport::Channel,
) -> Vec<tonic_health::pb::health_check_response::ServingStatus> {
    let mut statuses = Vec::new();
    for service in PUBLIC_SERVICES {
        let request = tonic_health::pb::HealthCheckRequest { service: service.to_owned() };
        let response = tonic_health::pb::health_client::HealthClient::new(channel.clone())
            .check(request)
            .await
            .unwrap();
        statuses.push(response.into_inner().status());
    }
    statuses
}

const HELD_MAX: usize = 64;

const HELD_BODIES: usize = 5;

const BODY_ENDS_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

async fn hung_collector() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::with_capacity(HELD_MAX);
        for _ in 0..HELD_MAX {
            let (stream, _) = listener.accept().await.unwrap();
            held.push(stream);
        }
        std::future::pending::<()>().await;
    });
    endpoint
}

async fn refuses(address: std::net::SocketAddr) -> bool {
    tokio::net::TcpStream::connect(address).await.is_err()
}

async fn hold_grpc_request(channel: tonic::transport::Channel) -> tokio::sync::mpsc::Sender<()> {
    let (body, frames) = tokio::sync::mpsc::channel(1);
    let mut client = tonic::client::Grpc::new(channel.clone());
    client.ready().await.unwrap();
    let mut held = Box::pin(async move {
        let path = tonic::codegen::http::uri::PathAndQuery::from_static(
            "/serialmint.v1.SerialmintService/Ping",
        );
        let codec = tonic_prost::ProstCodec::<(), ()>::default();
        let request = tonic::Request::new(tokio_stream::wrappers::ReceiverStream::new(frames));
        client.client_streaming(request, path, codec).await.map(drop)
    });
    let mut later = crate::proto::serialmint_service_client::SerialmintServiceClient::new(channel);
    let answered = tokio::time::timeout(crate::WAIT_MAX, async {
        tokio::select! {
            biased;
            ended = &mut held => panic!("the held request ended: {ended:?}"),
            pong = later.ping(crate::proto::PingRequest {}) => pong,
        }
    });
    answered.await.unwrap().unwrap();
    tokio::spawn(held);
    body
}

#[tokio::test]
async fn sigterm_on_an_idle_server_exits_0_within_the_drain_window() {
    let environment = [("DRAIN_SECONDS", "1")];
    let booted =
        crate::booted::Booted::start_on_its_own("sigterm_on_an_idle_server", &environment).await;

    let ended = booted.terminate().await;
    ended.well();
    let window = std::time::Duration::from_secs(1);
    assert!(ended.took >= window, "{:?}", ended.took);
    assert!(ended.took < window + crate::booted::EXIT_AFTER_DRAIN_MAX, "{:?}", ended.took);
    let draining = crate::line_of(&ended.stdout, " draining ");
    assert!(draining.contains("signal=\"SIGTERM\" drain_seconds=1"), "{draining}");
}

#[tokio::test]
async fn after_the_signal_health_and_readyz_say_not_ready_before_the_listeners_close() {
    let drain = DRAIN.as_secs().to_string();
    let environment = [("DRAIN_SECONDS", drain.as_str())];
    let mut booted =
        crate::booted::Booted::start_on_its_own("after_the_signal_not_ready", &environment).await;
    let (grpc_address, rest_address) = (booted.grpc_address, booted.rest_address);
    let channel = booted.channel().await;
    assert_eq!(
        health(channel.clone()).await,
        [tonic_health::pb::health_check_response::ServingStatus::Serving; 2]
    );
    assert_eq!(readyz(rest_address).await, "HTTP/1.1 200 OK");

    let signalled = booted.signal("TERM").await;
    let not_serving = async || {
        health(channel.clone()).await
            == [tonic_health::pb::health_check_response::ServingStatus::NotServing; 2]
    };
    until("gRPC's health not serving", not_serving).await;
    let not_ready = async || readyz(rest_address).await == "HTTP/1.1 503 Service Unavailable";
    until("/readyz not ready", not_ready).await;
    assert!(signalled.elapsed() + MARGIN < DRAIN, "{:?}", signalled.elapsed());
    assert!(!refuses(grpc_address).await);
    assert!(!refuses(rest_address).await);

    let ended = booted.ended(signalled).await;
    ended.well();
    assert!(ended.took >= DRAIN, "{:?}", ended.took);
}

#[tokio::test]
async fn health_watch_is_unimplemented_and_sigterm_exits_0() {
    let window = std::time::Duration::from_secs(1);
    let environment = [("DRAIN_SECONDS", "1")];
    let mut booted =
        crate::booted::Booted::start_on_its_own("health_watch_is_unimplemented", &environment)
            .await;
    let channel = booted.channel().await;
    for service in PUBLIC_SERVICES {
        let request = tonic_health::pb::HealthCheckRequest { service: service.to_owned() };
        let status = tonic_health::pb::health_client::HealthClient::new(channel.clone())
            .watch(request)
            .await
            .unwrap_err();
        assert_eq!(status.code(), tonic::Code::Unimplemented, "{service:?}: {status:?}");
    }

    let signalled = booted.signal("TERM").await;
    let ended = booted.ended(signalled).await;
    ended.well();
    assert!(ended.took >= window, "{:?}", ended.took);
    assert!(ended.took < window + crate::booted::EXIT_AFTER_DRAIN_MAX, "{:?}", ended.took);
}

#[tokio::test]
async fn a_second_signal_during_the_drain_exits_non_zero_at_once() {
    let drain = DRAIN.as_secs().to_string();
    let endpoint = hung_collector().await;
    let environment =
        [("DRAIN_SECONDS", drain.as_str()), ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let booted =
        crate::booted::Booted::start_on_its_own("a_second_signal_during_the_drain", &environment)
            .await;
    let rest_address = booted.rest_address;

    let signalled = booted.signal("TERM").await;
    let draining = async || readyz(rest_address).await == "HTTP/1.1 503 Service Unavailable";
    until("draining", draining).await;
    let interrupted = booted.signal("INT").await;

    let ended = booted.ended(interrupted).await;
    assert_eq!(ended.status.code(), Some(1), "{}: {}", ended.status, ended.stdout);
    assert!(ended.took < MARGIN, "{:?}", ended.took);
    assert!(signalled.elapsed() < DRAIN, "{:?}", signalled.elapsed());
    let line = crate::line_of(&ended.stdout, "a second signal, so the process exits now");
    assert!(line.contains(" ERROR "), "{line}");
    assert!(line.contains("signal=\"SIGINT\""), "{line}");
}

#[tokio::test]
async fn a_second_signal_during_the_wait_exits_non_zero_at_once() {
    let mut booted =
        crate::booted::Booted::start_on_its_own("a_second_signal_during_the_wait", &[]).await;
    let (grpc_address, rest_address) = (booted.grpc_address, booted.rest_address);
    let _body = hold_grpc_request(booted.channel().await).await;

    let signalled = booted.signal("TERM").await;
    until("gRPC's listener closed", async || refuses(grpc_address).await).await;
    until("REST's listener closed", async || refuses(rest_address).await).await;
    let interrupted = booted.signal("INT").await;

    let ended = booted.ended(interrupted).await;
    assert_eq!(ended.status.code(), Some(1), "{}: {}", ended.status, ended.stdout);
    assert!(ended.took < MARGIN, "{:?}", ended.took);
    assert!(signalled.elapsed() < crate::booted::FINISHED_BY, "{:?}", signalled.elapsed());
    let line = crate::line_of(&ended.stdout, "a second signal, so the process exits now");
    assert!(line.contains("signal=\"SIGINT\""), "{line}");
}

async fn look(database_url: &str) -> tokio_postgres::Client {
    let (client, connection) =
        tokio_postgres::connect(database_url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
}

async fn waiting(client: &tokio_postgres::Client) -> i64 {
    let waiting = "SELECT count(*) FROM pg_stat_activity \
                   WHERE wait_event_type = 'Lock' AND datname = current_database() \
                     AND application_name IN ('public', 'admin', 'mcp')";
    client.query_one(waiting, &[]).await.unwrap().get(0)
}

#[tokio::test]
async fn requests_in_flight_at_sigterm_finish_and_the_exit_is_0() {
    let test_database = database::testing::test_database().await;
    let booted = crate::booted::Booted::start(
        "requests_in_flight_at_sigterm",
        test_database.url(),
        &[crate::MCP_SOCKET],
    )
    .await;
    let (admin_address, grpc_address, rest_address) =
        (booted.admin_address, booted.grpc_address, booted.rest_address);
    let mcp_address = booted.mcp_address().await;
    let mut admin = crate::admin_proto::admin_service_client::AdminServiceClient::connect(format!(
        "http://{admin_address}"
    ))
    .await
    .unwrap();
    let (held, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    held.batch_execute(
        "BEGIN ISOLATION LEVEL READ COMMITTED;
         LOCK TABLE proofs, admin_users, mcp_tokens IN ACCESS EXCLUSIVE MODE",
    )
    .await
    .unwrap();
    let look = look(test_database.url()).await;

    let checked_by_rest = tokio::spawn(async move {
        let body =
            r#"{"Ys":["0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"]}"#;
        crate::booted::rest(rest_address, "POST", "/v1/checkstate", &[], body).await
    });
    let request = crate::admin_proto::SignInRequest {
        email: "missing@example.com".to_owned(),
        password: "the-wrong-password".to_owned(),
        second_factor: Some(crate::admin_proto::sign_in_request::SecondFactor::None(())),
    };
    let signed_in_by_grpc = tokio::spawn(async move { admin.sign_in(request).await });
    let asked_over_mcp = tokio::spawn(async move {
        let unknown = format!("Bearer serialmint_mcp_{}", "A".repeat(43));
        let headers = [("Authorization", unknown.as_str())];
        crate::booted::rest(mcp_address, "POST", "/mcp", &headers, "{}").await
    });
    until("each in flight", async || waiting(&look).await == 3).await;

    let signalled = booted.signal("TERM").await;
    until("gRPC's listener closed", async || refuses(grpc_address).await).await;
    until("admin gRPC's listener closed", async || refuses(admin_address).await).await;
    until("REST's listener closed", async || refuses(rest_address).await).await;
    until("MCP's listener closed", async || refuses(mcp_address).await).await;
    assert_eq!(waiting(&look).await, 3, "each is still in flight at the stop");
    held.batch_execute("ROLLBACK").await.unwrap();

    let checked = checked_by_rest.await.unwrap();
    assert!(checked.starts_with("HTTP/1.1 200 OK\r\n"), "{checked}");
    assert!(checked.contains("\"state\":\"UNSPENT\""), "{checked}");
    let refused = asked_over_mcp.await.unwrap();
    assert!(refused.starts_with("HTTP/1.1 401 Unauthorized\r\n"), "{refused}");
    let refused = signed_in_by_grpc.await.unwrap().err().unwrap();
    assert_eq!(refused.code(), tonic::Code::Unauthenticated, "{refused:?}");
    booted.ended(signalled).await.well();
}

#[tokio::test]
async fn a_task_stuck_past_the_deadline_is_named_and_the_exit_is_non_zero() {
    let collector = crate::collector::Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let mut booted =
        crate::booted::Booted::start_on_its_own("a_task_stuck_past_the_deadline", &environment)
            .await;
    let channel = booted.channel().await;
    let mut bodies = Vec::with_capacity(HELD_BODIES);
    for _ in 0..HELD_BODIES {
        bodies.push(hold_grpc_request(channel.clone()).await);
    }
    tokio::spawn(async move {
        for body in bodies {
            tokio::time::sleep(BODY_ENDS_EVERY).await;
            drop(body);
        }
    });
    let statuses = health(booted.channel().await).await;
    assert!(
        statuses.iter().all(
            |status| *status == tonic_health::pb::health_check_response::ServingStatus::Serving
        ),
        "{statuses:?}"
    );

    let ended = booted.terminate().await;
    assert_eq!(ended.status.code(), Some(1), "{}: {}", ended.status, ended.stdout);
    assert!(ended.took >= crate::booted::FINISHED_BY, "{:?}", ended.took);
    assert!(ended.took < crate::booted::SHUTDOWN_MAX, "{:?}", ended.took);
    let line = crate::line_of(&ended.stdout, "stopped error=still running at the deadline: gRPC");
    assert!(line.contains(" ERROR "), "{line}");
    assert!(line.ends_with(": gRPC"), "{line}");
    assert_eq!(ended.stderr, "");
    let logs = collector.logs();
    let stopped = logs.iter().filter(|(_, record)| crate::collector::body(record) == "stopped");
    assert_eq!(stopped.count(), 1, "{logs:?}");
}

async fn sessions(client: &tokio_postgres::Client) -> i64 {
    let others = "SELECT count(*) FROM pg_stat_activity \
                  WHERE datname = current_database() AND pid <> pg_backend_pid() \
                  AND pid NOT IN (SELECT pid FROM pg_locks WHERE locktype = 'advisory')";
    client.query_one(others, &[]).await.unwrap().get(0)
}

#[tokio::test]
async fn the_pool_closes_before_the_telemetry_is_flushed() {
    let endpoint = hung_collector().await;
    let test_database = database::testing::test_database().await;
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let mut booted =
        crate::booted::Booted::start("the_pool_closes_before", test_database.url(), &environment)
            .await;
    crate::booted::melt_quote(booted.rest_address, 100, 0x11).await;
    let client = look(test_database.url()).await;
    assert_ne!(sessions(&client).await, 0);

    let signalled = booted.signal("TERM").await;
    until("the pool's sessions ended", async || sessions(&client).await == 0).await;
    assert!(booted.runs(), "exited after {:?}", signalled.elapsed());

    booted.ended(signalled).await.well();
}
