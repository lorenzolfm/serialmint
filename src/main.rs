mod commands;
mod environment;
mod failure;
mod grpc;
mod keys;
mod leader;
mod migrate;
mod parse;
mod proto;
mod rest;
mod shutdown;
mod state;
#[cfg(test)]
mod testing;

const CONNECTIONS_MAX: std::num::NonZeroUsize = std::num::NonZeroUsize::new(10).unwrap();

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(5)).unwrap();

const _: () = assert!(
    crate::shutdown::WAIT_MIN.as_nanos()
        > CONNECTION_WAIT_MAX.get().checked_mul(3).unwrap().as_nanos()
);

const _: () =
    assert!(scaffold::cron::FINISHED_WITHIN.as_secs() < crate::shutdown::WAIT_MIN.as_secs());

const _: () =
    assert!(scaffold::outbox::FINISHED_WITHIN.as_nanos() < crate::shutdown::WAIT_MIN.as_nanos());

#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const _: () = assert!(
    (scaffold::outbox::BATCH.get() as usize + scaffold::outbox::BATCH_IN_DATABASE.get() as usize)
        * 2
        <= CONNECTIONS_MAX.get()
);

const _: () = assert!(telemetry::EXPORT_TIMEOUT.as_nanos() < crate::shutdown::FLUSH_MAX.as_nanos());

#[tokio::main]
async fn main() -> Result<std::process::ExitCode, Box<dyn std::error::Error>> {
    let command = crate::commands::Command::parse(std::env::args_os().skip(1))?;
    let settings = crate::environment::Settings::read()?;
    match command {
        crate::commands::Command::Serve => serve(settings).await,
        crate::commands::Command::AdminCreate => {
            crate::commands::admin_create(settings).await?;
            Ok(std::process::ExitCode::SUCCESS)
        },
        crate::commands::Command::AdminDeactivate => {
            crate::commands::admin_deactivate(settings).await?;
            Ok(std::process::ExitCode::SUCCESS)
        },
        crate::commands::Command::AdminRemovePasskeys => {
            crate::commands::admin_remove_passkeys(settings).await?;
            Ok(std::process::ExitCode::SUCCESS)
        },
    }
}

async fn serve(
    settings: crate::environment::Settings,
) -> Result<std::process::ExitCode, Box<dyn std::error::Error>> {
    let crate::environment::Settings {
        grpc_socket,
        rest_socket,
        admin_grpc_socket,
        admin_hasher_slots,
        admin_sign_in_refusal_floor,
        trusted_proxies,
        relying_party,
        database_url,
        cipher,
        indexes,
        drain_window,
        migrate_wait,
        telemetry,
    } = settings;
    let (cipher, indexes) = (std::sync::Arc::new(cipher), std::sync::Arc::new(indexes));
    let schedule = scaffold::cron::Schedule::new(scaffold::crons::CRONS)
        .map_err(|error| format!("crons: {error}"))?;
    let schedule = std::sync::Arc::new(schedule);
    let outbox = scaffold::outbox::Outbox::new(scaffold::messages::HANDLERS)
        .map_err(|error| format!("outbox: {error}"))?;

    let database =
        database::Database::build(database_url.expose(), CONNECTIONS_MAX, CONNECTION_WAIT_MAX)
            .map_err(|error| format!("DATABASE_URL: {error}"))?;

    let telemetry = telemetry::init(telemetry)?;
    let mut watches = scaffold::watch::Watches::new();
    let sample_watch = watches.hub::<scaffold::features::samples::Archival>();
    let admin = crate::grpc::admin::AdminState {
        database: database.clone(),
        cipher: std::sync::Arc::clone(&cipher),
        indexes: std::sync::Arc::clone(&indexes),
        hasher: std::sync::Arc::new(password::Hasher::new(admin_hasher_slots)),
        refusal_floor: admin_sign_in_refusal_floor,
        trusted_proxies: std::sync::Arc::new(trusted_proxies),
        relying_party: std::sync::Arc::new(relying_party),
        schedule: std::sync::Arc::clone(&schedule),
    };
    let state =
        crate::state::AppState { database: database.clone(), cipher, indexes, sample_watch };
    let sockets = Sockets { grpc: grpc_socket, rest: rest_socket, admin_grpc: admin_grpc_socket };
    let boot = Boot { sockets, admin, migrate_wait, schedule, outbox, watches };
    let (code, flush_by) = match run(state, boot, drain_window).await {
        Ran::Stopped { flush_by } => (std::process::ExitCode::SUCCESS, flush_by),
        Ran::Failed { flush_by } => (std::process::ExitCode::FAILURE, flush_by),
        Ran::Interrupted(signal) => {
            tracing::error!(signal = signal.name(), "a second signal, so the process exits now");
            std::process::exit(1);
        },
    };

    database.close();
    let within = flush_by.saturating_duration_since(tokio::time::Instant::now());
    if within.is_zero() {
        tracing::warn!("no time left to flush the telemetry");
    }
    flush_within(telemetry, within).await;
    Ok(code)
}

enum Ran {
    Stopped { flush_by: tokio::time::Instant },
    Failed { flush_by: tokio::time::Instant },
    Interrupted(crate::shutdown::Signal),
}

struct Sockets {
    grpc: std::net::SocketAddr,
    rest: std::net::SocketAddr,
    admin_grpc: std::net::SocketAddr,
}

struct Listeners {
    grpc: tokio::net::TcpListener,
    rest: tokio::net::TcpListener,
    admin_grpc: tokio::net::TcpListener,
}

struct Boot {
    sockets: Sockets,
    admin: crate::grpc::admin::AdminState,
    migrate_wait: crate::migrate::MigrateWait,
    schedule: std::sync::Arc<scaffold::cron::Schedule>,
    outbox: scaffold::outbox::Outbox,
    watches: scaffold::watch::Watches,
}

async fn run(
    state: crate::state::AppState,
    boot: Boot,
    drain_window: crate::shutdown::DrainWindow,
) -> Ran {
    let Boot { sockets, admin, migrate_wait, schedule, outbox, watches } = boot;
    let failed = |error: &dyn std::fmt::Display| {
        stopped(error);
        Ran::Failed { flush_by: tokio::time::Instant::now() + crate::shutdown::FLUSH_MAX }
    };

    let mut signals = match crate::shutdown::Signals::new() {
        Ok(signals) => signals,
        Err(error) => return failed(&format!("signals: {error}")),
    };
    if let Err(error) = migrate::migrate(&state.database, migrate_wait, &mut signals).await {
        return failed(&error);
    }
    let checked = tokio::select! {
        biased;
        signal = signals.next() => return failed(&format!("{} during the boot", signal.name())),
        checked = keys::check(&state.database, &*state.cipher, &state.indexes) => checked,
    };
    match checked {
        Ok(checked) => tracing::info!(?checked, "the keys are the database's"),
        Err(error) => return failed(&error),
    }
    let bound = tokio::select! {
        biased;
        signal = signals.next() => return failed(&format!("{} during the boot", signal.name())),
        bound = bind_all(sockets) => bound,
    };
    let listeners = match bound {
        Ok(listeners) => listeners,
        Err(error) => return failed(&error),
    };

    let (drain, mut tasks) = ready(state, admin, listeners, schedule, outbox, watches);

    let signal = tokio::select! {
        signal = signals.next() => signal,
        failure = tasks.failure() => return failed(&failure),
    };
    let signalled = tokio::time::Instant::now();
    let flush_by = signalled + crate::shutdown::SHUTDOWN_MAX;
    let drain_seconds = drain_window.get().as_secs();
    tracing::info!(signal = signal.name(), drain_seconds, "draining");
    drop(drain);
    assert!(drain_window.get() <= crate::shutdown::DRAIN_MAX, "{:?}", drain_window.get());
    let window = tokio::select! {
        () = tokio::time::sleep(drain_window.get()) => Window::RanItsCourse,
        signal = signals.next() => return Ran::Interrupted(signal),
        failure = tasks.failure() => {
            stopped(&failure);
            Window::CutShort
        },
    };

    let stopping = tasks.stop();

    let waited = tokio::select! {
        waited = stopping.wait(signalled + crate::shutdown::FINISHED_BY) => waited,
        signal = signals.next() => return Ran::Interrupted(signal),
    };
    ended(window, waited, flush_by)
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

fn ready(
    state: crate::state::AppState,
    admin: crate::grpc::admin::AdminState,
    listeners: Listeners,
    schedule: std::sync::Arc<scaffold::cron::Schedule>,
    outbox: scaffold::outbox::Outbox,
    watches: scaffold::watch::Watches,
) -> (stop::Drain, stop::Tasks) {
    let Listeners { grpc, rest, admin_grpc } = listeners;
    let mut tasks = stop::Tasks::new();
    let (draining, drain) = stop::Draining::within(&tasks);
    let (grpc_state, grpc_draining) = (state.clone(), draining.clone());
    tasks.spawn("gRPC", |stop| grpc::serve(grpc, grpc_state, grpc_draining, stop.closed()));
    let admin_draining = draining.clone();
    tasks.spawn("admin gRPC", |stop| {
        grpc::admin::serve(admin_grpc, admin, admin_draining, stop.closed())
    });
    let (database, leader_draining) = (state.database.clone(), draining.clone());
    let (context, crons_draining) =
        (scaffold::cron::Context { database: state.database.clone() }, draining.clone());
    tasks.spawn("crons", |stop| scaffold::cron::run(schedule, context, crons_draining, stop));
    let context = scaffold::outbox::Context { database: state.database.clone() };
    let outbox_addresses = outbox.addresses();
    tasks.spawn("outbox", |stop| scaffold::outbox::run(outbox, context, stop));
    let watch_database = state.database.clone();
    tasks.spawn("watch", |stop| scaffold::watch::run(watches, watch_database, stop));
    tasks.spawn("REST", |stop| rest::serve(rest, state, draining, stop.closed()));
    tasks.spawn("leader", |stop| leader::lead(database, outbox_addresses, leader_draining, stop));
    (drain, tasks)
}

fn stopped(error: &dyn std::fmt::Display) {
    tracing::error!(%error, "stopped");
}

async fn bind_all(sockets: Sockets) -> Result<Listeners, Box<dyn std::error::Error>> {
    let Sockets { grpc, rest, admin_grpc } = sockets;
    let grpc = bind("gRPC", "GRPC_SOCKET", grpc).await?;
    let rest = bind("REST", "REST_SOCKET", rest).await?;
    let admin_grpc = bind("admin gRPC", "ADMIN_GRPC_SOCKET", admin_grpc).await?;
    Ok(Listeners { grpc, rest, admin_grpc })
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

async fn flush_within(telemetry: telemetry::Telemetry, within: std::time::Duration) {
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
}

#[cfg(test)]
mod tests {
    async fn failures() -> stop::Failures {
        let mut tasks = stop::Tasks::new();
        tasks.spawn("REST", |_| async { Err("refused".into()) });
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        tasks.stop().wait(deadline).await.unwrap_err()
    }

    #[tokio::test]
    async fn the_run_stops_well_only_if_the_window_ran_its_course_and_every_task_finished() {
        let flush_by = tokio::time::Instant::now();

        let ran = crate::ended(crate::Window::RanItsCourse, Ok(()), flush_by);
        assert!(matches!(ran, crate::Ran::Stopped { flush_by: by } if by == flush_by));
        let ran = crate::ended(crate::Window::CutShort, Ok(()), flush_by);
        assert!(matches!(ran, crate::Ran::Failed { flush_by: by } if by == flush_by));
        for window in [crate::Window::RanItsCourse, crate::Window::CutShort] {
            let ran = crate::ended(window, Err(failures().await), flush_by);
            assert!(
                matches!(ran, crate::Ran::Failed { flush_by: by } if by == flush_by),
                "{window:?}"
            );
        }
    }
}
