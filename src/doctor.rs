#[derive(Clone, Copy)]
enum DatabaseState<'a> {
    Migrated(&'a database_runtime::Database),
    PendingMigrations,
    Unavailable,
    Unconfigured,
}

struct DoctorReport {
    checks: [crate::readiness::CheckResult; 9],
}

impl DoctorReport {
    fn new(checks: [crate::readiness::CheckResult; 9]) -> Self {
        let any = |status| checks.iter().any(|check| check.status == status);
        assert!(
            any(crate::readiness::CheckStatus::Fail) || !any(crate::readiness::CheckStatus::Skip),
            "a check was skipped, but none failed to block it"
        );
        Self { checks }
    }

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
        mint_limits,
        database_url,
        database_tls_certificate,
        database_pools,
        cipher,
        indexes,
        mint_keys,
        lnd_endpoint,
        lnd_tls_certificate,
        lnd_macaroon,
        lnd_pay_macaroon,
    } = settings;

    let now = serialmint::clock::now_utc();
    let environment = crate::readiness::evaluate_environment(
        &errors,
        allow_tracked_dev_keys,
        relying_party.as_ref(),
        mint_limits.as_ref(),
    );
    let certificate = lnd_tls_certificate.as_ref();
    let tls = check_lnd_tls_certificate(certificate, now);
    let probe = async |database: DatabaseState<'_>| {
        let endpoint = lnd_endpoint.as_ref();
        check_lnd_probe(endpoint, certificate, lnd_macaroon, lnd_pay_macaroon, database).await
    };
    let database_checks = if let Some(database_url) = database_url {
        let (database, close_pool) =
            database_runtime::Database::build(database_url.expose(), crate::databases::COMMAND);
        let (sessions, close_sessions) = database_runtime::Sessions::new(database_url.expose());
        let posture = database_url.expose().tls_posture();
        drop(database_url);

        let migration_state = crate::readiness::check_migrations(&sessions).await;
        let probed = crate::readiness::probe_postgres(&sessions).await;
        let probed = probed.as_ref().map_err(String::as_str);
        let connected = probed.map(|probe| probe.transport);
        let postgres_tls =
            check_postgres_tls(Some((posture, connected)), &database_tls_certificate, now);
        let capacity = check_postgres_capacity(probed, database_pools.as_ref(), &migration_state);
        let database_state = match migration_state {
            crate::readiness::MigrationState::Current => DatabaseState::Migrated(&database),
            crate::readiness::MigrationState::Pending(_) => DatabaseState::PendingMigrations,
            crate::readiness::MigrationState::Unavailable(_) => DatabaseState::Unavailable,
        };
        let migrations = migration_state.into_check();
        let registrations = check_cron_and_outbox(database_state).await;
        let keys = check_encryption_keys(
            database_state,
            cipher.as_ref(),
            indexes.as_ref(),
            mint_keys.as_ref(),
        )
        .await;
        let controls = check_operational_controls(database_state).await;
        let lnd = probe(database_state).await;
        close_pool.close();
        close_sessions.close();
        [registrations, postgres_tls, capacity, migrations, keys, controls, lnd]
    } else {
        let registrations = check_cron_and_outbox(DatabaseState::Unconfigured).await;
        let postgres_tls = check_postgres_tls(None, &database_tls_certificate, now);
        let [capacity, migrations] =
            ["postgres_capacity", "migrations"].map(|name| crate::readiness::CheckResult {
                name,
                status: crate::readiness::CheckStatus::Skip,
                detail: "DATABASE_URL is missing or invalid".to_owned(),
            });
        let keys = check_encryption_keys(
            DatabaseState::Unconfigured,
            cipher.as_ref(),
            indexes.as_ref(),
            mint_keys.as_ref(),
        )
        .await;
        let controls = check_operational_controls(DatabaseState::Unconfigured).await;
        let lnd = probe(DatabaseState::Unconfigured).await;
        [registrations, postgres_tls, capacity, migrations, keys, controls, lnd]
    };
    let [registrations, postgres_tls, capacity, migrations, keys, controls, lnd] = database_checks;

    DoctorReport::new([
        environment,
        registrations,
        postgres_tls,
        capacity,
        migrations,
        keys,
        controls,
        tls,
        lnd,
    ])
}

async fn check_cron_and_outbox(database: DatabaseState<'_>) -> crate::readiness::CheckResult {
    let result =
        |status, detail| crate::readiness::CheckResult { name: "cron_and_outbox", status, detail };
    let failed = |detail| result(crate::readiness::CheckStatus::Fail, detail);
    let schedule = serialmint::cron::Schedule::new(serialmint::crons::CRONS)
        .map_err(|error| format!("crons: {error}"));
    let outbox = serialmint::outbox::Outbox::new(serialmint::messages::HANDLERS)
        .map_err(|error| format!("outbox: {error}"));
    let schedule = match (schedule, outbox) {
        (Ok(schedule), Ok(_)) => schedule,
        (Err(crons), Err(outbox)) => return failed(format!("{crons}; {outbox}")),
        (Err(error), Ok(_)) | (Ok(_), Err(error)) => return failed(error),
    };
    let database = match database {
        DatabaseState::Migrated(database) => database,
        DatabaseState::PendingMigrations => {
            return result(
                crate::readiness::CheckStatus::Warn,
                format!(
                    "{}; cron switch checks wait for migrations",
                    crate::readiness::format_cron_and_outbox_registrations(),
                ),
            );
        },
        DatabaseState::Unavailable => {
            return result(
                crate::readiness::CheckStatus::Skip,
                format!(
                    "{}; database is unavailable to read cron switches",
                    crate::readiness::format_cron_and_outbox_registrations(),
                ),
            );
        },
        DatabaseState::Unconfigured => {
            return result(
                crate::readiness::CheckStatus::Skip,
                format!(
                    "{}; DATABASE_URL is missing or invalid so cron switches were not read",
                    crate::readiness::format_cron_and_outbox_registrations(),
                ),
            );
        },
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
    database: Option<(database_runtime::TlsPosture, Result<database_runtime::Transport, &str>)>,
    database_tls_certificate: &crate::environment::OptionalTlsCertificate,
    now: time::OffsetDateTime,
) -> crate::readiness::CheckResult {
    let result =
        |status, detail| crate::readiness::CheckResult { name: "postgres_tls", status, detail };
    let fail = |detail| result(crate::readiness::CheckStatus::Fail, detail);
    let skip = |detail| result(crate::readiness::CheckStatus::Skip, detail);

    let certificate = match database_tls_certificate {
        crate::environment::OptionalTlsCertificate::Invalid => {
            return skip("DATABASE_TLS_CERT is invalid".to_owned());
        },
        crate::environment::OptionalTlsCertificate::Unset => None,
        crate::environment::OptionalTlsCertificate::Valid(bundle) => {
            let assessment = bundle.assess_validity(now);
            let status = tls_bundle_status(assessment);
            let detail = describe_tls_bundle(assessment, TlsBundleKind::PostgresCa);
            if status == crate::readiness::CheckStatus::Fail {
                return fail(detail);
            }
            Some((status, detail))
        },
    };

    let Some((posture, connected)) = database else {
        return skip("DATABASE_URL is missing or invalid".to_owned());
    };

    let (status, detail) = match posture {
        database_runtime::TlsPosture::Unix => {
            (crate::readiness::CheckStatus::Pass, "unix socket".to_owned())
        },
        database_runtime::TlsPosture::Loopback(database_runtime::SslMode::Prefer) => (
            crate::readiness::CheckStatus::Pass,
            format!("sslmode=prefer on a loopback host {}", describe_preferred_tls(connected)),
        ),
        database_runtime::TlsPosture::Loopback(
            mode @ (database_runtime::SslMode::Disable | database_runtime::SslMode::Require),
        ) => (
            crate::readiness::CheckStatus::Pass,
            format!("sslmode={} on a loopback host", mode.name()),
        ),
        database_runtime::TlsPosture::Remote(database_runtime::SslMode::Require) => {
            (crate::readiness::CheckStatus::Pass, "sslmode=require on a remote host".to_owned())
        },
        database_runtime::TlsPosture::Remote(database_runtime::SslMode::Prefer) => (
            crate::readiness::CheckStatus::Warn,
            format!(
                "sslmode=prefer on a remote host {}; {}",
                describe_preferred_tls(connected),
                match connected {
                    Ok(database_runtime::Transport::Tls) => {
                        "plaintext fallback is still allowed, so set sslmode=require"
                    },
                    Ok(
                        database_runtime::Transport::Plaintext | database_runtime::Transport::Unix,
                    ) => "enable TLS on the server, then set sslmode=require",
                    Err(_) => "set sslmode=require once a connection negotiates TLS",
                },
            ),
        ),
        database_runtime::TlsPosture::Remote(database_runtime::SslMode::Disable) => (
            crate::readiness::CheckStatus::Warn,
            "sslmode=disable on a remote host uses plaintext; enable TLS on the server, then set \
             sslmode=require"
                .to_owned(),
        ),
    };
    match certificate {
        Some((certificate_status, certificate_detail)) => {
            result(status.max(certificate_status), format!("{detail}; {certificate_detail}"))
        },
        None => result(status, detail),
    }
}

fn describe_preferred_tls(connected: Result<database_runtime::Transport, &str>) -> String {
    match connected {
        Ok(database_runtime::Transport::Tls) => "negotiated TLS".to_owned(),
        Ok(database_runtime::Transport::Plaintext) => "fell back to plaintext".to_owned(),
        Ok(database_runtime::Transport::Unix) => "connected over a unix socket instead".to_owned(),
        Err(error) => format!("allows plaintext fallback (live TLS state unknown: {error})"),
    }
}

const fn tls_bundle_status(
    assessment: database_runtime::TlsBundleValidity,
) -> crate::readiness::CheckStatus {
    match assessment {
        database_runtime::TlsBundleValidity::Active { active, expired, .. } => {
            if expired.is_some() || active.soonest.expires_soon() {
                crate::readiness::CheckStatus::Warn
            } else {
                crate::readiness::CheckStatus::Pass
            }
        },
        database_runtime::TlsBundleValidity::Expired(_)
        | database_runtime::TlsBundleValidity::NotYetValid(_)
        | database_runtime::TlsBundleValidity::ExpiredAndNotYetValid { .. } => {
            crate::readiness::CheckStatus::Fail
        },
    }
}

#[derive(Clone, Copy)]
enum TlsBundleKind {
    PostgresCa,
    PinnedLnd,
}

struct TlsBundleWording {
    single_active_prefix: &'static str,
    single_unusable_prefix: &'static str,
    unusable_prefix: &'static str,
    count_unit: &'static str,
}

impl TlsBundleKind {
    const fn wording(self) -> TlsBundleWording {
        match self {
            Self::PostgresCa => TlsBundleWording {
                single_active_prefix: "custom CA",
                single_unusable_prefix: "DATABASE_TLS_CERT",
                unusable_prefix: "DATABASE_TLS_CERT has no currently valid certificate",
                count_unit: "in bundle",
            },
            Self::PinnedLnd => TlsBundleWording {
                single_active_prefix: "certificate",
                single_unusable_prefix: "certificate",
                unusable_prefix: "no pinned certificate is currently valid",
                count_unit: "pinned",
            },
        }
    }
}

fn describe_tls_bundle(
    assessment: database_runtime::TlsBundleValidity,
    kind: TlsBundleKind,
) -> String {
    let total = assessment.total();
    assert!(total >= 1);
    let wording = kind.wording();
    let unusable = |detail: &str| {
        assert!(total >= 2);
        assert_ne!(detail, "");
        format!("{} ({total} {}: {detail})", wording.unusable_prefix, wording.count_unit)
    };
    let description = match assessment {
        database_runtime::TlsBundleValidity::Active {
            active,
            expired: None,
            not_yet_valid: None,
        } if active.count.get() == 1 => {
            assert_eq!(total, 1);
            assert_eq!(active.soonest.not_after, active.latest_not_after);
            format!(
                "{} {}",
                wording.single_active_prefix,
                format_active_certificate(active.soonest),
            )
        },
        database_runtime::TlsBundleValidity::Active { active, expired, not_yet_valid } => {
            assert!(total >= 2);
            describe_tls_bundle_multi_active(kind, active, expired, not_yet_valid)
        },
        database_runtime::TlsBundleValidity::Expired(expired) if expired.count.get() == 1 => {
            assert_eq!(total, 1);
            format!(
                "{} expired at {}",
                wording.single_unusable_prefix,
                format_utc(expired.latest_not_after),
            )
        },
        database_runtime::TlsBundleValidity::Expired(expired) => {
            unusable(&format_expired_certificates(expired))
        },
        database_runtime::TlsBundleValidity::NotYetValid(not_yet_valid)
            if not_yet_valid.count.get() == 1 =>
        {
            assert_eq!(total, 1);
            format!(
                "{} is not valid until {}",
                wording.single_unusable_prefix,
                format_utc(not_yet_valid.earliest_not_before),
            )
        },
        database_runtime::TlsBundleValidity::NotYetValid(not_yet_valid) => {
            unusable(&format_not_yet_valid_certificates(not_yet_valid))
        },
        database_runtime::TlsBundleValidity::ExpiredAndNotYetValid { expired, not_yet_valid } => {
            unusable(&format!(
                "{}; {}",
                format_expired_certificates(expired),
                format_not_yet_valid_certificates(not_yet_valid),
            ))
        },
    };
    assert_ne!(description, "");
    description
}

fn describe_tls_bundle_multi_active(
    kind: TlsBundleKind,
    active: database_runtime::ActiveCertificates,
    expired: Option<database_runtime::ExpiredCertificates>,
    not_yet_valid: Option<database_runtime::NotYetValidCertificates>,
) -> String {
    let total =
        database_runtime::TlsBundleValidity::Active { active, expired, not_yet_valid }.total();
    assert!(total >= 2);
    assert!(active.soonest.not_after <= active.latest_not_after);
    let description = match kind {
        TlsBundleKind::PostgresCa => {
            let parts: Vec<String> = expired
                .map(format_expired_certificates)
                .into_iter()
                .chain([format_active_certificates(active)])
                .chain(not_yet_valid.map(format_not_yet_valid_certificates))
                .collect();
            format!("custom CA bundle ({total} certificates): {}", parts.join("; "))
        },
        TlsBundleKind::PinnedLnd => match (active.soonest.expires_soon(), expired, not_yet_valid) {
            (false, None, None) => {
                assert_eq!(active.count.get(), total);
                format!(
                    "{total} pinned certificates valid (soonest expires at {}, latest at {})",
                    format_utc(active.soonest.not_after),
                    format_utc(active.latest_not_after),
                )
            },
            (expires_soon, expired, not_yet_valid) => {
                let active_detail = if expires_soon {
                    format!("valid certificate {}", format_active_certificate(active.soonest))
                } else {
                    format!("{} {}", active.count, format_active_certificate(active.soonest))
                };
                let parts: Vec<String> = expired
                    .map(|expired| {
                        format!(
                            "{} expired certificate still pinned (expired at {})",
                            expired.count,
                            format_utc(expired.latest_not_after),
                        )
                    })
                    .into_iter()
                    .chain([active_detail])
                    .chain(not_yet_valid.map(format_not_yet_valid_certificates))
                    .chain((active.count.get() > 1).then(|| {
                        format!("latest valid until {}", format_utc(active.latest_not_after))
                    }))
                    .collect();
                format!("{total} pinned certificates: {}", parts.join("; "))
            },
        },
    };
    assert_ne!(description, "");
    description
}

fn format_active_certificate(certificate: database_runtime::ActiveCertificate) -> String {
    let not_after = format_utc(certificate.not_after);
    if certificate.expires_soon() {
        format!("expires soon at {not_after} ({} days remaining)", certificate.remaining_days())
    } else {
        format!("valid until {not_after}")
    }
}

fn format_active_certificates(active: database_runtime::ActiveCertificates) -> String {
    let count = active.count.get();
    if count == 1 {
        return format!("1 active {}", format_active_certificate(active.soonest));
    }
    let latest = format_utc(active.latest_not_after);
    if active.soonest.expires_soon() {
        format!(
            "{count} active (soonest {}, latest at {latest})",
            format_active_certificate(active.soonest),
        )
    } else {
        format!(
            "{count} active valid (soonest expires at {}, latest at {latest})",
            format_utc(active.soonest.not_after),
        )
    }
}

fn format_expired_certificates(expired: database_runtime::ExpiredCertificates) -> String {
    format!("{} expired (latest at {})", expired.count, format_utc(expired.latest_not_after))
}

fn format_not_yet_valid_certificates(
    not_yet_valid: database_runtime::NotYetValidCertificates,
) -> String {
    format!(
        "{} not valid until {}",
        not_yet_valid.count,
        format_utc(not_yet_valid.earliest_not_before),
    )
}

fn check_postgres_capacity(
    probed: Result<&database_runtime::lock::PostgresProbe, &str>,
    pools: Option<&crate::databases::PoolSizes>,
    migrations: &crate::readiness::MigrationState,
) -> crate::readiness::CheckResult {
    let Some(pools) = pools else {
        return crate::readiness::CheckResult {
            name: "postgres_capacity",
            status: crate::readiness::CheckStatus::Skip,
            detail: "database pool settings are invalid".to_owned(),
        };
    };
    crate::readiness::evaluate_postgres_capacity(probed, pools, Some(migrations))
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
            status: crate::readiness::CheckStatus::Skip,
            detail: "missing or invalid CIPHER_KEY_*, BLIND_INDEX_KEY or MINT_SEED".to_owned(),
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
                status: crate::readiness::CheckStatus::Skip,
                detail: "database is unavailable to inspect stored keys".to_owned(),
            };
        },
        DatabaseState::Unconfigured => {
            return crate::readiness::CheckResult {
                name: "encryption_keys",
                status: crate::readiness::CheckStatus::Skip,
                detail: "DATABASE_URL is missing or invalid".to_owned(),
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

async fn check_operational_controls(database: DatabaseState<'_>) -> crate::readiness::CheckResult {
    let failed = |detail| crate::readiness::evaluate_operational_controls(Err(detail));
    let database = match database {
        DatabaseState::Migrated(database) => database,
        DatabaseState::PendingMigrations => {
            return crate::readiness::CheckResult {
                name: "operational_controls",
                status: crate::readiness::CheckStatus::Warn,
                detail: "circuit breaker checks wait for migrations".to_owned(),
            };
        },
        DatabaseState::Unavailable => {
            return crate::readiness::CheckResult {
                name: "operational_controls",
                status: crate::readiness::CheckStatus::Skip,
                detail: "database is unavailable to read the circuit breakers".to_owned(),
            };
        },
        DatabaseState::Unconfigured => {
            return crate::readiness::CheckResult {
                name: "operational_controls",
                status: crate::readiness::CheckStatus::Skip,
                detail: "DATABASE_URL is missing or invalid".to_owned(),
            };
        },
    };
    let pool = database.pool();
    let loaded =
        database::within(database::Budget::of(1), features::operational_controls::load(&pool));
    match tokio::time::timeout(database_runtime::TRANSACTION_TIMEOUT, loaded).await {
        Ok(Ok(loaded)) => crate::readiness::evaluate_operational_controls(Ok(&loaded.snapshot)),
        Ok(Err(error)) => failed(error.to_string()),
        Err(_) => failed("database operational controls check timed out".to_owned()),
    }
}

fn check_lnd_tls_certificate(
    certificate: Option<&serialmint::lightning::LndTlsCertificate>,
    now: time::OffsetDateTime,
) -> crate::readiness::CheckResult {
    let result = |status, detail| crate::readiness::CheckResult {
        name: "lnd_tls_certificate",
        status,
        detail,
    };
    let Some(certificate) = certificate else {
        return result(
            crate::readiness::CheckStatus::Skip,
            "LND_TLS_CERT is missing or invalid".to_owned(),
        );
    };
    let assessment = match certificate.assess_validity(now) {
        Ok(assessment) => assessment,
        Err(error) => return result(crate::readiness::CheckStatus::Fail, error.to_string()),
    };
    result(tls_bundle_status(assessment), describe_tls_bundle(assessment, TlsBundleKind::PinnedLnd))
}

async fn check_lnd_probe(
    endpoint: Option<&serialmint::lightning::LndEndpoint>,
    certificate: Option<&serialmint::lightning::LndTlsCertificate>,
    macaroon: Option<crate::environment::Secret<serialmint::lightning::LndMacaroon>>,
    pay_macaroon: Option<crate::environment::Secret<serialmint::lightning::LndMacaroon>>,
    database: DatabaseState<'_>,
) -> crate::readiness::CheckResult {
    let failed = |detail| crate::readiness::CheckResult {
        name: "lnd_probe",
        status: crate::readiness::CheckStatus::Fail,
        detail,
    };
    let (Some(endpoint), Some(certificate), Some(macaroon)) = (endpoint, certificate, macaroon)
    else {
        return crate::readiness::CheckResult {
            name: "lnd_probe",
            status: crate::readiness::CheckStatus::Skip,
            detail: "LND_ENDPOINT, LND_TLS_CERT, or LND_MACAROON is missing or invalid".to_owned(),
        };
    };
    let client = match serialmint::lightning::LndClient::connect_lazy(
        endpoint,
        certificate,
        macaroon.into_exposed(),
    ) {
        Ok(client) => {
            client.with_pay_macaroon(pay_macaroon.map(crate::environment::Secret::into_exposed))
        },
        Err(error) => return failed(error.to_string()),
    };
    let node = match client.probe().await {
        Ok(node) => node,
        Err(error) => return failed(error.to_string()),
    };
    if let Err(error) = client.probe_wallet_balance().await {
        return failed(error.to_string());
    }
    let pay_macaroon_probe = client.probe_pay_macaroon().await;
    let checked = match database {
        DatabaseState::Migrated(database) => {
            let pool = database.pool();
            let inspection = database::within(
                database::Budget::of(1),
                features::mint::inspect_lightning_node(&pool, node.identity_pubkey),
            );
            match tokio::time::timeout(database::TRANSACTION_TIMEOUT, inspection).await {
                Ok(Ok(
                    binding @ (features::mint::LightningNodeInspection::Matched
                    | features::mint::LightningNodeInspection::Unbound),
                )) => check_cursor_bootstrap(&pool, &client, binding, node.identity_pubkey).await,
                Ok(Err(error)) => failed(error.to_string()),
                Err(_) => failed("database LND identity inspection timed out".to_owned()),
            }
        },
        DatabaseState::PendingMigrations => crate::readiness::CheckResult {
            name: "lnd_probe",
            status: crate::readiness::CheckStatus::Warn,
            detail: format!(
                "LND reachable, synced, and macaroon has all required permissions; \
                 node identity binding waits for migrations (identity_pubkey {})",
                node.identity_pubkey.to_hex(),
            ),
        },
        DatabaseState::Unavailable | DatabaseState::Unconfigured => crate::readiness::CheckResult {
            name: "lnd_probe",
            status: crate::readiness::CheckStatus::Warn,
            detail: "LND reachable but no database to check the node identity".to_owned(),
        },
    };
    with_pay_macaroon_probe(checked, pay_macaroon_probe)
}

fn with_pay_macaroon_probe(
    checked: crate::readiness::CheckResult,
    probed: Result<(), serialmint::lightning::LightningError>,
) -> crate::readiness::CheckResult {
    assert_eq!(checked.name, "lnd_probe");
    assert_ne!(checked.status, crate::readiness::CheckStatus::Skip);
    assert_ne!(checked.detail, "");
    let Err(error) = probed else {
        return checked;
    };
    crate::readiness::CheckResult {
        name: checked.name,
        status: crate::readiness::CheckStatus::Fail,
        detail: format!("{}; {error}", checked.detail),
    }
}

async fn check_cursor_bootstrap(
    pool: &database::Pool,
    client: &serialmint::lightning::LndClient,
    binding: features::mint::LightningNodeInspection,
    identity_pubkey: features::melt::NodePubkey,
) -> crate::readiness::CheckResult {
    let failed = |detail| crate::readiness::CheckResult {
        name: "lnd_probe",
        status: crate::readiness::CheckStatus::Fail,
        detail,
    };
    let cursor_state =
        database::within(database::Budget::of(1), features::mint::inspect_cursor_bootstrap(pool));
    let state = match tokio::time::timeout(database::TRANSACTION_TIMEOUT, cursor_state).await {
        Ok(Ok(state)) => state,
        Ok(Err(error)) => return failed(format!("settlement cursor inspection: {error}")),
        Err(_) => return failed("database settlement cursor inspection timed out".to_owned()),
    };
    let blocked = |reason: String| {
        let prefix = match binding {
            features::mint::LightningNodeInspection::Matched => "LND identity matches",
            features::mint::LightningNodeInspection::Unbound => {
                "LND reachable and database unbound"
            },
        };
        failed(format!("{prefix}, but {reason}; see docs/runbooks/disaster-recovery.md"))
    };
    match state {
        features::mint::CursorBootstrapState::AlreadySeeded { .. } => {},
        features::mint::CursorBootstrapState::EmptyWithoutUnpaidQuotes => {
            if let Err(error) = client.discover_settled_tip().await {
                return blocked(format!(
                    "lightning_cursor is empty and startup cannot seed it because LND tip \
                     discovery failed ({error})",
                ));
            }
        },
        features::mint::CursorBootstrapState::EmptyWithUnpaidQuotes => {
            if let Err(error) = client.check_first_settled().await {
                return blocked(format!(
                    "lightning_cursor is empty with unpaid mint_quotes blocking automatic tip \
                     seeding and settle_index 1 is unreachable ({error})",
                ));
            }
        },
    }
    match binding {
        features::mint::LightningNodeInspection::Matched => crate::readiness::CheckResult {
            name: "lnd_probe",
            status: crate::readiness::CheckStatus::Pass,
            detail: "LND identity matches and macaroon has all required permissions".to_owned(),
        },
        features::mint::LightningNodeInspection::Unbound => crate::readiness::CheckResult {
            name: "lnd_probe",
            status: crate::readiness::CheckStatus::Warn,
            detail: format!(
                "LND reachable but database unbound. Verify identity_pubkey {} before first boot",
                identity_pubkey.to_hex(),
            ),
        },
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

    const EXPIRY_WARNING_WINDOW: time::Duration =
        serialmint::lightning::TLS_CERTIFICATE_EXPIRY_WARNING_WINDOW;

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
        let validity = cert.validities().unwrap()[0];

        let at_start = crate::doctor::check_lnd_tls_certificate(Some(&cert), validity.not_before);
        assert_eq!(at_start.status, crate::readiness::CheckStatus::Pass, "{at_start:?}");
        assert_eq!(at_start.detail, "certificate valid until 2049-12-31T23:59:59Z");

        let before_warn = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after - EXPIRY_WARNING_WINDOW - time::Duration::seconds(1),
        );
        assert_eq!(before_warn.status, crate::readiness::CheckStatus::Pass, "{before_warn:?}");

        let at_warn = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after - EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(at_warn.status, crate::readiness::CheckStatus::Warn, "{at_warn:?}");
        assert_eq!(
            at_warn.detail,
            "certificate expires soon at 2049-12-31T23:59:59Z (30 days remaining)"
        );

        let at_end = crate::doctor::check_lnd_tls_certificate(Some(&cert), validity.not_after);
        assert_eq!(at_end.status, crate::readiness::CheckStatus::Warn, "{at_end:?}");
        assert_eq!(
            at_end.detail,
            "certificate expires soon at 2049-12-31T23:59:59Z (0 days remaining)"
        );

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
        assert_eq!(expired.detail, "certificate expired at 2049-12-31T23:59:59Z");

        let not_yet = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_before - time::Duration::seconds(1),
        );
        assert_eq!(not_yet.status, crate::readiness::CheckStatus::Fail, "{not_yet:?}");
        assert_eq!(not_yet.detail, "certificate is not valid until 2020-01-01T00:00:00Z");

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
        let dual: serialmint::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD
                .encode(format!("{earlier_cert_pem}{SAMPLE_CERT_PEM}"))
                .parse()
                .unwrap();
        let validities = dual.validities().unwrap();
        assert_eq!(validities.len(), 2);
        let earlier = validities[0];
        let later = validities[1];

        let both_valid = crate::doctor::check_lnd_tls_certificate(Some(&dual), earlier.not_before);
        assert_eq!(both_valid.status, crate::readiness::CheckStatus::Pass, "{both_valid:?}");
        assert_eq!(
            both_valid.detail,
            "2 pinned certificates valid (soonest expires at 2040-08-27T23:43:41Z, latest at \
             2049-12-31T23:59:59Z)"
        );

        let one_expiring = crate::doctor::check_lnd_tls_certificate(
            Some(&dual),
            earlier.not_after - EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(one_expiring.status, crate::readiness::CheckStatus::Warn, "{one_expiring:?}");
        assert_eq!(
            one_expiring.detail,
            "2 pinned certificates: valid certificate expires soon at 2040-08-27T23:43:41Z (30 \
             days remaining); latest valid until 2049-12-31T23:59:59Z"
        );

        let stale_expired = crate::doctor::check_lnd_tls_certificate(
            Some(&dual),
            earlier.not_after + time::Duration::seconds(1),
        );
        assert_eq!(stale_expired.status, crate::readiness::CheckStatus::Warn, "{stale_expired:?}");
        assert_eq!(
            stale_expired.detail,
            "2 pinned certificates: 1 expired certificate still pinned (expired at \
             2040-08-27T23:43:41Z); 1 valid until 2049-12-31T23:59:59Z"
        );

        let stale_and_expiring = crate::doctor::check_lnd_tls_certificate(
            Some(&dual),
            later.not_after - EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(
            stale_and_expiring.status,
            crate::readiness::CheckStatus::Warn,
            "{stale_and_expiring:?}"
        );
        assert_eq!(
            stale_and_expiring.detail,
            "2 pinned certificates: 1 expired certificate still pinned (expired at \
             2040-08-27T23:43:41Z); valid certificate expires soon at 2049-12-31T23:59:59Z (30 \
             days remaining)"
        );

        let pre_staged_future = crate::doctor::check_lnd_tls_certificate(
            Some(&dual),
            earlier.not_before - time::Duration::seconds(1),
        );
        assert_eq!(
            pre_staged_future.status,
            crate::readiness::CheckStatus::Pass,
            "{pre_staged_future:?}"
        );
        assert_eq!(
            pre_staged_future.detail,
            "2 pinned certificates: 1 valid until 2049-12-31T23:59:59Z; 1 not valid until \
             2026-12-19T23:43:41Z"
        );

        let at_expiry_boundary =
            crate::doctor::check_lnd_tls_certificate(Some(&dual), later.not_after);
        assert_eq!(
            at_expiry_boundary.status,
            crate::readiness::CheckStatus::Warn,
            "{at_expiry_boundary:?}"
        );
        assert_eq!(
            at_expiry_boundary.detail,
            "2 pinned certificates: 1 expired certificate still pinned (expired at \
             2040-08-27T23:43:41Z); valid certificate expires soon at 2049-12-31T23:59:59Z (0 days \
             remaining)"
        );

        let both_expired = crate::doctor::check_lnd_tls_certificate(
            Some(&dual),
            later.not_after + time::Duration::seconds(1),
        );
        assert_eq!(both_expired.status, crate::readiness::CheckStatus::Fail, "{both_expired:?}");
        assert_eq!(
            both_expired.detail,
            "no pinned certificate is currently valid (2 pinned: 2 expired (latest at \
             2049-12-31T23:59:59Z))"
        );

        let both_not_yet = crate::doctor::check_lnd_tls_certificate(
            Some(&dual),
            later.not_before - time::Duration::seconds(1),
        );
        assert_eq!(both_not_yet.status, crate::readiness::CheckStatus::Fail, "{both_not_yet:?}");
        assert_eq!(
            both_not_yet.detail,
            "no pinned certificate is currently valid (2 pinned: 2 not valid until \
             2020-01-01T00:00:00Z)"
        );

        let subsecond_warn = crate::doctor::check_lnd_tls_certificate(
            Some(&cert),
            validity.not_after - EXPIRY_WARNING_WINDOW + time::Duration::milliseconds(500),
        );
        assert_eq!(subsecond_warn.status, crate::readiness::CheckStatus::Warn);
        assert!(subsecond_warn.detail.contains("30 days remaining"), "{subsecond_warn:?}");

        let expired_2021_pem = "\
-----BEGIN CERTIFICATE-----
MIIBsDCCAVegAwIBAgICEAIwCgYIKoZIzj0EAwIwIDEeMBwGA1UEAwwVc2VyaWFs
bWludC10ZXN0LXBnLWNhMB4XDTIwMDEwMTAwMDAwMFoXDTIxMDEwMTAwMDAwMFow
FDESMBAGA1UEAwwJbG9jYWxob3N0MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE
10VQXyc2mOX7on6tSmKE55+ZiIKTu2mIO3sX2YuiWb8qtpBxgLz0Flqsy6XoQY7m
RKzsZ7/1PYCkX/z45m5BdaOBjDCBiTAJBgNVHRMEAjAAMAsGA1UdDwQEAwIHgDAT
BgNVHSUEDDAKBggrBgEFBQcDATAaBgNVHREEEzARgglsb2NhbGhvc3SHBH8AAAEw
HQYDVR0OBBYEFNn+7cwv3ekV2O4aloFRvy1wTTAzMB8GA1UdIwQYMBaAFFuxgcbL
+ReVTmUzYvj6uxtXop9CMAoGCCqGSM49BAMCA0cAMEQCIAUsRUarMLJn9Bnrj80A
bjEJnz2g0JbAcYojSmFmsj3fAiBRHBo+zBwQJDJDX2qpCe2xXq1aRfgU6HmTcv4r
mx1J1A==
-----END CERTIFICATE-----
";
        let gapped: serialmint::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD
                .encode(format!("{expired_2021_pem}{earlier_cert_pem}"))
                .parse()
                .unwrap();
        let gapped_validities = gapped.validities().unwrap();
        let old_cert = gapped_validities[0];
        let future_cert = gapped_validities[1];

        let expiring_with_future = crate::doctor::check_lnd_tls_certificate(
            Some(&gapped),
            old_cert.not_after - time::Duration::days(10),
        );
        assert_eq!(
            expiring_with_future.status,
            crate::readiness::CheckStatus::Warn,
            "{expiring_with_future:?}"
        );
        assert_eq!(
            expiring_with_future.detail,
            "2 pinned certificates: valid certificate expires soon at 2021-01-01T00:00:00Z (10 \
             days remaining); 1 not valid until 2026-12-19T23:43:41Z"
        );

        let expired_and_future = crate::doctor::check_lnd_tls_certificate(
            Some(&gapped),
            old_cert.not_after + time::Duration::days(1),
        );
        assert_eq!(
            expired_and_future.status,
            crate::readiness::CheckStatus::Fail,
            "{expired_and_future:?}"
        );
        assert_eq!(
            expired_and_future.detail,
            "no pinned certificate is currently valid (2 pinned: 1 expired (latest at \
             2021-01-01T00:00:00Z); 1 not valid until 2026-12-19T23:43:41Z)"
        );
        assert!(old_cert.not_after < future_cert.not_before);
    }

    #[test]
    fn postgres_tls_check_validates_modes_hosts_and_custom_ca_expiry() {
        let cert: database_runtime::TlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(SAMPLE_CERT_PEM).parse().unwrap();
        let validity = cert.validities()[0];
        let posture = |url: &str| database_runtime::Url::parse(url).unwrap().tls_posture();
        let tls = Ok(database_runtime::Transport::Tls);
        let plaintext = Ok(database_runtime::Transport::Plaintext);
        let unix = Ok(database_runtime::Transport::Unix);
        let remote_require = (posture("postgres://u@db.example.com/db?sslmode=require"), tls);
        let remote_prefer = (posture("postgres://u@db.example.com/db?sslmode=prefer"), plaintext);
        let remote_disable = (posture("postgres://u@db.example.com/db?sslmode=disable"), plaintext);
        let loopback_prefer = (posture("postgres://u@127.0.0.1/db?sslmode=prefer"), plaintext);
        let unix_prefer = (posture("postgres://u@%2Fvar%2Frun%2Fpostgresql/db"), unix);

        let unset = crate::environment::OptionalTlsCertificate::Unset;
        let valid = crate::environment::OptionalTlsCertificate::Valid(cert);
        let invalid = crate::environment::OptionalTlsCertificate::Invalid;

        let missing_url = crate::doctor::check_postgres_tls(None, &unset, validity.not_before);
        assert_eq!(missing_url.status, crate::readiness::CheckStatus::Skip);

        let bad_cert =
            crate::doctor::check_postgres_tls(Some(remote_require), &invalid, validity.not_before);
        assert_eq!(bad_cert.status, crate::readiness::CheckStatus::Skip);
        assert!(bad_cert.detail.contains("DATABASE_TLS_CERT"));

        let req_sys =
            crate::doctor::check_postgres_tls(Some(remote_require), &unset, validity.not_before);
        assert_eq!(req_sys.status, crate::readiness::CheckStatus::Pass);

        let req_ca =
            crate::doctor::check_postgres_tls(Some(remote_require), &valid, validity.not_before);
        assert_eq!(req_ca.status, crate::readiness::CheckStatus::Pass);
        assert_eq!(
            req_ca.detail,
            "sslmode=require on a remote host; custom CA valid until 2049-12-31T23:59:59Z"
        );

        let soon = crate::doctor::check_postgres_tls(
            Some(remote_require),
            &valid,
            validity.not_after - EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(soon.status, crate::readiness::CheckStatus::Warn);
        assert_eq!(
            soon.detail,
            "sslmode=require on a remote host; custom CA expires soon at 2049-12-31T23:59:59Z (30 \
             days remaining)"
        );

        let not_soon = crate::doctor::check_postgres_tls(
            Some(remote_require),
            &valid,
            validity.not_after - EXPIRY_WARNING_WINDOW - time::Duration::seconds(1),
        );
        assert_eq!(not_soon.status, crate::readiness::CheckStatus::Pass);

        let at_expiry =
            crate::doctor::check_postgres_tls(Some(remote_require), &valid, validity.not_after);
        assert_eq!(at_expiry.status, crate::readiness::CheckStatus::Warn);

        let expired = crate::doctor::check_postgres_tls(
            Some(remote_require),
            &valid,
            validity.not_after + time::Duration::seconds(1),
        );
        assert_eq!(expired.status, crate::readiness::CheckStatus::Fail);
        assert_eq!(expired.detail, "DATABASE_TLS_CERT expired at 2049-12-31T23:59:59Z");

        let not_yet = crate::doctor::check_postgres_tls(
            Some(remote_require),
            &valid,
            validity.not_before - time::Duration::seconds(1),
        );
        assert_eq!(not_yet.status, crate::readiness::CheckStatus::Fail);
        assert_eq!(not_yet.detail, "DATABASE_TLS_CERT is not valid until 2020-01-01T00:00:00Z");

        let rem_pref =
            crate::doctor::check_postgres_tls(Some(remote_prefer), &unset, validity.not_before);
        assert_eq!(rem_pref.status, crate::readiness::CheckStatus::Warn);

        let rem_pref_soon = crate::doctor::check_postgres_tls(
            Some(remote_prefer),
            &valid,
            validity.not_after - EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(rem_pref_soon.status, crate::readiness::CheckStatus::Warn);
        assert!(rem_pref_soon.detail.contains("expires soon"));

        let rem_dis =
            crate::doctor::check_postgres_tls(Some(remote_disable), &unset, validity.not_before);
        assert_eq!(rem_dis.status, crate::readiness::CheckStatus::Warn);

        let rem_dis_soon = crate::doctor::check_postgres_tls(
            Some(remote_disable),
            &valid,
            validity.not_after - EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(rem_dis_soon.status, crate::readiness::CheckStatus::Warn);
        assert!(rem_dis_soon.detail.contains("expires soon"));

        let loop_pref =
            crate::doctor::check_postgres_tls(Some(loopback_prefer), &unset, validity.not_before);
        assert_eq!(loop_pref.status, crate::readiness::CheckStatus::Pass);

        let loop_pref_ca =
            crate::doctor::check_postgres_tls(Some(loopback_prefer), &valid, validity.not_before);
        assert_eq!(loop_pref_ca.status, crate::readiness::CheckStatus::Pass);
        assert!(loop_pref_ca.detail.contains("custom CA"));

        let loop_pref_soon = crate::doctor::check_postgres_tls(
            Some(loopback_prefer),
            &valid,
            validity.not_after - EXPIRY_WARNING_WINDOW,
        );
        assert_eq!(loop_pref_soon.status, crate::readiness::CheckStatus::Warn);
        assert!(loop_pref_soon.detail.contains("expires soon"));

        let u_pref =
            crate::doctor::check_postgres_tls(Some(unix_prefer), &unset, validity.not_before);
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
        let earlier_validity = earlier_cert.validities()[0];
        let expired_2021_pem = "\
-----BEGIN CERTIFICATE-----
MIIBsDCCAVegAwIBAgICEAIwCgYIKoZIzj0EAwIwIDEeMBwGA1UEAwwVc2VyaWFs
bWludC10ZXN0LXBnLWNhMB4XDTIwMDEwMTAwMDAwMFoXDTIxMDEwMTAwMDAwMFow
FDESMBAGA1UEAwwJbG9jYWxob3N0MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE
10VQXyc2mOX7on6tSmKE55+ZiIKTu2mIO3sX2YuiWb8qtpBxgLz0Flqsy6XoQY7m
RKzsZ7/1PYCkX/z45m5BdaOBjDCBiTAJBgNVHRMEAjAAMAsGA1UdDwQEAwIHgDAT
BgNVHSUEDDAKBggrBgEFBQcDATAaBgNVHREEEzARgglsb2NhbGhvc3SHBH8AAAEw
HQYDVR0OBBYEFNn+7cwv3ekV2O4aloFRvy1wTTAzMB8GA1UdIwQYMBaAFFuxgcbL
+ReVTmUzYvj6uxtXop9CMAoGCCqGSM49BAMCA0cAMEQCIAUsRUarMLJn9Bnrj80A
bjEJnz2g0JbAcYojSmFmsj3fAiBRHBo+zBwQJDJDX2qpCe2xXq1aRfgU6HmTcv4r
mx1J1A==
-----END CERTIFICATE-----
";
        let expired_2021_cert: database_runtime::TlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(expired_2021_pem).parse().unwrap();
        let old_validity = expired_2021_cert.validities()[0];

        for combined in [
            format!("{earlier_cert_pem}{SAMPLE_CERT_PEM}"),
            format!("{SAMPLE_CERT_PEM}{earlier_cert_pem}"),
        ] {
            let bundle: database_runtime::TlsCertificate =
                base64::engine::general_purpose::STANDARD.encode(combined).parse().unwrap();
            let valid_bundle = crate::environment::OptionalTlsCertificate::Valid(bundle);
            let checked = crate::doctor::check_postgres_tls(
                Some(remote_require),
                &valid_bundle,
                earlier_validity.not_before,
            );
            assert_eq!(checked.status, crate::readiness::CheckStatus::Pass);
            assert_eq!(
                checked.detail,
                "sslmode=require on a remote host; custom CA bundle (2 certificates): 2 active \
                 valid (soonest expires at 2040-08-27T23:43:41Z, latest at 2049-12-31T23:59:59Z)"
            );

            let active_plus_future = crate::doctor::check_postgres_tls(
                Some(remote_require),
                &valid_bundle,
                validity.not_before + time::Duration::days(1),
            );
            assert_eq!(active_plus_future.status, crate::readiness::CheckStatus::Pass);
            assert_eq!(
                active_plus_future.detail,
                "sslmode=require on a remote host; custom CA bundle (2 certificates): 1 active \
                 valid until 2049-12-31T23:59:59Z; 1 not valid until 2026-12-19T23:43:41Z"
            );

            let active_plus_expired = crate::doctor::check_postgres_tls(
                Some(remote_require),
                &valid_bundle,
                earlier_validity.not_after + time::Duration::seconds(1),
            );
            assert_eq!(active_plus_expired.status, crate::readiness::CheckStatus::Warn);
            assert_eq!(
                active_plus_expired.detail,
                "sslmode=require on a remote host; custom CA bundle (2 certificates): 1 expired \
                 (latest at 2040-08-27T23:43:41Z); 1 active valid until 2049-12-31T23:59:59Z"
            );

            let expiring_two_active = crate::doctor::check_postgres_tls(
                Some(remote_require),
                &valid_bundle,
                earlier_validity.not_after - EXPIRY_WARNING_WINDOW,
            );
            assert_eq!(expiring_two_active.status, crate::readiness::CheckStatus::Warn);
            assert_eq!(
                expiring_two_active.detail,
                "sslmode=require on a remote host; custom CA bundle (2 certificates): 2 active \
                 (soonest expires soon at 2040-08-27T23:43:41Z (30 days remaining), latest at \
                 2049-12-31T23:59:59Z)"
            );

            let expiring_one_active = crate::doctor::check_postgres_tls(
                Some(remote_require),
                &valid_bundle,
                validity.not_after - EXPIRY_WARNING_WINDOW,
            );
            assert_eq!(expiring_one_active.status, crate::readiness::CheckStatus::Warn);
            assert_eq!(
                expiring_one_active.detail,
                "sslmode=require on a remote host; custom CA bundle (2 certificates): 1 expired \
                 (latest at 2040-08-27T23:43:41Z); 1 active expires soon at 2049-12-31T23:59:59Z \
                 (30 days remaining)"
            );

            let all_expired = crate::doctor::check_postgres_tls(
                Some(remote_require),
                &valid_bundle,
                validity.not_after + time::Duration::seconds(1),
            );
            assert_eq!(all_expired.status, crate::readiness::CheckStatus::Fail);
            assert_eq!(
                all_expired.detail,
                "DATABASE_TLS_CERT has no currently valid certificate (2 in bundle: 2 expired \
                 (latest at 2049-12-31T23:59:59Z))"
            );

            let all_future = crate::doctor::check_postgres_tls(
                Some(remote_require),
                &valid_bundle,
                validity.not_before - time::Duration::seconds(1),
            );
            assert_eq!(all_future.status, crate::readiness::CheckStatus::Fail);
            assert_eq!(
                all_future.detail,
                "DATABASE_TLS_CERT has no currently valid certificate (2 in bundle: 2 not valid \
                 until 2020-01-01T00:00:00Z)"
            );
        }

        for gapped_pem in [
            format!("{expired_2021_pem}{earlier_cert_pem}"),
            format!("{earlier_cert_pem}{expired_2021_pem}"),
        ] {
            let gapped: database_runtime::TlsCertificate =
                base64::engine::general_purpose::STANDARD.encode(gapped_pem).parse().unwrap();
            let gapped_bundle = crate::environment::OptionalTlsCertificate::Valid(gapped);
            let expired_and_future = crate::doctor::check_postgres_tls(
                Some(remote_require),
                &gapped_bundle,
                old_validity.not_after + time::Duration::days(1),
            );
            assert_eq!(expired_and_future.status, crate::readiness::CheckStatus::Fail);
            assert_eq!(
                expired_and_future.detail,
                "DATABASE_TLS_CERT has no currently valid certificate (2 in bundle: 1 expired \
                 (latest at 2021-01-01T00:00:00Z); 1 not valid until 2026-12-19T23:43:41Z)"
            );
        }

        let triple: database_runtime::TlsCertificate = base64::engine::general_purpose::STANDARD
            .encode(format!("{expired_2021_pem}{earlier_cert_pem}{SAMPLE_CERT_PEM}"))
            .parse()
            .unwrap();
        let triple_bundle = crate::environment::OptionalTlsCertificate::Valid(triple);
        let triple_warn = crate::doctor::check_postgres_tls(
            Some(remote_require),
            &triple_bundle,
            earlier_validity.not_before + time::Duration::days(1),
        );
        assert_eq!(triple_warn.status, crate::readiness::CheckStatus::Warn);
        assert_eq!(
            triple_warn.detail,
            "sslmode=require on a remote host; custom CA bundle (3 certificates): 1 expired \
             (latest at 2021-01-01T00:00:00Z); 2 active valid (soonest expires at \
             2040-08-27T23:43:41Z, latest at 2049-12-31T23:59:59Z)"
        );
    }

    #[test]
    fn postgres_tls_check_reports_what_sslmode_prefer_negotiated() {
        let check = |url: &str, connected| {
            let posture = database_runtime::Url::parse(url).unwrap().tls_posture();
            let checked = crate::doctor::check_postgres_tls(
                Some((posture, connected)),
                &crate::environment::OptionalTlsCertificate::Unset,
                time::OffsetDateTime::UNIX_EPOCH,
            );
            (checked.status, checked.detail)
        };
        let warn = |detail: &str| (crate::readiness::CheckStatus::Warn, detail.to_owned());
        let pass = |detail: &str| (crate::readiness::CheckStatus::Pass, detail.to_owned());
        let tls = Ok(database_runtime::Transport::Tls);
        let plaintext = Ok(database_runtime::Transport::Plaintext);

        let remote = "postgres://u@db.example.com/db?sslmode=prefer";
        assert_eq!(
            check(remote, tls),
            warn(
                "sslmode=prefer on a remote host negotiated TLS; plaintext fallback is still \
                 allowed, so set sslmode=require"
            ),
        );
        assert_eq!(
            check(remote, plaintext),
            warn(
                "sslmode=prefer on a remote host fell back to plaintext; enable TLS on the \
                 server, then set sslmode=require"
            ),
        );
        assert_eq!(
            check(remote, Err("no answer")),
            warn(
                "sslmode=prefer on a remote host allows plaintext fallback (live TLS state \
                 unknown: no answer); set sslmode=require once a connection negotiates TLS"
            ),
        );
        assert_eq!(
            check(
                "postgres://u@%2Fsocket,db.example.com/db?sslmode=prefer",
                Ok(database_runtime::Transport::Unix),
            ),
            warn(
                "sslmode=prefer on a remote host connected over a unix socket instead; enable \
                 TLS on the server, then set sslmode=require"
            ),
        );

        let loopback = "postgres://u@localhost/db?sslmode=prefer";
        assert_eq!(check(loopback, tls), pass("sslmode=prefer on a loopback host negotiated TLS"),);
        assert_eq!(
            check(loopback, plaintext),
            pass("sslmode=prefer on a loopback host fell back to plaintext"),
        );
        assert_eq!(
            check("postgres://u@localhost/db?sslmode=disable", plaintext),
            pass("sslmode=disable on a loopback host"),
        );
        assert_eq!(
            check("postgres://u@db.example.com/db?sslmode=disable", plaintext),
            warn(
                "sslmode=disable on a remote host uses plaintext; enable TLS on the server, then \
                 set sslmode=require"
            ),
        );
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
        assert_eq!(missing.status, crate::readiness::CheckStatus::Skip, "{missing:?}");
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
        assert_eq!(unavailable.status, crate::readiness::CheckStatus::Skip, "{unavailable:?}");
        assert!(unavailable.detail.contains("unavailable"), "{unavailable:?}");

        let unconfigured = crate::doctor::check_encryption_keys(
            crate::doctor::DatabaseState::Unconfigured,
            Some(&cipher),
            Some(&indexes),
            Some(&mint_keys),
        )
        .await;
        assert_eq!(unconfigured.status, crate::readiness::CheckStatus::Skip, "{unconfigured:?}");
        assert_eq!(unconfigured.detail, "DATABASE_URL is missing or invalid");
    }

    #[tokio::test]
    async fn cron_and_outbox_check_gates_on_database_state() {
        let registered = format!(
            "{} crons and {} outbox handlers registered",
            serialmint::crons::CRONS.len(),
            serialmint::messages::HANDLERS.len(),
        );
        let pending =
            crate::doctor::check_cron_and_outbox(crate::doctor::DatabaseState::PendingMigrations)
                .await;
        assert_eq!(pending.name, "cron_and_outbox");
        assert_eq!(pending.status, crate::readiness::CheckStatus::Warn, "{pending:?}");
        assert_eq!(pending.detail, format!("{registered}; cron switch checks wait for migrations"));

        let unavailable =
            crate::doctor::check_cron_and_outbox(crate::doctor::DatabaseState::Unavailable).await;
        assert_eq!(unavailable.name, "cron_and_outbox");
        assert_eq!(unavailable.status, crate::readiness::CheckStatus::Skip, "{unavailable:?}");
        assert_eq!(
            unavailable.detail,
            format!("{registered}; database is unavailable to read cron switches"),
        );

        let unconfigured =
            crate::doctor::check_cron_and_outbox(crate::doctor::DatabaseState::Unconfigured).await;
        assert_eq!(unconfigured.name, "cron_and_outbox");
        assert_eq!(unconfigured.status, crate::readiness::CheckStatus::Skip, "{unconfigured:?}");
        assert_eq!(
            unconfigured.detail,
            format!(
                "{registered}; DATABASE_URL is missing or invalid so cron switches were not read",
            ),
        );

        let (unreachable, _close_pool) = database_runtime::Database::build(
            &database_runtime::Url::parse("postgres://serialmint@127.0.0.1:1/serialmint").unwrap(),
            crate::databases::COMMAND,
        );
        let failed = crate::doctor::check_cron_and_outbox(crate::doctor::DatabaseState::Migrated(
            &unreachable,
        ))
        .await;
        assert_eq!(failed.name, "cron_and_outbox");
        assert_eq!(failed.status, crate::readiness::CheckStatus::Fail, "{failed:?}");
    }

    #[tokio::test]
    async fn operational_controls_check_gates_on_database_state() {
        let pending = crate::doctor::check_operational_controls(
            crate::doctor::DatabaseState::PendingMigrations,
        )
        .await;
        assert_eq!(pending.name, "operational_controls");
        assert_eq!(pending.status, crate::readiness::CheckStatus::Warn, "{pending:?}");
        assert!(pending.detail.contains("wait for migrations"), "{pending:?}");

        let unavailable =
            crate::doctor::check_operational_controls(crate::doctor::DatabaseState::Unavailable)
                .await;
        assert_eq!(unavailable.name, "operational_controls");
        assert_eq!(unavailable.status, crate::readiness::CheckStatus::Skip, "{unavailable:?}");
        assert!(unavailable.detail.contains("unavailable"), "{unavailable:?}");

        let unconfigured =
            crate::doctor::check_operational_controls(crate::doctor::DatabaseState::Unconfigured)
                .await;
        assert_eq!(unconfigured.name, "operational_controls");
        assert_eq!(unconfigured.status, crate::readiness::CheckStatus::Skip, "{unconfigured:?}");
        assert_eq!(unconfigured.detail, "DATABASE_URL is missing or invalid");

        let (unreachable, _close_pool) = database_runtime::Database::build(
            &database_runtime::Url::parse("postgres://serialmint@127.0.0.1:1/serialmint").unwrap(),
            crate::databases::COMMAND,
        );
        let failed = crate::doctor::check_operational_controls(
            crate::doctor::DatabaseState::Migrated(&unreachable),
        )
        .await;
        assert_eq!(failed.name, "operational_controls");
        assert_eq!(failed.status, crate::readiness::CheckStatus::Fail, "{failed:?}");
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

    #[test]
    fn a_report_shows_each_skip_beside_the_failure_that_blocked_it() {
        let report = crate::doctor::DoctorReport::new(std::array::from_fn(|index| {
            let (name, status, detail) = if index == 0 {
                ("environment", crate::readiness::CheckStatus::Fail, "DATABASE_URL: not set")
            } else {
                ("migrations", crate::readiness::CheckStatus::Skip, "DATABASE_URL is missing")
            };
            crate::readiness::CheckResult { name, status, detail: detail.to_owned() }
        }));
        assert_eq!(report.status(), crate::readiness::CheckStatus::Fail);

        let mut text = Vec::new();
        report.write_text(&mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.contains("[FAIL] environment: DATABASE_URL: not set\n"), "{text}");
        assert!(text.contains("[SKIP] migrations: DATABASE_URL is missing\n"), "{text}");

        let mut json = Vec::new();
        report.write_json(&mut json).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(parsed["status"], "fail");
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["checks"][1]["status"], "skip");
    }

    #[test]
    #[should_panic = "a check was skipped, but none failed to block it"]
    fn a_report_of_a_skip_that_no_failure_explains_is_refused() {
        let _ = crate::doctor::DoctorReport::new(std::array::from_fn(|index| {
            crate::readiness::CheckResult {
                name: "migrations",
                status: if index == 0 {
                    crate::readiness::CheckStatus::Skip
                } else {
                    crate::readiness::CheckStatus::Pass
                },
                detail: "DATABASE_URL is missing".to_owned(),
            }
        }));
    }

    #[tokio::test]
    async fn prerequisite_blocked_checks_report_skip() {
        let missing_cert =
            crate::doctor::check_lnd_tls_certificate(None, time::OffsetDateTime::UNIX_EPOCH);
        assert_eq!(missing_cert.status, crate::readiness::CheckStatus::Skip);
        assert!(missing_cert.detail.contains("LND_TLS_CERT"), "{missing_cert:?}");

        let missing_lnd = crate::doctor::check_lnd_probe(
            None,
            None,
            None,
            None,
            crate::doctor::DatabaseState::Unavailable,
        )
        .await;
        assert_eq!(missing_lnd.status, crate::readiness::CheckStatus::Skip);
        assert!(missing_lnd.detail.contains("LND_ENDPOINT"), "{missing_lnd:?}");

        let invalid_pools = crate::doctor::check_postgres_capacity(
            Err("unavailable"),
            None,
            &crate::readiness::MigrationState::Unavailable("unavailable".to_owned()),
        );
        assert_eq!(invalid_pools.status, crate::readiness::CheckStatus::Skip);
        assert!(invalid_pools.detail.contains("database pool settings"), "{invalid_pools:?}");
    }

    #[test]
    fn pay_macaroon_probe_failure_fails_lnd_probe_and_success_preserves_status() {
        let base = |status, detail: &str| crate::readiness::CheckResult {
            name: "lnd_probe",
            status,
            detail: detail.to_owned(),
        };
        let failure = || {
            serialmint::lightning::LightningError::InvalidConfiguration(
                "LND_PAY_MACAROON failed live ChannelBalance".to_owned(),
            )
        };

        let passed = crate::doctor::with_pay_macaroon_probe(
            base(
                crate::readiness::CheckStatus::Pass,
                "LND identity matches and macaroon has all required permissions",
            ),
            Ok(()),
        );
        assert_eq!(passed.name, "lnd_probe");
        assert_eq!(passed.status, crate::readiness::CheckStatus::Pass, "{passed:?}");
        assert_eq!(passed.detail, "LND identity matches and macaroon has all required permissions");

        let failed_from_pass = crate::doctor::with_pay_macaroon_probe(
            base(
                crate::readiness::CheckStatus::Pass,
                "LND identity matches and macaroon has all required permissions",
            ),
            Err(failure()),
        );
        assert_eq!(failed_from_pass.name, "lnd_probe");
        assert_eq!(
            failed_from_pass.status,
            crate::readiness::CheckStatus::Fail,
            "{failed_from_pass:?}"
        );
        assert!(failed_from_pass.detail.contains("LND identity matches"), "{failed_from_pass:?}");
        assert!(
            failed_from_pass.detail.contains("LND_PAY_MACAROON failed live ChannelBalance"),
            "{failed_from_pass:?}"
        );

        let warned = crate::doctor::with_pay_macaroon_probe(
            base(
                crate::readiness::CheckStatus::Warn,
                "LND reachable but no database to check the node identity",
            ),
            Ok(()),
        );
        assert_eq!(warned.status, crate::readiness::CheckStatus::Warn, "{warned:?}");
        assert_eq!(warned.detail, "LND reachable but no database to check the node identity");

        let failed_from_warn = crate::doctor::with_pay_macaroon_probe(
            base(
                crate::readiness::CheckStatus::Warn,
                "LND reachable but no database to check the node identity",
            ),
            Err(failure()),
        );
        assert_eq!(
            failed_from_warn.status,
            crate::readiness::CheckStatus::Fail,
            "{failed_from_warn:?}"
        );
        assert!(failed_from_warn.detail.contains("no database"), "{failed_from_warn:?}");
        assert!(
            failed_from_warn.detail.contains("LND_PAY_MACAROON failed live ChannelBalance"),
            "{failed_from_warn:?}"
        );

        let failed_from_fail = crate::doctor::with_pay_macaroon_probe(
            base(crate::readiness::CheckStatus::Fail, "LND identity mismatch"),
            Err(failure()),
        );
        assert_eq!(
            failed_from_fail.status,
            crate::readiness::CheckStatus::Fail,
            "{failed_from_fail:?}"
        );
        assert!(failed_from_fail.detail.contains("LND identity mismatch"), "{failed_from_fail:?}");
        assert!(
            failed_from_fail.detail.contains("LND_PAY_MACAROON failed live ChannelBalance"),
            "{failed_from_fail:?}"
        );
    }
}
