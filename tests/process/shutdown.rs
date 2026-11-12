//! How the binary stops, from the signal to the exit, as `src/main.rs` lays out its phases: the
//! readiness that it drops and the drain window that it serves through, what it lets finish, what
//! it cuts short, and what it closes before it flushes.

use std::{future, net::SocketAddr, time::Duration};

use tokio::{
    io::AsyncWriteExt as _,
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};
use tokio_postgres::{Client, NoTls};
use tonic::transport::Channel;
use tonic_health::pb::{
    HealthCheckRequest, health_check_response::ServingStatus, health_client::HealthClient,
};

use super::{
    WAIT_MAX,
    booted::{Booted, FINISHED_BY, SHUTDOWN_MAX, rest, sample_json},
    collector::{self, Collector},
    line_of, list_services,
    proto::{ArchiveSampleRequest, samples_service_client::SamplesServiceClient},
};

/// What a test that holds the drain window open sets it to, as `DRAIN_SECONDS` takes it: long
/// enough for the test to see what the binary says within it.
const DRAIN: Duration = Duration::from_secs(3);

/// What a test allows past a time that the binary keeps to: for the exit, and for the test's own
/// steps, which a busy machine makes slow.
const MARGIN: Duration = Duration::from_secs(2);

/// The services that reflection lists whose health isn't asked, as they answer for the server.
const UNREPORTED: [&str; 2] = ["grpc.health.v1.Health", "grpc.reflection.v1.ServerReflection"];

/// `condition`, asked every 10ms until it holds, for at most [`WAIT_MAX`].
async fn until(what: &str, mut condition: impl AsyncFnMut() -> bool) {
    let held = timeout(WAIT_MAX, async {
        while !condition().await {
            sleep(Duration::from_millis(10)).await;
        }
    });
    held.await.unwrap_or_else(|_| panic!("{what}, still not after {WAIT_MAX:?}"));
}

/// The status line of the response to `GET /readyz`.
async fn readyz(rest_address: SocketAddr) -> String {
    let response = rest(rest_address, "GET", "/readyz", &[], "").await;
    response.lines().next().unwrap().to_owned()
}

/// What gRPC's health says of the server's own, `""`, and of each service that reflection lists
/// but [`UNREPORTED`], so that a service added to the binary is asked about too.
async fn health(channel: Channel) -> Vec<ServingStatus> {
    let mut services = list_services(channel.clone()).await;
    services.retain(|service| !UNREPORTED.contains(&service.as_str()));
    let mut statuses = Vec::new();
    for service in [String::new()].into_iter().chain(services) {
        let request = HealthCheckRequest { service };
        let response = HealthClient::new(channel.clone()).check(request).await.unwrap();
        statuses.push(response.into_inner().status());
    }
    statuses
}

/// The most connections that [`hung_collector`] takes, far past the few that a test makes: one for
/// each signal's exporter, and one for each retry.
const HELD_MAX: usize = 64;

/// The endpoint of a collector that takes each connection and never answers, so that a flush of
/// what is left waits out the exporter's timeout. It holds each one for as long as the test runs,
/// up to [`HELD_MAX`]. Past that, a connection waits in the listener's backlog, which the system
/// completes the handshake of, and so it hangs just the same.
async fn hung_collector() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::with_capacity(HELD_MAX);
        for _ in 0..HELD_MAX {
            let (stream, _) = listener.accept().await.unwrap();
            held.push(stream);
        }
        // Holds them, and the listener, until the runtime of the test ends.
        future::pending::<()>().await;
    });
    endpoint
}

/// Whether nothing listens at `address` any more.
async fn refuses(address: SocketAddr) -> bool {
    TcpStream::connect(address).await.is_err()
}

/// With nothing in flight, the binary serves on through the drain window, and then exits 0 at
/// once, with the signal and the window in its log.
#[tokio::test]
async fn sigterm_on_an_idle_server_exits_0_within_the_drain_window() {
    let environment = [("DRAIN_SECONDS", "1")];
    let booted = Booted::start_on_its_own("sigterm_on_an_idle_server", &environment).await;

    let ended = booted.terminate().await;
    ended.well();
    let window = Duration::from_secs(1);
    assert!(ended.took >= window, "{:?}", ended.took);
    assert!(ended.took < window + MARGIN, "{:?}", ended.took);
    let draining = line_of(&ended.stdout, " draining ");
    assert!(draining.contains("signal=\"SIGTERM\" drain_seconds=1"), "{draining}");
}

/// Ready until the signal: then, while both listeners still take connections, gRPC's health says
/// `NOT_SERVING` for the server and each service, and `/readyz` 503, for the whole window.
#[tokio::test]
async fn after_the_signal_health_and_readyz_say_not_ready_before_the_listeners_close() {
    let drain = DRAIN.as_secs().to_string();
    let environment = [("DRAIN_SECONDS", drain.as_str())];
    let mut booted = Booted::start_on_its_own("after_the_signal_not_ready", &environment).await;
    let (grpc_address, rest_address) = (booted.grpc_address, booted.rest_address);
    let channel = booted.channel().await;
    assert_eq!(health(channel.clone()).await, [ServingStatus::Serving; 3]);
    assert_eq!(readyz(rest_address).await, "HTTP/1.1 200 OK");

    let signalled = booted.signal("TERM").await;
    let not_serving = async || health(channel.clone()).await == [ServingStatus::NotServing; 3];
    until("gRPC's health not serving", not_serving).await;
    let not_ready = async || readyz(rest_address).await == "HTTP/1.1 503 Service Unavailable";
    until("/readyz not ready", not_ready).await;
    // Each check was a new request, which a listener took, and a new connection too, at REST.
    // Within the window, with a margin to spare, so the listeners stay open past what was seen.
    assert!(signalled.elapsed() + MARGIN < DRAIN, "{:?}", signalled.elapsed());
    assert!(!refuses(grpc_address).await);
    assert!(!refuses(rest_address).await);

    let ended = booted.ended(signalled).await;
    ended.well();
    assert!(ended.took >= DRAIN, "{:?}", ended.took);
}

/// A watch of gRPC's health, of the server's own and of each service, is a stream that runs until
/// its status goes, which a client that checks health from its side holds on each connection. Each
/// says `NOT_SERVING` at the signal and ends at the stop, after the drain window and not before,
/// and so the server finishes, and the exit is 0 at once, not at the deadline.
#[tokio::test]
async fn each_watch_of_the_health_ends_at_the_stop_and_the_exit_is_0() {
    let window = Duration::from_secs(1);
    let environment = [("DRAIN_SECONDS", "1")];
    let mut booted = Booted::start_on_its_own("each_watch_of_the_health", &environment).await;
    let channel = booted.channel().await;
    let mut services = list_services(channel.clone()).await;
    services.retain(|service| !UNREPORTED.contains(&service.as_str()));
    let mut watches = Vec::new();
    for service in [String::new()].into_iter().chain(services) {
        let request = HealthCheckRequest { service: service.clone() };
        let watch = HealthClient::new(channel.clone()).watch(request).await.unwrap();
        let mut watch = watch.into_inner();
        let first = watch.message().await.unwrap().unwrap();
        assert_eq!(first.status(), ServingStatus::Serving, "{service:?}");
        watches.push((service, watch));
    }
    assert_eq!(watches.len(), 3);

    let signalled = booted.signal("TERM").await;
    for (service, watch) in &mut watches {
        let next = timeout(WAIT_MAX, watch.message()).await.unwrap().unwrap();
        assert_eq!(next.unwrap().status(), ServingStatus::NotServing, "{service:?}");
    }
    for (service, watch) in &mut watches {
        let last = timeout(WAIT_MAX, watch.message()).await.unwrap();
        assert!(matches!(last, Ok(None)), "{service:?}: {last:?}");
    }
    assert!(signalled.elapsed() >= window, "{:?}", signalled.elapsed());

    let ended = booted.ended(signalled).await;
    ended.well();
    assert!(ended.took < window + MARGIN, "{:?}", ended.took);
}

/// A second signal, once the first has started the drain window, ends the process at once, with
/// 1 and a line that says why, and not at the end of the window. Nothing more runs, not even the
/// flush, which a collector that never answers would hold up to the exporter's timeout.
#[tokio::test]
async fn a_second_signal_during_the_drain_exits_non_zero_at_once() {
    let drain = DRAIN.as_secs().to_string();
    let endpoint = hung_collector().await;
    let environment =
        [("DRAIN_SECONDS", drain.as_str()), ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let booted = Booted::start_on_its_own("a_second_signal_during_the_drain", &environment).await;
    let rest_address = booted.rest_address;

    let signalled = booted.signal("TERM").await;
    let draining = async || readyz(rest_address).await == "HTTP/1.1 503 Service Unavailable";
    until("draining", draining).await;
    let interrupted = booted.signal("INT").await;

    let ended = booted.ended(interrupted).await;
    assert_eq!(ended.status.code(), Some(1), "{}: {}", ended.status, ended.stdout);
    assert!(ended.took < MARGIN, "{:?}", ended.took);
    assert!(signalled.elapsed() < DRAIN, "{:?}", signalled.elapsed());
    let line = line_of(&ended.stdout, "a second signal, so the process exits now");
    assert!(line.contains(" ERROR "), "{line}");
    assert!(line.contains("signal=\"SIGINT\""), "{line}");
}

/// A second signal ends the wait too: once the stop has come and a client that sends nothing
/// holds gRPC's server past it, the next signal ends the process at once, with 1, and not at the
/// deadline.
#[tokio::test]
async fn a_second_signal_during_the_wait_exits_non_zero_at_once() {
    let booted = Booted::start_on_its_own("a_second_signal_during_the_wait", &[]).await;
    let (grpc_address, rest_address) = (booted.grpc_address, booted.rest_address);
    let mut silent = TcpStream::connect(grpc_address).await.unwrap();

    let signalled = booted.signal("TERM").await;
    until("gRPC's listener closed", async || refuses(grpc_address).await).await;
    until("REST's listener closed", async || refuses(rest_address).await).await;
    let interrupted = booted.signal("INT").await;

    let ended = booted.ended(interrupted).await;
    assert_eq!(ended.status.code(), Some(1), "{}: {}", ended.status, ended.stdout);
    assert!(ended.took < MARGIN, "{:?}", ended.took);
    assert!(signalled.elapsed() < FINISHED_BY, "{:?}", signalled.elapsed());
    let line = line_of(&ended.stdout, "a second signal, so the process exits now");
    assert!(line.contains("signal=\"SIGINT\""), "{line}");
    silent.shutdown().await.unwrap();
}

/// The rows of `public_ids`, held by a transaction of the test's own, so that an archive of any
/// of them waits on it until the test rolls it back. READ COMMITTED, as it takes no part in what
/// the server serializes.
async fn hold(database_url: &str, public_ids: &[&str]) -> Client {
    let (client, connection) = tokio_postgres::connect(database_url, NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
    for public_id in public_ids {
        let hold = format!("SELECT FROM samples WHERE public_id = '{public_id}'::uuid FOR UPDATE");
        assert_eq!(client.execute(hold.as_str(), &[]).await.unwrap(), 1);
    }
    client
}

/// A client to the test's database that looks at it from outside any transaction, as a session
/// reads `pg_stat_activity` once in each of its transactions, and then the same until its end.
async fn look(database_url: &str) -> Client {
    let (client, connection) = tokio_postgres::connect(database_url, NoTls).await.unwrap();
    tokio::spawn(connection);
    client
}

/// How many of the server's statements wait on a lock that the test holds.
async fn waiting(client: &Client) -> i64 {
    let waiting = "SELECT count(*) FROM pg_stat_activity \
                   WHERE wait_event_type = 'Lock' AND datname = current_database()";
    client.query_one(waiting, &[]).await.unwrap().get(0)
}

/// The public id of a sample made through REST.
async fn create(rest_address: SocketAddr, text: &str) -> String {
    let created = rest(rest_address, "POST", "/samples", &[], &sample_json(text)).await;
    assert!(created.starts_with("HTTP/1.1 201 Created\r\n"), "{created}");
    let location = created.lines().find_map(|line| line.strip_prefix("location: ")).unwrap();
    location.strip_prefix("/samples/").unwrap().to_owned()
}

/// A request in flight on each server at the signal: a real archive, which waits on a row that
/// the test holds. The listeners close, which is the stop, while both still wait, and once the
/// test lets the rows go, both finish and are answered, and the exit is 0. The session's lock
/// timeout is 2s, which all of this is well within.
#[tokio::test]
async fn requests_in_flight_at_sigterm_finish_and_the_exit_is_0() {
    let test_database = database::testing::test_database().await;
    let mut booted = Booted::start("requests_in_flight_at_sigterm", test_database.url(), &[]).await;
    let (grpc_address, rest_address) = (booted.grpc_address, booted.rest_address);
    let by_rest = create(rest_address, "by-rest").await;
    let by_grpc = create(rest_address, "by-grpc").await;
    let held = hold(test_database.url(), &[&by_rest, &by_grpc]).await;
    let look = look(test_database.url()).await;

    let path = format!("/samples/{by_rest}/archive");
    let archived_by_rest =
        tokio::spawn(async move { rest(rest_address, "POST", &path, &[], "").await });
    let mut samples = SamplesServiceClient::new(booted.channel().await);
    let request = ArchiveSampleRequest { public_id: by_grpc.clone() };
    let archived_by_grpc = tokio::spawn(async move { samples.archive_sample(request).await });
    until("both in flight", async || waiting(&look).await == 2).await;

    let signalled = booted.signal("TERM").await;
    until("gRPC's listener closed", async || refuses(grpc_address).await).await;
    until("REST's listener closed", async || refuses(rest_address).await).await;
    assert_eq!(waiting(&look).await, 2, "both are still in flight at the stop");
    held.batch_execute("ROLLBACK").await.unwrap();

    let archived = archived_by_rest.await.unwrap();
    assert!(archived.starts_with("HTTP/1.1 200 OK\r\n"), "{archived}");
    assert!(archived.contains(&format!("\"public_id\":\"{by_rest}\"")), "{archived}");
    let archived = archived_by_grpc.await.unwrap().unwrap().into_inner().sample.unwrap();
    assert_eq!(archived.public_id, by_grpc);
    assert!(archived.archived_at.is_some());
    booted.ended(signalled).await.well();
}

/// A client that connects to gRPC and sends nothing keeps its server from finishing, as hyper
/// waits on its handshake: the task is still running at the deadline, which the log names it by,
/// alone, and the exit is 1, within the shutdown's time. The error reaches the collector first, in
/// what is left of that time.
#[tokio::test]
async fn a_task_stuck_past_the_deadline_is_named_and_the_exit_is_non_zero() {
    let collector = Collector::start().await;
    let endpoint = collector.endpoint();
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let mut booted = Booted::start_on_its_own("a_task_stuck_past_the_deadline", &environment).await;
    let mut silent = TcpStream::connect(booted.grpc_address).await.unwrap();
    // Until the server has accepted it, as one that is still in the listener's queue at the stop
    // is never accepted, and holds nothing up. The listener accepts in order, so a connection made
    // after it that is served shows that it was. The process's other tasks share the runtime with
    // the accept, the crons' claims at the boot among them, so the stop can come first.
    let statuses = health(booted.channel().await).await;
    assert!(statuses.iter().all(|status| *status == ServingStatus::Serving), "{statuses:?}");

    let ended = booted.terminate().await;
    assert_eq!(ended.status.code(), Some(1), "{}: {}", ended.status, ended.stdout);
    assert!(ended.took >= FINISHED_BY, "{:?}", ended.took);
    assert!(ended.took < SHUTDOWN_MAX, "{:?}", ended.took);
    let line = line_of(&ended.stdout, "stopped error=still running at the deadline: gRPC");
    assert!(line.contains(" ERROR "), "{line}");
    assert!(line.ends_with(": gRPC"), "{line}");
    assert_eq!(ended.stderr, "");
    let logs = collector.logs();
    let stopped = logs.iter().filter(|(_, record)| collector::body(record) == "stopped");
    assert_eq!(stopped.count(), 1, "{logs:?}");
    silent.shutdown().await.unwrap();
}

/// How many sessions other than the test's own are open on its database, but for the one that
/// holds the leader's lock: the server's pool's, and the outbox's listener and turns, which end
/// with the outbox's task, before the pool closes.
async fn sessions(client: &Client) -> i64 {
    let others = "SELECT count(*) FROM pg_stat_activity \
                  WHERE datname = current_database() AND pid <> pg_backend_pid() \
                  AND pid NOT IN (SELECT pid FROM pg_locks WHERE locktype = 'advisory')";
    client.query_one(others, &[]).await.unwrap().get(0)
}

/// The pool closes once the tasks have finished, before the telemetry is flushed: here a
/// collector that never answers holds the flush up to its timeout, and the server's sessions end
/// while the process still runs.
#[tokio::test]
async fn the_pool_closes_before_the_telemetry_is_flushed() {
    let endpoint = hung_collector().await;
    let test_database = database::testing::test_database().await;
    let environment = [("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str())];
    let mut booted =
        Booted::start("the_pool_closes_before", test_database.url(), &environment).await;
    create(booted.rest_address, "a").await;
    let client = look(test_database.url()).await;
    // One, or two where the leader's gauge counted the samples as the sample was made.
    assert_ne!(sessions(&client).await, 0);

    let signalled = booted.signal("TERM").await;
    until("the pool's sessions ended", async || sessions(&client).await == 0).await;
    assert!(booted.runs(), "exited after {:?}", signalled.elapsed());

    booted.ended(signalled).await.well();
}
