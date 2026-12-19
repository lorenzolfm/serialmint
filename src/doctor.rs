const EXPIRY_WARNING_WINDOW: time::Duration = time::Duration::days(30);

const MIGRATIONS_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum CheckStatus {
    Pass,
    Warn,
    Fail,
}

impl CheckStatus {
    const fn label(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        }
    }
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
struct CheckResult {
    name: &'static str,
    status: CheckStatus,
    detail: String,
}

struct DoctorReport {
    checks: [CheckResult; 8],
}

impl DoctorReport {
    fn status(&self) -> CheckStatus {
        self.checks.iter().map(|check| check.status).fold(CheckStatus::Pass, CheckStatus::max)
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
            status: CheckStatus,
            checks: &'a [CheckResult],
        }
        let status = self.status();
        let report = JsonReport { ok: status != CheckStatus::Fail, status, checks: &self.checks };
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
    if report.status() == CheckStatus::Fail {
        Ok(std::process::ExitCode::FAILURE)
    } else {
        Ok(std::process::ExitCode::SUCCESS)
    }
}

async fn evaluate(settings: crate::environment::DoctorSettings) -> DoctorReport {
    let crate::environment::DoctorSettings {
        errors,
        allow_tracked_dev_keys,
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
    let environment = check_environment(&errors, allow_tracked_dev_keys);
    let registrations = check_cron_and_outbox();
    let postgres_tls = check_postgres_tls(
        database_url.as_ref().map(crate::environment::Secret::expose),
        &database_tls_certificate,
        now,
    );
    let certificate = lnd_tls_certificate.as_ref();
    let tls = check_lnd_tls_certificate(certificate, now);
    let probe = async |database: Option<&database_runtime::Database>| {
        check_lnd_probe(lnd_endpoint.as_ref(), certificate, lnd_macaroon, database).await
    };
    let [capacity, migrations, keys, lnd] = if let Some(database_url) = database_url {
        let (database, close_pool) =
            database_runtime::Database::build(database_url.expose(), crate::databases::COMMAND);
        let (sessions, close_sessions) = database_runtime::Sessions::new(database_url.expose());
        drop(database_url);

        let results = [
            check_postgres_capacity(&sessions, database_pools.as_ref()).await,
            check_migrations(&sessions).await,
            check_encryption_keys(&database, cipher.as_ref(), indexes.as_ref(), mint_keys.as_ref())
                .await,
            probe(Some(&database)).await,
        ];
        close_pool.close();
        close_sessions.close();
        results
    } else {
        let [capacity, migrations, keys] = ["postgres_capacity", "migrations", "encryption_keys"]
            .map(|name| CheckResult {
                name,
                status: CheckStatus::Fail,
                detail: "skipped: DATABASE_URL is missing or invalid".to_owned(),
            });
        [capacity, migrations, keys, probe(None).await]
    };

    DoctorReport {
        checks: [environment, registrations, postgres_tls, capacity, migrations, keys, tls, lnd],
    }
}

fn check_environment(errors: &[String], allow_tracked_dev_keys: bool) -> CheckResult {
    if !errors.is_empty() {
        return CheckResult {
            name: "environment",
            status: CheckStatus::Fail,
            detail: errors.join("; "),
        };
    }
    if allow_tracked_dev_keys {
        return CheckResult {
            name: "environment",
            status: CheckStatus::Warn,
            detail: "all settings valid (ALLOW_TRACKED_DEV_KEYS=true is enabled)".to_owned(),
        };
    }
    CheckResult {
        name: "environment",
        status: CheckStatus::Pass,
        detail: "all settings valid".to_owned(),
    }
}

fn check_cron_and_outbox() -> CheckResult {
    let mut failures = Vec::new();
    if let Err(error) = serialmint::cron::Schedule::new(serialmint::crons::CRONS) {
        failures.push(format!("crons: {error}"));
    }
    if let Err(error) = serialmint::outbox::Outbox::new(serialmint::messages::HANDLERS) {
        failures.push(format!("outbox: {error}"));
    }
    if failures.is_empty() {
        CheckResult {
            name: "cron_and_outbox",
            status: CheckStatus::Pass,
            detail: format!(
                "{} crons and {} outbox handlers registered",
                serialmint::crons::CRONS.len(),
                serialmint::messages::HANDLERS.len(),
            ),
        }
    } else {
        CheckResult {
            name: "cron_and_outbox",
            status: CheckStatus::Fail,
            detail: failures.join("; "),
        }
    }
}

fn check_postgres_tls(
    database_url: Option<&database_runtime::Url>,
    database_tls_certificate: &crate::environment::OptionalTlsCertificate,
    now: time::OffsetDateTime,
) -> CheckResult {
    let fail =
        |detail: String| CheckResult { name: "postgres_tls", status: CheckStatus::Fail, detail };

    let cert_status = match database_tls_certificate {
        crate::environment::OptionalTlsCertificate::Invalid => {
            return fail("skipped: DATABASE_TLS_CERT is invalid".to_owned());
        },
        crate::environment::OptionalTlsCertificate::Unset => None,
        crate::environment::OptionalTlsCertificate::Valid(bundle) => {
            let mut earliest_not_after: Option<time::OffsetDateTime> = None;
            for validity in bundle.validities() {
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
                earliest_not_after = Some(match earliest_not_after {
                    Some(current) if current <= validity.not_after => current,
                    _ => validity.not_after,
                });
            }
            let earliest = earliest_not_after
                .unwrap_or_else(|| unreachable!("TlsCertificate always holds at least one cert"));
            let remaining = earliest - now;
            if remaining <= EXPIRY_WARNING_WINDOW {
                Some((
                    CheckStatus::Warn,
                    format!(
                        "custom CA expires soon at {} ({} days remaining)",
                        format_utc(earliest),
                        remaining.whole_days(),
                    ),
                ))
            } else {
                Some((CheckStatus::Pass, format!("custom CA valid until {}", format_utc(earliest))))
            }
        },
    };

    let Some(database_url) = database_url else {
        return fail("skipped: DATABASE_URL is missing or invalid".to_owned());
    };

    let posture = database_url.tls_posture();
    match (posture.ssl_mode, posture.transport) {
        (database_runtime::SslMode::Require, database_runtime::Transport::Unix) => {
            fail("sslmode=require cannot be used with a Unix socket".to_owned())
        },
        (database_runtime::SslMode::Require, _) => match cert_status {
            Some((CheckStatus::Warn, detail)) => CheckResult {
                name: "postgres_tls",
                status: CheckStatus::Warn,
                detail: format!("sslmode=require; {detail}"),
            },
            Some((_, detail)) => CheckResult {
                name: "postgres_tls",
                status: CheckStatus::Pass,
                detail: format!("sslmode=require ({detail})"),
            },
            None => CheckResult {
                name: "postgres_tls",
                status: CheckStatus::Pass,
                detail: "sslmode=require (system root certificates)".to_owned(),
            },
        },
        (database_runtime::SslMode::Prefer, database_runtime::Transport::Remote) => {
            let detail = match cert_status {
                Some((CheckStatus::Warn, cert_detail)) => format!(
                    "sslmode=prefer on a remote host allows plaintext fallback; set \
                     sslmode=require; {cert_detail}"
                ),
                _ => "sslmode=prefer on a remote host allows plaintext fallback; set \
                      sslmode=require"
                    .to_owned(),
            };
            CheckResult { name: "postgres_tls", status: CheckStatus::Warn, detail }
        },
        (database_runtime::SslMode::Disable, database_runtime::Transport::Remote) => {
            let detail = match cert_status {
                Some((CheckStatus::Warn, cert_detail)) => format!(
                    "sslmode=disable on a remote host uses plaintext; set sslmode=require; \
                     {cert_detail}"
                ),
                _ => "sslmode=disable on a remote host uses plaintext; set sslmode=require"
                    .to_owned(),
            };
            CheckResult { name: "postgres_tls", status: CheckStatus::Warn, detail }
        },
        (mode, transport) => {
            let mode_label = match mode {
                database_runtime::SslMode::Disable => "sslmode=disable",
                database_runtime::SslMode::Prefer => "sslmode=prefer",
                database_runtime::SslMode::Require => "sslmode=require",
            };
            let transport_label = match transport {
                database_runtime::Transport::Unix => "unix socket",
                database_runtime::Transport::Loopback => "loopback",
                database_runtime::Transport::Remote => "remote",
            };
            match cert_status {
                Some((CheckStatus::Warn, cert_detail)) => CheckResult {
                    name: "postgres_tls",
                    status: CheckStatus::Warn,
                    detail: format!("{mode_label} on {transport_label}; {cert_detail}"),
                },
                Some((_, cert_detail)) => CheckResult {
                    name: "postgres_tls",
                    status: CheckStatus::Pass,
                    detail: format!("{mode_label} on {transport_label} ({cert_detail})"),
                },
                None => CheckResult {
                    name: "postgres_tls",
                    status: CheckStatus::Pass,
                    detail: format!("{mode_label} on {transport_label}"),
                },
            }
        },
    }
}

async fn check_postgres_capacity(
    sessions: &database_runtime::Sessions,
    pools: Option<&crate::databases::PoolSizes>,
) -> CheckResult {
    let Some(pools) = pools else {
        return CheckResult {
            name: "postgres_capacity",
            status: CheckStatus::Fail,
            detail: "skipped: database pool settings are invalid".to_owned(),
        };
    };
    match crate::databases::check_capacity(sessions, pools).await {
        Ok(()) => CheckResult {
            name: "postgres_capacity",
            status: CheckStatus::Pass,
            detail: format!(
                "usable connections meet requirement ({} required)",
                pools.connections_required(),
            ),
        },
        Err(error) => {
            CheckResult { name: "postgres_capacity", status: CheckStatus::Fail, detail: error }
        },
    }
}

async fn check_migrations(sessions: &database_runtime::Sessions) -> CheckResult {
    let pending = tokio::time::timeout(MIGRATIONS_WAIT_MAX, sessions.pending_migrations()).await;
    let Ok(pending) = pending else {
        return CheckResult {
            name: "migrations",
            status: CheckStatus::Fail,
            detail: format!("migrations check timed out after {MIGRATIONS_WAIT_MAX:?}"),
        };
    };
    migrations_check_result(pending)
}

fn migrations_check_result(pending: Result<Vec<String>, impl std::fmt::Display>) -> CheckResult {
    match pending {
        Ok(pending) if pending.is_empty() => CheckResult {
            name: "migrations",
            status: CheckStatus::Pass,
            detail: "no pending migrations".to_owned(),
        },
        Ok(pending) => CheckResult {
            name: "migrations",
            status: CheckStatus::Fail,
            detail: format!("pending migrations: {}", pending.join(", ")),
        },
        Err(error) => {
            CheckResult { name: "migrations", status: CheckStatus::Fail, detail: error.to_string() }
        },
    }
}

async fn check_encryption_keys(
    database: &database_runtime::Database,
    cipher: Option<&seal::Cipher>,
    indexes: Option<&blind_index::Indexes>,
    mint_keys: Option<&features::keysets::MintKeys>,
) -> CheckResult {
    let (Some(cipher), Some(indexes), Some(mint_keys)) = (cipher, indexes, mint_keys) else {
        return CheckResult {
            name: "encryption_keys",
            status: CheckStatus::Fail,
            detail: "skipped: missing or invalid CIPHER_KEY_*, BLIND_INDEX_KEY or MINT_SEED"
                .to_owned(),
        };
    };
    let inspection = crate::keys::inspect(database, cipher, indexes, mint_keys);
    let Ok(result) = tokio::time::timeout(database_runtime::TRANSACTION_TIMEOUT, inspection).await
    else {
        return CheckResult {
            name: "encryption_keys",
            status: CheckStatus::Fail,
            detail: "database key inspection timed out".to_owned(),
        };
    };
    match result {
        Ok(crate::keys::Inspected::Matched) => CheckResult {
            name: "encryption_keys",
            status: CheckStatus::Pass,
            detail: "encryption keys, blind-index key and mint seed match database".to_owned(),
        },
        Ok(crate::keys::Inspected::NoKeysets) => CheckResult {
            name: "encryption_keys",
            status: CheckStatus::Warn,
            detail: "no mint keysets recorded yet to verify MINT_SEED".to_owned(),
        },
        Ok(crate::keys::Inspected::Uninitialized) => CheckResult {
            name: "encryption_keys",
            status: CheckStatus::Warn,
            detail: "key checks are not yet recorded in the database".to_owned(),
        },
        Err(error) => CheckResult {
            name: "encryption_keys",
            status: CheckStatus::Fail,
            detail: error.to_string(),
        },
    }
}

fn check_lnd_tls_certificate(
    certificate: Option<&serialmint::lightning::LndTlsCertificate>,
    now: time::OffsetDateTime,
) -> CheckResult {
    let Some(certificate) = certificate else {
        return CheckResult {
            name: "lnd_tls_certificate",
            status: CheckStatus::Fail,
            detail: "skipped: LND_TLS_CERT is missing or invalid".to_owned(),
        };
    };
    let validity = match certificate.validity() {
        Ok(validity) => validity,
        Err(error) => {
            return CheckResult {
                name: "lnd_tls_certificate",
                status: CheckStatus::Fail,
                detail: error.to_string(),
            };
        },
    };
    if now.unix_timestamp() < validity.not_before.unix_timestamp() {
        return CheckResult {
            name: "lnd_tls_certificate",
            status: CheckStatus::Fail,
            detail: format!("certificate is not valid until {}", format_utc(validity.not_before)),
        };
    }
    if now.unix_timestamp() > validity.not_after.unix_timestamp() {
        return CheckResult {
            name: "lnd_tls_certificate",
            status: CheckStatus::Fail,
            detail: format!("certificate expired at {}", format_utc(validity.not_after)),
        };
    }
    let remaining = validity.not_after - now;
    if remaining <= EXPIRY_WARNING_WINDOW {
        return CheckResult {
            name: "lnd_tls_certificate",
            status: CheckStatus::Warn,
            detail: format!(
                "certificate expires soon at {} ({} days remaining)",
                format_utc(validity.not_after),
                remaining.whole_days(),
            ),
        };
    }
    CheckResult {
        name: "lnd_tls_certificate",
        status: CheckStatus::Pass,
        detail: format!("certificate valid until {}", format_utc(validity.not_after)),
    }
}

async fn check_lnd_probe(
    endpoint: Option<&serialmint::lightning::LndEndpoint>,
    certificate: Option<&serialmint::lightning::LndTlsCertificate>,
    macaroon: Option<crate::environment::Secret<serialmint::lightning::LndMacaroon>>,
    database: Option<&database_runtime::Database>,
) -> CheckResult {
    let failed = |detail| CheckResult { name: "lnd_probe", status: CheckStatus::Fail, detail };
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
    let Some(database) = database else {
        return CheckResult {
            name: "lnd_probe",
            status: CheckStatus::Warn,
            detail: "LND reachable but no database to check the node identity".to_owned(),
        };
    };
    let pool = database.pool();
    let inspection = database::within(
        database::Budget::of(1),
        features::mint::inspect_lightning_node(&pool, node.identity_pubkey),
    );
    match tokio::time::timeout(database::TRANSACTION_TIMEOUT, inspection).await {
        Ok(Ok(features::mint::LightningNodeInspection::Matched)) => CheckResult {
            name: "lnd_probe",
            status: CheckStatus::Pass,
            detail: "LND identity matches and macaroon has all required permissions".to_owned(),
        },
        Ok(Ok(features::mint::LightningNodeInspection::Unbound)) => CheckResult {
            name: "lnd_probe",
            status: CheckStatus::Warn,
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
        assert_eq!(at_start.status, crate::doctor::CheckStatus::Pass, "{at_start:?}");
        assert!(at_start.detail.contains("2049-12-31T23:59:59Z"), "{at_start:?}");

        let before_warn = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after - crate::doctor::EXPIRY_WARNING_WINDOW - time::Duration::seconds(1),
        );
        assert_eq!(before_warn.status, crate::doctor::CheckStatus::Pass, "{before_warn:?}");

        let at_warn = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after - crate::doctor::EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(at_warn.status, crate::doctor::CheckStatus::Warn, "{at_warn:?}");
        assert!(at_warn.detail.contains("expires soon at 2049-12-31T23:59:59Z"), "{at_warn:?}");

        let at_end = crate::doctor::check_lnd_tls_certificate(Some(&cert), validity.not_after);
        assert_eq!(at_end.status, crate::doctor::CheckStatus::Warn, "{at_end:?}");
        assert!(at_end.detail.contains("2049-12-31T23:59:59Z"), "{at_end:?}");

        let final_second = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after + time::Duration::milliseconds(999),
        );
        assert_eq!(final_second.status, crate::doctor::CheckStatus::Warn);

        let expired = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after + time::Duration::seconds(1),
        );
        assert_eq!(expired.status, crate::doctor::CheckStatus::Fail, "{expired:?}");
        assert!(expired.detail.contains("expired at 2049-12-31T23:59:59Z"), "{expired:?}");

        let not_yet = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_before - time::Duration::seconds(1),
        );
        assert_eq!(not_yet.status, crate::doctor::CheckStatus::Fail, "{not_yet:?}");
        assert!(not_yet.detail.contains("not valid until 2020-01-01T00:00:00Z"), "{not_yet:?}");
    }

    #[test]
    fn postgres_tls_check_validates_modes_hosts_and_custom_ca_expiry() {
        let cert: database_runtime::TlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(SAMPLE_CERT_PEM).parse().unwrap();
        let validity = cert.validities()[0];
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
        let unix_require = database_runtime::Url::parse(
            "postgres://u@%2Fvar%2Frun%2Fpostgresql/db?sslmode=require",
        )
        .unwrap();

        let unset = crate::environment::OptionalTlsCertificate::Unset;
        let valid = crate::environment::OptionalTlsCertificate::Valid(cert);
        let invalid = crate::environment::OptionalTlsCertificate::Invalid;

        let missing_url = crate::doctor::check_postgres_tls(None, &unset, validity.not_before);
        assert_eq!(missing_url.status, crate::doctor::CheckStatus::Fail);

        let bad_cert =
            crate::doctor::check_postgres_tls(Some(&remote_require), &invalid, validity.not_before);
        assert_eq!(bad_cert.status, crate::doctor::CheckStatus::Fail);
        assert!(bad_cert.detail.contains("DATABASE_TLS_CERT"));

        let req_sys =
            crate::doctor::check_postgres_tls(Some(&remote_require), &unset, validity.not_before);
        assert_eq!(req_sys.status, crate::doctor::CheckStatus::Pass);

        let req_ca =
            crate::doctor::check_postgres_tls(Some(&remote_require), &valid, validity.not_before);
        assert_eq!(req_ca.status, crate::doctor::CheckStatus::Pass);
        assert!(req_ca.detail.contains("2049-12-31T23:59:59Z"));

        let soon = crate::doctor::check_postgres_tls(
            Some(&remote_require),
            &valid,
            validity.not_after - crate::doctor::EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(soon.status, crate::doctor::CheckStatus::Warn);
        assert!(soon.detail.contains("expires soon"));

        let expired = crate::doctor::check_postgres_tls(
            Some(&remote_require),
            &valid,
            validity.not_after + time::Duration::seconds(1),
        );
        assert_eq!(expired.status, crate::doctor::CheckStatus::Fail);
        assert!(expired.detail.contains("expired"));

        let not_yet = crate::doctor::check_postgres_tls(
            Some(&remote_require),
            &valid,
            validity.not_before - time::Duration::seconds(1),
        );
        assert_eq!(not_yet.status, crate::doctor::CheckStatus::Fail);
        assert!(not_yet.detail.contains("not valid until"));

        let rem_pref =
            crate::doctor::check_postgres_tls(Some(&remote_prefer), &unset, validity.not_before);
        assert_eq!(rem_pref.status, crate::doctor::CheckStatus::Warn);

        let rem_dis =
            crate::doctor::check_postgres_tls(Some(&remote_disable), &unset, validity.not_before);
        assert_eq!(rem_dis.status, crate::doctor::CheckStatus::Warn);

        let loop_pref =
            crate::doctor::check_postgres_tls(Some(&loopback_prefer), &unset, validity.not_before);
        assert_eq!(loop_pref.status, crate::doctor::CheckStatus::Pass);

        let u_pref =
            crate::doctor::check_postgres_tls(Some(&unix_prefer), &unset, validity.not_before);
        assert_eq!(u_pref.status, crate::doctor::CheckStatus::Pass);

        let u_req =
            crate::doctor::check_postgres_tls(Some(&unix_require), &unset, validity.not_before);
        assert_eq!(u_req.status, crate::doctor::CheckStatus::Fail);
    }

    #[test]
    fn migration_results_distinguish_pending_from_unavailable() {
        let pass_mig = crate::doctor::migrations_check_result(Ok::<_, &str>(Vec::new()));
        assert_eq!(pass_mig.status, crate::doctor::CheckStatus::Pass);
        let pending_mig = crate::doctor::migrations_check_result(Ok::<_, &str>(vec![
            "2026_add_table".to_owned(),
        ]));
        assert_eq!(pending_mig.status, crate::doctor::CheckStatus::Fail);
        assert!(pending_mig.detail.contains("2026_add_table"), "{pending_mig:?}");
        let err_mig = crate::doctor::migrations_check_result(Err("connection refused"));
        assert_eq!(err_mig.status, crate::doctor::CheckStatus::Fail);
        assert!(err_mig.detail.contains("connection refused"), "{err_mig:?}");
    }

    #[test]
    fn report_status_aggregates_and_serializes_as_text_and_json() {
        let mut report = crate::doctor::DoctorReport {
            checks: std::array::from_fn(|_| crate::doctor::CheckResult {
                name: "environment",
                status: crate::doctor::CheckStatus::Pass,
                detail: "ok".to_owned(),
            }),
        };
        assert_eq!(report.status(), crate::doctor::CheckStatus::Pass);
        report.checks[1] = crate::doctor::CheckResult {
            name: "lnd_tls_certificate",
            status: crate::doctor::CheckStatus::Warn,
            detail: "expires soon".to_owned(),
        };
        assert_eq!(report.status(), crate::doctor::CheckStatus::Warn);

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

        report.checks[0].status = crate::doctor::CheckStatus::Fail;
        assert_eq!(report.status(), crate::doctor::CheckStatus::Fail);
        json.clear();
        report.write_json(&mut json).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(parsed["status"], "fail");
        assert_eq!(parsed["ok"], false);
    }
}
