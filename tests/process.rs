#[path = "process/admin.rs"]
mod admin;
#[path = "process/booted.rs"]
mod booted;
#[path = "process/collector.rs"]
mod collector;
#[path = "process/leader.rs"]
mod leader;
#[path = "process/lnd.rs"]
mod lnd;
#[path = "process/mcp.rs"]
mod mcp;
#[path = "process/postgres.rs"]
mod postgres;
#[path = "process/shutdown.rs"]
mod shutdown;
#[path = "process/telemetry.rs"]
mod telemetry;
#[path = "process/watch.rs"]
mod watch;

#[expect(
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    dead_code,
    reason = "it is generated, and this calls the one method of it that a test needs"
)]
mod proto {
    tonic::include_proto!("serialmint.v1");
}

#[expect(
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    clippy::doc_markdown,
    clippy::struct_field_names,
    clippy::trivially_copy_pass_by_ref,
    dead_code,
    reason = "it is generated, and this calls the methods of it that a test needs"
)]
mod admin_proto {
    tonic::include_proto!("serialmint.admin.v1");
}

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(30);

const NO_DATABASE: &str = "postgres://serialmint@127.0.0.1:1/serialmint";

const BYTES_MAX: usize = 65535;

const LOG: (&str, &str) = ("RUST_LOG", "info");
const VERSION: (&str, &str) = ("SERVICE_VERSION", "test");
const SENSITIVE: (&str, &str) =
    ("CIPHER_KEY_SENSITIVE", "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=");
const REGULAR: (&str, &str) =
    ("CIPHER_KEY_REGULAR", "HxwdHB0bGhkYFxYVFBMSERAPDg0MCwoJCAcGBQQDAgE=");
const TOTP: (&str, &str) = ("CIPHER_KEY_TOTP", "VFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFRUVFQ=");
const ADMIN_LOG: (&str, &str) =
    ("CIPHER_KEY_ADMIN_LOG", "TExMTExMTExMTExMTExMTExMTExMTExMTExMTExMTEw=");
const BLIND_INDEX: (&str, &str) = (
    "BLIND_INDEX_KEY",
    "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+Pw==",
);
const MINT_SEED: (&str, &str) = (
    "MINT_SEED",
    "EBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8wMTIzNDU2Nzg5Ojs8PT4/QEFCQ0RFRkdISUpLTE1OTw==",
);
const LND_ENDPOINT: (&str, &str) = ("LND_ENDPOINT", "https://127.0.0.1:10009");
const LND_TLS_CERT: (&str, &str) = (
    "LND_TLS_CERT",
    "LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tClZFVlRWQT09Ci0tLS0tRU5EIENFUlRJRklDQVRFLS0tLS0K",
);
const LND_MACAROON: (&str, &str) = ("LND_MACAROON", "0102030405060708090a0b0c0d0e0f10");
const ADMIN_SOCKET: (&str, &str) = ("ADMIN_GRPC_SOCKET", "127.0.0.1:0");
const MCP_SOCKET: (&str, &str) = ("MCP_SOCKET", "127.0.0.1:0");
const ADMIN_SLOTS: (&str, &str) = ("ADMIN_HASHER_SLOTS", "1");
const ERROR_FLOOR: (&str, &str) = ("ADMIN_ERROR_FLOOR_MILLIS", "1");
const TRUSTED: (&str, &str) = ("TRUSTED_PROXIES", "none");
const RELYING_PARTY_ID: (&str, &str) = ("WEBAUTHN_RELYING_PARTY_ID", "example.com");
const ORIGIN: (&str, &str) = ("WEBAUTHN_ORIGIN", "https://admin.example.com");
const DRAIN: (&str, &str) = ("DRAIN_SECONDS", "0");
const MIGRATE_WAIT: (&str, &str) = ("MIGRATE_WAIT_SECONDS", "60");

async fn hold(
    database_url: &str,
    lock: database_runtime::lock::Lock,
) -> database_runtime::lock::Held {
    let url: database_runtime::Url = database_url.parse().unwrap();
    let (sessions, _close) = database_runtime::Sessions::new(&url);
    sessions.acquire(lock).await.unwrap()
}

#[tokio::test]
async fn serves_on_each_socket_until_sigterm() {
    let name = "serves_on_each_socket_until_sigterm";
    let mut booted = booted::Booted::start_on_its_own(name, &[]).await;

    let channel = booted.channel().await;
    let pong = proto::serialmint_service_client::SerialmintServiceClient::new(channel.clone())
        .ping(proto::PingRequest {})
        .await
        .unwrap()
        .into_inner();
    assert_eq!(pong.message, "pong");

    let health = tonic_health::pb::health_client::HealthClient::new(channel.clone())
        .check(tonic_health::pb::HealthCheckRequest {
            service: "serialmint.v1.SerialmintService".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(health.status(), tonic_health::pb::health_check_response::ServingStatus::Serving);

    let watch = tonic_health::pb::health_client::HealthClient::new(channel.clone())
        .watch(tonic_health::pb::HealthCheckRequest { service: String::new() })
        .await
        .unwrap_err();
    assert_eq!(watch.code(), tonic::Code::Unimplemented, "{watch:?}");

    let reflection =
        tonic_reflection::pb::v1::server_reflection_client::ServerReflectionClient::new(channel)
            .server_reflection_info(tokio_stream::pending())
            .await
            .unwrap_err();
    assert_eq!(reflection.code(), tonic::Code::Unimplemented, "{reflection:?}");

    let response = booted::rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");

    let admin = booted.admin_channel().await;
    let health = tonic_health::pb::health_client::HealthClient::new(admin.clone())
        .check(tonic_health::pb::HealthCheckRequest {
            service: "serialmint.admin.v1.AdminService".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(health.status(), tonic_health::pb::health_check_response::ServingStatus::Serving);

    let watch = tonic_health::pb::health_client::HealthClient::new(admin.clone())
        .watch(tonic_health::pb::HealthCheckRequest { service: String::new() })
        .await
        .unwrap_err();
    assert_eq!(watch.code(), tonic::Code::Unimplemented, "{watch:?}");

    let reflection =
        tonic_reflection::pb::v1::server_reflection_client::ServerReflectionClient::new(admin)
            .server_reflection_info(tokio_stream::pending())
            .await
            .unwrap_err();
    assert_eq!(reflection.code(), tonic::Code::Unimplemented, "{reflection:?}");

    booted.terminate().await.well();
}

#[tokio::test]
async fn the_running_commit_is_required_for_releases_and_recorded_in_admin_logs() {
    let name = "running_commit";
    let revision = "0123456789abcdef0123456789abcdef01234567";
    let version = ("SERVICE_VERSION", revision);
    let key = "SERIALMINT_COMMIT";
    let path = directory(name);
    std::fs::write(path.join(".env"), settings()).unwrap();
    for environment in [
        vec![version],
        vec![version, (key, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")],
        vec![(key, "")],
        vec![(key, "not-a-commit")],
    ] {
        let error = refused(&path, &environment).await;
        assert!(error.contains("SERIALMINT_COMMIT:"), "{error}");
    }

    let database = database::testing::test_database().await;
    let mut booted = booted::Booted::start(name, database.url(), &[version, (key, revision)]).await;
    let mut admin =
        admin_proto::admin_service_client::AdminServiceClient::new(booted.admin_channel().await);
    let error = admin.who_am_i(admin_proto::WhoAmIRequest {}).await.err().unwrap();
    assert_eq!(error.code(), tonic::Code::Unauthenticated);
    let request = admin_proto::ListAdminsRequest {
        after: None,
        active_only: None,
        redact_personal_data: None,
    };
    let error = admin.list_admins(request).await.err().unwrap();
    assert_eq!(error.code(), tonic::Code::Unauthenticated);
    let (client, connection) =
        tokio_postgres::connect(database.url(), tokio_postgres::NoTls).await.unwrap();
    let connection = tokio::spawn(connection);
    let query = "SELECT method::text, commit::text FROM admin_logs ORDER BY id LIMIT 3";
    let rows = client.query(query, &[]).await.unwrap();
    let [session, permissioned] = rows.as_slice() else { panic!("expected two admin logs") };
    let service = "/serialmint.admin.v1.AdminService";
    assert_eq!(session.get::<_, &str>(0), format!("{service}/WhoAmI"));
    assert_eq!(permissioned.get::<_, &str>(0), format!("{service}/ListAdmins"));
    assert_eq!(session.get::<_, &str>(1), revision);
    assert_eq!(permissioned.get::<_, &str>(1), revision);
    drop(client);
    connection.await.unwrap().unwrap();
    booted.terminate().await.well();
}

#[tokio::test]
async fn reads_the_settings_files_in_its_working_directory() {
    let directory = directory("reads_the_settings_files_in_its_working_directory");
    let mock_lnd = lnd::MockLnd::start(LND_MACAROON.1).await;
    let base = format!(
        "GRPC_SOCKET=127.0.0.1:1\nREST_SOCKET=127.0.0.1:2\nADMIN_GRPC_SOCKET=127.0.0.1:0\n\
         ADMIN_HASHER_SLOTS=1\nADMIN_ERROR_FLOOR_MILLIS=1\nTRUSTED_PROXIES=none\n\
         WEBAUTHN_RELYING_PARTY_ID=example.com\n\
         WEBAUTHN_ORIGIN=https://admin.example.com\n{}",
        others()
    );
    let test_database = database::testing::test_database().await;
    std::fs::write(directory.join(".env"), base).unwrap();
    std::fs::write(
        directory.join(".env.override"),
        format!(
            "GRPC_SOCKET=127.0.0.1:3\nREST_SOCKET=127.0.0.1:0\nDATABASE_URL={}\n\
             LND_ENDPOINT={}\nLND_TLS_CERT={}\n\
             MINT_NAME=\"Alice's Mint\"\nMINT_MOTD=\"Don't reuse tokens\"\n",
            test_database.url(),
            mock_lnd.endpoint(),
            mock_lnd.tls_cert_base64()
        ),
    )
    .unwrap();

    let command = binary(&directory, &[("GRPC_SOCKET", "127.0.0.1:0")]);
    let booted = booted::Booted::spawn(command, Some(mock_lnd)).await;
    assert!(![1, 3].contains(&booted.grpc_address.port()), "{}", booted.grpc_address);
    assert_ne!(booted.rest_address.port(), 2);

    let response = booted::rest(booted.rest_address, "GET", "/healthz", &[], "").await;
    assert!(response.starts_with("HTTP/1.1 204 No Content\r\n"), "{response}");
    let response = booted::rest(booted.rest_address, "GET", "/v1/info", &[], "").await;
    assert!(response.contains(r#""name":"Alice's Mint""#), "{response}");
    assert!(response.contains(r#""motd":"Don't reuse tokens""#), "{response}");

    booted.terminate().await.well();
}

struct Refused {
    name: &'static str,
    base: Option<String>,
    over: Option<&'static str>,
    environment: &'static [(&'static str, &'static str)],
    error: &'static str,
}

const DATABASE: &[(&str, &str)] = &[("DATABASE_URL", NO_DATABASE)];

#[tokio::test]
async fn a_wrong_setting_stops_the_boot_and_is_named() {
    let refusals: [Refused; 27] = [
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
            environment: &[("DATABASE_URL", "dbname=serialmint")],
            error: "DATABASE_URL: the database URL names no host, so every connection would fail",
        },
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
        Refused {
            name: "same_keys",
            base: Some(settings().replace(REGULAR.1, SENSITIVE.1)),
            over: None,
            environment: DATABASE,
            error: "CIPHER_KEY_SENSITIVE, CIPHER_KEY_REGULAR: one key for Sensitive and Regular, \
                        where each class has its own",
        },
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
        Refused {
            name: "tracked_key",
            base: Some(settings().replace(&format!("{}={}\n", SENSITIVE.0, SENSITIVE.1), "")),
            over: None,
            environment: &[
                ("DATABASE_URL", NO_DATABASE),
                ("CIPHER_KEY_SENSITIVE", "XnmfzTlR+QK/vA9cgEemHIUmRaWLYeb8P7EJqUqv0Ps="),
            ],
            error: "CIPHER_KEY_SENSITIVE: uses a tracked development key from .env, which is \
                    blocked by default: set your own in .env.override or the process environment, \
                    or set ALLOW_TRACKED_DEV_KEYS=true for isolated local development",
        },
        Refused {
            name: "bad",
            base: Some(settings().replace("GRPC_SOCKET=127.0.0.1:1\n", "GRPC_SOCKET=localhost\n")),
            over: None,
            environment: DATABASE,
            error: "GRPC_SOCKET=localhost: invalid socket address syntax",
        },
        Refused {
            name: "mcp_bad",
            base: Some(settings()),
            over: Some("MCP_SOCKET=localhost\n"),
            environment: DATABASE,
            error: "MCP_SOCKET: invalid socket address syntax",
        },
        Refused {
            name: "mcp_empty",
            base: Some(settings()),
            over: None,
            environment: &[("DATABASE_URL", NO_DATABASE), ("MCP_SOCKET", "")],
            error: "MCP_SOCKET: empty",
        },
        Refused {
            name: "not_in_base",
            base: Some(settings()),
            over: Some("GRPC_SOKCET=127.0.0.1:3\n"),
            environment: DATABASE,
            error: ".env.override: GRPC_SOKCET: unknown or misspelled setting",
        },
        Refused {
            name: "read_by_nothing",
            base: Some(format!("{}DB_POOL=10\n", settings())),
            over: None,
            environment: DATABASE,
            error: ".env: DB_POOL: unknown or misspelled setting",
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
            name: "error_floor_past_max",
            base: Some(
                settings()
                    .replace("ADMIN_ERROR_FLOOR_MILLIS=1\n", "ADMIN_ERROR_FLOOR_MILLIS=5001\n"),
            ),
            over: None,
            environment: DATABASE,
            error: "ADMIN_ERROR_FLOOR_MILLIS=5001: at most 5000, so that a held error \
                    finishes within a shutdown",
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
            name: "trusted_proxies_host_bits",
            base: Some(settings().replace("TRUSTED_PROXIES=none", "TRUSTED_PROXIES=10.0.0.1/8")),
            over: None,
            environment: DATABASE,
            error: "TRUSTED_PROXIES=10.0.0.1/8: 10.0.0.1/8 sets bits past its prefix: name its \
                        first address",
        },
        Refused {
            name: "protocol",
            base: Some(format!("{}OTEL_EXPORTER_OTLP_PROTOCOL=grpc\n", settings())),
            over: None,
            environment: DATABASE,
            error: "OTEL_EXPORTER_OTLP_PROTOCOL=grpc: the exporter speaks only http/protobuf",
        },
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
            base: Some(settings().replace("RUST_LOG=info", "RUST_LOG=info,serialmint=loud")),
            over: None,
            environment: DATABASE,
            error: "RUST_LOG=info,serialmint=loud: error parsing level filter: expected one of \
                        \"off\", \"error\", \"warn\", \"info\", \"debug\", \
                        \"trace\", or a number 0-5",
        },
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
    ];
    for Refused { name, base, over, environment, error } in refusals {
        let directory = directory(&format!("a_wrong_setting_stops_the_boot_and_is_named_{name}"));
        if let Some(base) = base {
            std::fs::write(directory.join(".env"), base).unwrap();
        }
        if let Some(over) = over {
            std::fs::write(directory.join(".env.override"), over).unwrap();
        }

        let stderr = refused(&directory, environment).await;
        assert_eq!(stderr, format!("{error}\n"), "{name}");
    }
}

fn sockets() -> String {
    "GRPC_SOCKET=127.0.0.1:1\nREST_SOCKET=127.0.0.1:2\nADMIN_GRPC_SOCKET=127.0.0.1:3\n\
     ADMIN_HASHER_SLOTS=1\nADMIN_ERROR_FLOOR_MILLIS=1\nTRUSTED_PROXIES=none\n\
     WEBAUTHN_RELYING_PARTY_ID=example.com\nWEBAUTHN_ORIGIN=https://admin.example.com\n"
        .to_owned()
}

fn others() -> String {
    [
        SENSITIVE,
        REGULAR,
        TOTP,
        ADMIN_LOG,
        BLIND_INDEX,
        MINT_SEED,
        LND_ENDPOINT,
        LND_TLS_CERT,
        LND_MACAROON,
        LOG,
        VERSION,
        DRAIN,
        MIGRATE_WAIT,
    ]
    .map(|(key, value)| format!("{key}={value}\n"))
    .concat()
}

fn settings() -> String {
    format!("{}{}", sockets(), others())
}

fn padded(bytes: usize) -> String {
    let all = settings();
    let comment = "x".repeat(bytes - all.len() - "#\n".len());
    let text = format!("{all}#{comment}\n");
    assert_eq!(text.len(), bytes);
    text
}

#[tokio::test]
async fn a_settings_file_that_cant_be_opened_stops_the_boot() {
    let directory = directory("a_settings_file_that_cant_be_opened_stops_the_boot");
    std::fs::write(directory.join(".env"), sockets()).unwrap();
    let link = directory.join(".env.override");
    std::os::unix::fs::symlink(".env.override", &link).unwrap();
    let opened = std::fs::File::open(&link).unwrap_err();

    let stderr = refused(&directory, &[("DATABASE_URL", NO_DATABASE)]).await;
    assert_eq!(stderr, format!(".env.override: {opened}\n"));
}

#[tokio::test]
async fn every_command_names_every_wrong_line_of_both_settings_files() {
    let directory = directory("every_command_names_every_wrong_line_of_both_settings_files");
    std::fs::write(directory.join(".env"), "RUST_LOG=info # hunter2\n").unwrap();
    std::fs::write(
        directory.join(".env.override"),
        "MINT_NAME='Alice's Mint'\nMINT_URLS=\"https://mint.example.com\"\n\
         MINT_MOTD=\"$hunter2\"\n",
    )
    .unwrap();
    let errors = [
        ".env:1: RUST_LOG: a value with whitespace, \", #, $ or \\ goes in '...', and one with a ' \
         in \"...\"",
        ".env.override:1: MINT_NAME: a value that starts with ' ends its line with ' and holds no \
         other ', so one with a ' goes in \"...\"",
        ".env.override:3: MINT_MOTD: an unescaped $: in \"...\", write \" as \\\", \\ as \\\\, \
         $ as \\$ and a line break as \\n",
    ];

    let commands: [&[&str]; 6] = [
        &[],
        &["admin", "create"],
        &["admin", "deactivate"],
        &["admin", "remove-passkeys"],
        &["admin", "sync-permissions"],
        &["admin", "whoami"],
    ];
    for arguments in commands {
        let output = binary(&directory, &[]).args(arguments).output();
        let output = tokio::time::timeout(WAIT_MAX, output).await.unwrap().unwrap();
        assert_eq!(output.status.code(), Some(1), "{arguments:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr, format!("{}\n", errors.join("\n")), "{arguments:?}");
    }

    let output = binary(&directory, &[]).arg("doctor").output();
    let output = tokio::time::timeout(WAIT_MAX, output).await.unwrap().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        stdout.lines().next().unwrap(),
        format!("[FAIL] environment: {}", errors.join("; "))
    );
    assert!(!stdout.contains("hunter2"), "{stdout}");
}

#[tokio::test]
async fn multiple_wrong_settings_are_printed_on_separate_lines() {
    let directory = directory("multiple_wrong_settings_are_printed_on_separate_lines");
    let bad = settings()
        .replace("GRPC_SOCKET=127.0.0.1:1\n", "GRPC_SOCKET=localhost\n")
        .replace("REST_SOCKET=127.0.0.1:2\n", "REST_SOCKET=localhost\n");
    std::fs::write(directory.join(".env"), bad).unwrap();

    let stderr = refused(&directory, &[("DATABASE_URL", NO_DATABASE)]).await;
    assert_eq!(
        stderr,
        "GRPC_SOCKET=localhost: invalid socket address syntax\n\
         REST_SOCKET=localhost: invalid socket address syntax\n"
    );
}

#[tokio::test]
async fn plain_errors_escape_terminal_controls() {
    let directory = directory("plain_errors_escape_terminal_controls");
    let output = binary(&directory, &[])
        .args(["admin", "--endpoint", "bad\x1b[0m\r\u{202e}", "whoami"])
        .output()
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    assert_eq!(
        output.stderr,
        b"admin whoami: --endpoint bad\\u{1b}[0m\\r\\u{202e}: \
          expected http:// or https:// URI or host:port: invalid uri character\n\
          run 'serialmint admin whoami --help' for usage\n"
    );
}

#[tokio::test]
async fn rejected_admin_endpoint_does_not_print_credentials() {
    let directory = directory("rejected_admin_endpoint_does_not_print_credentials");
    let output = binary(&directory, &[])
        .args(["admin", "whoami", "--endpoint", "user:secret@localhost:50052"])
        .output()
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    assert_eq!(
        output.stderr,
        b"admin whoami: --endpoint: expected host:port without userinfo\n\
          run 'serialmint admin whoami --help' for usage\n"
    );
    for endpoint in [
        "https://user:secret@localhost",
        "https://localhost/?token=secret",
        "https://localhost/secret",
        "https://localhost#secret",
    ] {
        let output = binary(&directory, &[])
            .args(["admin", "whoami", "--endpoint", endpoint])
            .output()
            .await
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stdout, b"");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.starts_with("admin whoami: --endpoint:"), "{error}");
        assert!(!error.contains("secret"));
    }
}

async fn refused(directory: &std::path::Path, environment: &[(&str, &str)]) -> String {
    let output = binary(directory, environment).output();
    let output = tokio::time::timeout(WAIT_MAX, output).await.unwrap().unwrap();
    assert!(!output.status.success(), "{}", output.status);
    String::from_utf8(output.stderr).unwrap()
}

fn directory(name: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    match std::fs::remove_dir_all(&path) {
        Ok(()) => {},
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
        Err(error) => panic!("{}: {error}", path.display()),
    }
    std::fs::create_dir(&path).unwrap();
    path
}

fn binary(directory: &std::path::Path, environment: &[(&str, &str)]) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_serialmint"));
    command.current_dir(directory).env_clear().envs(environment.iter().copied()).kill_on_drop(true);
    command
}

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
    let said =
        "CIPHER_KEY_SENSITIVE: does not match the encryption key used to initialize this database";
    assert!(ended.stdout.contains(said), "{}", ended.stdout);
    assert!(ended.stdout.contains("docs/runbooks/disaster-recovery.md"), "{}", ended.stdout);
    assert!(!ended.stdout.contains(other[0].1), "{}", ended.stdout);
}

#[tokio::test]
async fn a_mint_seed_other_than_the_databases_stops_the_boot() {
    let test_database = database::testing::test_database().await;
    let first = booted::Booted::start(
        "a_mint_seed_other_than_the_databases_first",
        test_database.url(),
        &[],
    );
    first.await.terminate().await.well();

    let other = [(
        "MINT_SEED",
        "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQ==",
    )];
    let name = "a_mint_seed_other_than_the_databases";
    let ended = booted::Booted::refused(name, test_database.url(), &other).await;

    assert_eq!(ended.stderr, "");
    let said = "MINT_SEED: keyset (sat, index 0) in database has id ";
    assert!(ended.stdout.contains(said), "{}", ended.stdout);
    assert!(!ended.stdout.contains(other[0].1), "{}", ended.stdout);

    let lnd = lnd::MockLnd::start(LND_MACAROON.1).await;
    let capped = [("MINT_LIABILITIES_MAX", "1000000")];
    for (overrides, expected) in [(&other[..], "fail"), (&capped[..], "pass")] {
        let output = tokio::time::timeout(
            WAIT_MAX,
            booted::command("doctor_mint_seed", test_database.url(), Some(&lnd), overrides)
                .args(["doctor", "--json"])
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let report: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(report["status"], expected, "{text}");
        assert_eq!(output.status.success(), expected == "pass");
        if expected == "fail" {
            assert!(text.contains(said), "{text}");
        }
        assert!(!text.contains(other[0].1));
    }
}

#[tokio::test]
async fn an_undersized_database_stops_the_boot_before_migrating() {
    let test_database = database::testing::empty_test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(
            "DO $$ BEGIN
               EXECUTE format('ALTER DATABASE %I CONNECTION LIMIT 10', current_database());
             END $$",
        )
        .await
        .unwrap();

    let name = "an_undersized_database_stops_the_boot_before_migrating";
    let ended = booted::Booted::refused(name, test_database.url(), &[]).await;

    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("the database allows 10 connections"), "{}", ended.stdout);
    assert!(!ended.stdout.contains(" migrated "), "{}", ended.stdout);
    let migrations: Option<String> = client
        .query_one("SELECT to_regclass('__diesel_schema_migrations')::text", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(migrations, None);
}

#[tokio::test]
async fn a_socket_that_cant_be_bound_stops_the_boot_and_is_logged() {
    for variable in ["GRPC_SOCKET", "REST_SOCKET", "ADMIN_GRPC_SOCKET", "MCP_SOCKET"] {
        let collector = collector::Collector::start().await;
        let endpoint = collector.endpoint();
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let held_address = held.local_addr().unwrap().to_string();
        let address = |of: &str| if of == variable { &held_address } else { "127.0.0.1:0" };
        let directory = directory(&format!("a_socket_that_cant_be_bound_{variable}"));
        let test_database = database::testing::test_database().await;
        let mock_lnd = lnd::MockLnd::start(LND_MACAROON.1).await;
        let (grpc, rest, admin) =
            (address("GRPC_SOCKET"), address("REST_SOCKET"), address("ADMIN_GRPC_SOCKET"));
        let environment = [
            ("GRPC_SOCKET", grpc),
            ("REST_SOCKET", rest),
            ("ADMIN_GRPC_SOCKET", admin),
            ("MCP_SOCKET", address("MCP_SOCKET")),
            ADMIN_SLOTS,
            ERROR_FLOOR,
            TRUSTED,
            RELYING_PARTY_ID,
            ORIGIN,
            ("DATABASE_URL", test_database.url()),
            SENSITIVE,
            REGULAR,
            TOTP,
            ADMIN_LOG,
            BLIND_INDEX,
            MINT_SEED,
            ("LND_ENDPOINT", mock_lnd.endpoint()),
            ("LND_TLS_CERT", mock_lnd.tls_cert_base64()),
            LND_MACAROON,
            LOG,
            VERSION,
            DRAIN,
            MIGRATE_WAIT,
            ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.as_str()),
        ];

        let output = binary(&directory, &environment).output();
        let output = tokio::time::timeout(WAIT_MAX, output).await.unwrap().unwrap();
        assert_eq!(output.status.code(), Some(1), "{variable}: {}", output.status);
        assert_eq!(String::from_utf8(output.stderr).unwrap(), "", "{variable}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let error = line_of(&stdout, &format!("stopped error={variable}={held_address}: "));
        assert!(error.contains(" ERROR "), "{error}");
        assert!(!stdout.contains("no time left to flush the telemetry"), "{variable}: {stdout}");
        let logs = collector.logs();
        let stopped = logs.iter().filter(|(_, record)| collector::body(record) == "stopped");
        assert_eq!(stopped.count(), 1, "{variable}: {logs:?}");
        drop(held);
    }
}

#[tokio::test]
async fn help_and_version_succeed_without_any_environment_variables() {
    let directory = directory("help_and_version_succeed_without_env");
    for arguments in [
        &["-h"][..],
        &["--help"],
        &["doctor", "-h"],
        &["doctor", "--help"],
        &["admin", "--help"],
        &["admin", "create", "--help"],
        &["admin", "deactivate", "--help"],
        &["admin", "remove-passkeys", "--help"],
        &["admin", "sync-permissions", "--help"],
        &["admin", "list", "--help"],
        &["admin", "logs", "list", "--endpoint", "mint.internal:50052", "-h"],
        &["admin", "sign-in", "--session-file", "session.token", "--help"],
        &["admin", "create", "--solo", "--help"],
    ] {
        let output = binary(&directory, &[]).args(arguments).output().await.unwrap();
        assert!(output.status.success(), "{arguments:?}: {}", output.status);
        assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("Usage:"), "{arguments:?}: {stdout}");
    }
    for flag in ["-V", "--version"] {
        let output = binary(&directory, &[]).arg(flag).output().await.unwrap();
        assert!(output.status.success(), "{flag}: {}", output.status);
        assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(stdout, format!("serialmint {}\n", env!("CARGO_PKG_VERSION")));
    }
}

#[tokio::test]
async fn admin_permissions_methods_succeeds_without_any_environment_variables() {
    let directory = directory("admin_permissions_methods_without_env");
    let output =
        binary(&directory, &[]).args(["admin", "permissions", "methods"]).output().await.unwrap();
    assert!(output.status.success(), "{}", output.status);
    assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let mut expected = String::new();
    for method in database::queries::admin_user_permissions::PermissionMethod::ALL {
        expected.push_str(method.name());
        expected.push('\n');
    }
    assert_eq!(stdout, expected);
}

#[tokio::test]
async fn lnd_probe_fails_before_binding_sockets_when_unreachable_untrusted_or_unauthorized() {
    let test_database = database::testing::test_database().await;

    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let unreachable_endpoint = format!("https://{}", closed.local_addr().unwrap());
    drop(closed);
    let ended = booted::Booted::refused(
        "lnd_probe_unreachable",
        test_database.url(),
        &[("LND_ENDPOINT", &unreachable_endpoint), LND_TLS_CERT],
    )
    .await;
    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("stopped error=LND: "), "{}", ended.stdout);

    let mock_lnd = lnd::MockLnd::start(LND_MACAROON.1).await;
    let untrusted = lnd::MockLnd::untrusted_cert_base64();
    let ended = booted::Booted::refused(
        "lnd_probe_untrusted",
        test_database.url(),
        &[("LND_ENDPOINT", mock_lnd.endpoint()), ("LND_TLS_CERT", &untrusted)],
    )
    .await;
    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("stopped error=LND: "), "{}", ended.stdout);

    let ended = booted::Booted::refused(
        "lnd_probe_bad_macaroon",
        test_database.url(),
        &[
            ("LND_ENDPOINT", mock_lnd.endpoint()),
            ("LND_TLS_CERT", mock_lnd.tls_cert_base64()),
            ("LND_MACAROON", "ffffffffffffffffffffffffffffffff"),
        ],
    )
    .await;
    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("stopped error=LND: "), "{}", ended.stdout);
}

#[tokio::test]
async fn single_node_starts_with_forty_usable_connections_and_rejects_fewer() {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(
            "DO $$ BEGIN
               EXECUTE format('ALTER DATABASE %I CONNECTION LIMIT 40', current_database());
             END $$",
        )
        .await
        .unwrap();
    let minimal = [
        ("PODS_MAX", "1"),
        ("DB_POOL_PUBLIC_MAX", "1"),
        ("DB_POOL_ADMIN_MAX", "1"),
        ("DB_POOL_OUTBOX_MAX", "24"),
        ("DB_POOL_CRONS_MAX", "10"),
    ];
    let started = booted::Booted::start("single_node_40_ok", test_database.url(), &minimal).await;
    started.terminate().await.well();

    client
        .batch_execute(
            "DO $$ BEGIN
               EXECUTE format('ALTER DATABASE %I CONNECTION LIMIT 38', current_database());
             END $$",
        )
        .await
        .unwrap();
    let ended =
        booted::Booted::refused("single_node_38_refused", test_database.url(), &minimal).await;
    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("the database allows 38 connections"), "{}", ended.stdout);
}

#[tokio::test]
async fn binds_lnd_identity_pubkey_and_refuses_mismatched_node_before_subscribing() {
    let test_database = database::testing::test_database().await;
    let first_pubkey = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
    let other_pubkey = "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5";

    let first_lnd = lnd::MockLnd::start_with_pubkey(LND_MACAROON.1, first_pubkey).await;
    let first_env =
        [("LND_ENDPOINT", first_lnd.endpoint()), ("LND_TLS_CERT", first_lnd.tls_cert_base64())];
    let first_boot = booted::Booted::start("lnd_bind_first", test_database.url(), &first_env).await;
    first_boot.terminate().await.well();

    let second_boot =
        booted::Booted::start("lnd_bind_second", test_database.url(), &first_env).await;
    second_boot.terminate().await.well();

    let other_lnd = lnd::MockLnd::start_with_pubkey(LND_MACAROON.1, other_pubkey).await;
    let doctor = tokio::time::timeout(
        WAIT_MAX,
        booted::command("doctor_lnd_mismatch", test_database.url(), Some(&other_lnd), &[])
            .args(["doctor", "--json"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(doctor.status.code(), Some(1), "{report}");
    assert_eq!(report["ok"], false);
    let probe = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"] == "lnd_probe")
        .unwrap();
    assert_eq!(probe["status"], "fail");
    let detail = probe["detail"].as_str().unwrap();
    assert!(detail.contains(first_pubkey), "{detail}");
    assert!(detail.contains(other_pubkey), "{detail}");

    let other_env =
        [("LND_ENDPOINT", other_lnd.endpoint()), ("LND_TLS_CERT", other_lnd.tls_cert_base64())];
    let refused =
        booted::Booted::refused("lnd_bind_mismatch", test_database.url(), &other_env).await;
    assert_eq!(refused.stderr, "");
    assert!(refused.stdout.contains(first_pubkey), "{}", refused.stdout);
    assert!(refused.stdout.contains(other_pubkey), "{}", refused.stdout);
    assert!(refused.stdout.contains("docs/runbooks/disaster-recovery.md"), "{}", refused.stdout);
    assert_eq!(other_lnd.subscribe_calls(), 0);
}

#[tokio::test]
async fn doctor_passes_healthy_stack_and_is_read_only_without_leaking_secrets() {
    let test_database = database::testing::test_database().await;
    let mock_lnd = lnd::MockLnd::start(LND_MACAROON.1).await;
    let doctor = || {
        booted::command("doctor_passes_healthy_stack", test_database.url(), Some(&mock_lnd), &[])
    };

    let output =
        tokio::time::timeout(WAIT_MAX, doctor().arg("doctor").output()).await.unwrap().unwrap();
    assert!(output.status.success(), "{}", output.status);
    assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("environment"), "{stdout}");
    assert!(stdout.contains("encryption_keys"), "{stdout}");
    assert!(stdout.contains("lnd_probe"), "{stdout}");
    for secret in
        [SENSITIVE.1, REGULAR.1, TOTP.1, ADMIN_LOG.1, BLIND_INDEX.1, MINT_SEED.1, LND_MACAROON.1]
    {
        assert!(!stdout.contains(secret), "doctor leaked secret in text output: {stdout}");
    }

    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let rows = client
        .query_one(
            "SELECT (SELECT count(*) FROM key_checks), (SELECT count(*) FROM keysets),
                    (SELECT count(*) FROM lightning_node)",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(rows.get::<_, i64>(0), 0, "doctor must not write to key_checks");
    assert_eq!(rows.get::<_, i64>(1), 0, "doctor must not create a keyset");
    assert_eq!(rows.get::<_, i64>(2), 0, "doctor must not bind an LND node");

    let json_output = tokio::time::timeout(WAIT_MAX, doctor().args(["doctor", "--json"]).output())
        .await
        .unwrap()
        .unwrap();
    assert!(json_output.status.success(), "{}", json_output.status);
    assert_eq!(String::from_utf8(json_output.stderr).unwrap(), "");
    let json_stdout = String::from_utf8(json_output.stdout).unwrap();
    let report: serde_json::Value = serde_json::from_str(&json_stdout).unwrap();
    assert_eq!(report["ok"], serde_json::Value::Bool(true), "{json_stdout}");
    assert_eq!(report["status"], "warn");
    let checks = report["checks"].as_array().unwrap();
    let names: Vec<_> = checks.iter().map(|check| check["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "environment",
            "cron_and_outbox",
            "postgres_tls",
            "postgres_capacity",
            "migrations",
            "encryption_keys",
            "operational_controls",
            "lnd_tls_certificate",
            "lnd_probe",
        ]
    );
    assert_eq!(checks[2]["status"], "pass");
    assert_eq!(checks[5]["status"], "warn");
    assert_eq!(checks[6]["status"], "pass");
    assert_eq!(checks[8]["status"], "warn");
    assert!(checks[8]["detail"].as_str().unwrap().contains("unbound"));
    for secret in
        [SENSITIVE.1, REGULAR.1, TOTP.1, ADMIN_LOG.1, BLIND_INDEX.1, MINT_SEED.1, LND_MACAROON.1]
    {
        assert!(!json_stdout.contains(secret), "doctor leaked secret in JSON: {json_stdout}");
    }
}

#[tokio::test]
async fn doctor_reports_the_live_tls_state_of_sslmode_prefer_and_exits_0() {
    let test_database = database::testing::test_database().await;
    let lnd = lnd::MockLnd::start(LND_MACAROON.1).await;
    let ca = postgres::RemotePostgres::ca_base64();
    for (name, tls, negotiated) in [
        (
            "doctor_prefer_encrypted",
            postgres::Tls::Offered,
            "sslmode=prefer on a remote host negotiated TLS; ",
        ),
        (
            "doctor_prefer_plaintext",
            postgres::Tls::Declined,
            "sslmode=prefer on a remote host fell back to plaintext; ",
        ),
    ] {
        let remote = postgres::RemotePostgres::start(test_database.url(), tls).await;
        let url = remote.url("prefer");
        let doctor = async |format: &[&str]| {
            let mut command =
                booted::command(name, &url, Some(&lnd), &[("DATABASE_TLS_CERT", ca.as_str())]);
            let output = command.arg("doctor").args(format).output();
            let output = tokio::time::timeout(WAIT_MAX, output).await.unwrap().unwrap();
            let stdout = String::from_utf8(output.stdout).unwrap();
            assert_eq!(output.status.code(), Some(0), "{stdout}");
            stdout
        };

        let text = doctor(&[]).await;
        let line = line_of(&text, "postgres_tls");
        assert!(line.starts_with(&format!("[WARN] postgres_tls: {negotiated}")), "{line}");

        let report: serde_json::Value = serde_json::from_str(&doctor(&["--json"]).await).unwrap();
        assert_eq!(report["ok"], true, "{report}");
        let checks = report["checks"].as_array().unwrap();
        let check = checks.iter().find(|check| check["name"] == "postgres_tls").unwrap();
        assert_eq!(check["status"], "warn");
        assert!(check["detail"].as_str().unwrap().starts_with(negotiated), "{check}");
    }
}

#[tokio::test]
async fn doctor_does_not_ask_for_tls_on_a_server_whose_certificate_is_untrusted() {
    let test_database = database::testing::test_database().await;
    let tls = postgres::Tls::Offered;
    let remote = postgres::RemotePostgres::start(test_database.url(), tls).await;
    let mut command = booted::command("doctor_untrusted_tls", &remote.url("prefer"), None, &[]);
    let output = tokio::time::timeout(WAIT_MAX, command.arg("doctor").output()).await;
    let output = output.unwrap().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    let line = line_of(&stdout, "postgres_tls");
    assert!(line.starts_with("[WARN] postgres_tls: "), "{line}");
    assert!(line.contains("live TLS state unknown: "), "{line}");
    assert!(line.contains("invalid peer certificate: UnknownIssuer"), "{line}");
    assert!(line.ends_with("; set sslmode=require once a connection negotiates TLS"), "{line}");
}

#[tokio::test]
async fn serve_warns_once_at_boot_only_of_a_remote_database_that_allows_plaintext() {
    let boots = [
        ("remote_prefer", "0.0.0.0:1", "?sslmode=prefer", Some("sslmode=prefer")),
        ("remote_disable", "0.0.0.0:1", "?sslmode=disable", Some("sslmode=disable")),
        ("remote_require", "0.0.0.0:1", "?sslmode=require", None),
        ("loopback_prefer", "127.0.0.1:1", "?sslmode=prefer", None),
        ("loopback_disable", "127.0.0.1:1", "?sslmode=disable", None),
        ("unix", "%2Fnonexistent", "", None),
    ]
    .map(async |(name, host, options, warned)| {
        let name = format!("serve_tls_posture_{name}");
        let url = format!("postgres://serialmint@{host}/serialmint{options}");
        let ended = booted::Booted::refused(&name, &url, &[]).await;
        let warnings: Vec<_> =
            ended.stdout.lines().filter(|line| line.contains("DATABASE_URL has")).collect();
        assert_eq!(warnings.len(), usize::from(warned.is_some()), "{name}: {}", ended.stdout);
        for (warning, sslmode) in warnings.into_iter().zip(warned) {
            assert!(warning.contains("WARN"), "{warning}");
            assert!(warning.contains(sslmode), "{warning}");
        }
    });
    futures_util::future::join_all(boots).await;
}

#[tokio::test]
async fn doctor_redacts_invalid_credentials_and_reports_all_skipped_checks() {
    let dir = directory("doctor_invalid_credentials");
    let environment = [
        ("DATABASE_URL", "postgres://user:database-secret@localhost:bad/db"),
        ("LND_TLS_CERT", "misplaced-private-key"),
        ("LND_MACAROON", "invalid-macaroon"),
        ("ALLOW_TRACKED_DEV_KEYS", "yes"),
    ];
    let output = tokio::time::timeout(
        WAIT_MAX,
        binary(&dir, &environment).args(["doctor", "--json"]).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stderr, b"");
    let text = String::from_utf8(output.stdout).unwrap();
    for secret in ["database-secret", "misplaced-private-key", "invalid-macaroon"] {
        assert!(!text.contains(secret));
    }
    let report: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(report["ok"], false);
    assert_eq!(report["status"], "fail");
    let checks = report["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 9);
    for (name, _) in environment {
        assert!(checks[0]["detail"].as_str().unwrap().contains(name), "{text}");
    }
    for check in &checks[1..] {
        assert_eq!(check["status"], "skip");
        assert!(check["detail"].as_str().unwrap().contains("missing or invalid"), "{text}");
    }
}

#[tokio::test]
async fn doctor_and_serve_reject_tracked_dev_keys_across_sources_unless_opted_in() {
    let tracked_sensitive = "XnmfzTlR+QK/vA9cgEemHIUmRaWLYeb8P7EJqUqv0Ps=";
    let test_database = database::testing::test_database().await;
    let mock_lnd = lnd::MockLnd::start(LND_MACAROON.1).await;

    let base_without_sensitive = |sensitive_value: &str| {
        format!(
            "{}DATABASE_URL={}\n",
            settings()
                .replace(SENSITIVE.1, sensitive_value)
                .replace(LND_ENDPOINT.1, mock_lnd.endpoint())
                .replace(LND_TLS_CERT.1, mock_lnd.tls_cert_base64()),
            test_database.url(),
        )
    };

    for source in ["dot_env", "dot_env_override", "process_env"] {
        let dir = directory(&format!("tracked_dev_key_{source}"));
        let extra_env: Vec<(&str, &str)> = match source {
            "dot_env" => {
                std::fs::write(dir.join(".env"), base_without_sensitive(tracked_sensitive))
                    .unwrap();
                Vec::new()
            },
            "dot_env_override" => {
                std::fs::write(dir.join(".env"), base_without_sensitive(SENSITIVE.1)).unwrap();
                std::fs::write(
                    dir.join(".env.override"),
                    format!("CIPHER_KEY_SENSITIVE={tracked_sensitive}\n"),
                )
                .unwrap();
                Vec::new()
            },
            "process_env" => {
                std::fs::write(dir.join(".env"), base_without_sensitive(SENSITIVE.1)).unwrap();
                vec![("CIPHER_KEY_SENSITIVE", tracked_sensitive)]
            },
            _ => unreachable!(),
        };

        let serve_stderr = refused(&dir, &extra_env).await;
        assert!(serve_stderr.contains("CIPHER_KEY_SENSITIVE"), "{source}: {serve_stderr}");
        assert!(
            serve_stderr.contains("uses a tracked development key from .env"),
            "{source}: {serve_stderr}"
        );
        assert!(serve_stderr.contains("ALLOW_TRACKED_DEV_KEYS=true"), "{source}: {serve_stderr}");
        assert!(serve_stderr.contains(".env.override"), "{source}: {serve_stderr}");

        let doctor_out = tokio::time::timeout(
            WAIT_MAX,
            binary(&dir, &extra_env).args(["doctor", "--json"]).output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(doctor_out.status.code(), Some(1), "{source}: {}", doctor_out.status);
        let report: serde_json::Value = serde_json::from_slice(&doctor_out.stdout).unwrap();
        assert_eq!(report["ok"], serde_json::Value::Bool(false), "{source}: {report}");

        let mut opted_in_env = extra_env;
        opted_in_env.push(("ALLOW_TRACKED_DEV_KEYS", "true"));
        let allowed_out = tokio::time::timeout(
            WAIT_MAX,
            binary(&dir, &opted_in_env).args(["doctor", "--json"]).output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(allowed_out.status.success(), "{source}: {}", allowed_out.status);
        let allowed_report: serde_json::Value =
            serde_json::from_slice(&allowed_out.stdout).unwrap();
        assert_eq!(
            allowed_report["ok"],
            serde_json::Value::Bool(true),
            "{source}: {allowed_report}"
        );
    }
}

#[tokio::test]
async fn doctor_and_serve_reject_expired_lnd_tls_certificate() {
    let test_database = database::testing::test_database().await;
    let expired_lnd = lnd::MockLnd::start_expired(LND_MACAROON.1).await;

    let ended = booted::Booted::refused(
        "serve_expired_lnd_tls_cert",
        test_database.url(),
        &[
            ("LND_ENDPOINT", expired_lnd.endpoint()),
            ("LND_TLS_CERT", expired_lnd.tls_cert_base64()),
        ],
    )
    .await;
    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("stopped error=LND: "), "{}", ended.stdout);

    let doctor = || {
        booted::command("doctor_expired_lnd_tls_cert", test_database.url(), Some(&expired_lnd), &[])
    };
    let output = tokio::time::timeout(WAIT_MAX, doctor().args(["doctor", "--json"]).output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], serde_json::Value::Bool(false), "{report}");
    let tls_check = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "lnd_tls_certificate")
        .unwrap();
    assert_eq!(tls_check["status"], "fail", "{tls_check}");
    assert!(tls_check["detail"].as_str().unwrap().contains("expired"), "{tls_check}");
}

#[tokio::test]
async fn doctor_reports_missing_wallet_permission_for_solvency() {
    let test_database = database::testing::test_database().await;
    let lnd = lnd::MockLnd::start_with_permissions(
        LND_MACAROON.1,
        &[
            ("info", "read"),
            ("invoices", "read"),
            ("invoices", "write"),
            ("offchain", "read"),
            ("offchain", "write"),
            ("macaroon", "read"),
        ],
    )
    .await;
    let mut command = booted::command("doctor_no_wallet", test_database.url(), Some(&lnd), &[]);
    let output =
        tokio::time::timeout(WAIT_MAX, command.arg("doctor").output()).await.unwrap().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("WalletBalance"), "{text}");
    assert!(text.contains("onchain:read"), "{text}");
}

#[tokio::test]
async fn doctor_and_serve_reject_readonly_and_invoice_macaroons() {
    let test_database = database::testing::test_database().await;

    let readonly_lnd = lnd::MockLnd::start_with_permissions(
        LND_MACAROON.1,
        &[("info", "read"), ("invoices", "read"), ("offchain", "read"), ("macaroon", "read")],
    )
    .await;
    let ended = booted::Booted::refused(
        "serve_readonly_macaroon",
        test_database.url(),
        &[
            ("LND_ENDPOINT", readonly_lnd.endpoint()),
            ("LND_TLS_CERT", readonly_lnd.tls_cert_base64()),
        ],
    )
    .await;
    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("invoices:write"), "{}", ended.stdout);
    assert!(ended.stdout.contains("offchain:write"), "{}", ended.stdout);

    let doctor = || {
        booted::command("doctor_readonly_macaroon", test_database.url(), Some(&readonly_lnd), &[])
    };
    let output = tokio::time::timeout(WAIT_MAX, doctor().args(["doctor", "--json"]).output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let probe = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "lnd_probe")
        .unwrap();
    assert_eq!(probe["status"], "fail", "{probe}");
    assert!(probe["detail"].as_str().unwrap().contains("invoices:write"), "{probe}");
    assert!(probe["detail"].as_str().unwrap().contains("offchain:write"), "{probe}");

    let unprivileged = lnd::MockLnd::start_with_permissions(
        LND_MACAROON.1,
        &[
            ("info", "read"),
            ("invoices", "read"),
            ("invoices", "write"),
            ("offchain", "read"),
            ("offchain", "write"),
        ],
    )
    .await;
    let output = tokio::time::timeout(
        WAIT_MAX,
        booted::command(
            "doctor_no_permission_probe",
            test_database.url(),
            Some(&unprivileged),
            &[],
        )
        .arg("doctor")
        .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("uri:/lnrpc.Lightning/CheckMacaroonPermissions"), "{text}");
    assert!(text.contains("macaroon:read"), "{text}");

    let invoice_lnd = lnd::MockLnd::start_with_permissions(
        LND_MACAROON.1,
        &[("invoices", "read"), ("invoices", "write")],
    )
    .await;
    let ended = booted::Booted::refused(
        "serve_invoice_macaroon",
        test_database.url(),
        &[
            ("LND_ENDPOINT", invoice_lnd.endpoint()),
            ("LND_TLS_CERT", invoice_lnd.tls_cert_base64()),
        ],
    )
    .await;
    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("info:read"), "{}", ended.stdout);
}

#[tokio::test]
async fn a_paying_macaroon_that_lnd_refuses_fails_doctor_and_the_mint_still_serves() {
    const REFUSED: &str = "0f0e0d0c0b0a0908";
    let test_database = database::testing::test_database().await;
    let unpaying = [
        ("info", "read"),
        ("invoices", "read"),
        ("invoices", "write"),
        ("offchain", "read"),
        ("onchain", "read"),
        ("macaroon", "read"),
    ];
    let lnd = lnd::MockLnd::start_with_permissions(LND_MACAROON.1, &unpaying).await;
    let environment = [
        ("LND_ENDPOINT", lnd.endpoint()),
        ("LND_TLS_CERT", lnd.tls_cert_base64()),
        ("LND_PAY_MACAROON", REFUSED),
        ("MINT_LIABILITIES_MAX", "500000"),
    ];
    let booted =
        booted::Booted::start("serve_pay_macaroon", test_database.url(), &environment).await;
    let ended = booted.terminate().await;
    ended.well();
    assert!(ended.stdout.contains("LND paying macaroon probe failed"), "{}", ended.stdout);
    assert!(!ended.stdout.contains(REFUSED), "{}", ended.stdout);
    assert!(!ended.stdout.contains("MINT_LIABILITIES_MAX is unset"), "{}", ended.stdout);

    let mut doctor =
        booted::command("doctor_pay_macaroon", test_database.url(), Some(&lnd), &environment);
    let output = tokio::time::timeout(WAIT_MAX, doctor.args(["doctor", "--json"]).output())
        .await
        .unwrap()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(1), "{report}");
    let mut checks = report["checks"].as_array().unwrap().iter();
    let probe = checks.find(|item| item["name"] == "lnd_probe").unwrap();
    assert_eq!(probe["status"], "fail", "{probe}");
    assert!(probe["detail"].as_str().unwrap().contains("LND_PAY_MACAROON"), "{probe}");
}

#[tokio::test]
async fn doctor_and_serve_reject_unsynced_lnd() {
    let test_database = database::testing::test_database().await;
    let unsynced = lnd::MockLnd::start_unsynced(LND_MACAROON.1).await;

    let ended = booted::Booted::refused(
        "serve_unsynced_lnd",
        test_database.url(),
        &[("LND_ENDPOINT", unsynced.endpoint()), ("LND_TLS_CERT", unsynced.tls_cert_base64())],
    )
    .await;
    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("not synced to chain"), "{}", ended.stdout);

    let output = tokio::time::timeout(
        WAIT_MAX,
        booted::command("doctor_unsynced_lnd", test_database.url(), Some(&unsynced), &[])
            .args(["doctor", "--json"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], serde_json::Value::Bool(false), "{report}");
    let probe = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "lnd_probe")
        .unwrap();
    assert_eq!(probe["status"], "fail", "{probe}");
    assert!(probe["detail"].as_str().unwrap().contains("not synced to chain"), "{probe}");
}

#[tokio::test]
async fn doctor_and_serve_warn_on_dev_environment_and_disabled_crons() {
    let test_database = database::testing::test_database().await;
    let lnd = lnd::MockLnd::start(LND_MACAROON.1).await;
    let switcher = database::testing::Switcher::new(test_database.url()).await.unwrap();
    switcher.switch("expire-quotes", false).await.unwrap();

    let dev_env = [
        ("ALLOW_TRACKED_DEV_KEYS", "true"),
        ("WEBAUTHN_RELYING_PARTY_ID", "localhost"),
        ("WEBAUTHN_ORIGIN", "http://localhost"),
    ];
    let output = tokio::time::timeout(
        WAIT_MAX,
        booted::command("doctor_dev_warnings", test_database.url(), Some(&lnd), &dev_env)
            .args(["doctor", "--json"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], serde_json::Value::Bool(true), "{report}");
    assert_eq!(report["status"], "warn", "{report}");
    let checks = report["checks"].as_array().unwrap();
    let env_check = checks.iter().find(|item| item["name"] == "environment").unwrap();
    assert_eq!(env_check["status"], "warn", "{env_check}");
    let env_detail = env_check["detail"].as_str().unwrap();
    assert!(env_detail.contains("ALLOW_TRACKED_DEV_KEYS=true"), "{env_detail}");
    assert!(env_detail.contains("WEBAUTHN_RELYING_PARTY_ID is localhost"), "{env_detail}");
    assert!(env_detail.contains("WEBAUTHN_ORIGIN"), "{env_detail}");

    let cron_check = checks.iter().find(|item| item["name"] == "cron_and_outbox").unwrap();
    assert_eq!(cron_check["status"], "warn", "{cron_check}");
    assert!(cron_check["detail"].as_str().unwrap().contains("expire-quotes"), "{cron_check}");

    let booted = booted::Booted::start("serve_dev_warnings", test_database.url(), &dev_env).await;
    let ended = booted.terminate().await;
    ended.well();
    assert!(ended.stdout.contains("ALLOW_TRACKED_DEV_KEYS=true"), "{}", ended.stdout);
    assert!(ended.stdout.contains("WEBAUTHN_RELYING_PARTY_ID is localhost"), "{}", ended.stdout);
    assert!(ended.stdout.contains("WEBAUTHN_ORIGIN"), "{}", ended.stdout);
    assert!(ended.stdout.contains("expire-quotes"), "{}", ended.stdout);
}

#[tokio::test]
async fn serve_warns_without_blocking_when_wallet_balance_permission_is_missing() {
    let test_database = database::testing::test_database().await;
    let lnd = lnd::MockLnd::start_with_permissions(
        LND_MACAROON.1,
        &[
            ("info", "read"),
            ("invoices", "read"),
            ("invoices", "write"),
            ("offchain", "read"),
            ("offchain", "write"),
            ("macaroon", "read"),
        ],
    )
    .await;
    let booted = booted::Booted::start(
        "serve_missing_wallet_balance",
        test_database.url(),
        &[("LND_ENDPOINT", lnd.endpoint()), ("LND_TLS_CERT", lnd.tls_cert_base64())],
    )
    .await;
    let ended = booted.terminate().await;
    ended.well();
    assert!(ended.stdout.contains("WalletBalance"), "{}", ended.stdout);
    assert!(ended.stdout.contains("onchain:read"), "{}", ended.stdout);
}

#[tokio::test]
async fn doctor_and_serve_reject_tracked_lnd_tls_cert_placeholder() {
    let directory = directory("tracked_lnd_tls_cert");
    let tracked =
        "LS0tLS1CRUdJTiBDRVJUSUZJQ0FURS0tLS0tClptRnJaUT09Ci0tLS0tRU5EIENFUlRJRklDQVRFLS0tLS0K";
    std::fs::write(directory.join(".env"), settings().replace(LND_TLS_CERT.1, tracked)).unwrap();

    let stderr = refused(&directory, DATABASE).await;
    assert!(stderr.contains("LND_TLS_CERT"), "{stderr}");
    assert!(stderr.contains("uses a tracked development key from .env"), "{stderr}");
    assert!(stderr.contains("ALLOW_TRACKED_DEV_KEYS=true"), "{stderr}");
    assert!(stderr.contains(".env.override"), "{stderr}");

    let output = tokio::time::timeout(
        WAIT_MAX,
        binary(&directory, DATABASE).args(["doctor", "--json"]).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let env_check = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "environment")
        .unwrap();
    assert_eq!(env_check["status"], "fail", "{env_check}");
    assert!(env_check["detail"].as_str().unwrap().contains("LND_TLS_CERT"), "{env_check}");
}

#[tokio::test]
async fn doctor_and_serve_reject_postgres_role_without_write_privileges() {
    let test_database = database::testing::test_database().await;
    let lnd = lnd::MockLnd::start(LND_MACAROON.1).await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let db_name: String = client.query_one("SELECT current_database()", &[]).await.unwrap().get(0);
    let role = format!("{db_name}_ro");
    client
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN; \
             GRANT USAGE ON SCHEMA public TO {role}; \
             GRANT SELECT ON ALL TABLES IN SCHEMA public TO {role};"
        ))
        .await
        .unwrap();
    let rest = test_database.url().strip_prefix("postgres://").unwrap();
    let ro_url = match rest.split_once('@') {
        Some((_, after)) => format!("postgres://{role}@{after}"),
        None => format!("postgres://{role}@{rest}"),
    };

    let output = tokio::time::timeout(
        WAIT_MAX,
        booted::command("doctor_ro_role", &ro_url, Some(&lnd), &[])
            .args(["doctor", "--json"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let pg = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "postgres_capacity")
        .unwrap();
    assert_eq!(pg["status"], "fail", "{pg}");
    assert!(pg["detail"].as_str().unwrap().contains("lacks required write privileges"), "{pg}");

    let ended = booted::Booted::refused(
        "serve_ro_role",
        &ro_url,
        &[("LND_ENDPOINT", lnd.endpoint()), ("LND_TLS_CERT", lnd.tls_cert_base64())],
    )
    .await;
    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("lacks required write privileges"), "{}", ended.stdout);

    client
        .batch_execute(&format!(
            "REVOKE ALL PRIVILEGES ON ALL TABLES IN SCHEMA public FROM {role}; \
                                 REVOKE USAGE ON SCHEMA public FROM {role}; \
                                 DROP ROLE {role};"
        ))
        .await
        .unwrap();
}

#[tokio::test]
async fn startup_auto_seeds_cursor_from_lnd_tip_and_blocks_when_unpaid_quotes_exist() {
    let test_database = database::testing::test_database().await;
    let lnd = lnd::MockLnd::start_with_settled_tip(LND_MACAROON.1, 15_000).await;
    let env = [("LND_ENDPOINT", lnd.endpoint()), ("LND_TLS_CERT", lnd.tls_cert_base64())];

    let booted = booted::Booted::start("auto_seed_tip", test_database.url(), &env).await;
    booted.terminate().await.well();

    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    let _driver = tokio::spawn(connection);
    let cursor: i64 =
        client.query_one("SELECT settle_index FROM lightning_cursor", &[]).await.unwrap().get(0);
    assert_eq!(cursor, 15_000);
    let sync_count: i64 = client
        .query_one("SELECT count(*) FROM lightning_settlement_sync", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(sync_count, 1);

    client
        .batch_execute(
            "DELETE FROM lightning_cursor; \
             DELETE FROM lightning_settlement_sync; \
             INSERT INTO mint_quotes ( \
               quote_sha256, unit, amount, created_at, expires_at, updated_at, \
               amount_paid, amount_issued \
             ) VALUES ( \
               decode('0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20', 'hex'), \
               'sat', 100, now(), now() + interval '10 minutes', now(), 0, 0 \
             );",
        )
        .await
        .unwrap();

    let dir = directory("doctor_unpaid_cursor_blocked");
    let doctor_env = [
        ("DATABASE_URL", test_database.url()),
        ("LND_ENDPOINT", lnd.endpoint()),
        ("LND_TLS_CERT", lnd.tls_cert_base64()),
        LND_MACAROON,
        ("ALLOW_TRACKED_DEV_KEYS", "yes"),
    ];
    let output = tokio::time::timeout(
        WAIT_MAX,
        binary(&dir, &doctor_env).args(["doctor", "--json"]).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let lnd_check = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "lnd_probe")
        .unwrap();
    assert_eq!(lnd_check["status"], "fail", "{lnd_check}");
    let matched_detail = lnd_check["detail"].as_str().unwrap();
    assert!(matched_detail.contains("LND identity matches"), "{lnd_check}");
    assert!(matched_detail.contains("unpaid mint_quotes"), "{lnd_check}");

    let ended = booted::Booted::refused("unpaid_blocks_seed", test_database.url(), &env).await;
    assert_eq!(ended.stderr, "");
    assert!(
        ended.stdout.contains("unpaid mint_quotes block automatic tip seeding"),
        "{}",
        ended.stdout
    );
    let cursor_count: i64 =
        client.query_one("SELECT count(*) FROM lightning_cursor", &[]).await.unwrap().get(0);
    assert_eq!(cursor_count, 0);

    client.batch_execute("DELETE FROM lightning_node;").await.unwrap();
    let unbound_dir = directory("doctor_unbound_unpaid_cursor_blocked");
    let unbound_output = tokio::time::timeout(
        WAIT_MAX,
        binary(&unbound_dir, &doctor_env).args(["doctor", "--json"]).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(unbound_output.status.code(), Some(1));
    let unbound_report: serde_json::Value = serde_json::from_slice(&unbound_output.stdout).unwrap();
    let unbound_lnd_check = unbound_report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "lnd_probe")
        .unwrap();
    assert_eq!(unbound_lnd_check["status"], "fail", "{unbound_lnd_check}");
    let unbound_detail = unbound_lnd_check["detail"].as_str().unwrap();
    assert!(unbound_detail.contains("database unbound"), "{unbound_lnd_check}");
    assert!(unbound_detail.contains("unpaid mint_quotes"), "{unbound_lnd_check}");
}

async fn doctor_lnd_probe(
    name: &str,
    database_url: &str,
    lnd: &lnd::MockLnd,
) -> (Option<i32>, serde_json::Value) {
    let output = tokio::time::timeout(
        WAIT_MAX,
        booted::command(name, database_url, Some(lnd), &[]).args(["doctor", "--json"]).output(),
    )
    .await
    .unwrap()
    .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut checks = report["checks"].as_array().unwrap().iter();
    let probe = checks.find(|item| item["name"] == "lnd_probe").unwrap().clone();
    (output.status.code(), probe)
}

async fn settlement_rows(client: &tokio_postgres::Client) -> (i64, i64) {
    let rows = client
        .query_one(
            "SELECT (SELECT count(*) FROM lightning_cursor),
                    (SELECT count(*) FROM lightning_settlement_sync)",
            &[],
        )
        .await
        .unwrap();
    (rows.get(0), rows.get(1))
}

#[tokio::test]
async fn doctor_and_serve_reject_an_lnd_whose_settled_tip_is_undiscoverable() {
    let test_database = database::testing::test_database().await;
    let url = test_database.url();
    let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
    let _driver = tokio::spawn(connection);
    let lnd = lnd::MockLnd::start_with_undiscoverable_tip(LND_MACAROON.1).await;
    let assert_undiscoverable = |(code, probe): (Option<i32>, serde_json::Value), binding: &str| {
        assert_eq!(code, Some(1), "{probe}");
        assert_eq!(probe["status"], "fail", "{probe}");
        let detail = probe["detail"].as_str().unwrap();
        assert!(detail.starts_with(binding), "{probe}");
        assert!(detail.contains("LND tip discovery failed"), "{probe}");
        assert!(detail.contains("mock LND refuses SubscribeInvoices"), "{probe}");
        assert!(detail.contains("docs/runbooks/disaster-recovery.md"), "{probe}");
    };

    let unbound = doctor_lnd_probe("doctor_unbound_undiscoverable_tip", url, &lnd).await;
    assert_undiscoverable(unbound, "LND reachable and database unbound");
    assert_eq!(settlement_rows(&client).await, (0, 0));

    let env = [("LND_ENDPOINT", lnd.endpoint()), ("LND_TLS_CERT", lnd.tls_cert_base64())];
    let ended = booted::Booted::refused("serve_undiscoverable_tip", url, &env).await;
    assert_eq!(ended.stderr, "");
    assert!(ended.stdout.contains("LND tip discovery"), "{}", ended.stdout);

    let matched = doctor_lnd_probe("doctor_matched_undiscoverable_tip", url, &lnd).await;
    assert_undiscoverable(matched, "LND identity matches");
    assert_eq!(settlement_rows(&client).await, (0, 0));

    client
        .batch_execute(
            "INSERT INTO lightning_cursor (id, settle_index, moved_at) VALUES (true, 1, now())",
        )
        .await
        .unwrap();
    let subscribed = lnd.subscribe_calls();
    let (code, seeded) = doctor_lnd_probe("doctor_seeded_undiscoverable_tip", url, &lnd).await;
    assert_eq!(code, Some(0), "{seeded}");
    assert_eq!(seeded["status"], "pass", "{seeded}");
    assert_eq!(lnd.subscribe_calls(), subscribed);
}

#[tokio::test]
async fn doctor_discovers_the_settled_tip_without_seeding_the_cursor() {
    let test_database = database::testing::test_database().await;
    let url = test_database.url();
    let (client, connection) = tokio_postgres::connect(url, tokio_postgres::NoTls).await.unwrap();
    let _driver = tokio::spawn(connection);
    let lnd = lnd::MockLnd::start_with_settled_tip(LND_MACAROON.1, 15_000).await;

    let (code, unbound) = doctor_lnd_probe("doctor_unbound_settled_tip", url, &lnd).await;
    assert_eq!(code, Some(0), "{unbound}");
    assert_eq!(unbound["status"], "warn", "{unbound}");
    assert!(unbound["detail"].as_str().unwrap().contains("database unbound"), "{unbound}");
    assert_eq!(lnd.subscribe_calls(), 1);
    assert_eq!(settlement_rows(&client).await, (0, 0));

    client
        .batch_execute(
            "INSERT INTO lightning_node (id, identity_pubkey, bound_at) VALUES (true, decode( \
               '0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798', 'hex' \
             ), now());",
        )
        .await
        .unwrap();
    let (code, matched) = doctor_lnd_probe("doctor_matched_settled_tip", url, &lnd).await;
    assert_eq!(code, Some(0), "{matched}");
    assert_eq!(matched["status"], "pass", "{matched}");
    assert!(matched["detail"].as_str().unwrap().contains("LND identity matches"), "{matched}");
    assert_eq!(lnd.subscribe_calls(), 2);
    assert_eq!(settlement_rows(&client).await, (0, 0));
}

#[tokio::test]
async fn doctor_and_serve_reject_missing_tables_when_migrations_are_current() {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client.batch_execute("ALTER TABLE proofs RENAME TO misplaced_proofs").await.unwrap();

    let lnd = lnd::MockLnd::start(LND_MACAROON.1).await;
    let output = tokio::time::timeout(
        WAIT_MAX,
        booted::command("doctor_missing_table", test_database.url(), Some(&lnd), &[])
            .args(["doctor", "--json"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let checks = report["checks"].as_array().unwrap();
    let migrations = checks.iter().find(|item| item["name"] == "migrations").unwrap();
    assert_eq!(migrations["status"], "pass", "{report}");
    let capacity = checks.iter().find(|item| item["name"] == "postgres_capacity").unwrap();
    assert_eq!(capacity["status"], "fail", "{report}");
    let detail = "required tables missing despite current migrations: proofs";
    assert_eq!(capacity["detail"], detail, "{report}");

    let ended = booted::Booted::refused(
        "serve_missing_table",
        test_database.url(),
        &[("LND_ENDPOINT", lnd.endpoint()), ("LND_TLS_CERT", lnd.tls_cert_base64())],
    )
    .await;
    assert!(ended.stdout.contains(detail), "{}", ended.stdout);
}

#[tokio::test]
async fn serve_rechecks_missing_tables_after_an_unrelated_migration() {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
        .batch_execute(include_str!("../migrations/2026-12-15-160000-0000_admin_solvency/down.sql"))
        .await
        .unwrap();
    let deleted = client
        .execute("DELETE FROM __diesel_schema_migrations WHERE version = '202612151600000000'", &[])
        .await
        .unwrap();
    assert_eq!(deleted, 1);
    client.batch_execute("ALTER TABLE proofs RENAME TO misplaced_proofs").await.unwrap();

    let lnd = lnd::MockLnd::start(LND_MACAROON.1).await;
    let ended = booted::Booted::refused(
        "serve_missing_after_migration",
        test_database.url(),
        &[("LND_ENDPOINT", lnd.endpoint()), ("LND_TLS_CERT", lnd.tls_cert_base64())],
    )
    .await;
    assert!(ended.stdout.contains("migration run"), "{}", ended.stdout);
    let detail = "required tables missing despite current migrations: proofs";
    assert!(ended.stdout.contains(detail), "{}", ended.stdout);
}

#[tokio::test]
async fn doctor_unmigrated_database_reports_preflight_diagnostics_and_schema_create_privilege() {
    let test_database = database::testing::empty_test_database().await;
    let pubkey = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
    let lnd = lnd::MockLnd::start_with_pubkey(LND_MACAROON.1, pubkey).await;

    let output = tokio::time::timeout(
        WAIT_MAX,
        booted::command("doctor_unmigrated_owner", test_database.url(), Some(&lnd), &[])
            .args(["doctor", "--json"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], false, "{report}");
    let checks = report["checks"].as_array().unwrap();
    let find = |name: &str| {
        checks.iter().find(|item| item["name"] == name).unwrap_or_else(|| panic!("missing {name}"))
    };

    let migrations = find("migrations");
    assert_eq!(migrations["status"], "fail", "{migrations}");
    assert!(migrations["detail"].as_str().unwrap().contains("pending migrations"), "{migrations}");
    assert!(
        migrations["detail"]
            .as_str()
            .unwrap()
            .contains("start serialmint to apply them automatically"),
        "{migrations}"
    );

    let crons = find("cron_and_outbox");
    assert_eq!(crons["status"], "warn", "{crons}");
    assert!(crons["detail"].as_str().unwrap().contains("wait for migrations"), "{crons}");

    let keys = find("encryption_keys");
    assert_eq!(keys["status"], "warn", "{keys}");
    let keys_detail = keys["detail"].as_str().unwrap();
    assert!(!keys_detail.contains("does not exist"), "{keys}");
    assert!(!keys_detail.contains("relation"), "{keys}");

    let controls = find("operational_controls");
    assert_eq!(controls["status"], "warn", "{controls}");
    assert_eq!(controls["detail"], "circuit breaker checks wait for migrations");

    let lnd_probe = find("lnd_probe");
    assert_eq!(lnd_probe["status"], "warn", "{lnd_probe}");
    let lnd_detail = lnd_probe["detail"].as_str().unwrap();
    assert!(lnd_detail.contains(pubkey), "{lnd_probe}");
    assert!(!lnd_detail.contains("does not exist"), "{lnd_probe}");
    assert!(!lnd_detail.contains("relation"), "{lnd_probe}");

    let pg = find("postgres_capacity");
    assert_eq!(pg["status"], "warn", "{pg}");
    assert!(pg["detail"].as_str().unwrap().contains("skipped until migrations run"), "{pg}");

    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let db_name: String = client.query_one("SELECT current_database()", &[]).await.unwrap().get(0);
    let role = format!("{db_name}_ro");
    client
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN; \
             GRANT USAGE ON SCHEMA public TO {role};"
        ))
        .await
        .unwrap();
    let rest = test_database.url().strip_prefix("postgres://").unwrap();
    let ro_url = match rest.split_once('@') {
        Some((_, after)) => format!("postgres://{role}@{after}"),
        None => format!("postgres://{role}@{rest}"),
    };

    let ro_output = tokio::time::timeout(
        WAIT_MAX,
        booted::command("doctor_unmigrated_ro", &ro_url, Some(&lnd), &[])
            .args(["doctor", "--json"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(ro_output.status.code(), Some(1));
    assert_eq!(String::from_utf8(ro_output.stderr).unwrap(), "");
    let ro_report: serde_json::Value = serde_json::from_slice(&ro_output.stdout).unwrap();
    let ro_pg = ro_report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "postgres_capacity")
        .unwrap();
    assert_eq!(ro_pg["status"], "fail", "{ro_pg}");
    assert!(ro_pg["detail"].as_str().unwrap().contains("schema CREATE privilege"), "{ro_pg}");

    client
        .batch_execute(&format!(
            "REVOKE USAGE ON SCHEMA public FROM {role}; \
             DROP ROLE {role};"
        ))
        .await
        .unwrap();
}

#[tokio::test]
async fn doctor_probes_paying_macaroon_when_database_is_unmigrated_or_unavailable() {
    const REFUSED: &str = "0f0e0d0c0b0a0908";
    let unpaying = [
        ("info", "read"),
        ("invoices", "read"),
        ("invoices", "write"),
        ("offchain", "read"),
        ("onchain", "read"),
        ("macaroon", "read"),
    ];
    let lnd = lnd::MockLnd::start_with_permissions(LND_MACAROON.1, &unpaying).await;
    let extra = [("LND_PAY_MACAROON", REFUSED)];

    let empty_database = database::testing::empty_test_database().await;
    let unmigrated = tokio::time::timeout(
        WAIT_MAX,
        booted::command("doctor_unmigrated_pay_macaroon", empty_database.url(), Some(&lnd), &extra)
            .args(["doctor", "--json"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(unmigrated.status.code(), Some(1));
    assert_eq!(String::from_utf8(unmigrated.stderr).unwrap(), "");
    let unmigrated_stdout = String::from_utf8(unmigrated.stdout).unwrap();
    assert!(!unmigrated_stdout.contains(REFUSED), "{unmigrated_stdout}");
    let unmigrated_report: serde_json::Value = serde_json::from_str(&unmigrated_stdout).unwrap();
    let unmigrated_probe = unmigrated_report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "lnd_probe")
        .unwrap();
    assert_eq!(unmigrated_probe["status"], "fail", "{unmigrated_probe}");
    let unmigrated_detail = unmigrated_probe["detail"].as_str().unwrap();
    assert!(unmigrated_detail.contains("waits for migrations"), "{unmigrated_probe}");
    assert!(unmigrated_detail.contains("LND_PAY_MACAROON"), "{unmigrated_probe}");

    let unavailable = tokio::time::timeout(
        WAIT_MAX,
        booted::command("doctor_unavailable_pay_macaroon", NO_DATABASE, Some(&lnd), &extra)
            .args(["doctor", "--json"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(unavailable.status.code(), Some(1));
    assert_eq!(String::from_utf8(unavailable.stderr).unwrap(), "");
    let unavailable_stdout = String::from_utf8(unavailable.stdout).unwrap();
    assert!(!unavailable_stdout.contains(REFUSED), "{unavailable_stdout}");
    let unavailable_report: serde_json::Value = serde_json::from_str(&unavailable_stdout).unwrap();
    let unavailable_probe = unavailable_report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "lnd_probe")
        .unwrap();
    assert_eq!(unavailable_probe["status"], "fail", "{unavailable_probe}");
    let unavailable_detail = unavailable_probe["detail"].as_str().unwrap();
    assert!(unavailable_detail.contains("no database"), "{unavailable_probe}");
    assert!(unavailable_detail.contains("LND_PAY_MACAROON"), "{unavailable_probe}");
}

#[tokio::test]
async fn doctor_warns_when_mint_liabilities_max_is_unset_and_passes_when_set() {
    let test_database = database::testing::test_database().await;
    let lnd = lnd::MockLnd::start(LND_MACAROON.1).await;

    let unset = tokio::time::timeout(
        WAIT_MAX,
        booted::command("doctor_liabilities_unset", test_database.url(), Some(&lnd), &[])
            .args(["doctor", "--json"])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(unset.status.code(), Some(0));
    assert_eq!(String::from_utf8(unset.stderr).unwrap(), "");
    let unset_report: serde_json::Value = serde_json::from_slice(&unset.stdout).unwrap();
    assert_eq!(unset_report["ok"], true, "{unset_report}");
    let unset_env = unset_report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "environment")
        .unwrap();
    assert_eq!(unset_env["status"], "warn", "{unset_env}");
    assert!(
        unset_env["detail"]
            .as_str()
            .unwrap()
            .contains("MINT_LIABILITIES_MAX is unset, so outstanding ecash has no cap"),
        "{unset_env}",
    );

    let set = tokio::time::timeout(
        WAIT_MAX,
        booted::command(
            "doctor_liabilities_set",
            test_database.url(),
            Some(&lnd),
            &[("MINT_LIABILITIES_MAX", "500000")],
        )
        .args(["doctor", "--json"])
        .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(set.status.code(), Some(0));
    assert_eq!(String::from_utf8(set.stderr).unwrap(), "");
    let set_report: serde_json::Value = serde_json::from_slice(&set.stdout).unwrap();
    assert_eq!(set_report["ok"], true, "{set_report}");
    let set_env = set_report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "environment")
        .unwrap();
    assert_eq!(set_env["status"], "pass", "{set_env}");
    assert_eq!(set_env["detail"], "all settings valid", "{set_env}");
}

fn line_of<'text>(text: &'text str, part: &str) -> &'text str {
    let lines: Vec<_> = text.lines().filter(|line| line.contains(part)).collect();
    assert_eq!(lines.len(), 1, "{part}: {text}");
    lines[0]
}

async fn connect(
    server: &mut tokio::process::Child,
    grpc_address: std::net::SocketAddr,
) -> tonic::transport::Channel {
    let endpoint =
        tonic::transport::Endpoint::from_shared(format!("http://{grpc_address}")).unwrap();
    let connected = tokio::time::timeout(WAIT_MAX, async {
        loop {
            if let Ok(channel) = endpoint.connect().await {
                return channel;
            }
            if let Some(status) = server.try_wait().unwrap() {
                panic!("the server exited before it served, {status}");
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    connected.await.unwrap()
}
