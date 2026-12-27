const PRED_LOCKS_PER_TRANSACTION_MIN: u32 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CheckStatus {
    Skip,
    Pass,
    Warn,
    Fail,
}

impl CheckStatus {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Skip => "SKIP",
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        }
    }
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CheckResult {
    pub(crate) name: &'static str,
    pub(crate) status: CheckStatus,
    pub(crate) detail: String,
}

pub(crate) fn environment_warnings(
    allow_tracked_dev_keys: bool,
    relying_party: &webauthn::RelyingParty,
    mint_limits: &features::mint::MintLimits,
) -> Vec<&'static str> {
    let mut warnings = Vec::new();
    if allow_tracked_dev_keys {
        warnings.push("ALLOW_TRACKED_DEV_KEYS=true is enabled");
    }
    if relying_party.id() == "localhost" {
        warnings.push("WEBAUTHN_RELYING_PARTY_ID is localhost");
    }
    if relying_party.origin().starts_with("http://") {
        warnings.push("WEBAUTHN_ORIGIN uses plaintext http://");
    }
    if mint_limits.liabilities_max().is_none() {
        warnings.push("MINT_LIABILITIES_MAX is unset, so outstanding ecash has no cap");
    }
    warnings
}

pub(crate) const fn postgres_tls_warning(
    posture: database_runtime::TlsPosture,
) -> Option<&'static str> {
    match posture {
        database_runtime::TlsPosture::Remote(database_runtime::SslMode::Prefer) => Some(
            "DATABASE_URL has sslmode=prefer on a remote host, which allows plaintext PostgreSQL \
             connections; enable TLS on the server, then set sslmode=require",
        ),
        database_runtime::TlsPosture::Remote(database_runtime::SslMode::Disable) => Some(
            "DATABASE_URL has sslmode=disable on a remote host, so PostgreSQL connections are in \
             plaintext; enable TLS on the server, then set sslmode=require",
        ),
        database_runtime::TlsPosture::Remote(database_runtime::SslMode::Require)
        | database_runtime::TlsPosture::Loopback(_)
        | database_runtime::TlsPosture::Unix => None,
    }
}

pub(crate) fn evaluate_environment(
    errors: &[String],
    allow_tracked_dev_keys: bool,
    relying_party: Option<&webauthn::RelyingParty>,
    mint_limits: Option<&features::mint::MintLimits>,
) -> CheckResult {
    if !errors.is_empty() {
        return CheckResult {
            name: "environment",
            status: CheckStatus::Fail,
            detail: errors.join("; "),
        };
    }
    let (Some(relying_party), Some(mint_limits)) = (relying_party, mint_limits) else {
        unreachable!("errors was empty, so the relying party and mint limits parsed");
    };
    let warnings = environment_warnings(allow_tracked_dev_keys, relying_party, mint_limits);
    if !warnings.is_empty() {
        return CheckResult {
            name: "environment",
            status: CheckStatus::Warn,
            detail: format!("all settings valid ({})", warnings.join("; ")),
        };
    }
    CheckResult {
        name: "environment",
        status: CheckStatus::Pass,
        detail: "all settings valid".to_owned(),
    }
}

pub(crate) enum MigrationState {
    Current,
    Pending(String),
    Unavailable(String),
}

impl MigrationState {
    pub(crate) fn into_check(self) -> CheckResult {
        let (status, detail) = match self {
            Self::Current => (CheckStatus::Pass, "no pending migrations".to_owned()),
            Self::Pending(versions) => (
                CheckStatus::Fail,
                format!(
                    "pending migrations: {versions}; start serialmint to apply them automatically"
                ),
            ),
            Self::Unavailable(error) => (CheckStatus::Fail, error),
        };
        CheckResult { name: "migrations", status, detail }
    }
}

pub(crate) async fn check_migrations(sessions: &database_runtime::Sessions) -> MigrationState {
    const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(5);
    match tokio::time::timeout(WAIT_MAX, sessions.pending_migrations()).await {
        Ok(Ok(pending)) if pending.is_empty() => MigrationState::Current,
        Ok(Ok(pending)) => MigrationState::Pending(pending.join(", ")),
        Ok(Err(error)) => MigrationState::Unavailable(error.to_string()),
        Err(_) => {
            MigrationState::Unavailable(format!("migrations check timed out after {WAIT_MAX:?}"))
        },
    }
}

pub(crate) fn evaluate_postgres_probe(
    probe: &database_runtime::lock::PostgresProbe,
    sizes: &crate::databases::PoolSizes,
    migrations: Option<&MigrationState>,
) -> CheckResult {
    let mut failures = Vec::new();
    if probe.in_recovery {
        failures.push("the database is in recovery (read-only replica)".to_owned());
    }
    if !probe.missing_write_privileges.is_empty() {
        failures.push(format!(
            "the database role lacks required write privileges: {}",
            probe.missing_write_privileges.join(", "),
        ));
    }
    if !probe.missing_write_tables.is_empty() {
        let missing = probe.missing_write_tables.join(", ");
        match migrations {
            Some(MigrationState::Current) => failures
                .push(format!("required tables missing despite current migrations: {missing}")),
            Some(MigrationState::Pending(_)) if probe.can_create_in_schema => {},
            Some(MigrationState::Pending(_)) => failures.push(format!(
                "the database role lacks schema CREATE privilege required to run migrations \
                 for missing tables: {missing}"
            )),
            Some(MigrationState::Unavailable(_)) | None => {
                failures.push(format!("cannot verify migrations for missing tables: {missing}"));
            },
        }
    }
    let required = sizes.connections_required();
    if probe.usable_connections < required {
        let pods = sizes.pods_max.get();
        let noun = if pods == 1 { "pod" } else { "pods" };
        failures.push(format!(
            "the database allows {} connections, under the {required} that \
             {pods} {noun} and a command need",
            probe.usable_connections,
        ));
    }
    if !failures.is_empty() {
        return CheckResult {
            name: "postgres_capacity",
            status: CheckStatus::Fail,
            detail: failures.join("; "),
        };
    }
    let mut warnings = Vec::new();
    if probe.max_pred_locks_per_transaction < PRED_LOCKS_PER_TRANSACTION_MIN {
        warnings.push(format!(
            "max_pred_locks_per_transaction is {} (recommended >= \
             {PRED_LOCKS_PER_TRANSACTION_MIN} for SERIALIZABLE)",
            probe.max_pred_locks_per_transaction,
        ));
    }
    if !probe.missing_write_tables.is_empty() {
        warnings.push(format!(
            "table write-privilege checks were skipped until migrations run (missing: {})",
            probe.missing_write_tables.join(", "),
        ));
    }
    let capacity_detail = format!("usable connections meet requirement ({required} required)");
    if !warnings.is_empty() {
        return CheckResult {
            name: "postgres_capacity",
            status: CheckStatus::Warn,
            detail: format!("{}; {capacity_detail}", warnings.join("; ")),
        };
    }
    CheckResult { name: "postgres_capacity", status: CheckStatus::Pass, detail: capacity_detail }
}

pub(crate) async fn check_postgres(
    sessions: &database_runtime::Sessions,
    sizes: &crate::databases::PoolSizes,
) -> CheckResult {
    check_postgres_with_migrations(sessions, sizes, None).await
}

pub(crate) async fn check_postgres_with_migrations(
    sessions: &database_runtime::Sessions,
    sizes: &crate::databases::PoolSizes,
    migrations: Option<&MigrationState>,
) -> CheckResult {
    let probed = probe_postgres(sessions).await;
    match &probed {
        Ok(probe) if migrations.is_none() && !probe.missing_write_tables.is_empty() => {
            let state = check_migrations(sessions).await;
            evaluate_postgres_probe(probe, sizes, Some(&state))
        },
        _ => {
            let probed = probed.as_ref().map_err(String::as_str);
            evaluate_postgres_capacity(probed, sizes, migrations)
        },
    }
}

pub(crate) async fn probe_postgres(
    sessions: &database_runtime::Sessions,
) -> Result<database_runtime::lock::PostgresProbe, String> {
    const WAIT_MAX: std::time::Duration = crate::databases::CAPACITY_WAIT_MAX;
    match tokio::time::timeout(WAIT_MAX, sessions.probe_postgres()).await {
        Ok(Ok(probe)) => Ok(probe),
        Ok(Err(error)) => Err(format!("the database readiness probe: {error}")),
        Err(_) => Err(format!("the database readiness probe: no answer within {WAIT_MAX:?}")),
    }
}

pub(crate) fn evaluate_postgres_capacity(
    probed: Result<&database_runtime::lock::PostgresProbe, &str>,
    sizes: &crate::databases::PoolSizes,
    migrations: Option<&MigrationState>,
) -> CheckResult {
    match probed {
        Ok(probe) => evaluate_postgres_probe(probe, sizes, migrations),
        Err(error) => CheckResult {
            name: "postgres_capacity",
            status: CheckStatus::Fail,
            detail: error.to_owned(),
        },
    }
}

pub(crate) fn disabled_cron_keys(
    schedule: &serialmint::cron::Schedule,
    switches: &[database::queries::crons::Switch],
) -> Vec<&'static str> {
    assert_eq!(switches.len(), schedule.crons().len(), "a switch for each cron");
    schedule
        .crons()
        .iter()
        .zip(switches)
        .filter(|(cron, switch)| !switch.enabled(cron.default_enabled()))
        .map(|(cron, _)| cron.key().get())
        .collect()
}

#[derive(Clone, Copy)]
struct RegistrationCounts {
    crons: usize,
    outbox_handlers: usize,
}

fn format_registrations(counts: RegistrationCounts) -> String {
    let RegistrationCounts { crons, outbox_handlers } = counts;
    let cron_noun = if crons == 1 { "cron" } else { "crons" };
    let handler_noun = if outbox_handlers == 1 { "outbox handler" } else { "outbox handlers" };
    format!("{crons} {cron_noun} and {outbox_handlers} {handler_noun} registered")
}

pub(crate) fn format_cron_and_outbox_registrations() -> String {
    format_registrations(RegistrationCounts {
        crons: serialmint::crons::CRONS.len(),
        outbox_handlers: serialmint::messages::HANDLERS.len(),
    })
}

pub(crate) fn evaluate_cron_and_outbox(disabled_crons: &[&'static str]) -> CheckResult {
    let registered = format_cron_and_outbox_registrations();
    if disabled_crons.is_empty() {
        CheckResult { name: "cron_and_outbox", status: CheckStatus::Pass, detail: registered }
    } else {
        CheckResult {
            name: "cron_and_outbox",
            status: CheckStatus::Warn,
            detail: format!("{registered} (disabled crons: {})", disabled_crons.join(", ")),
        }
    }
}

pub(crate) fn evaluate_operational_controls(
    controls: Result<&features::operational_controls::Snapshot, String>,
) -> CheckResult {
    let result = |status, detail| CheckResult { name: "operational_controls", status, detail };
    let controls = match controls {
        Ok(controls) => controls,
        Err(error) => return result(CheckStatus::Fail, error),
    };
    let active = match (controls.mint_disabled, controls.melt_disabled) {
        (true, true) => "mint_disabled, melt_disabled",
        (true, false) => "mint_disabled",
        (false, true) => "melt_disabled",
        (false, false) => {
            let detail = "minting and melting are enabled".to_owned();
            return result(CheckStatus::Pass, detail);
        },
    };
    result(CheckStatus::Warn, format!("active circuit breakers: {active}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn evaluate_operational_controls_warns_of_each_active_circuit_breaker() {
        let evaluate = |mint_disabled, melt_disabled| {
            let snapshot = features::operational_controls::Snapshot {
                mint_disabled,
                melt_disabled,
                motd: None,
            };
            let check = crate::readiness::evaluate_operational_controls(Ok(&snapshot));
            assert_eq!(check.name, "operational_controls");
            (check.status, check.detail)
        };
        let warn = |detail: &str| (crate::readiness::CheckStatus::Warn, detail.to_owned());
        assert_eq!(
            evaluate(false, false),
            (crate::readiness::CheckStatus::Pass, "minting and melting are enabled".to_owned()),
        );
        assert_eq!(evaluate(true, false), warn("active circuit breakers: mint_disabled"));
        assert_eq!(evaluate(false, true), warn("active circuit breakers: melt_disabled"));
        assert_eq!(
            evaluate(true, true),
            warn("active circuit breakers: mint_disabled, melt_disabled"),
        );

        let failed =
            crate::readiness::evaluate_operational_controls(Err("connection refused".to_owned()));
        assert_eq!(failed.status, crate::readiness::CheckStatus::Fail);
        assert_eq!(failed.detail, "connection refused");
    }

    #[test]
    fn evaluate_environment_reports_pass_warn_and_fail() {
        let prod_rp =
            webauthn::RelyingParty::new("example.com", "https://admin.example.com").unwrap();
        let secure_rp = webauthn::RelyingParty::new("localhost", "https://localhost").unwrap();
        let plain_rp = webauthn::RelyingParty::new("localhost", "http://localhost").unwrap();
        let uncapped = features::mint::MintLimits::DEFAULT;
        let capped = uncapped.with_liabilities_max(std::num::NonZeroU64::new(500_000));

        let pass =
            crate::readiness::evaluate_environment(&[], false, Some(&prod_rp), Some(&capped));
        assert_eq!(pass.status, crate::readiness::CheckStatus::Pass);
        assert_eq!(pass.detail, "all settings valid");

        let no_cap =
            crate::readiness::evaluate_environment(&[], false, Some(&prod_rp), Some(&uncapped));
        assert_eq!(no_cap.status, crate::readiness::CheckStatus::Warn);
        assert!(
            no_cap
                .detail
                .contains("MINT_LIABILITIES_MAX is unset, so outstanding ecash has no cap"),
            "{no_cap:?}"
        );

        let dev_keys =
            crate::readiness::evaluate_environment(&[], true, Some(&prod_rp), Some(&capped));
        assert_eq!(dev_keys.status, crate::readiness::CheckStatus::Warn);
        assert!(dev_keys.detail.contains("ALLOW_TRACKED_DEV_KEYS=true"), "{dev_keys:?}");

        let localhost_only =
            crate::readiness::evaluate_environment(&[], false, Some(&secure_rp), Some(&capped));
        assert_eq!(localhost_only.status, crate::readiness::CheckStatus::Warn);
        assert!(
            localhost_only.detail.contains("WEBAUTHN_RELYING_PARTY_ID is localhost"),
            "{localhost_only:?}"
        );
        assert!(!localhost_only.detail.contains("plaintext http://"), "{localhost_only:?}");

        let localhost_http =
            crate::readiness::evaluate_environment(&[], true, Some(&plain_rp), Some(&uncapped));
        assert_eq!(localhost_http.status, crate::readiness::CheckStatus::Warn);
        assert!(
            localhost_http.detail.contains("ALLOW_TRACKED_DEV_KEYS=true"),
            "{localhost_http:?}"
        );
        assert!(
            localhost_http.detail.contains("WEBAUTHN_RELYING_PARTY_ID is localhost"),
            "{localhost_http:?}"
        );
        assert!(
            localhost_http.detail.contains("WEBAUTHN_ORIGIN uses plaintext http://"),
            "{localhost_http:?}"
        );
        assert!(
            localhost_http
                .detail
                .contains("MINT_LIABILITIES_MAX is unset, so outstanding ecash has no cap"),
            "{localhost_http:?}"
        );

        let fail = crate::readiness::evaluate_environment(
            &["DATABASE_URL: not set".to_owned()],
            true,
            Some(&plain_rp),
            Some(&uncapped),
        );
        assert_eq!(fail.status, crate::readiness::CheckStatus::Fail);
        assert!(fail.detail.contains("DATABASE_URL: not set"), "{fail:?}");

        let unparsed = crate::readiness::evaluate_environment(
            &["MINT_LIABILITIES_MAX: empty".to_owned()],
            false,
            Some(&prod_rp),
            None,
        );
        assert_eq!(unparsed.status, crate::readiness::CheckStatus::Fail);
        assert_eq!(unparsed.detail, "MINT_LIABILITIES_MAX: empty");
    }

    #[test]
    #[should_panic = "errors was empty, so the relying party and mint limits parsed"]
    fn an_environment_missing_mint_limits_without_an_error_is_refused() {
        let relying_party =
            webauthn::RelyingParty::new("example.com", "https://admin.example.com").unwrap();
        let _ = crate::readiness::evaluate_environment(&[], false, Some(&relying_party), None);
    }

    #[test]
    fn postgres_tls_warning_is_for_remote_hosts_that_allow_plaintext() {
        let warning = |url: &str| {
            let url = database_runtime::Url::parse(url).unwrap();
            crate::readiness::postgres_tls_warning(url.tls_posture())
        };
        let prefer = warning("postgres://u@db.example.com/db").unwrap();
        assert!(prefer.contains("sslmode=prefer on a remote host"), "{prefer}");
        let disable = warning("postgres://u@db.example.com/db?sslmode=disable").unwrap();
        assert!(disable.contains("sslmode=disable on a remote host"), "{disable}");
        for quiet in [
            "postgres://u@db.example.com/db?sslmode=require",
            "postgres://u@localhost/db?sslmode=disable",
            "postgres://u@localhost/db?sslmode=prefer",
            "postgres://u@localhost/db?sslmode=require",
            "postgres://u@%2Fvar%2Frun%2Fpostgresql/db",
        ] {
            assert_eq!(warning(quiet), None, "{quiet}");
        }
    }

    #[test]
    fn evaluate_postgres_probe_checks_recovery_privileges_capacity_and_pred_locks() {
        let sizes = crate::databases::PoolSizes::default();
        let required = sizes.connections_required();

        let healthy = database_runtime::lock::PostgresProbe {
            usable_connections: required,
            max_pred_locks_per_transaction: crate::readiness::PRED_LOCKS_PER_TRANSACTION_MIN,
            in_recovery: false,
            missing_write_privileges: Vec::new(),
            missing_write_tables: Vec::new(),
            can_create_in_schema: true,
            transport: database_runtime::Transport::Unix,
        };
        let pass = crate::readiness::evaluate_postgres_probe(&healthy, &sizes, None);
        assert_eq!(pass.status, crate::readiness::CheckStatus::Pass, "{pass:?}");

        let migrated_least_priv = database_runtime::lock::PostgresProbe {
            can_create_in_schema: false,
            ..healthy.clone()
        };
        let pass_least_priv =
            crate::readiness::evaluate_postgres_probe(&migrated_least_priv, &sizes, None);
        assert_eq!(
            pass_least_priv.status,
            crate::readiness::CheckStatus::Pass,
            "{pass_least_priv:?}",
        );

        let low_pred = database_runtime::lock::PostgresProbe {
            max_pred_locks_per_transaction: crate::readiness::PRED_LOCKS_PER_TRANSACTION_MIN - 1,
            ..healthy.clone()
        };
        let warn = crate::readiness::evaluate_postgres_probe(&low_pred, &sizes, None);
        assert_eq!(warn.status, crate::readiness::CheckStatus::Warn, "{warn:?}");
        assert!(warn.detail.contains("max_pred_locks_per_transaction"), "{warn:?}");

        let pending = crate::readiness::MigrationState::Pending("2026_add_table".to_owned());
        let unmigrated_creatable = database_runtime::lock::PostgresProbe {
            missing_write_tables: vec!["keysets".to_owned(), "proofs".to_owned()],
            can_create_in_schema: true,
            ..healthy.clone()
        };
        let unavailable =
            crate::readiness::MigrationState::Unavailable("connection refused".to_owned());
        let failed = crate::readiness::evaluate_postgres_probe(
            &unmigrated_creatable,
            &sizes,
            Some(&unavailable),
        );
        assert_eq!(failed.status, crate::readiness::CheckStatus::Fail, "{failed:?}");
        assert!(failed.detail.contains("cannot verify migrations"), "{failed:?}");
        let error = unavailable.into_check();
        assert_eq!(error.status, crate::readiness::CheckStatus::Fail);
        assert_eq!(error.detail, "connection refused");

        let warn_unmigrated = crate::readiness::evaluate_postgres_probe(
            &unmigrated_creatable,
            &sizes,
            Some(&pending),
        );
        assert_eq!(
            warn_unmigrated.status,
            crate::readiness::CheckStatus::Warn,
            "{warn_unmigrated:?}",
        );
        assert!(
            warn_unmigrated
                .detail
                .contains("table write-privilege checks were skipped until migrations run"),
            "{warn_unmigrated:?}",
        );

        let unmigrated_low_pred = database_runtime::lock::PostgresProbe {
            max_pred_locks_per_transaction: crate::readiness::PRED_LOCKS_PER_TRANSACTION_MIN - 1,
            ..unmigrated_creatable.clone()
        };
        let warn_both =
            crate::readiness::evaluate_postgres_probe(&unmigrated_low_pred, &sizes, Some(&pending));
        assert_eq!(warn_both.status, crate::readiness::CheckStatus::Warn, "{warn_both:?}");
        assert!(warn_both.detail.contains("max_pred_locks_per_transaction"), "{warn_both:?}");
        assert!(
            warn_both
                .detail
                .contains("table write-privilege checks were skipped until migrations run"),
            "{warn_both:?}",
        );

        let unmigrated_no_create = database_runtime::lock::PostgresProbe {
            can_create_in_schema: false,
            ..unmigrated_creatable
        };
        let fail_create = crate::readiness::evaluate_postgres_probe(
            &unmigrated_no_create,
            &sizes,
            Some(&pending),
        );
        assert_eq!(fail_create.status, crate::readiness::CheckStatus::Fail, "{fail_create:?}");
        assert!(fail_create.detail.contains("schema CREATE privilege"), "{fail_create:?}");

        let recovery =
            database_runtime::lock::PostgresProbe { in_recovery: true, ..healthy.clone() };
        let fail_recovery = crate::readiness::evaluate_postgres_probe(&recovery, &sizes, None);
        assert_eq!(fail_recovery.status, crate::readiness::CheckStatus::Fail, "{fail_recovery:?}");
        assert!(fail_recovery.detail.contains("in recovery"), "{fail_recovery:?}");

        let readonly = database_runtime::lock::PostgresProbe {
            missing_write_privileges: vec!["proofs (INSERT)".to_owned()],
            ..healthy.clone()
        };
        let fail_privs = crate::readiness::evaluate_postgres_probe(&readonly, &sizes, None);
        assert_eq!(fail_privs.status, crate::readiness::CheckStatus::Fail, "{fail_privs:?}");
        assert!(fail_privs.detail.contains("proofs (INSERT)"), "{fail_privs:?}");

        let low_conns =
            database_runtime::lock::PostgresProbe { usable_connections: required - 1, ..healthy };
        let fail_conns = crate::readiness::evaluate_postgres_probe(&low_conns, &sizes, None);
        assert_eq!(fail_conns.status, crate::readiness::CheckStatus::Fail, "{fail_conns:?}");
        assert!(fail_conns.detail.contains("connections"), "{fail_conns:?}");
    }

    #[test]
    fn disabled_cron_keys_and_cron_evaluation_report_disabled_switches() {
        static JOBS: [serialmint::cron::Cron; 1] = [serialmint::cron::Cron::new(
            "default-off",
            std::time::Duration::from_mins(1),
            std::time::Duration::from_secs(5),
            false,
            database::Budget::of(0),
            |_, _| Box::pin(async { Ok(serialmint::cron::JobEnd::Finished) }),
        )];
        let schedule = serialmint::cron::Schedule::new(&JOBS).unwrap();
        let switches = [database::queries::crons::Switch::NeverChanged; 2];
        assert_eq!(crate::readiness::disabled_cron_keys(&schedule, &switches), ["default-off"]);

        let schedule = serialmint::cron::Schedule::new(serialmint::crons::CRONS).unwrap();
        let count = schedule.crons().len();
        assert_eq!(count, 8);

        let all_default = vec![database::queries::crons::Switch::NeverChanged; count];
        assert_eq!(
            crate::readiness::disabled_cron_keys(&schedule, &all_default),
            Vec::<&str>::new()
        );

        let pass = crate::readiness::evaluate_cron_and_outbox(&[]);
        assert_eq!(pass.status, crate::readiness::CheckStatus::Pass);
        assert_eq!(
            pass.detail,
            format!(
                "{} crons and {} outbox handlers registered",
                serialmint::crons::CRONS.len(),
                serialmint::messages::HANDLERS.len(),
            ),
        );
        assert_eq!(
            crate::readiness::format_registrations(crate::readiness::RegistrationCounts {
                crons: 0,
                outbox_handlers: 0,
            }),
            "0 crons and 0 outbox handlers registered",
        );
        assert_eq!(
            crate::readiness::format_registrations(crate::readiness::RegistrationCounts {
                crons: 1,
                outbox_handlers: 2,
            }),
            "1 cron and 2 outbox handlers registered",
        );
        assert_eq!(
            crate::readiness::format_registrations(crate::readiness::RegistrationCounts {
                crons: 2,
                outbox_handlers: 1,
            }),
            "2 crons and 1 outbox handler registered",
        );

        let at = time::OffsetDateTime::UNIX_EPOCH;
        let by_public_id = database::types::Uuidv7::new(database::testing::transaction_at(at));
        let mut mixed = all_default;
        mixed[0] = database::queries::crons::Switch::Changed(database::queries::crons::Change {
            enabled: false,
            at,
            by_public_id,
        });
        mixed[2] = database::queries::crons::Switch::Changed(database::queries::crons::Change {
            enabled: true,
            at,
            by_public_id,
        });
        mixed[4] = database::queries::crons::Switch::Changed(database::queries::crons::Change {
            enabled: false,
            at,
            by_public_id,
        });
        let disabled = crate::readiness::disabled_cron_keys(&schedule, &mixed);
        assert_eq!(
            disabled,
            vec![schedule.crons()[0].key().get(), schedule.crons()[4].key().get()]
        );

        let warn = crate::readiness::evaluate_cron_and_outbox(&disabled);
        assert_eq!(warn.status, crate::readiness::CheckStatus::Warn);
        assert!(warn.detail.contains(schedule.crons()[0].key().get()), "{warn:?}");
        assert!(warn.detail.contains(schedule.crons()[4].key().get()), "{warn:?}");
    }

    #[test]
    fn check_status_skip_formats_and_orders_below_pass() {
        assert_eq!(crate::readiness::CheckStatus::Skip.label(), "SKIP");
        assert_eq!(
            serde_json::to_string(&crate::readiness::CheckStatus::Skip).unwrap(),
            "\"skip\""
        );
        assert!(crate::readiness::CheckStatus::Skip < crate::readiness::CheckStatus::Pass);
        assert!(crate::readiness::CheckStatus::Pass < crate::readiness::CheckStatus::Warn);
        assert!(crate::readiness::CheckStatus::Warn < crate::readiness::CheckStatus::Fail);
    }

    #[test]
    fn migration_state_pending_includes_auto_migration_hint() {
        let pending =
            crate::readiness::MigrationState::Pending("2026_add_table".to_owned()).into_check();
        assert_eq!(pending.name, "migrations");
        assert_eq!(pending.status, crate::readiness::CheckStatus::Fail);
        assert_eq!(
            pending.detail,
            "pending migrations: 2026_add_table; start serialmint to apply them automatically"
        );
    }
}
