use std::io::Write as _;
use tracing::Instrument as _;

mod admin_cli;
mod commands;
mod databases;
mod doctor;
mod environment;
mod keys;
mod leader;
mod migrate;
#[expect(
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    clippy::doc_markdown,
    clippy::struct_field_names,
    clippy::trivially_copy_pass_by_ref,
    dead_code,
    reason = "it is generated, and the CLI and tests call the clients"
)]
mod proto {
    tonic::include_proto!("serialmint.v1");

    pub(crate) mod admin {
        tonic::include_proto!("serialmint.admin.v1");
    }
}
mod readiness;
mod serve;
mod shutdown;
#[cfg(test)]
mod testing;

const _: () =
    assert!(serialmint::cron::FINISHED_WITHIN.as_secs() < crate::shutdown::WAIT_MIN.as_secs());

const _: () =
    assert!(serialmint::outbox::FINISHED_WITHIN.as_nanos() < crate::shutdown::WAIT_MIN.as_nanos());

const _: () = assert!(telemetry::EXPORT_TIMEOUT.as_nanos() < crate::shutdown::FLUSH_MAX.as_nanos());

const LND_TLS_EXPIRY_METRIC: &str = "serialmint.lnd.tls_certificate_remaining_seconds";

const DATABASE_TLS_EXPIRY_METRIC: &str = "serialmint.database.tls_certificate_remaining_seconds";

const TLS_EXPIRY_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_hours(1);

const _: () =
    assert!(TLS_EXPIRY_CHECK_INTERVAL.as_nanos() >= telemetry::METRICS_INTERVAL.as_nanos());

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run().await {
        Ok(code) => code,
        Err(error) => {
            let mut stderr = std::io::stderr();
            let message = error.to_string();
            let mut plain = String::with_capacity(message.len());
            for character in message.chars() {
                match character {
                    '\n' | '\\' | '"' | '\'' => plain.push(character),
                    _ => plain.extend(character.escape_debug()),
                }
            }
            drop(writeln!(stderr, "{plain}"));
            std::process::ExitCode::FAILURE
        },
    }
}

async fn run() -> Result<std::process::ExitCode, Box<dyn std::error::Error>> {
    let command = crate::commands::Command::parse(std::env::args_os().skip(1))?;
    match command {
        crate::commands::Command::Help(topic) => {
            crate::commands::print_help(topic)?;
            Ok(std::process::ExitCode::SUCCESS)
        },
        crate::commands::Command::Version => {
            crate::commands::print_version()?;
            Ok(std::process::ExitCode::SUCCESS)
        },
        crate::commands::Command::Serve => {
            let settings = crate::environment::Settings::read()?;
            Box::pin(serve(settings)).await
        },
        crate::commands::Command::Doctor { json } => Ok(crate::doctor::run(json).await?),
        crate::commands::Command::AdminCreate { solo } => {
            let settings = crate::environment::AdminCreateSettings::read()?;
            crate::commands::admin_create(settings, solo).await?;
            Ok(std::process::ExitCode::SUCCESS)
        },
        crate::commands::Command::AdminDeactivate { yes } => {
            let settings = crate::environment::AdminSettings::read()?;
            crate::commands::admin_deactivate(settings, yes).await?;
            Ok(std::process::ExitCode::SUCCESS)
        },
        crate::commands::Command::AdminRemovePasskeys { yes } => {
            let settings = crate::environment::AdminSettings::read()?;
            crate::commands::admin_remove_passkeys(settings, yes).await?;
            Ok(std::process::ExitCode::SUCCESS)
        },
        crate::commands::Command::AdminSyncPermissions { yes } => {
            let settings = crate::environment::AdminSettings::read()?;
            crate::commands::admin_sync_permissions(settings, yes).await?;
            Ok(std::process::ExitCode::SUCCESS)
        },
        crate::commands::Command::AdminPermissionsMethods => {
            crate::commands::print_permission_methods()?;
            Ok(std::process::ExitCode::SUCCESS)
        },
        crate::commands::Command::AdminClient(request) => {
            Ok(crate::admin_cli::run(*request).await?)
        },
    }
}

fn should_recheck_postgres(status: crate::readiness::CheckStatus, ran: &[String]) -> bool {
    !ran.is_empty() && status == crate::readiness::CheckStatus::Warn
}

async fn serve(
    settings: crate::environment::Settings,
) -> Result<std::process::ExitCode, Box<dyn std::error::Error>> {
    let crate::environment::Settings {
        allow_tracked_dev_keys,
        listeners,
        admin_hasher_slots,
        commit,
        admin_error_floor,
        trusted_proxies,
        quote_limits,
        relying_party,
        database_url,
        database_pools,
        cipher,
        indexes,
        mint_keys,
        lnd_endpoint,
        lnd_tls_certificate,
        lnd_macaroon,
        lnd_pay_macaroon,
        drain_window,
        migrate_wait,
        operator_info,
        mint_limits,
        melt_limits,
        telemetry,
    } = settings;
    let lnd = serialmint::lightning::LndClient::connect_lazy(
        &lnd_endpoint,
        &lnd_tls_certificate,
        lnd_macaroon.into_exposed(),
    )
    .map_err(|error| format!("LND: {error}"))?
    .with_pay_macaroon(lnd_pay_macaroon.map(crate::environment::Secret::into_exposed));
    let (cipher, indexes, mint_keys) =
        (std::sync::Arc::new(cipher), std::sync::Arc::new(indexes), std::sync::Arc::new(mint_keys));
    let schedule = serialmint::cron::Schedule::new(serialmint::crons::CRONS)
        .map_err(|error| format!("crons: {error}"))?;
    let schedule = std::sync::Arc::new(schedule);
    let outbox = serialmint::outbox::Outbox::new(serialmint::messages::HANDLERS)
        .map_err(|error| format!("outbox: {error}"))?;

    let database_tls_certificate = database_url.expose().tls_certificate().cloned();
    let database_tls_posture = database_url.expose().tls_posture();
    let databases = crate::databases::Databases::build(database_url.expose(), &database_pools);
    drop(database_url);

    let telemetry = telemetry::init(telemetry)?;
    let meter = opentelemetry::global::meter(env!("CARGO_PKG_NAME"));
    let lnd_tls_observer = LndTlsExpiryObserver::new(&meter);
    lnd_tls_observer.observe(&lnd_tls_certificate, serialmint::clock::now_utc());
    let database_tls_watcher = database_tls_certificate.map(|certificate| {
        let observer = DatabaseTlsExpiryObserver::new(&meter);
        observer.observe(&certificate, serialmint::clock::now_utc());
        (certificate, observer)
    });
    for warning in
        crate::readiness::environment_warnings(allow_tracked_dev_keys, &relying_party, &mint_limits)
    {
        tracing::warn!("{warning}");
    }
    if let Some(warning) = crate::readiness::postgres_tls_warning(database_tls_posture) {
        tracing::warn!("{warning}");
    }
    let mut watches = serialmint::watch::Builder::new();
    let mint_quote_watch = watches.hub::<features::mint::MintQuoteWatch>();
    let melt_quote_watch = watches.hub::<features::melt::MeltQuoteWatch>();
    let proof_state_watch = watches.hub::<features::swap::ProofStateWatch>();
    let watches = watches.build();
    let ran = 'ran: {
        let failed = |error: &dyn std::fmt::Display| {
            stopped(error);
            Ran::Failed { flush_by: tokio::time::Instant::now() + crate::shutdown::FLUSH_MAX }
        };

        let mut signals = match crate::shutdown::Signals::new() {
            Ok(signals) => signals,
            Err(error) => break 'ran failed(&format!("signals: {error}")),
        };
        let acquired = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            () = tokio::time::sleep(migrate_wait.get()) => {
                break 'ran failed(&format!(
                    "MIGRATE_WAIT_SECONDS={}: timed out waiting for the database migration lock: \
                     another instance may hold it, or the database may not be answering, so check \
                     both before increasing MIGRATE_WAIT_SECONDS",
                    migrate_wait.get().as_secs(),
                ))
            },
            acquired = databases.sessions.acquire(database_runtime::lock::Lock::Migrations) => {
                acquired
            },
        };
        let held = match acquired {
            Ok(held) => held,
            Err(error) => break 'ran failed(&format!("the migrations' lock: {error}")),
        };
        let postgres = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            postgres = crate::readiness::check_postgres(&databases.sessions, &database_pools) => {
                postgres
            },
        };
        match postgres.status {
            crate::readiness::CheckStatus::Pass => {},
            crate::readiness::CheckStatus::Warn => {
                tracing::warn!(detail = %postgres.detail, "database readiness warning");
            },
            crate::readiness::CheckStatus::Skip | crate::readiness::CheckStatus::Fail => {
                break 'ran failed(&postgres.detail);
            },
        }
        let ran = match held.migrate().await {
            Ok(ran) => ran,
            Err(error) => break 'ran failed(&error),
        };
        for version in &ran {
            tracing::info!(%version, "migration run");
        }
        tracing::info!(count = ran.len(), "migrated");
        if should_recheck_postgres(postgres.status, &ran) {
            let migrated = crate::readiness::check_postgres_with_migrations(
                &databases.sessions,
                &database_pools,
                Some(&crate::readiness::MigrationState::Current),
            )
            .await;
            if migrated.status == crate::readiness::CheckStatus::Fail {
                break 'ran failed(&migrated.detail);
            }
        }
        let checked = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            checked = keys::check(&databases.public, &*cipher, &indexes) => checked,
        };
        match checked {
            Ok(checked) => tracing::info!(?checked, "the keys are the database's"),
            Err(error) => break 'ran failed(&error),
        }
        let public_pool = databases.public.pool();
        let keysets_booted = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            booted = database::within(
                database::Budget::of(2),
                features::keysets::boot(&public_pool, &mint_keys),
            )
            .instrument(tracing::info_span!("keyset boot")) => booted,
        };
        match keysets_booted {
            Ok(booted) => tracing::info!(?booted, "the keysets are ready"),
            Err(error) => break 'ran failed(&error),
        }
        let lnd_probed = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            probed = lnd.probe() => probed,
        };
        let lightning_node_info = match lnd_probed {
            Ok(info) => info,
            Err(error) => break 'ran failed(&format!("LND: {error}")),
        };
        let wallet_probed = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            probed = lnd.probe_wallet_balance() => probed,
        };
        if let Err(error) = wallet_probed {
            tracing::warn!(%error, "LND wallet balance probe failed");
        }
        let pay_macaroon_probed = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            probed = lnd.probe_pay_macaroon() => probed,
        };
        if let Err(error) = pay_macaroon_probed {
            tracing::warn!(%error, "LND paying macaroon probe failed");
        }
        let node_checked = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            checked = async {
                let binding = database::within(
                    database::Budget::of(1),
                    features::mint::verify_lightning_node(
                        &public_pool,
                        lightning_node_info.identity_pubkey,
                    ),
                )
                .await
                .map_err(|error| error.to_string())?;
                let cursor_bootstrap = bootstrap_lightning_cursor(&public_pool, &lnd).await?;
                Ok::<_, String>((binding, cursor_bootstrap))
            }
            .instrument(tracing::info_span!("lightning node check")) => checked,
        };
        let (binding, cursor_bootstrap) = match node_checked {
            Ok(checked) => checked,
            Err(error) => break 'ran failed(&error),
        };
        let lnd = serialmint::lightning_calls::Measured::new(lnd, &meter);
        let paying_account = lnd.paying_account().map(|account| {
            let account: std::sync::Arc<dyn features::solvency::PayingAccount> =
                std::sync::Arc::new(account);
            account
        });
        let lnd = std::sync::Arc::new(lnd);
        let lnd_for_solvency = std::sync::Arc::clone(&lnd);
        let reserves: std::sync::Arc<dyn features::solvency::ReserveBalance> = lnd_for_solvency;
        let lightning: std::sync::Arc<dyn serialmint::lightning::Lightning> = lnd;
        tracing::info!(
            network = ?lightning_node_info.network,
            ?binding,
            ?cursor_bootstrap,
            "LND is reachable"
        );
        let cron_switches = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            switches = database::within(
                database::Budget::of(1),
                databases.crons.read(async |connection| {
                    database::queries::crons::switches(connection, schedule.keys()).await
                }),
            )
            .instrument(tracing::info_span!("cron switches")) => switches,
        };
        let cron_switches = match cron_switches {
            Ok(switches) => switches,
            Err(error) => break 'ran failed(&error),
        };
        let disabled_crons = crate::readiness::disabled_cron_keys(&schedule, &cron_switches);
        if !disabled_crons.is_empty() {
            let crons = disabled_crons.join(", ");
            tracing::warn!(
                count = disabled_crons.len(),
                %crons,
                "scheduled background crons are disabled"
            );
        }
        let initial_controls = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            controls = database::within(
                database::Budget::of(1),
                features::operational_controls::load(&public_pool),
            )
            .instrument(tracing::info_span!("operational controls")) => controls,
        };
        let initial_controls = match initial_controls {
            Ok(controls) => controls,
            Err(error) => break 'ran failed(&error),
        };
        let active_breakers = initial_controls.snapshot.active_circuit_breakers();
        if !active_breakers.is_empty() {
            let controls = active_breakers.join(", ");
            tracing::warn!(
                count = active_breakers.len(),
                %controls,
                "circuit breakers are active"
            );
        }
        let operational_controls =
            features::operational_controls::ControlsCache::new(initial_controls);
        let trusted_proxies = std::sync::Arc::new(trusted_proxies);
        let grpc_trusted_proxies = std::sync::Arc::clone(&trusted_proxies);
        let operator_info = std::sync::Arc::new(operator_info);
        let mcp = databases.mcp.as_ref().map(|database| {
            let schedule = std::sync::Arc::clone(&schedule);
            let schedule: std::sync::Arc<dyn features::cron::Schedule> = schedule;
            handlers::mcp::McpState {
                commit,
                database: database.pool(),
                cipher: std::sync::Arc::clone(&cipher),
                crons: handlers::mcp::Crons(schedule),
                outbox_addresses: serialmint::messages::ADDRESSES,
                reserves: std::sync::Arc::clone(&reserves),
                paying_account: paying_account.clone(),
                operator_info: std::sync::Arc::clone(&operator_info),
                mint_limits,
                melt_limits,
                solvency_runs: handlers::mcp::SolvencyRuns::default(),
            }
        });
        let mcp_trusted_proxies = std::sync::Arc::clone(&trusted_proxies);
        let admin = handlers::grpc::admin::AdminState {
            commit,
            database: databases.admin.pool(),
            cipher,
            indexes,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            hasher: std::sync::Arc::new(password::Hasher::new(admin_hasher_slots)),
            error_floor: admin_error_floor,
            trusted_proxies: std::sync::Arc::clone(&trusted_proxies),
            relying_party: std::sync::Arc::new(relying_party),
            schedule: std::sync::Arc::clone(&schedule),
            outbox_addresses: serialmint::messages::ADDRESSES,
            reserves,
            paying_account: paying_account.clone(),
            operator_info: std::sync::Arc::clone(&operator_info),
            operational_controls: operational_controls.clone(),
            mint_limits,
            melt_limits,
        };
        let state = handlers::state::AppState {
            database: public_pool,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info,
            operational_controls: operational_controls.clone(),
            mint_limits,
            melt_limits,
            unix_seconds_now: serialmint::clock::unix_seconds,
            mint_quote_watch,
            melt_quote_watch,
            proof_state_watch,
            lightning_node_info,
            trusted_proxies,
        };
        let bind_all = async {
            let grpc = bind(
                "gRPC",
                crate::environment::listeners::Listener::Grpc.variable(),
                listeners.grpc(),
            )
            .await?;
            let rest = bind(
                "REST",
                crate::environment::listeners::Listener::Rest.variable(),
                listeners.rest(),
            )
            .await?;
            let admin_grpc = bind(
                "admin gRPC",
                crate::environment::listeners::Listener::AdminGrpc.variable(),
                listeners.admin_grpc(),
            )
            .await?;
            let mcp = match listeners.mcp() {
                None => None,
                Some(socket) => Some(
                    bind("MCP", crate::environment::listeners::Listener::Mcp.variable(), socket)
                        .await?,
                ),
            };
            Ok::<_, Box<dyn std::error::Error>>((grpc, rest, admin_grpc, mcp))
        };
        let bound = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            bound = bind_all => bound,
        };
        let (grpc, rest, admin_grpc, mcp_listener) = match bound {
            Ok(listeners) => listeners,
            Err(error) => break 'ran failed(&error),
        };

        let mut tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let grpc_draining = draining.clone();
        tasks.spawn("gRPC", |stop| {
            serve::grpc(grpc, grpc_trusted_proxies, grpc_draining, stop.closed())
        });
        let admin_draining = draining.clone();
        tasks.spawn("admin gRPC", |stop| {
            serve::admin_grpc(admin_grpc, admin, admin_draining, stop.closed())
        });
        assert_eq!(mcp_listener.is_some(), mcp.is_some(), "MCP has a pool where it has a socket");
        if let Some((listener, state)) = mcp_listener.zip(mcp) {
            tasks.spawn("MCP", |stop| {
                serve::mcp(listener, state, mcp_trusted_proxies, stop.closed())
            });
        }
        let (leader_outbox, leader_settlement, leader_sessions) =
            (databases.outbox.clone(), databases.crons.clone(), databases.sessions.clone());
        let (leader_lightning, leader_draining) =
            (std::sync::Arc::clone(&lightning), draining.clone());
        let (cron_context, crons_draining) = (
            serialmint::cron::Context {
                database: databases.crons.clone(),
                lightning: std::sync::Arc::clone(&lightning),
                mint_keys: std::sync::Arc::clone(&mint_keys),
                paying_account,
                mint_limits,
            },
            draining.clone(),
        );
        tasks.spawn("crons", |stop| {
            serialmint::cron::run(schedule, cron_context, crons_draining, stop)
        });
        let outbox_context = serialmint::outbox::Context {
            database: databases.outbox.clone(),
            lightning,
            mint_keys,
        };
        let outbox_sessions = databases.sessions.clone();
        let outbox_addresses = outbox.addresses();
        tasks.spawn("outbox", |stop| {
            serialmint::outbox::run(outbox, outbox_context, outbox_sessions, stop)
        });
        let (watch_database, watch_sessions) =
            (databases.public.clone(), databases.sessions.clone());
        tasks.spawn("watch", |stop| {
            serialmint::watch::run(
                watches,
                operational_controls,
                watch_database,
                watch_sessions,
                stop,
            )
        });
        tasks.spawn("REST", |stop| serve::rest(rest, state, quote_limits, draining, stop.closed()));
        tasks.spawn("leader", |stop| {
            leader::lead(
                leader_outbox,
                leader_settlement,
                leader_lightning,
                leader_sessions,
                outbox_addresses,
                leader_draining,
                stop,
            )
        });
        tasks.spawn("LND TLS expiry", |stop| async move {
            watch_tls_expiry(TLS_EXPIRY_CHECK_INTERVAL, stop, |now| {
                lnd_tls_observer.observe(&lnd_tls_certificate, now);
            })
            .await;
            Ok(())
        });
        if let Some((database_tls_certificate, database_tls_observer)) = database_tls_watcher {
            tasks.spawn("database TLS expiry", |stop| async move {
                watch_tls_expiry(TLS_EXPIRY_CHECK_INTERVAL, stop, |now| {
                    database_tls_observer.observe(&database_tls_certificate, now);
                })
                .await;
                Ok(())
            });
        }

        wait_for_stop(tasks, drain, drain_window, &mut signals).await
    };
    let (code, flush_by) = match ran {
        Ran::Stopped { flush_by } => (std::process::ExitCode::SUCCESS, flush_by),
        Ran::Failed { flush_by } => (std::process::ExitCode::FAILURE, flush_by),
        Ran::Interrupted(signal) => {
            tracing::error!(signal = signal.name(), "a second signal, so the process exits now");
            std::process::exit(1);
        },
    };

    databases.close();
    let within = flush_by.saturating_duration_since(tokio::time::Instant::now());
    if within.is_zero() {
        tracing::warn!("no time left to flush the telemetry");
    }
    let flushed = tokio::task::spawn_blocking(move || telemetry.shutdown(within)).await;
    match flushed {
        Ok(Ok(())) => {},
        Ok(Err(error)) => {
            tracing::warn!(target: telemetry::STDOUT_ALONE, %error, "telemetry left unexported");
        },
        Err(error) => {
            tracing::warn!(target: telemetry::STDOUT_ALONE, %error, "telemetry's shutdown failed");
        },
    }
    Ok(code)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorBootstrapOutcome {
    AlreadySeeded,
    SeededTip(std::num::NonZeroU64),
    SyncedEmptyHistory,
    DeferredToFirstSettled,
}

async fn bootstrap_lightning_cursor(
    pool: &database::Pool,
    lnd: &serialmint::lightning::LndClient,
) -> Result<CursorBootstrapOutcome, String> {
    let state =
        database::within(database::Budget::of(1), features::mint::inspect_cursor_bootstrap(pool))
            .await
            .map_err(|error| format!("the settlement cursor check: {error}"))?;
    match state {
        features::mint::CursorBootstrapState::AlreadySeeded { .. } => {
            Ok(CursorBootstrapOutcome::AlreadySeeded)
        },
        features::mint::CursorBootstrapState::EmptyWithoutUnpaidQuotes => {
            let tip = lnd
                .discover_settled_tip()
                .await
                .map_err(|error| format!("LND tip discovery: {error}"))?;
            let seeded = database::within(
                database::Budget::of(1),
                features::mint::seed_cursor_if_empty(pool, tip),
            )
            .await
            .map_err(|error| format!("the settlement cursor bootstrap: {error}"))?;
            match seeded {
                features::mint::SeedCursorOutcome::Seeded { settle_index, .. } => {
                    Ok(CursorBootstrapOutcome::SeededTip(settle_index))
                },
                features::mint::SeedCursorOutcome::SyncedEmptyHistory { .. } => {
                    Ok(CursorBootstrapOutcome::SyncedEmptyHistory)
                },
                features::mint::SeedCursorOutcome::AlreadySeeded => {
                    Ok(CursorBootstrapOutcome::AlreadySeeded)
                },
                features::mint::SeedCursorOutcome::BlockedByUnpaidQuotes => {
                    verify_unpaid_replay_from_first(lnd).await
                },
            }
        },
        features::mint::CursorBootstrapState::EmptyWithUnpaidQuotes => {
            verify_unpaid_replay_from_first(lnd).await
        },
    }
}

async fn verify_unpaid_replay_from_first(
    lnd: &serialmint::lightning::LndClient,
) -> Result<CursorBootstrapOutcome, String> {
    lnd.check_first_settled().await.map_err(|error| {
        format!(
            "lightning_cursor is empty and unpaid mint_quotes block automatic tip seeding; \
             settle_index 1 is unreachable ({error}); resolve or verify unpaid mint quotes \
             before restarting (see docs/runbooks/disaster-recovery.md)",
        )
    })?;
    tracing::warn!(
        "lightning_cursor is empty with unpaid mint_quotes; skipping automatic tip seeding so \
         settlement replays from settle_index 1"
    );
    Ok(CursorBootstrapOutcome::DeferredToFirstSettled)
}

trait SignalStream {
    async fn next(&mut self) -> crate::shutdown::Signal;
}

impl SignalStream for crate::shutdown::Signals {
    async fn next(&mut self) -> crate::shutdown::Signal {
        Self::next(self).await
    }
}

enum Trigger {
    Signal(crate::shutdown::Signal),
    Failure(stop::Failure),
}

async fn wait_for_stop(
    mut tasks: stop::Tasks,
    drain: stop::Drain,
    drain_window: crate::shutdown::DrainWindow,
    signals: &mut impl SignalStream,
) -> Ran {
    let trigger = tokio::select! {
        signal = signals.next() => Trigger::Signal(signal),
        failure = tasks.failure() => Trigger::Failure(failure),
    };
    let triggered_at = tokio::time::Instant::now();
    let flush_by = triggered_at + crate::shutdown::SHUTDOWN_MAX;
    let window = match trigger {
        Trigger::Signal(signal) => {
            let drain_seconds = drain_window.get().as_secs();
            tracing::info!(signal = signal.name(), drain_seconds, "draining");
            drop(drain);
            assert!(drain_window.get() <= crate::shutdown::DRAIN_MAX, "{:?}", drain_window.get());
            tokio::select! {
                () = tokio::time::sleep(drain_window.get()) => Window::RanItsCourse,
                signal = signals.next() => return Ran::Interrupted(signal),
                failure = tasks.failure() => {
                    stopped(&failure);
                    Window::CutShort
                },
            }
        },
        Trigger::Failure(failure) => {
            stopped(&failure);
            drop(drain);
            Window::CutShort
        },
    };

    let stopping = tasks.stop();

    let waited = tokio::select! {
        waited = stopping.wait(triggered_at + crate::shutdown::FINISHED_BY) => waited,
        signal = signals.next() => return Ran::Interrupted(signal),
    };
    ended(window, waited, flush_by)
}

enum Ran {
    Stopped { flush_by: tokio::time::Instant },
    Failed { flush_by: tokio::time::Instant },
    Interrupted(crate::shutdown::Signal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Window {
    RanItsCourse,
    CutShort,
}

fn ended(
    window: Window,
    waited: Result<(), stop::Failures>,
    flush_by: tokio::time::Instant,
) -> Ran {
    match waited {
        Ok(()) => match window {
            Window::RanItsCourse => Ran::Stopped { flush_by },
            Window::CutShort => Ran::Failed { flush_by },
        },
        Err(failures) => {
            for failure in failures.iter() {
                stopped(failure);
            }
            Ran::Failed { flush_by }
        },
    }
}

fn stopped(error: &dyn std::fmt::Display) {
    tracing::error!(%error, "stopped");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObservedTlsBundle {
    Lnd,
    PostgresCa,
}

struct ObservedTlsGaugeSpec {
    metric_name: &'static str,
    description: &'static str,
}

struct ObservedTlsMessages {
    expires_soon: &'static str,
    expired_alongside_active: &'static str,
    expired: &'static str,
    not_yet_valid: &'static str,
    expired_and_not_yet_valid: &'static str,
}

impl ObservedTlsBundle {
    const ALL: [Self; 2] = [Self::Lnd, Self::PostgresCa];

    const fn gauge_spec(self) -> ObservedTlsGaugeSpec {
        match self {
            Self::Lnd => ObservedTlsGaugeSpec {
                metric_name: LND_TLS_EXPIRY_METRIC,
                description: "Remaining validity in seconds until not_after for the \
                              soonest-expiring valid pinned LND TLS certificate, or 0 when no \
                              pinned certificate is currently valid",
            },
            Self::PostgresCa => ObservedTlsGaugeSpec {
                metric_name: DATABASE_TLS_EXPIRY_METRIC,
                description: "Remaining validity in seconds until not_after for the \
                              soonest-expiring valid configured PostgreSQL TLS CA certificate, or \
                              0 when no configured certificate is currently valid",
            },
        }
    }

    const fn messages(self) -> ObservedTlsMessages {
        match self {
            Self::Lnd => ObservedTlsMessages {
                expires_soon: "LND TLS certificate expires soon",
                expired_alongside_active: "expired LND TLS certificate remains pinned alongside a \
                                           valid certificate",
                expired: "LND TLS certificate has expired",
                not_yet_valid: "LND TLS certificate is not yet valid",
                expired_and_not_yet_valid: "LND TLS certificate has expired and remaining pinned \
                                            certificate is not yet valid",
            },
            Self::PostgresCa => ObservedTlsMessages {
                expires_soon: "PostgreSQL TLS CA certificate expires soon",
                expired_alongside_active: "expired PostgreSQL TLS CA certificate remains \
                                           configured alongside active certificates",
                expired: "PostgreSQL TLS CA certificate has expired",
                not_yet_valid: "PostgreSQL TLS CA certificate is not yet valid",
                expired_and_not_yet_valid: "PostgreSQL TLS CA bundle has no valid certificate: \
                                            configured certificates are expired or not yet valid",
            },
        }
    }
}

const _: () = {
    let [first, second] = ObservedTlsBundle::ALL;
    let first_spec = first.gauge_spec();
    assert!(!first_spec.metric_name.is_empty(), "TLS metric name must not be empty");
    assert!(!first_spec.description.is_empty(), "TLS metric description must not be empty");
    let first_messages = first.messages();
    assert!(!first_messages.expires_soon.is_empty(), "TLS expires_soon message must not be empty");
    assert!(
        !first_messages.expired_alongside_active.is_empty(),
        "TLS expired_alongside_active message must not be empty",
    );
    assert!(!first_messages.expired.is_empty(), "TLS expired message must not be empty");
    assert!(
        !first_messages.not_yet_valid.is_empty(),
        "TLS not_yet_valid message must not be empty",
    );
    assert!(
        !first_messages.expired_and_not_yet_valid.is_empty(),
        "TLS expired_and_not_yet_valid message must not be empty",
    );
    let second_spec = second.gauge_spec();
    assert!(!second_spec.metric_name.is_empty(), "TLS metric name must not be empty");
    assert!(!second_spec.description.is_empty(), "TLS metric description must not be empty");
    let second_messages = second.messages();
    assert!(!second_messages.expires_soon.is_empty(), "TLS expires_soon message must not be empty");
    assert!(
        !second_messages.expired_alongside_active.is_empty(),
        "TLS expired_alongside_active message must not be empty",
    );
    assert!(!second_messages.expired.is_empty(), "TLS expired message must not be empty");
    assert!(
        !second_messages.not_yet_valid.is_empty(),
        "TLS not_yet_valid message must not be empty",
    );
    assert!(
        !second_messages.expired_and_not_yet_valid.is_empty(),
        "TLS expired_and_not_yet_valid message must not be empty",
    );
    assert!(
        {
            let lnd_name = first_spec.metric_name.as_bytes();
            let database_name = second_spec.metric_name.as_bytes();
            let mut names_differ = lnd_name.len() != database_name.len();
            let mut byte_index = 0;
            while !names_differ && byte_index < lnd_name.len() {
                if lnd_name[byte_index] != database_name[byte_index] {
                    names_differ = true;
                }
                byte_index += 1;
            }
            names_differ
        },
        "TLS metric names must be distinct",
    );
};

struct TlsExpiryGauge {
    bundle: ObservedTlsBundle,
    gauge: opentelemetry::metrics::Gauge<u64>,
}

impl TlsExpiryGauge {
    fn new(meter: &opentelemetry::metrics::Meter, bundle: ObservedTlsBundle) -> Self {
        let spec = bundle.gauge_spec();
        assert_ne!(spec.metric_name, "");
        assert_ne!(spec.description, "");
        let gauge = meter
            .u64_gauge(spec.metric_name)
            .with_unit("s")
            .with_description(spec.description)
            .build();
        Self { bundle, gauge }
    }

    fn observe(&self, assessment: database_runtime::TlsBundleValidity) {
        let remaining_seconds = assessment.remaining_seconds();
        let total_certificates = assessment.total();
        assert!(total_certificates >= 1);
        self.gauge.record(remaining_seconds, &[]);
        let messages = self.bundle.messages();
        match assessment {
            database_runtime::TlsBundleValidity::Active { active, expired, not_yet_valid } => {
                let expired_count = expired.map_or(0, |group| group.count.get());
                let not_yet_valid_count = not_yet_valid.map_or(0, |group| group.count.get());
                assert_eq!(
                    active.count.get() + expired_count + not_yet_valid_count,
                    total_certificates,
                );
                let soonest = active.soonest;
                assert_eq!(remaining_seconds, soonest.remaining_seconds);
                assert!(soonest.not_after <= active.latest_not_after);
                if soonest.expires_soon() {
                    assert!(
                        remaining_seconds
                            <= database_runtime::TLS_CERTIFICATE_EXPIRY_WARNING_SECONDS,
                    );
                    tracing::warn!(
                        remaining_seconds,
                        remaining_days = soonest.remaining_days(),
                        not_after = %soonest.not_after,
                        active_certificates = active.count,
                        total_certificates,
                        "{}",
                        messages.expires_soon,
                    );
                }
                if let Some(expired) = expired {
                    assert!(expired.latest_not_after < soonest.not_after);
                    tracing::warn!(
                        expired_count = expired.count,
                        expired_at = %expired.latest_not_after,
                        remaining_seconds,
                        not_after = %soonest.not_after,
                        active_certificates = active.count,
                        total_certificates,
                        "{}",
                        messages.expired_alongside_active,
                    );
                }
            },
            database_runtime::TlsBundleValidity::ExpiredAndNotYetValid {
                expired,
                not_yet_valid,
            } => {
                assert_eq!(remaining_seconds, 0);
                assert_eq!(expired.count.get() + not_yet_valid.count.get(), total_certificates);
                assert!(expired.latest_not_after < not_yet_valid.earliest_not_before);
                tracing::error!(
                    remaining_seconds,
                    expired_count = expired.count,
                    expired_at = %expired.latest_not_after,
                    not_yet_valid_count = not_yet_valid.count,
                    not_before = %not_yet_valid.earliest_not_before,
                    total_certificates,
                    "{}",
                    messages.expired_and_not_yet_valid,
                );
            },
            database_runtime::TlsBundleValidity::Expired(expired) => {
                assert_eq!(remaining_seconds, 0);
                assert_eq!(expired.count.get(), total_certificates);
                tracing::error!(
                    remaining_seconds,
                    expired_count = expired.count,
                    expired_at = %expired.latest_not_after,
                    total_certificates,
                    "{}",
                    messages.expired,
                );
            },
            database_runtime::TlsBundleValidity::NotYetValid(not_yet_valid) => {
                assert_eq!(remaining_seconds, 0);
                assert_eq!(not_yet_valid.count.get(), total_certificates);
                tracing::error!(
                    remaining_seconds,
                    not_yet_valid_count = not_yet_valid.count,
                    not_before = %not_yet_valid.earliest_not_before,
                    total_certificates,
                    "{}",
                    messages.not_yet_valid,
                );
            },
        }
    }
}

struct LndTlsExpiryObserver(TlsExpiryGauge);

impl LndTlsExpiryObserver {
    fn new(meter: &opentelemetry::metrics::Meter) -> Self {
        let gauge = TlsExpiryGauge::new(meter, ObservedTlsBundle::Lnd);
        assert_eq!(gauge.bundle, ObservedTlsBundle::Lnd);
        Self(gauge)
    }

    fn observe(
        &self,
        certificate: &serialmint::lightning::LndTlsCertificate,
        now: time::OffsetDateTime,
    ) {
        assert_eq!(self.0.bundle, ObservedTlsBundle::Lnd);
        let pinned_count = certificate.certificates().len();
        assert!(pinned_count >= 1);
        let assessment = match certificate.assess_validity(now) {
            Ok(assessment) => assessment,
            Err(error) => {
                self.0.gauge.record(0, &[]);
                tracing::error!(%error, "LND TLS certificate validity could not be parsed");
                return;
            },
        };
        assert_eq!(assessment.total(), pinned_count);
        self.0.observe(assessment);
    }
}

struct DatabaseTlsExpiryObserver(TlsExpiryGauge);

impl DatabaseTlsExpiryObserver {
    fn new(meter: &opentelemetry::metrics::Meter) -> Self {
        let gauge = TlsExpiryGauge::new(meter, ObservedTlsBundle::PostgresCa);
        assert_eq!(gauge.bundle, ObservedTlsBundle::PostgresCa);
        Self(gauge)
    }

    fn observe(&self, certificate: &database_runtime::TlsCertificate, now: time::OffsetDateTime) {
        assert_eq!(self.0.bundle, ObservedTlsBundle::PostgresCa);
        let assessment = certificate.assess_validity(now);
        assert!(assessment.total() >= 1);
        self.0.observe(assessment);
    }
}

async fn watch_tls_expiry(
    interval: std::time::Duration,
    stop: stop::Stop,
    observe: impl Fn(time::OffsetDateTime),
) {
    assert!(!interval.is_zero(), "TLS expiry check interval must be positive");
    loop {
        tokio::select! {
            biased;
            () = stop.closed() => return,
            () = tokio::time::sleep(interval) => {},
        }
        observe(serialmint::clock::now_utc());
    }
}

async fn bind(
    server: &str,
    variable: &str,
    address: std::net::SocketAddr,
) -> Result<tokio::net::TcpListener, Box<dyn std::error::Error>> {
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .map_err(|error| format!("{variable}={address}: {error}"))?;
    let bound = listener.local_addr().map_err(|error| format!("{variable}={address}: {error}"))?;
    tracing::info!(address = %bound, "{server} listening");
    Ok(listener)
}

#[cfg(test)]
mod tests {
    #[test]
    fn recheck_postgres_only_after_a_warning_and_applied_migrations() {
        let ran = ["001".to_owned()];
        assert!(crate::should_recheck_postgres(crate::readiness::CheckStatus::Warn, &ran));
        assert!(!crate::should_recheck_postgres(crate::readiness::CheckStatus::Warn, &[]));
        assert!(!crate::should_recheck_postgres(crate::readiness::CheckStatus::Pass, &ran));
        assert!(!crate::should_recheck_postgres(crate::readiness::CheckStatus::Pass, &[]));
    }

    #[tokio::test]
    async fn the_run_stops_well_only_if_the_window_ran_its_course_and_every_task_finished() {
        let flush_by = tokio::time::Instant::now();

        let ran = crate::ended(crate::Window::RanItsCourse, Ok(()), flush_by);
        assert!(matches!(ran, crate::Ran::Stopped { flush_by: by } if by == flush_by));
        let ran = crate::ended(crate::Window::CutShort, Ok(()), flush_by);
        assert!(matches!(ran, crate::Ran::Failed { flush_by: by } if by == flush_by));
        for window in [crate::Window::RanItsCourse, crate::Window::CutShort] {
            let mut tasks = stop::Tasks::new();
            tasks.spawn("REST", |_| async { Err("refused".into()) });
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
            let failures = tasks.stop().wait(deadline).await.unwrap_err();
            let ran = crate::ended(window, Err(failures), flush_by);
            assert!(
                matches!(ran, crate::Ran::Failed { flush_by: by } if by == flush_by),
                "{window:?}"
            );
        }
    }

    const LATER_CERT_PEM: &str = "\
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

    const EARLIER_CERT_PEM: &str = "\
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

    #[derive(Clone, Default)]
    struct SharedLogBuffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for SharedLogBuffer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn last_lnd_tls_gauge_value(
        exporter: &opentelemetry_sdk::metrics::InMemoryMetricExporter,
        provider: &opentelemetry_sdk::metrics::SdkMeterProvider,
    ) -> u64 {
        provider.force_flush().unwrap();
        let finished = exporter.get_finished_metrics().unwrap();
        let values: Vec<u64> = finished
            .iter()
            .flat_map(opentelemetry_sdk::metrics::data::ResourceMetrics::scope_metrics)
            .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
            .filter(|metric| metric.name() == crate::LND_TLS_EXPIRY_METRIC)
            .flat_map(|metric| {
                assert_eq!(metric.unit(), "s");
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                    opentelemetry_sdk::metrics::data::MetricData::Gauge(gauge),
                ) = metric.data()
                else {
                    panic!("expected u64 gauge for {}", crate::LND_TLS_EXPIRY_METRIC);
                };
                gauge
                    .data_points()
                    .map(opentelemetry_sdk::metrics::data::GaugeDataPoint::value)
                    .collect::<Vec<_>>()
            })
            .collect();
        *values.last().expect("gauge value recorded")
    }

    #[test]
    fn lnd_tls_expiry_gauge_and_logs_report_remaining_seconds_warnings_and_expiry() {
        use base64::Engine as _;
        use opentelemetry::metrics::MeterProvider as _;

        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let provider = opentelemetry_sdk::metrics::SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        let meter = provider.meter("test");
        let observer = crate::LndTlsExpiryObserver::new(&meter);

        let dual: serialmint::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD
                .encode(format!("{EARLIER_CERT_PEM}{LATER_CERT_PEM}"))
                .parse()
                .unwrap();
        let dual_reversed: serialmint::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD
                .encode(format!("{LATER_CERT_PEM}{EARLIER_CERT_PEM}"))
                .parse()
                .unwrap();
        let validities = dual.validities().unwrap();
        let earlier = validities[0];
        let later = validities[1];

        let buffer = SharedLogBuffer::default();
        let make_writer = {
            let buffer = buffer.clone();
            move || buffer.clone()
        };
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_max_level(tracing::Level::WARN)
            .with_writer(make_writer)
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            let healthy_now = earlier.not_after
                - serialmint::lightning::TLS_CERTIFICATE_EXPIRY_WARNING_WINDOW
                - time::Duration::seconds(10);
            observer.observe(&dual, healthy_now);
            let expected_healthy =
                u64::try_from(earlier.not_after.unix_timestamp() - healthy_now.unix_timestamp())
                    .unwrap();
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), expected_healthy);
            assert_eq!(buffer.0.lock().unwrap().as_slice(), b"");

            observer.observe(&dual_reversed, healthy_now);
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), expected_healthy);
            assert_eq!(buffer.0.lock().unwrap().as_slice(), b"");

            observer.observe(&dual, later.not_before);
            let expected_at_start =
                u64::try_from(later.not_after.unix_timestamp() - later.not_before.unix_timestamp())
                    .unwrap();
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), expected_at_start);
            assert_eq!(buffer.0.lock().unwrap().as_slice(), b"");

            observer.observe(&dual, later.not_before - time::Duration::seconds(1));
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), 0);
            let not_yet_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                not_yet_logged,
                "ERROR serialmint: LND TLS certificate is not yet valid remaining_seconds=0 \
                 not_yet_valid_count=2 not_before=2020-01-01 0:00:00.0 +00:00:00 \
                 total_certificates=2\n"
            );

            buffer.0.lock().unwrap().clear();
            let warning_now = earlier.not_after - time::Duration::days(10);
            observer.observe(&dual, warning_now);
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), 10 * 86_400);
            let logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                logged,
                " WARN serialmint: LND TLS certificate expires soon remaining_seconds=864000 \
                 remaining_days=10 not_after=2040-08-27 23:43:41.0 +00:00:00 \
                 active_certificates=2 total_certificates=2\n"
            );

            buffer.0.lock().unwrap().clear();
            let stale_now = earlier.not_after + time::Duration::seconds(5);
            observer.observe(&dual, stale_now);
            let expected_later =
                u64::try_from(later.not_after.unix_timestamp() - stale_now.unix_timestamp())
                    .unwrap();
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), expected_later);
            let stale_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                stale_logged,
                format!(
                    " WARN serialmint: expired LND TLS certificate remains pinned alongside a \
                     valid certificate expired_count=1 expired_at=2040-08-27 23:43:41.0 +00:00:00 \
                     remaining_seconds={expected_later} not_after=2049-12-31 23:59:59.0 +00:00:00 \
                     active_certificates=1 total_certificates=2\n"
                )
            );

            buffer.0.lock().unwrap().clear();
            observer.observe(&dual, later.not_after);
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), 0);
            let boundary_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                boundary_logged,
                " WARN serialmint: LND TLS certificate expires soon remaining_seconds=0 \
                 remaining_days=0 not_after=2049-12-31 23:59:59.0 +00:00:00 active_certificates=1 \
                 total_certificates=2\n \
                 WARN serialmint: expired LND TLS certificate remains pinned alongside a valid \
                 certificate expired_count=1 expired_at=2040-08-27 23:43:41.0 +00:00:00 \
                 remaining_seconds=0 not_after=2049-12-31 23:59:59.0 +00:00:00 \
                 active_certificates=1 total_certificates=2\n"
            );

            buffer.0.lock().unwrap().clear();
            let expired_now = later.not_after + time::Duration::seconds(1);
            observer.observe(&dual, expired_now);
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), 0);
            let expired_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                expired_logged,
                "ERROR serialmint: LND TLS certificate has expired remaining_seconds=0 \
                 expired_count=2 expired_at=2049-12-31 23:59:59.0 +00:00:00 \
                 total_certificates=2\n"
            );

            buffer.0.lock().unwrap().clear();
            let single: serialmint::lightning::LndTlsCertificate =
                base64::engine::general_purpose::STANDARD.encode(EARLIER_CERT_PEM).parse().unwrap();
            let subsecond_warn_now = earlier.not_after
                - serialmint::lightning::TLS_CERTIFICATE_EXPIRY_WARNING_WINDOW
                + time::Duration::milliseconds(500);
            observer.observe(&single, subsecond_warn_now);
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), 30 * 86_400);
            let single_warn = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                single_warn,
                " WARN serialmint: LND TLS certificate expires soon remaining_seconds=2592000 \
                 remaining_days=30 not_after=2040-08-27 23:43:41.0 +00:00:00 \
                 active_certificates=1 total_certificates=1\n"
            );

            buffer.0.lock().unwrap().clear();
            observer.observe(&single, earlier.not_before - time::Duration::seconds(1));
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), 0);
            let single_not_yet = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                single_not_yet,
                "ERROR serialmint: LND TLS certificate is not yet valid remaining_seconds=0 \
                 not_yet_valid_count=1 not_before=2026-12-19 23:43:41.0 +00:00:00 \
                 total_certificates=1\n"
            );

            buffer.0.lock().unwrap().clear();
            observer.observe(&single, earlier.not_after + time::Duration::seconds(1));
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), 0);
            let single_expired = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                single_expired,
                "ERROR serialmint: LND TLS certificate has expired remaining_seconds=0 \
                 expired_count=1 expired_at=2040-08-27 23:43:41.0 +00:00:00 \
                 total_certificates=1\n"
            );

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
                    .encode(format!("{expired_2021_pem}{EARLIER_CERT_PEM}"))
                    .parse()
                    .unwrap();
            let old_validity = gapped.validities().unwrap()[0];

            buffer.0.lock().unwrap().clear();
            observer.observe(&gapped, old_validity.not_after - time::Duration::days(5));
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), 5 * 86_400);
            let future_expiring = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                future_expiring,
                " WARN serialmint: LND TLS certificate expires soon remaining_seconds=432000 \
                 remaining_days=5 not_after=2021-01-01 0:00:00.0 +00:00:00 active_certificates=1 \
                 total_certificates=2\n"
            );

            buffer.0.lock().unwrap().clear();
            observer.observe(&gapped, old_validity.not_after + time::Duration::days(1));
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), 0);
            let gapped_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                gapped_logged,
                "ERROR serialmint: LND TLS certificate has expired and remaining pinned \
                 certificate is not yet valid remaining_seconds=0 expired_count=1 \
                 expired_at=2021-01-01 0:00:00.0 +00:00:00 not_yet_valid_count=1 \
                 not_before=2026-12-19 23:43:41.0 +00:00:00 total_certificates=2\n"
            );

            buffer.0.lock().unwrap().clear();
            let invalid_der: serialmint::lightning::LndTlsCertificate =
                base64::engine::general_purpose::STANDARD
                    .encode("-----BEGIN CERTIFICATE-----\nZmFrZQ==\n-----END CERTIFICATE-----\n")
                    .parse()
                    .unwrap();
            observer.observe(&invalid_der, healthy_now);
            assert_eq!(last_lnd_tls_gauge_value(&exporter, &provider), 0);
            let invalid_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert!(
                invalid_logged.contains("LND TLS certificate validity could not be parsed"),
                "{invalid_logged}"
            );
        });
    }

    #[tokio::test(start_paused = true)]
    async fn watch_lnd_tls_certificate_ticks_periodically_and_stops_cleanly() {
        use base64::Engine as _;
        use opentelemetry::metrics::MeterProvider as _;

        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let provider = opentelemetry_sdk::metrics::SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        let meter = provider.meter("test");
        let observer = crate::LndTlsExpiryObserver::new(&meter);

        let cert: serialmint::lightning::LndTlsCertificate =
            base64::engine::general_purpose::STANDARD.encode(LATER_CERT_PEM).parse().unwrap();
        let (stop, guard) = stop::new();
        let handle = tokio::spawn(crate::watch_tls_expiry(
            std::time::Duration::from_mins(1),
            stop,
            move |now| observer.observe(&cert, now),
        ));
        tokio::task::yield_now().await;
        tokio::time::advance(std::time::Duration::from_secs(61)).await;
        tokio::task::yield_now().await;
        assert!(last_lnd_tls_gauge_value(&exporter, &provider) > 0);
        drop(guard);
        handle.await.unwrap();
    }

    fn last_gauge_value(
        exporter: &opentelemetry_sdk::metrics::InMemoryMetricExporter,
        provider: &opentelemetry_sdk::metrics::SdkMeterProvider,
        metric_name: &str,
    ) -> u64 {
        provider.force_flush().unwrap();
        let finished = exporter.get_finished_metrics().unwrap();
        let values: Vec<u64> = finished
            .iter()
            .flat_map(opentelemetry_sdk::metrics::data::ResourceMetrics::scope_metrics)
            .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
            .filter(|metric| metric.name() == metric_name)
            .flat_map(|metric| {
                assert_eq!(metric.unit(), "s");
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                    opentelemetry_sdk::metrics::data::MetricData::Gauge(gauge),
                ) = metric.data()
                else {
                    panic!("expected u64 gauge for {metric_name}");
                };
                gauge
                    .data_points()
                    .map(opentelemetry_sdk::metrics::data::GaugeDataPoint::value)
                    .collect::<Vec<_>>()
            })
            .collect();
        *values.last().expect("gauge value recorded")
    }

    #[test]
    fn database_tls_expiry_gauge_and_logs_report_remaining_seconds_warnings_and_expiry() {
        use opentelemetry::metrics::MeterProvider as _;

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
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let provider = opentelemetry_sdk::metrics::SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        let meter = provider.meter("test");
        let observer = crate::DatabaseTlsExpiryObserver::new(&meter);

        let single = database_runtime::TlsCertificate::from_pem(EARLIER_CERT_PEM).unwrap();
        let bundle = database_runtime::TlsCertificate::from_pem(&format!(
            "{expired_2021_pem}{EARLIER_CERT_PEM}{LATER_CERT_PEM}"
        ))
        .unwrap();
        let bundle_reversed = database_runtime::TlsCertificate::from_pem(&format!(
            "{LATER_CERT_PEM}{EARLIER_CERT_PEM}{expired_2021_pem}"
        ))
        .unwrap();
        let gapped = database_runtime::TlsCertificate::from_pem(&format!(
            "{expired_2021_pem}{EARLIER_CERT_PEM}"
        ))
        .unwrap();
        let old = bundle.validities()[0];
        let earlier = bundle.validities()[1];
        let later = bundle.validities()[2];

        let buffer = SharedLogBuffer::default();
        let make_writer = {
            let buffer = buffer.clone();
            move || buffer.clone()
        };
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_max_level(tracing::Level::WARN)
            .with_writer(make_writer)
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            let healthy_now = earlier.not_after
                - time::Duration::seconds(
                    i64::try_from(database_runtime::TLS_CERTIFICATE_EXPIRY_WARNING_SECONDS)
                        .unwrap(),
                )
                - time::Duration::seconds(10);
            observer.observe(&single, healthy_now);
            let expected_single =
                u64::try_from(earlier.not_after.unix_timestamp() - healthy_now.unix_timestamp())
                    .unwrap();
            assert_eq!(
                last_gauge_value(&exporter, &provider, crate::DATABASE_TLS_EXPIRY_METRIC),
                expected_single,
            );
            assert_eq!(buffer.0.lock().unwrap().as_slice(), b"");

            let active_plus_future_now = old.not_before + time::Duration::days(10);
            observer.observe(&gapped, active_plus_future_now);
            let expected_old = u64::try_from(
                old.not_after.unix_timestamp() - active_plus_future_now.unix_timestamp(),
            )
            .unwrap();
            assert_eq!(
                last_gauge_value(&exporter, &provider, crate::DATABASE_TLS_EXPIRY_METRIC),
                expected_old,
            );
            assert_eq!(buffer.0.lock().unwrap().as_slice(), b"");

            observer.observe(&bundle, healthy_now);
            assert_eq!(
                last_gauge_value(&exporter, &provider, crate::DATABASE_TLS_EXPIRY_METRIC),
                expected_single,
            );
            let stale_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            let expected_stale_logged = format!(
                " WARN serialmint: expired PostgreSQL TLS CA certificate remains configured \
                 alongside active certificates expired_count=1 expired_at=2021-01-01 0:00:00.0 \
                 +00:00:00 remaining_seconds={expected_single} not_after=2040-08-27 23:43:41.0 \
                 +00:00:00 active_certificates=2 total_certificates=3\n"
            );
            assert_eq!(stale_logged, expected_stale_logged);

            buffer.0.lock().unwrap().clear();
            observer.observe(&bundle_reversed, healthy_now);
            assert_eq!(
                last_gauge_value(&exporter, &provider, crate::DATABASE_TLS_EXPIRY_METRIC),
                expected_single,
            );
            let reversed_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(reversed_logged, expected_stale_logged);

            buffer.0.lock().unwrap().clear();
            let warning_now = earlier.not_after - time::Duration::days(10);
            observer.observe(&bundle, warning_now);
            assert_eq!(
                last_gauge_value(&exporter, &provider, crate::DATABASE_TLS_EXPIRY_METRIC),
                10 * 86_400,
            );
            let warn_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                warn_logged,
                " WARN serialmint: PostgreSQL TLS CA certificate expires soon \
                 remaining_seconds=864000 remaining_days=10 not_after=2040-08-27 23:43:41.0 \
                 +00:00:00 active_certificates=2 total_certificates=3\n \
                 WARN serialmint: expired PostgreSQL TLS CA certificate remains configured \
                 alongside active certificates expired_count=1 expired_at=2021-01-01 0:00:00.0 \
                 +00:00:00 remaining_seconds=864000 not_after=2040-08-27 23:43:41.0 +00:00:00 \
                 active_certificates=2 total_certificates=3\n"
            );

            buffer.0.lock().unwrap().clear();
            observer.observe(&gapped, old.not_after + time::Duration::days(1));
            assert_eq!(
                last_gauge_value(&exporter, &provider, crate::DATABASE_TLS_EXPIRY_METRIC),
                0,
            );
            let gapped_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                gapped_logged,
                "ERROR serialmint: PostgreSQL TLS CA bundle has no valid certificate: configured \
                 certificates are expired or not yet valid remaining_seconds=0 expired_count=1 \
                 expired_at=2021-01-01 0:00:00.0 +00:00:00 not_yet_valid_count=1 \
                 not_before=2026-12-19 23:43:41.0 +00:00:00 total_certificates=2\n"
            );

            buffer.0.lock().unwrap().clear();
            observer.observe(&bundle, later.not_after + time::Duration::seconds(1));
            assert_eq!(
                last_gauge_value(&exporter, &provider, crate::DATABASE_TLS_EXPIRY_METRIC),
                0,
            );
            let all_expired_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                all_expired_logged,
                "ERROR serialmint: PostgreSQL TLS CA certificate has expired remaining_seconds=0 \
                 expired_count=3 expired_at=2049-12-31 23:59:59.0 +00:00:00 \
                 total_certificates=3\n"
            );

            buffer.0.lock().unwrap().clear();
            observer.observe(&bundle, later.not_before - time::Duration::seconds(1));
            assert_eq!(
                last_gauge_value(&exporter, &provider, crate::DATABASE_TLS_EXPIRY_METRIC),
                0,
            );
            let all_future_logged = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(
                all_future_logged,
                "ERROR serialmint: PostgreSQL TLS CA certificate is not yet valid \
                 remaining_seconds=0 not_yet_valid_count=3 not_before=2020-01-01 0:00:00.0 \
                 +00:00:00 total_certificates=3\n"
            );
        });
    }

    #[tokio::test(start_paused = true)]
    async fn watch_database_tls_certificate_ticks_periodically_and_stops_cleanly() {
        use opentelemetry::metrics::MeterProvider as _;

        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let provider = opentelemetry_sdk::metrics::SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        let meter = provider.meter("test");
        let observer = crate::DatabaseTlsExpiryObserver::new(&meter);

        let cert = database_runtime::TlsCertificate::from_pem(LATER_CERT_PEM).unwrap();
        let (stop, guard) = stop::new();
        let handle = tokio::spawn(crate::watch_tls_expiry(
            std::time::Duration::from_mins(1),
            stop,
            move |now| observer.observe(&cert, now),
        ));
        tokio::task::yield_now().await;
        tokio::time::advance(std::time::Duration::from_secs(61)).await;
        tokio::task::yield_now().await;
        assert!(last_gauge_value(&exporter, &provider, crate::DATABASE_TLS_EXPIRY_METRIC) > 0);
        drop(guard);
        handle.await.unwrap();
    }

    struct ChannelSignals(tokio::sync::mpsc::UnboundedReceiver<crate::shutdown::Signal>);

    impl crate::SignalStream for ChannelSignals {
        async fn next(&mut self) -> crate::shutdown::Signal {
            match self.0.recv().await {
                Some(signal) => signal,
                None => std::future::pending().await,
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_top_level_task_failure_drops_drain_and_waits_for_siblings_before_failing() {
        let mut tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let sibling_finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sibling_saw_drain = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        tasks.spawn("failing", |_stop| async {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            Err("boom".into())
        });
        let sibling_draining = draining.clone();
        let finished_flag = std::sync::Arc::clone(&sibling_finished);
        let drain_flag = std::sync::Arc::clone(&sibling_saw_drain);
        tasks.spawn("sibling", |stop| async move {
            stop.closed().await;
            drain_flag.store(sibling_draining.has_begun(), std::sync::atomic::Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            finished_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        });

        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut signals = ChannelSignals(rx);
        let drain_window: crate::shutdown::DrainWindow = "2".parse().unwrap();
        let started = tokio::time::Instant::now();
        let ran = crate::wait_for_stop(tasks, drain, drain_window, &mut signals).await;

        assert!(draining.has_begun());
        assert!(sibling_saw_drain.load(std::sync::atomic::Ordering::SeqCst));
        assert!(sibling_finished.load(std::sync::atomic::Ordering::SeqCst));
        assert!(started.elapsed() >= std::time::Duration::from_secs(2));
        assert!(started.elapsed() < crate::shutdown::FINISHED_BY);
        assert!(matches!(ran, crate::Ran::Failed { .. }));
    }

    #[tokio::test(start_paused = true)]
    async fn a_signal_begins_the_drain_and_the_stop_comes_once_the_window_ends() {
        let mut tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let started = tokio::time::Instant::now();
        let (record, mut moments) = tokio::sync::mpsc::unbounded_channel();
        tasks.spawn("idle", |stop| async move {
            draining.begun().await;
            record.send(started.elapsed()).unwrap();
            stop.closed().await;
            record.send(started.elapsed()).unwrap();
            Ok(())
        });

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut signals = ChannelSignals(rx);
        tx.send(crate::shutdown::Signal::Terminate).unwrap();
        let drain_window: crate::shutdown::DrainWindow = "2".parse().unwrap();
        let ran = crate::wait_for_stop(tasks, drain, drain_window, &mut signals).await;

        let tick = std::time::Duration::from_millis(1);
        let drained_at = moments.recv().await.unwrap();
        assert!(drained_at <= tick, "{drained_at:?}");
        let stopped_at = moments.recv().await.unwrap();
        assert!(stopped_at >= drain_window.get(), "{stopped_at:?}");
        assert!(stopped_at <= drain_window.get() + tick, "{stopped_at:?}");
        assert!(started.elapsed() <= drain_window.get() + tick, "{:?}", started.elapsed());
        assert!(matches!(ran, crate::Ran::Stopped { .. }));
    }

    #[tokio::test(start_paused = true)]
    async fn a_signal_during_failure_shutdown_interrupts_the_wait() {
        let mut tasks = stop::Tasks::new();
        let (_draining, drain) = stop::Draining::within(&tasks);

        tasks.spawn("failing", |_stop| async { Err("boom".into()) });
        tasks.spawn("slow", |stop| async move {
            stop.closed().await;
            tokio::time::sleep(crate::shutdown::FINISHED_BY).await;
            Ok(())
        });

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut signals = ChannelSignals(rx);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let _sent = tx.send(crate::shutdown::Signal::Interrupt);
        });
        let drain_window: crate::shutdown::DrainWindow = "2".parse().unwrap();
        let ran = crate::wait_for_stop(tasks, drain, drain_window, &mut signals).await;
        assert!(matches!(ran, crate::Ran::Interrupted(crate::shutdown::Signal::Interrupt)));
    }
}
