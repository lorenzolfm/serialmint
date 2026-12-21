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
            serve(settings).await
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
        grpc_socket,
        rest_socket,
        admin_grpc_socket,
        admin_hasher_slots,
        commit,
        admin_error_floor,
        trusted_proxies,
        relying_party,
        database_url,
        database_pools,
        cipher,
        indexes,
        mint_keys,
        lnd_endpoint,
        lnd_tls_certificate,
        lnd_macaroon,
        drain_window,
        migrate_wait,
        operator_info,
        telemetry,
    } = settings;
    let lnd = serialmint::lightning::LndClient::connect_lazy(
        &lnd_endpoint,
        &lnd_tls_certificate,
        lnd_macaroon.into_exposed(),
    )
    .map_err(|error| format!("LND: {error}"))?;
    let (cipher, indexes, mint_keys) =
        (std::sync::Arc::new(cipher), std::sync::Arc::new(indexes), std::sync::Arc::new(mint_keys));
    let schedule = serialmint::cron::Schedule::new(serialmint::crons::CRONS)
        .map_err(|error| format!("crons: {error}"))?;
    let schedule = std::sync::Arc::new(schedule);
    let outbox = serialmint::outbox::Outbox::new(serialmint::messages::HANDLERS)
        .map_err(|error| format!("outbox: {error}"))?;

    let databases = crate::databases::Databases::build(database_url.expose(), &database_pools);
    drop(database_url);

    let telemetry = telemetry::init(telemetry)?;
    for warning in
        crate::readiness::environment_warnings(allow_tracked_dev_keys, Some(&relying_party))
    {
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
                    "MIGRATE_WAIT_SECONDS={}: the migrations' lock was held for all of it",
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
            crate::readiness::CheckStatus::Fail => break 'ran failed(&postgres.detail),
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
        let meter = opentelemetry::global::meter(env!("CARGO_PKG_NAME"));
        let lnd = serialmint::lightning_calls::Measured::new(lnd, &meter);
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
        let trusted_proxies = std::sync::Arc::new(trusted_proxies);
        let admin = handlers::grpc::admin::AdminState {
            commit,
            database: databases.admin.pool(),
            cipher: std::sync::Arc::clone(&cipher),
            indexes: std::sync::Arc::clone(&indexes),
            mint_keys: std::sync::Arc::clone(&mint_keys),
            hasher: std::sync::Arc::new(password::Hasher::new(admin_hasher_slots)),
            error_floor: admin_error_floor,
            trusted_proxies: std::sync::Arc::clone(&trusted_proxies),
            relying_party: std::sync::Arc::new(relying_party),
            schedule: std::sync::Arc::clone(&schedule),
            outbox_addresses: serialmint::messages::ADDRESSES,
            reserves,
        };
        let state = handlers::state::AppState {
            database: public_pool,
            cipher,
            indexes,
            mint_keys: std::sync::Arc::clone(&mint_keys),
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info: std::sync::Arc::new(operator_info),
            unix_seconds_now: serialmint::clock::unix_seconds,
            mint_quote_watch,
            melt_quote_watch,
            proof_state_watch,
            lightning_node_info,
            trusted_proxies,
        };
        let bind_all = async {
            let grpc = bind("gRPC", "GRPC_SOCKET", grpc_socket).await?;
            let rest = bind("REST", "REST_SOCKET", rest_socket).await?;
            let admin_grpc = bind("admin gRPC", "ADMIN_GRPC_SOCKET", admin_grpc_socket).await?;
            Ok::<_, Box<dyn std::error::Error>>((grpc, rest, admin_grpc))
        };
        let bound = tokio::select! {
            biased;
            signal = signals.next() => {
                break 'ran failed(&format!("{} during the boot", signal.name()))
            },
            bound = bind_all => bound,
        };
        let (grpc, rest, admin_grpc) = match bound {
            Ok(listeners) => listeners,
            Err(error) => break 'ran failed(&error),
        };

        let mut tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let grpc_draining = draining.clone();
        tasks.spawn("gRPC", |stop| serve::grpc(grpc, grpc_draining, stop.closed()));
        let admin_draining = draining.clone();
        tasks.spawn("admin gRPC", |stop| {
            serve::admin_grpc(admin_grpc, admin, admin_draining, stop.closed())
        });
        let (leader_outbox, leader_settlement, leader_sessions) =
            (databases.outbox.clone(), databases.crons.clone(), databases.sessions.clone());
        let (leader_lightning, leader_draining) =
            (std::sync::Arc::clone(&lightning), draining.clone());
        let (cron_context, crons_draining) = (
            serialmint::cron::Context {
                database: databases.crons.clone(),
                lightning: std::sync::Arc::clone(&lightning),
                mint_keys: std::sync::Arc::clone(&mint_keys),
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
            serialmint::watch::run(watches, watch_database, watch_sessions, stop)
        });
        tasks.spawn("REST", |stop| serve::rest(rest, state, draining, stop.closed()));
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

        let signal = tokio::select! {
            signal = signals.next() => signal,
            failure = tasks.failure() => break 'ran failed(&failure),
        };
        let signalled = tokio::time::Instant::now();
        let flush_by = signalled + crate::shutdown::SHUTDOWN_MAX;
        let drain_seconds = drain_window.get().as_secs();
        tracing::info!(signal = signal.name(), drain_seconds, "draining");
        drop(drain);
        assert!(drain_window.get() <= crate::shutdown::DRAIN_MAX, "{:?}", drain_window.get());
        let window = tokio::select! {
            () = tokio::time::sleep(drain_window.get()) => Window::RanItsCourse,
            signal = signals.next() => break 'ran Ran::Interrupted(signal),
            failure = tasks.failure() => {
                stopped(&failure);
                Window::CutShort
            },
        };

        let stopping = tasks.stop();

        let waited = tokio::select! {
            waited = stopping.wait(signalled + crate::shutdown::FINISHED_BY) => waited,
            signal = signals.next() => break 'ran Ran::Interrupted(signal),
        };
        ended(window, waited, flush_by)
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
            return Ok(CursorBootstrapOutcome::AlreadySeeded);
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
                    return Ok(CursorBootstrapOutcome::SeededTip(settle_index));
                },
                features::mint::SeedCursorOutcome::SyncedEmptyHistory { .. } => {
                    return Ok(CursorBootstrapOutcome::SyncedEmptyHistory);
                },
                features::mint::SeedCursorOutcome::AlreadySeeded => {
                    return Ok(CursorBootstrapOutcome::AlreadySeeded);
                },
                features::mint::SeedCursorOutcome::BlockedByUnpaidQuotes => {},
            }
        },
        features::mint::CursorBootstrapState::EmptyWithUnpaidQuotes => {},
    }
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
}
