//! The real binary, started and stopped as a deployment does. `grpc`, `rest` and `proto` live in
//! the bin, so this can't name the services: it asks gRPC through the clients of health and
//! reflection and the one that the build script generates for the tests, and REST over a socket by
//! hand. `telemetry` holds what it exports, to `collector`, `shutdown` how it stops, `leader` how
//! two of it share a database, and `watch` how a watch reaches both and ends at the stop, each on
//! a binary that `booted` starts.

// Under `process/`, so that cargo doesn't take any of them for a test of its own.
#[path = "process/booted.rs"]
mod booted;
#[path = "process/collector.rs"]
mod collector;
#[path = "process/leader.rs"]
mod leader;
#[path = "process/shutdown.rs"]
mod shutdown;
#[path = "process/telemetry.rs"]
mod telemetry;
#[path = "process/watch.rs"]
mod watch;

/// The messages of `proto/scaffold/v1/scaffold.proto`, and the client, which the build script
/// generates under `cfg(test)`, as only the tests call the service, and so this crate has it too.
#[expect(
    clippy::pedantic,
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    clippy::as_conversions,
    dead_code,
    reason = "it is generated, and this calls the one method of it that a test needs"
)]
mod proto {
    tonic::include_proto!("scaffold.v1");
}

use std::{
    fs, io,
    net::{SocketAddr, TcpListener},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    time::Duration,
};

use database::{
    Database, WaitTimeout,
    lock::{Held, Lock},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    process::{Child, Command},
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

/// What the `Database` that [`hold`] takes a lock through waits for a connection. Its pool is never
/// used.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(WAIT_MAX).unwrap();

/// A URL that names no server, which is enough for a boot that a setting stops, before it connects.
const NO_DATABASE: &str = "postgres://scaffold@127.0.0.1:1/scaffold";

/// The most that a settings file may hold, as `src/environment.rs` says.
const BYTES_MAX: usize = 65535;

/// The settings with no working default that a boot needs, which no test of either is about.
const LOG: (&str, &str) = ("RUST_LOG", "info");
const VERSION: (&str, &str) = ("SERVICE_VERSION", "test");
const SENSITIVE: (&str, &str) =
    ("CIPHER_KEY_SENSITIVE", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=");
const REGULAR: (&str, &str) =
    ("CIPHER_KEY_REGULAR", "HxwdHB0bGhkYFxYVFBMSERAPDg0MCwoJCAcGBQQDAgE=");
const BLIND_INDEX: (&str, &str) = (
    "BLIND_INDEX_KEY",
    "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+Pw==",
);
const DRAIN: (&str, &str) = ("DRAIN_SECONDS", "0");
/// `.env`'s, so that a test that holds the migrations' lock past it sets its own.
const MIGRATE_WAIT: (&str, &str) = ("MIGRATE_WAIT_SECONDS", "60");

/// `lock` on the database at `database_url`, held by the test, as another process would hold it.
async fn hold(database_url: &str, lock: Lock) -> Held {
    let database = Database::build(database_url, NonZeroUsize::MIN, CONNECTION_WAIT_MAX).unwrap();
    database.acquire(lock).await.unwrap()
}

/// With no `.env` in its working directory, as in the image, every setting comes from the process
/// environment.
#[tokio::test]
async fn serves_on_both_sockets_until_sigterm() {
    let (grpc_address, rest_address) = free_addresses();
    // Its own, as the variable that `dev test` sets names the template, which takes no connection.
    let test_database = database::testing::test_database().await;

    let directory = directory("serves_on_both_sockets_until_sigterm");
    let mut server = binary(
        &directory,
        &[
            ("GRPC_SOCKET", &grpc_address.to_string()),
            ("REST_SOCKET", &rest_address.to_string()),
            ("DATABASE_URL", test_database.url()),
            SENSITIVE,
            REGULAR,
            BLIND_INDEX,
            LOG,
            VERSION,
            DRAIN,
            MIGRATE_WAIT,
        ],
    )
    .spawn()
    .unwrap();

    let channel = connect(&mut server, grpc_address).await;
    let mut services = list_services(channel.clone()).await;
    services.sort_unstable();
    assert_eq!(
        services,
        [
            "grpc.health.v1.Health",
            "grpc.reflection.v1.ServerReflection",
            "scaffold.v1.SamplesService",
            "scaffold.v1.ScaffoldService",
        ],
    );

    // That list comes from the descriptors, so it doesn't show that health is routed.
    let health = HealthClient::new(channel)
        .check(HealthCheckRequest { service: "scaffold.v1.ScaffoldService".to_owned() })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(health.status(), ServingStatus::Serving);

    // Bound before gRPC served, so it takes the connection.
    let response = get_healthz(rest_address).await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");

    terminate(&mut server).await;
}

/// `.env` in the working directory, an override laid over it, and the process environment for the
/// one key that neither file has.
#[tokio::test]
async fn reads_the_settings_files_in_its_working_directory() {
    let (grpc_address, rest_address) = free_addresses();
    let directory = directory("reads_the_settings_files_in_its_working_directory");
    let base = format!("GRPC_SOCKET={grpc_address}\nREST_SOCKET=127.0.0.1:1\n{}", others());
    fs::write(directory.join(".env"), base).unwrap();
    fs::write(directory.join(".env.override"), format!("REST_SOCKET={rest_address}\n")).unwrap();

    let test_database = database::testing::test_database().await;
    let mut server = binary(&directory, &[("DATABASE_URL", test_database.url())]).spawn().unwrap();

    connect(&mut server, grpc_address).await;
    let response = get_healthz(rest_address).await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");

    terminate(&mut server).await;
}

/// A boot that a wrong setting stops: the files in the working directory, the process
/// environment, and the one line that the boot fails with, which names what is wrong.
struct Refused {
    name: &'static str,
    base: Option<String>,
    over: Option<&'static str>,
    environment: &'static [(&'static str, &'static str)],
    error: &'static str,
}

/// The process environment of a boot whose files have every other setting.
const DATABASE: &[(&str, &str)] = &[("DATABASE_URL", NO_DATABASE)];

#[tokio::test]
async fn a_wrong_setting_stops_the_boot_and_is_named() {
    for Refused { name, base, over, environment, error } in refusals() {
        let directory = directory(&format!("a_wrong_setting_stops_the_boot_and_is_named_{name}"));
        if let Some(base) = base {
            fs::write(directory.join(".env"), base).unwrap();
        }
        if let Some(over) = over {
            fs::write(directory.join(".env.override"), over).unwrap();
        }

        let stderr = refused(&directory, environment).await;
        assert_eq!(stderr, format!("Error: \"{error}\"\n"), "{name}");
    }
}

/// Each wrong setting, one at a time, with all else right.
fn refusals() -> [Refused; 24] {
    [
        Refused {
            name: "missing",
            base: Some(settings()),
            over: None,
            environment: &[],
            error: "DATABASE_URL: not set",
        },
        Refused {
            name: "empty",
            base: Some(settings()),
            over: None,
            environment: &[("DATABASE_URL", "")],
            error: "DATABASE_URL: empty",
        },
        Refused {
            name: "no_host",
            base: Some(settings()),
            over: None,
            environment: &[("DATABASE_URL", "dbname=scaffold")],
            error: "DATABASE_URL: the database URL names no host, so every connection would fail",
        },
        // A key is a secret, so the error names its variable and says what is wrong with it, and
        // never prints it: what the boot writes is this line and nothing else.
        Refused {
            name: "key_not_base64",
            base: Some(settings().replace(SENSITIVE.1, "hunter2")),
            over: None,
            environment: DATABASE,
            error: "CIPHER_KEY_SENSITIVE: not base64 of the standard alphabet, padded",
        },
        Refused {
            name: "key_length",
            base: Some(settings().replace(REGULAR.1, &format!("{}hunter2AA==", "A".repeat(33)))),
            over: None,
            environment: DATABASE,
            error: "CIPHER_KEY_REGULAR: 31 bytes, where a key is 32",
        },
        // Each key is right on its own, and the two are one.
        Refused {
            name: "same_keys",
            base: Some(settings().replace(REGULAR.1, SENSITIVE.1)),
            over: None,
            environment: DATABASE,
            error: "CIPHER_KEY_SENSITIVE, CIPHER_KEY_REGULAR: one key for Sensitive and Regular, \
                    where each class has its own",
        },
        // So is the indexes' key, here from the process environment, as a deployment sets it.
        Refused {
            name: "blind_index_key_not_base64",
            base: Some(settings().replace(&format!("{}={}\n", BLIND_INDEX.0, BLIND_INDEX.1), "")),
            over: None,
            environment: &[("DATABASE_URL", NO_DATABASE), ("BLIND_INDEX_KEY", "hunter2")],
            error: "BLIND_INDEX_KEY: not base64 of the standard alphabet, padded",
        },
        Refused {
            name: "blind_index_key_length",
            base: Some(settings().replace(BLIND_INDEX.1, &format!("{}hunter2", "A".repeat(77)))),
            over: None,
            environment: DATABASE,
            error: "BLIND_INDEX_KEY: 63 bytes, where a key is 64",
        },
        // A key from the process environment, as a deployment sets one, that is the one that git
        // tracks in `.env`, so public.
        Refused {
            name: "tracked_key",
            base: Some(settings().replace(&format!("{}={}\n", SENSITIVE.0, SENSITIVE.1), "")),
            over: None,
            environment: &[
                ("DATABASE_URL", NO_DATABASE),
                ("CIPHER_KEY_SENSITIVE", "XnmfzTlR+QK/vA9cgEemHIUmRaWLYeb8P7EJqUqv0Ps="),
            ],
            error: "CIPHER_KEY_SENSITIVE: the public key that .env tracks, where a deployment sets \
                    its own",
        },
        Refused {
            name: "bad",
            base: Some("GRPC_SOCKET=localhost\n".to_owned()),
            over: None,
            environment: DATABASE,
            error: "GRPC_SOCKET=localhost: invalid socket address syntax",
        },
        Refused {
            name: "not_in_base",
            base: Some(settings()),
            over: Some("GRPC_SOKCET=127.0.0.1:3\n"),
            environment: DATABASE,
            error: ".env.override: GRPC_SOKCET: not in .env",
        },
        Refused {
            name: "read_by_nothing",
            base: Some(format!("{}DB_POOL=10\n", settings())),
            over: None,
            environment: DATABASE,
            error: ".env: DB_POOL: read by nothing",
        },
        Refused {
            name: "set_twice",
            base: Some(settings()),
            over: None,
            environment: &[("REST_SOCKET", "127.0.0.1:3"), ("DATABASE_URL", NO_DATABASE)],
            error: "REST_SOCKET: set in .env and in the process environment",
        },
        Refused {
            name: "unparsed",
            base: Some("GRPC_SOCKET = 127.0.0.1:1\n".to_owned()),
            over: None,
            environment: DATABASE,
            error: ".env:1: a key is A-Z, 0-9 and _, and doesn't start with a digit",
        },
        Refused {
            name: "drain_past_max",
            base: Some(settings().replace("DRAIN_SECONDS=0", "DRAIN_SECONDS=5")),
            over: None,
            environment: DATABASE,
            error: "DRAIN_SECONDS=5: at most 4, so that what is in flight has 16s to finish within \
                    the shutdown's 25s",
        },
        Refused {
            name: "drain_not_seconds",
            base: Some(settings().replace("DRAIN_SECONDS=0", "DRAIN_SECONDS=2s")),
            over: None,
            environment: DATABASE,
            error: "DRAIN_SECONDS=2s: a whole number of seconds",
        },
        Refused {
            name: "migrate_wait_zero",
            base: Some(settings().replace("MIGRATE_WAIT_SECONDS=60", "MIGRATE_WAIT_SECONDS=0")),
            over: None,
            environment: DATABASE,
            error: "MIGRATE_WAIT_SECONDS=0: at least 1, so that the lock can be waited for",
        },
        Refused {
            name: "protocol",
            base: Some(format!("{}OTEL_EXPORTER_OTLP_PROTOCOL=grpc\n", settings())),
            over: None,
            environment: DATABASE,
            error: "OTEL_EXPORTER_OTLP_PROTOCOL=grpc: the exporter speaks only http/protobuf",
        },
        // The text that is refused holds the credential, so the error names the key alone.
        Refused {
            name: "endpoint_credential",
            base: Some(format!(
                "{}OTEL_EXPORTER_OTLP_ENDPOINT=http://user:hunter2@alloy:4318\n",
                settings()
            )),
            over: None,
            environment: DATABASE,
            error: "OTEL_EXPORTER_OTLP_ENDPOINT: a credential goes in OTEL_EXPORTER_OTLP_HEADERS",
        },
        // The exporter would lay it over the headers that were read, unparsed, so it is refused,
        // and by the key alone.
        Refused {
            name: "signal_headers",
            base: Some(settings()),
            over: None,
            environment: &[
                ("DATABASE_URL", NO_DATABASE),
                ("OTEL_EXPORTER_OTLP_METRICS_HEADERS", "authorization=Basic%20hunter2"),
            ],
            error: "OTEL_EXPORTER_OTLP_METRICS_HEADERS: every signal's headers are \
                    OTEL_EXPORTER_OTLP_HEADERS",
        },
        Refused {
            name: "logs_endpoint_unused",
            base: Some(format!(
                "{}OTEL_LOGS_EXPORTER=none\nOTEL_EXPORTER_OTLP_LOGS_ENDPOINT=http://loki/otlp\n",
                settings()
            )),
            over: None,
            environment: DATABASE,
            error: "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT: set, and OTEL_LOGS_EXPORTER=none sends no \
                    logs",
        },
        Refused {
            name: "log_filter",
            base: Some(settings().replace("RUST_LOG=info", "RUST_LOG=info,scaffold=loud")),
            over: None,
            environment: DATABASE,
            error: "RUST_LOG=info,scaffold=loud: error parsing level filter: expected one of \
                    \\\"off\\\", \\\"error\\\", \\\"warn\\\", \\\"info\\\", \\\"debug\\\", \
                    \\\"trace\\\", or a number 0-5",
        },
        // At the most, the file is read, and here it lacks `DATABASE_URL`. One byte more, it
        // isn't.
        Refused {
            name: "at_the_most",
            base: Some(padded(BYTES_MAX)),
            over: None,
            environment: &[],
            error: "DATABASE_URL: not set",
        },
        Refused {
            name: "too_long",
            base: Some(padded(BYTES_MAX + 1)),
            over: None,
            environment: DATABASE,
            error: ".env: over 65535 bytes",
        },
    ]
}

/// Both sockets, at addresses that a refused boot never binds.
fn sockets() -> String {
    "GRPC_SOCKET=127.0.0.1:1\nREST_SOCKET=127.0.0.1:2\n".to_owned()
}

/// The settings past the sockets and the database that a boot needs, as lines of a file.
fn others() -> String {
    [SENSITIVE, REGULAR, BLIND_INDEX, LOG, VERSION, DRAIN, MIGRATE_WAIT]
        .map(|(key, value)| format!("{key}={value}\n"))
        .concat()
}

/// Every setting but the database's, which a refused boot never binds.
fn settings() -> String {
    format!("{}{}", sockets(), others())
}

/// The sockets, then a comment that brings the file to `bytes`.
fn padded(bytes: usize) -> String {
    let sockets = sockets();
    let comment = "x".repeat(bytes - sockets.len() - "#\n".len());
    let text = format!("{sockets}#{comment}\n");
    assert_eq!(text.len(), bytes);
    text
}

/// An override that is there and can't be opened isn't taken for one that isn't there: here a link
/// to itself. The error is the system's, whose number differs by system, so the test opens the link
/// too and expects what it gets.
#[tokio::test]
async fn a_settings_file_that_cant_be_opened_stops_the_boot() {
    let directory = directory("a_settings_file_that_cant_be_opened_stops_the_boot");
    fs::write(directory.join(".env"), sockets()).unwrap();
    let link = directory.join(".env.override");
    std::os::unix::fs::symlink(".env.override", &link).unwrap();
    let opened = fs::File::open(&link).unwrap_err();

    let stderr = refused(&directory, &[("DATABASE_URL", NO_DATABASE)]).await;
    assert_eq!(stderr, format!("Error: \".env.override: {opened}\"\n"));
}

/// What the binary, in `directory` with `environment`, writes to stderr as it fails to boot.
async fn refused(directory: &Path, environment: &[(&str, &str)]) -> String {
    let output = binary(directory, environment).output();
    let output = timeout(WAIT_MAX, output).await.unwrap().unwrap();
    assert!(!output.status.success(), "{}", output.status);
    String::from_utf8(output.stderr).unwrap()
}

/// Two addresses on loopback that nothing holds. The binary binds what it is told and the test has
/// to know it, so free ports and not port 0. Both held at once, so that the two differ, and let go
/// before the binary binds them.
fn free_addresses() -> (SocketAddr, SocketAddr) {
    let free = || TcpListener::bind("127.0.0.1:0").unwrap();
    let (grpc, rest) = (free(), free());
    (grpc.local_addr().unwrap(), rest.local_addr().unwrap())
}

/// An empty directory of the test's own, `name`, for the binary to run in, so that it reads the
/// settings files that the test writes there and not the checkout's. Emptied first, as a run before
/// this one leaves it behind.
fn directory(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    match fs::remove_dir_all(&path) {
        Ok(()) => {},
        Err(error) if error.kind() == io::ErrorKind::NotFound => {},
        Err(error) => panic!("{}: {error}", path.display()),
    }
    fs::create_dir(&path).unwrap();
    path
}

/// The binary, in `directory`, with `environment` as all of its process environment, so that a
/// variable of the shell that runs the tests can't set a key twice.
fn binary(directory: &Path, environment: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scaffold"));
    command.current_dir(directory).env_clear().envs(environment.iter().copied()).kill_on_drop(true);
    command
}

/// A boot under a key other than the one that the database's values are sealed under stops before
/// either server listens, and names the setting, through the telemetry, as it comes after it: here
/// the sensitive class's key, changed after a boot that recorded the first. Not the key itself.
#[tokio::test]
async fn a_key_other_than_the_databases_stops_the_boot() {
    let test_database = database::testing::test_database().await;
    let first =
        booted::Booted::start("a_key_other_than_the_databases_first", test_database.url(), &[]);
    first.await.terminate().await.well();

    let other = [("CIPHER_KEY_SENSITIVE", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")];
    let name = "a_key_other_than_the_databases";
    let ended = booted::Booted::refused(name, test_database.url(), &other).await;

    assert_eq!(ended.stderr, "");
    let said = "CIPHER_KEY_SENSITIVE: not the key that the database's values are sealed under";
    assert!(ended.stdout.contains(said), "{}", ended.stdout);
    assert!(!ended.stdout.contains(other[0].1), "{}", ended.stdout);
}

/// Once the telemetry is set up, an error goes through it and not to stderr, as one that stops the
/// boot before then does: here a socket that another holds, gRPC's and then REST's. The process
/// exits with 1, and the error reaches the collector first.
#[tokio::test]
async fn a_socket_that_cant_be_bound_stops_the_boot_and_is_logged() {
    for variable in ["GRPC_SOCKET", "REST_SOCKET"] {
        let collector = collector::Collector::start().await;
        let endpoint = collector.endpoint();
        let held = TcpListener::bind("127.0.0.1:0").unwrap();
        let held_address = held.local_addr().unwrap();
        let (free, _) = free_addresses();
        let (grpc_address, rest_address) =
            if variable == "GRPC_SOCKET" { (held_address, free) } else { (free, held_address) };
        let directory = directory(&format!("a_socket_that_cant_be_bound_{variable}"));
        let test_database = database::testing::test_database().await;
        let grpc = grpc_address.to_string();
        let rest = rest_address.to_string();
        let environment = [
            ("GRPC_SOCKET", grpc.as_str()),
            ("REST_SOCKET", rest.as_str()),
            ("DATABASE_URL", test_database.url()),
            SENSITIVE,
            REGULAR,
            BLIND_INDEX,
            LOG,
            VERSION,
            DRAIN,
            MIGRATE_WAIT,
            ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()),
        ];

        let output = binary(&directory, &environment).output();
        let output = timeout(WAIT_MAX, output).await.unwrap().unwrap();
        assert_eq!(output.status.code(), Some(1), "{variable}: {}", output.status);
        assert_eq!(String::from_utf8(output.stderr).unwrap(), "", "{variable}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let error = line_of(&stdout, &format!("stopped error={variable}={held_address}: "));
        assert!(error.contains(" ERROR "), "{error}");
        let logs = collector.logs();
        let stopped = logs.iter().filter(|(_, record)| collector::body(record) == "stopped");
        assert_eq!(stopped.count(), 1, "{variable}: {logs:?}");
        drop(held);
    }
}

/// The one line of `text` that holds `part`.
fn line_of<'text>(text: &'text str, part: &str) -> &'text str {
    let lines: Vec<_> = text.lines().filter(|line| line.contains(part)).collect();
    assert_eq!(lines.len(), 1, "{part}: {text}");
    lines[0]
}

/// SIGTERM, as a deployment sends, and the exit that says that it ended well.
async fn terminate(server: &mut Child) {
    let pid = server.id().unwrap().to_string();
    let kill_status = Command::new("kill").args(["-TERM", &pid]).status().await.unwrap();
    assert!(kill_status.success());

    let exit_status = timeout(WAIT_MAX, server.wait()).await.unwrap().unwrap();
    assert!(exit_status.success(), "{exit_status}");
}

/// A channel to the binary's gRPC socket, once it serves, which is some time after it starts. A
/// server that exits first fails the test at once with its exit status, and not with a timeout.
async fn connect(server: &mut Child, grpc_address: SocketAddr) -> Channel {
    let endpoint = Endpoint::from_shared(format!("http://{grpc_address}")).unwrap();
    let connected = timeout(WAIT_MAX, async {
        loop {
            if let Ok(channel) = endpoint.connect().await {
                return channel;
            }
            if let Some(status) = server.try_wait().unwrap() {
                panic!("the server exited before it served, {status}");
            }
            sleep(Duration::from_millis(10)).await;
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
