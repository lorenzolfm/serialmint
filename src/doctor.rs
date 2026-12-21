const EXPIRY_WARNING_WINDOW: time::Duration = time::Duration::days(30);

const MIGRATIONS_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MigrationState {
    Current,
    Pending,
    Unavailable,
}

#[derive(Clone, Copy)]
enum DatabaseState<'a> {
    Migrated(&'a database_runtime::Database),
    PendingMigrations,
    Unavailable,
}

struct DoctorReport {
    checks: [crate::readiness::CheckResult; 8],
}

impl DoctorReport {
    fn status(&self) -> crate::readiness::CheckStatus {
        self.checks
            .iter()
            .map(|check| check.status)
            .fold(crate::readiness::CheckStatus::Pass, crate::readiness::CheckStatus::max)
    }

    fn write_text(&self, out: &mut impl std::io::Write) -> std::io::Result<()> {
        for check in &self.checks {
            writeln!(out, "[{}] {}: {}", check.status.label(), check.name, check.detail)?;
        }
        out.flush()
    }

    fn write_json(&self, out: &mut impl std::io::Write) -> Result<(), String> {
        #[derive(serde::Serialize)]
        struct JsonReport<'a> {
            ok: bool,
            status: crate::readiness::CheckStatus,
            checks: &'a [crate::readiness::CheckResult],
        }
        let status = self.status();
        let report = JsonReport {
            ok: status != crate::readiness::CheckStatus::Fail,
            status,
            checks: &self.checks,
        };
        let json = serde_json::to_string_pretty(&report)
            .map_err(|error| format!("doctor json: {error}"))?;
        writeln!(out, "{json}")
            .and_then(|()| out.flush())
            .map_err(|error| format!("stdout: {error}"))
    }
}

pub(crate) async fn run(json: bool) -> Result<std::process::ExitCode, String> {
    let settings = crate::environment::DoctorSettings::read();
    let report = evaluate(settings).await;
    let mut out = std::io::stdout().lock();
    if json {
        report.write_json(&mut out)?;
    } else {
        report.write_text(&mut out).map_err(|error| format!("stdout: {error}"))?;
    }
    if report.status() == crate::readiness::CheckStatus::Fail {
        Ok(std::process::ExitCode::FAILURE)
    } else {
        Ok(std::process::ExitCode::SUCCESS)
    }
}

async fn evaluate(settings: crate::environment::DoctorSettings) -> DoctorReport {
    let crate::environment::DoctorSettings {
        errors,
        allow_tracked_dev_keys,
        relying_party,
        database_url,
        database_tls_certificate,
        database_pools,
        cipher,
        indexes,
        mint_keys,
        lnd_endpoint,
        lnd_tls_certificate,
        lnd_macaroon,
    } = settings;

    let now = serialmint::clock::now_utc();
    let environment = crate::readiness::evaluate_environment(
        &errors,
        allow_tracked_dev_keys,
        relying_party.as_ref(),
    );
    let postgres_tls = check_postgres_tls(
        database_url.as_ref().map(crate::environment::Secret::expose),
        &database_tls_certificate,
        now,
    );
    let certificate = lnd_tls_certificate.as_ref();
    let tls = check_lnd_tls_certificate(certificate, now);
    let probe = async |database: DatabaseState<'_>| {
        check_lnd_probe(lnd_endpoint.as_ref(), certificate, lnd_macaroon, database).await
    };
    let [registrations, capacity, migrations, keys, lnd] = if let Some(database_url) = database_url
    {
        let (database, close_pool) =
            database_runtime::Database::build(database_url.expose(), crate::databases::COMMAND);
        let (sessions, close_sessions) = database_runtime::Sessions::new(database_url.expose());
        drop(database_url);

        let capacity = check_postgres_capacity(&sessions, database_pools.as_ref()).await;
        let (migrations, migration_state) = check_migrations(&sessions).await;
        let database_state = match migration_state {
            MigrationState::Current => DatabaseState::Migrated(&database),
            MigrationState::Pending => DatabaseState::PendingMigrations,
            MigrationState::Unavailable => DatabaseState::Unavailable,
        };
        let registrations = check_cron_and_outbox(match database_state {
            DatabaseState::Migrated(database) => Some(database),
            DatabaseState::PendingMigrations | DatabaseState::Unavailable => None,
        })
        .await;
        let keys = check_encryption_keys(
            database_state,
            cipher.as_ref(),
            indexes.as_ref(),
            mint_keys.as_ref(),
        )
        .await;
        let lnd = probe(database_state).await;
        close_pool.close();
        close_sessions.close();
        [registrations, capacity, migrations, keys, lnd]
    } else {
        let registrations = check_cron_and_outbox(None).await;
        let [capacity, migrations, keys] = ["postgres_capacity", "migrations", "encryption_keys"]
            .map(|name| crate::readiness::CheckResult {
                name,
                status: crate::readiness::CheckStatus::Fail,
                detail: "skipped: DATABASE_URL is missing or invalid".to_owned(),
            });
        [registrations, capacity, migrations, keys, probe(DatabaseState::Unavailable).await]
    };

    DoctorReport {
        checks: [environment, registrations, postgres_tls, capacity, migrations, keys, tls, lnd],
    }
}

async fn check_cron_and_outbox(
    database: Option<&database_runtime::Database>,
) -> crate::readiness::CheckResult {
    let failed = |detail| crate::readiness::CheckResult {
        name: "cron_and_outbox",
        status: crate::readiness::CheckStatus::Fail,
        detail,
    };
    let schedule = serialmint::cron::Schedule::new(serialmint::crons::CRONS)
        .map_err(|error| format!("crons: {error}"));
    let outbox = serialmint::outbox::Outbox::new(serialmint::messages::HANDLERS)
        .map_err(|error| format!("outbox: {error}"));
    let schedule = match (schedule, outbox) {
        (Ok(schedule), Ok(_)) => schedule,
        (Err(crons), Err(outbox)) => return failed(format!("{crons}; {outbox}")),
        (Err(error), Ok(_)) | (Ok(_), Err(error)) => return failed(error),
    };
    let Some(database) = database else {
        return crate::readiness::evaluate_cron_and_outbox(&[]);
    };
    let switches = database::within(
        database::Budget::of(1),
        database.read(async |connection| {
            database::queries::crons::switches(connection, schedule.keys()).await
        }),
    );
    let Ok(switches) = tokio::time::timeout(database_runtime::TRANSACTION_TIMEOUT, switches).await
    else {
        return failed("database cron switches check timed out".to_owned());
    };
    match switches {
        Ok(switches) => {
            let disabled = crate::readiness::disabled_cron_keys(&schedule, &switches);
            crate::readiness::evaluate_cron_and_outbox(&disabled)
        },
        Err(error) => failed(error.to_string()),
    }
}

fn check_postgres_tls(
    database_url: Option<&database_runtime::Url>,
    database_tls_certificate: &crate::environment::OptionalTlsCertificate,
    now: time::OffsetDateTime,
) -> crate::readiness::CheckResult {
    let result =
        |status, detail| crate::readiness::CheckResult { name: "postgres_tls", status, detail };
    let fail = |detail| result(crate::readiness::CheckStatus::Fail, detail);

    let certificate = match database_tls_certificate {
        crate::environment::OptionalTlsCertificate::Invalid => {
            return fail("skipped: DATABASE_TLS_CERT is invalid".to_owned());
        },
        crate::environment::OptionalTlsCertificate::Unset => None,
        crate::environment::OptionalTlsCertificate::Valid(bundle) => {
            let validity = bundle.validity();
            if now.unix_timestamp() < validity.not_before.unix_timestamp() {
                return fail(format!(
                    "DATABASE_TLS_CERT is not valid until {}",
                    format_utc(validity.not_before),
                ));
            }
            if now.unix_timestamp() > validity.not_after.unix_timestamp() {
                return fail(format!(
                    "DATABASE_TLS_CERT expired at {}",
                    format_utc(validity.not_after),
                ));
            }
            let remaining = validity.not_after - now;
            Some(if remaining <= EXPIRY_WARNING_WINDOW {
                (
                    crate::readiness::CheckStatus::Warn,
                    format!(
                        "custom CA expires soon at {} ({} days remaining)",
                        format_utc(validity.not_after),
                        remaining.whole_days(),
                    ),
                )
            } else {
                (
                    crate::readiness::CheckStatus::Pass,
                    format!("custom CA valid until {}", format_utc(validity.not_after)),
                )
            })
        },
    };

    let Some(database_url) = database_url else {
        return fail("skipped: DATABASE_URL is missing or invalid".to_owned());
    };

    let (status, detail) = match database_url.tls_posture() {
        database_runtime::TlsPosture::Unix => {
            (crate::readiness::CheckStatus::Pass, "unix socket".to_owned())
        },
        database_runtime::TlsPosture::Loopback(mode) => (
            crate::readiness::CheckStatus::Pass,
            format!("sslmode={} on a loopback host", mode.name()),
        ),
        database_runtime::TlsPosture::Remote(database_runtime::SslMode::Require) => {
            (crate::readiness::CheckStatus::Pass, "sslmode=require on a remote host".to_owned())
        },
        database_runtime::TlsPosture::Remote(database_runtime::SslMode::Prefer) => (
            crate::readiness::CheckStatus::Warn,
            "sslmode=prefer on a remote host allows plaintext fallback; set sslmode=require"
                .to_owned(),
        ),
        database_runtime::TlsPosture::Remote(database_runtime::SslMode::Disable) => (
            crate::readiness::CheckStatus::Warn,
            "sslmode=disable on a remote host uses plaintext; set sslmode=require".to_owned(),
        ),
    };
    match certificate {
        Some((certificate_status, certificate_detail)) => {
            result(status.max(certificate_status), format!("{detail}; {certificate_detail}"))
        },
        None => result(status, detail),
    }
}

async fn check_postgres_capacity(
    sessions: &database_runtime::Sessions,
    pools: Option<&crate::databases::PoolSizes>,
) -> crate::readiness::CheckResult {
    let Some(pools) = pools else {
        return crate::readiness::CheckResult {
            name: "postgres_capacity",
            status: crate::readiness::CheckStatus::Fail,
            detail: "skipped: database pool settings are invalid".to_owned(),
        };
    };
    crate::readiness::check_postgres(sessions, pools).await
}

async fn check_migrations(
    sessions: &database_runtime::Sessions,
) -> (crate::readiness::CheckResult, MigrationState) {
    let pending = tokio::time::timeout(MIGRATIONS_WAIT_MAX, sessions.pending_migrations()).await;
    let Ok(pending) = pending else {
        return (
            crate::readiness::CheckResult {
                name: "migrations",
                status: crate::readiness::CheckStatus::Fail,
                detail: format!("migrations check timed out after {MIGRATIONS_WAIT_MAX:?}"),
            },
            MigrationState::Unavailable,
        );
    };
    migrations_check_result(pending)
}

fn migrations_check_result(
    pending: Result<Vec<String>, impl std::fmt::Display>,
) -> (crate::readiness::CheckResult, MigrationState) {
    match pending {
        Ok(pending) if pending.is_empty() => (
            crate::readiness::CheckResult {
                name: "migrations",
                status: crate::readiness::CheckStatus::Pass,
                detail: "no pending migrations".to_owned(),
            },
            MigrationState::Current,
        ),
        Ok(pending) => (
            crate::readiness::CheckResult {
                name: "migrations",
                status: crate::readiness::CheckStatus::Fail,
                detail: format!("pending migrations: {}", pending.join(", ")),
            },
            MigrationState::Pending,
        ),
        Err(error) => (
            crate::readiness::CheckResult {
                name: "migrations",
                status: crate::readiness::CheckStatus::Fail,
                detail: error.to_string(),
            },
            MigrationState::Unavailable,
        ),
    }
}

async fn check_encryption_keys(
    database: DatabaseState<'_>,
    cipher: Option<&seal::Cipher>,
    indexes: Option<&blind_index::Indexes>,
    mint_keys: Option<&features::keysets::MintKeys>,
) -> crate::readiness::CheckResult {
    let (Some(cipher), Some(indexes), Some(mint_keys)) = (cipher, indexes, mint_keys) else {
        return crate::readiness::CheckResult {
            name: "encryption_keys",
            status: crate::readiness::CheckStatus::Fail,
            detail: "skipped: missing or invalid CIPHER_KEY_*, BLIND_INDEX_KEY or MINT_SEED"
                .to_owned(),
        };
    };
    let database = match database {
        DatabaseState::Migrated(database) => database,
        DatabaseState::PendingMigrations => {
            return crate::readiness::CheckResult {
                name: "encryption_keys",
                status: crate::readiness::CheckStatus::Warn,
                detail: "secrets are valid; stored key checks wait for migrations".to_owned(),
            };
        },
        DatabaseState::Unavailable => {
            return crate::readiness::CheckResult {
                name: "encryption_keys",
                status: crate::readiness::CheckStatus::Fail,
                detail: "skipped: database is unavailable to inspect stored keys".to_owned(),
            };
        },
    };
    let inspection = crate::keys::inspect(database, cipher, indexes, mint_keys);
    let Ok(result) = tokio::time::timeout(database_runtime::TRANSACTION_TIMEOUT, inspection).await
    else {
        return crate::readiness::CheckResult {
            name: "encryption_keys",
            status: crate::readiness::CheckStatus::Fail,
            detail: "database key inspection timed out".to_owned(),
        };
    };
    match result {
        Ok(crate::keys::Inspected::Matched) => crate::readiness::CheckResult {
            name: "encryption_keys",
            status: crate::readiness::CheckStatus::Pass,
            detail: "encryption keys, blind-index key and mint seed match database".to_owned(),
        },
        Ok(crate::keys::Inspected::NoKeysets) => crate::readiness::CheckResult {
            name: "encryption_keys",
            status: crate::readiness::CheckStatus::Warn,
            detail: "no mint keysets recorded yet to verify MINT_SEED".to_owned(),
        },
        Ok(crate::keys::Inspected::Uninitialized) => crate::readiness::CheckResult {
            name: "encryption_keys",
            status: crate::readiness::CheckStatus::Warn,
            detail: "key checks are not yet recorded in the database".to_owned(),
        },
        Err(error) => crate::readiness::CheckResult {
            name: "encryption_keys",
            status: crate::readiness::CheckStatus::Fail,
            detail: error.to_string(),
        },
    }
}

fn check_lnd_tls_certificate(
    certificate: Option<&serialmint::lightning::LndTlsCertificate>,
    now: time::OffsetDateTime,
) -> crate::readiness::CheckResult {
    let Some(certificate) = certificate else {
        return crate::readiness::CheckResult {
            name: "lnd_tls_certificate",
            status: crate::readiness::CheckStatus::Fail,
            detail: "skipped: LND_TLS_CERT is missing or invalid".to_owned(),
        };
    };
    let validity = match certificate.validity() {
        Ok(validity) => validity,
        Err(error) => {
            return crate::readiness::CheckResult {
                name: "lnd_tls_certificate",
                status: crate::readiness::CheckStatus::Fail,
                detail: error.to_string(),
            };
        },
    };
    if now.unix_timestamp() < validity.not_before.unix_timestamp() {
        return crate::readiness::CheckResult {
            name: "lnd_tls_certificate",
            status: crate::readiness::CheckStatus::Fail,
            detail: format!("certificate is not valid until {}", format_utc(validity.not_before)),
        };
    }
    if now.unix_timestamp() > validity.not_after.unix_timestamp() {
        return crate::readiness::CheckResult {
            name: "lnd_tls_certificate",
            status: crate::readiness::CheckStatus::Fail,
            detail: format!("certificate expired at {}", format_utc(validity.not_after)),
        };
    }
    let remaining = validity.not_after - now;
    if remaining <= EXPIRY_WARNING_WINDOW {
        return crate::readiness::CheckResult {
            name: "lnd_tls_certificate",
            status: crate::readiness::CheckStatus::Warn,
            detail: format!(
                "certificate expires soon at {} ({} days remaining)",
                format_utc(validity.not_after),
                remaining.whole_days(),
            ),
        };
    }
    crate::readiness::CheckResult {
        name: "lnd_tls_certificate",
        status: crate::readiness::CheckStatus::Pass,
        detail: format!("certificate valid until {}", format_utc(validity.not_after)),
    }
}

async fn check_lnd_probe(
    endpoint: Option<&serialmint::lightning::LndEndpoint>,
    certificate: Option<&serialmint::lightning::LndTlsCertificate>,
    macaroon: Option<crate::environment::Secret<serialmint::lightning::LndMacaroon>>,
    database: DatabaseState<'_>,
) -> crate::readiness::CheckResult {
    let failed = |detail| crate::readiness::CheckResult {
        name: "lnd_probe",
        status: crate::readiness::CheckStatus::Fail,
        detail,
    };
    let (Some(endpoint), Some(certificate), Some(macaroon)) = (endpoint, certificate, macaroon)
    else {
        return failed(
            "skipped: LND_ENDPOINT, LND_TLS_CERT, or LND_MACAROON is missing or invalid".to_owned(),
        );
    };
    let client = match serialmint::lightning::LndClient::connect_lazy(
        endpoint,
        certificate,
        macaroon.into_exposed(),
    ) {
        Ok(client) => client,
        Err(error) => return failed(error.to_string()),
    };
    let node = match client.probe().await {
        Ok(node) => node,
        Err(error) => return failed(error.to_string()),
    };
    if let Err(error) = client.probe_wallet_balance().await {
        return failed(error.to_string());
    }
    let database = match database {
        DatabaseState::Migrated(database) => database,
        DatabaseState::PendingMigrations => {
            return crate::readiness::CheckResult {
                name: "lnd_probe",
                status: crate::readiness::CheckStatus::Warn,
                detail: format!(
                    "LND reachable, synced, and macaroon has all required permissions; \
                     node identity binding waits for migrations (identity_pubkey {})",
                    node.identity_pubkey.to_hex(),
                ),
            };
        },
        DatabaseState::Unavailable => {
            return crate::readiness::CheckResult {
                name: "lnd_probe",
                status: crate::readiness::CheckStatus::Warn,
                detail: "LND reachable but no database to check the node identity".to_owned(),
            };
        },
    };
    let pool = database.pool();
    let inspection = database::within(
        database::Budget::of(1),
        features::mint::inspect_lightning_node(&pool, node.identity_pubkey),
    );
    match tokio::time::timeout(database::TRANSACTION_TIMEOUT, inspection).await {
        Ok(Ok(features::mint::LightningNodeInspection::Matched)) => crate::readiness::CheckResult {
            name: "lnd_probe",
            status: crate::readiness::CheckStatus::Pass,
            detail: "LND identity matches and macaroon has all required permissions".to_owned(),
        },
        Ok(Ok(features::mint::LightningNodeInspection::Unbound)) => crate::readiness::CheckResult {
            name: "lnd_probe",
            status: crate::readiness::CheckStatus::Warn,
            detail: format!(
                "LND reachable but database unbound. Verify identity_pubkey {} before first boot",
                node.identity_pubkey.to_hex(),
            ),
        },
        Ok(Err(error)) => failed(error.to_string()),
        Err(_) => failed("database LND identity inspection timed out".to_owned()),
    }
}

fn format_utc(timestamp: time::OffsetDateTime) -> String {
    timestamp
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| timestamp.unix_timestamp().to_string())
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;

    const SAMPLE_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----
MIIB2jCCAYCgAwIBAgICEAEwCgYIKoZIzj0EAwIwRjEfMB0GA1UECgwWbG5kIGF1
dG9nZW5lcmF0ZWQgY2VydDEjMCEGA1UEAwwac2VyaWFsbWludC10ZXN0LWxuZC1w
aW5uZWQwHhcNMjAwMTAxMDAwMDAwWhcNNDkxMjMxMjM1OTU5WjBGMR8wHQYDVQQK
DBZsbmQgYXV0b2dlbmVyYXRlZCBjZXJ0MSMwIQYDVQQDDBpzZXJpYWxtaW50LXRl
c3QtbG5kLXBpbm5lZDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABBIqqQU6jLpB
2YSueBNRjDE+Q7XV1DNIjtkT3pFRXjU96sKix4aJfCY+xE9i+nfs2gqbV4mIkcxt
reTXqEoeMSGjXjBcMA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/BAQDAgKkMBoG
A1UdEQQTMBGCCWxvY2FsaG9zdIcEfwAAATAdBgNVHQ4EFgQU/Ii7IkCg+TJDZHvo
Btzl19Pa8F8wCgYIKoZIzj0EAwIDSAAwRQIgOhkh5637I01w0UDiw8lElwsqvbgi
olkbfWkBjr3YAr4CIQD0rAqMtNNuA77AXRtPtbWz1IBQtBs9ihqjzFU6P0vIVg==
-----END CERTIFICATE-----
";

    #[test]
    fn tls_certificate_check_reports_pass_warn_and_fail_by_validity_window() {
        let cert: serialmint::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(SAMPLE_CERT_PEM).parse().unwrap();
        let validity = cert.validity().unwrap();

        let at_start = crate::doctor::check_lnd_tls_certificate(Some(&cert), validity.not_before);
        assert_eq!(at_start.status, crate::readiness::CheckStatus::Pass, "{at_start:?}");
        assert!(at_start.detail.contains("2049-12-31T23:59:59Z"), "{at_start:?}");

        let before_warn = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after - crate::doctor::EXPIRY_WARNING_WINDOW - time::Duration::seconds(1),
        );
        assert_eq!(before_warn.status, crate::readiness::CheckStatus::Pass, "{before_warn:?}");

        let at_warn = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after - crate::doctor::EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(at_warn.status, crate::readiness::CheckStatus::Warn, "{at_warn:?}");
        assert!(at_warn.detail.contains("expires soon at 2049-12-31T23:59:59Z"), "{at_warn:?}");

        let at_end = crate::doctor::check_lnd_tls_certificate(Some(&cert), validity.not_after);
        assert_eq!(at_end.status, crate::readiness::CheckStatus::Warn, "{at_end:?}");
        assert!(at_end.detail.contains("2049-12-31T23:59:59Z"), "{at_end:?}");

        let final_second = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after + time::Duration::milliseconds(999),
        );
        assert_eq!(final_second.status, crate::readiness::CheckStatus::Warn);

        let expired = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after + time::Duration::seconds(1),
        );
        assert_eq!(expired.status, crate::readiness::CheckStatus::Fail, "{expired:?}");
        assert!(expired.detail.contains("expired at 2049-12-31T23:59:59Z"), "{expired:?}");

        let not_yet = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_before - time::Duration::seconds(1),
        );
        assert_eq!(not_yet.status, crate::readiness::CheckStatus::Fail, "{not_yet:?}");
        assert!(not_yet.detail.contains("not valid until 2020-01-01T00:00:00Z"), "{not_yet:?}");
    }

    #[test]
    fn postgres_tls_check_validates_modes_hosts_and_custom_ca_expiry() {
        let cert: database_runtime::TlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(SAMPLE_CERT_PEM).parse().unwrap();
        let validity = cert.validity();
        let remote_require =
            database_runtime::Url::parse("postgres://u@db.example.com/db?sslmode=require").unwrap();
        let remote_prefer =
            database_runtime::Url::parse("postgres://u@db.example.com/db?sslmode=prefer").unwrap();
        let remote_disable =
            database_runtime::Url::parse("postgres://u@db.example.com/db?sslmode=disable").unwrap();
        let loopback_prefer =
            database_runtime::Url::parse("postgres://u@127.0.0.1/db?sslmode=prefer").unwrap();
        let unix_prefer =
            database_runtime::Url::parse("postgres://u@%2Fvar%2Frun%2Fpostgresql/db").unwrap();

        let unset = crate::environment::OptionalTlsCertificate::Unset;
        let valid = crate::environment::OptionalTlsCertificate::Valid(cert);
        let invalid = crate::environment::OptionalTlsCertificate::Invalid;

        let missing_url = crate::doctor::check_postgres_tls(None, &unset, validity.not_before);
        assert_eq!(missing_url.status, crate::readiness::CheckStatus::Fail);

        let bad_cert =
            crate::doctor::check_postgres_tls(Some(&remote_require), &invalid, validity.not_before);
        assert_eq!(bad_cert.status, crate::readiness::CheckStatus::Fail);
        assert!(bad_cert.detail.contains("DATABASE_TLS_CERT"));

        let req_sys =
            crate::doctor::check_postgres_tls(Some(&remote_require), &unset, validity.not_before);
        assert_eq!(req_sys.status, crate::readiness::CheckStatus::Pass);

        let req_ca =
            crate::doctor::check_postgres_tls(Some(&remote_require), &valid, validity.not_before);
        assert_eq!(req_ca.status, crate::readiness::CheckStatus::Pass);
        assert!(req_ca.detail.contains("2049-12-31T23:59:59Z"));

        let soon = crate::doctor::check_postgres_tls(
            Some(&remote_require),
            &valid,
            validity.not_after - crate::doctor::EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(soon.status, crate::readiness::CheckStatus::Warn);
        assert!(soon.detail.contains("expires soon"));

        let not_soon = crate::doctor::check_postgres_tls(
            Some(&remote_require),
            &valid,
            validity.not_after - crate::doctor::EXPIRY_WARNING_WINDOW - time::Duration::seconds(1),
        );
        assert_eq!(not_soon.status, crate::readiness::CheckStatus::Pass);

        let at_expiry =
            crate::doctor::check_postgres_tls(Some(&remote_require), &valid, validity.not_after);
        assert_eq!(at_expiry.status, crate::readiness::CheckStatus::Warn);

        let expired = crate::doctor::check_postgres_tls(
            Some(&remote_require),
            &valid,
            validity.not_after + time::Duration::seconds(1),
        );
        assert_eq!(expired.status, crate::readiness::CheckStatus::Fail);
        assert!(expired.detail.contains("expired"));

        let not_yet = crate::doctor::check_postgres_tls(
            Some(&remote_require),
            &valid,
            validity.not_before - time::Duration::seconds(1),
        );
        assert_eq!(not_yet.status, crate::readiness::CheckStatus::Fail);
        assert!(not_yet.detail.contains("not valid until"));

        let rem_pref =
            crate::doctor::check_postgres_tls(Some(&remote_prefer), &unset, validity.not_before);
        assert_eq!(rem_pref.status, crate::readiness::CheckStatus::Warn);

        let rem_pref_soon = crate::doctor::check_postgres_tls(
            Some(&remote_prefer),
            &valid,
            validity.not_after - crate::doctor::EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(rem_pref_soon.status, crate::readiness::CheckStatus::Warn);
        assert!(rem_pref_soon.detail.contains("expires soon"));

        let rem_dis =
            crate::doctor::check_postgres_tls(Some(&remote_disable), &unset, validity.not_before);
        assert_eq!(rem_dis.status, crate::readiness::CheckStatus::Warn);

        let rem_dis_soon = crate::doctor::check_postgres_tls(
            Some(&remote_disable),
            &valid,
            validity.not_after - crate::doctor::EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(rem_dis_soon.status, crate::readiness::CheckStatus::Warn);
        assert!(rem_dis_soon.detail.contains("expires soon"));

        let loop_pref =
            crate::doctor::check_postgres_tls(Some(&loopback_prefer), &unset, validity.not_before);
        assert_eq!(loop_pref.status, crate::readiness::CheckStatus::Pass);

        let loop_pref_ca =
            crate::doctor::check_postgres_tls(Some(&loopback_prefer), &valid, validity.not_before);
        assert_eq!(loop_pref_ca.status, crate::readiness::CheckStatus::Pass);
        assert!(loop_pref_ca.detail.contains("custom CA"));

        let loop_pref_soon = crate::doctor::check_postgres_tls(
            Some(&loopback_prefer),
            &valid,
            validity.not_after - crate::doctor::EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(loop_pref_soon.status, crate::readiness::CheckStatus::Warn);
        assert!(loop_pref_soon.detail.contains("expires soon"));

        let u_pref =
            crate::doctor::check_postgres_tls(Some(&unix_prefer), &unset, validity.not_before);
        assert_eq!(u_pref.status, crate::readiness::CheckStatus::Pass);

        let earlier_cert_pem = "\
-----BEGIN CERTIFICATE-----
MIIBfzCCASWgAwIBAgIUNOpuSKIG1YxlHxg44JEDtPCQaZUwCgYIKoZIzj0EAwIw
FTETMBEGA1UEAwwKZWFybGllci1jYTAeFw0yNjEyMTkyMzQzNDFaFw00MDA4Mjcy
MzQzNDFaMBUxEzARBgNVBAMMCmVhcmxpZXItY2EwWTATBgcqhkjOPQIBBggqhkjO
PQMBBwNCAATUz3CZreSewgZEJZzjcCfDMwfvaKaEGCTZkf5lzhaYdPdL3hb6Rpqy
K62dBMsTxj1jblpGGrhV/p9xbF+G3w2eo1MwUTAdBgNVHQ4EFgQURbfQDE1HUsoU
gp8NimZRSBJYMWEwHwYDVR0jBBgwFoAURbfQDE1HUsoUgp8NimZRSBJYMWEwDwYD
VR0TAQH/BAUwAwEB/zAKBggqhkjOPQQDAgNIADBFAiBpKxCk3Lvpl3yi93wjVu3N
LCu0OeLaok7rDdDKYpUvlQIhAPX7SF+pNKTJqps9+S3BZee/TVRuiQoai3D8+41T
u7DF
-----END CERTIFICATE-----
";
        let earlier_cert: database_runtime::TlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(earlier_cert_pem).parse().unwrap();
        let earlier_validity = earlier_cert.validity();
        for combined in [
            format!("{earlier_cert_pem}{SAMPLE_CERT_PEM}"),
            format!("{SAMPLE_CERT_PEM}{earlier_cert_pem}"),
        ] {
            let bundle: database_runtime::TlsCertificate =
                base64::engine::general_purpose::STANDARD.encode(combined).parse().unwrap();
            let valid_bundle = crate::environment::OptionalTlsCertificate::Valid(bundle);
            let checked = crate::doctor::check_postgres_tls(
                Some(&remote_require),
                &valid_bundle,
                earlier_validity.not_before,
            );
            assert_eq!(checked.status, crate::readiness::CheckStatus::Pass);
            assert!(
                checked.detail.contains("2040-08-27T23:43:41Z"),
                "expected earliest expiry, got: {}",
                checked.detail,
            );
        }
    }

    #[test]
    fn migration_results_distinguish_pending_from_unavailable() {
        let (pass_mig, pass_state) =
            crate::doctor::migrations_check_result(Ok::<_, &str>(Vec::new()));
        assert_eq!(pass_mig.status, crate::readiness::CheckStatus::Pass);
        assert_eq!(pass_state, crate::doctor::MigrationState::Current);
        let (pending_mig, pending_state) =
            crate::doctor::migrations_check_result(Ok::<_, &str>(vec![
                "2026_add_table".to_owned(),
            ]));
        assert_eq!(pending_mig.status, crate::readiness::CheckStatus::Fail);
        assert_eq!(pending_state, crate::doctor::MigrationState::Pending);
        assert!(pending_mig.detail.contains("2026_add_table"), "{pending_mig:?}");
        let (err_mig, err_state) =
            crate::doctor::migrations_check_result(Err("connection refused"));
        assert_eq!(err_mig.status, crate::readiness::CheckStatus::Fail);
        assert_eq!(err_state, crate::doctor::MigrationState::Unavailable);
        assert!(err_mig.detail.contains("connection refused"), "{err_mig:?}");
    }

    #[tokio::test]
    async fn encryption_keys_check_validates_secrets_and_gates_on_database_state() {
        let missing = crate::doctor::check_encryption_keys(
            crate::doctor::DatabaseState::PendingMigrations,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(missing.status, crate::readiness::CheckStatus::Fail, "{missing:?}");
        assert!(missing.detail.contains("missing or invalid"), "{missing:?}");

        let cipher = seal::testing::cipher();
        let indexes = blind_index::testing::indexes();
        let mint_keys = features::keysets::MintKeys::new(cashu::testing::seed()).unwrap();

        let pending = crate::doctor::check_encryption_keys(
            crate::doctor::DatabaseState::PendingMigrations,
            Some(&cipher),
            Some(&indexes),
            Some(&mint_keys),
        )
        .await;
        assert_eq!(pending.status, crate::readiness::CheckStatus::Warn, "{pending:?}");
        assert!(pending.detail.contains("wait for migrations"), "{pending:?}");

        let unavailable = crate::doctor::check_encryption_keys(
            crate::doctor::DatabaseState::Unavailable,
            Some(&cipher),
            Some(&indexes),
            Some(&mint_keys),
        )
        .await;
        assert_eq!(unavailable.status, crate::readiness::CheckStatus::Fail, "{unavailable:?}");
        assert!(unavailable.detail.contains("unavailable"), "{unavailable:?}");
    }

    #[test]
    fn report_status_aggregates_and_serializes_as_text_and_json() {
        let mut report = crate::doctor::DoctorReport {
            checks: std::array::from_fn(|_| crate::readiness::CheckResult {
                name: "environment",
                status: crate::readiness::CheckStatus::Pass,
                detail: "ok".to_owned(),
            }),
        };
        assert_eq!(report.status(), crate::readiness::CheckStatus::Pass);
        report.checks[1] = crate::readiness::CheckResult {
            name: "lnd_tls_certificate",
            status: crate::readiness::CheckStatus::Warn,
            detail: "expires soon".to_owned(),
        };
        assert_eq!(report.status(), crate::readiness::CheckStatus::Warn);

        let mut text = Vec::new();
        report.write_text(&mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.contains("[PASS] environment: ok\n"), "{text}");
        assert!(text.contains("[WARN] lnd_tls_certificate: expires soon\n"), "{text}");

        let mut json = Vec::new();
        report.write_json(&mut json).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(parsed["status"], "warn");
        assert_eq!(parsed["checks"][0]["name"], "environment");
        assert_eq!(parsed["checks"][1]["status"], "warn");
        assert_eq!(parsed["ok"], true);

        report.checks[0].status = crate::readiness::CheckStatus::Fail;
        assert_eq!(report.status(), crate::readiness::CheckStatus::Fail);
        json.clear();
        report.write_json(&mut json).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(parsed["status"], "fail");
        assert_eq!(parsed["ok"], false);
    }
}
