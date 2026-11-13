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

use std::{
    error::Error, fmt::Display, net::SocketAddr, num::NonZeroUsize, process::ExitCode, sync::Arc,
    time::Duration,
};

use database::{Database, WaitTimeout};
use scaffold::{
    cron::{self, Context, Schedule},
    crons::CRONS,
    features::samples::Archival,
    messages::HANDLERS,
    outbox::{self, Outbox},
    watch::{self, Watches},
};
use stop::{Drain, Draining, Failures, Tasks};
use telemetry::Telemetry;
use tokio::{
    net::TcpListener,
    time::{Instant, sleep},
};

use crate::{
    environment::Settings,
    migrate::MigrateWait,
    shutdown::{
        DRAIN_MAX, DrainWindow, FINISHED_BY, FLUSH_MAX, SHUTDOWN_MAX, Signal, Signals, WAIT_MIN,
    },
    state::AppState,
};

const CONNECTIONS_MAX: NonZeroUsize = NonZeroUsize::new(10).unwrap();

const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(5)).unwrap();

const _: () =
    assert!(WAIT_MIN.as_nanos() > CONNECTION_WAIT_MAX.get().checked_mul(3).unwrap().as_nanos());

const _: () = assert!(cron::FINISHED_WITHIN.as_secs() < WAIT_MIN.as_secs());

const _: () = assert!(outbox::FINISHED_WITHIN.as_nanos() < WAIT_MIN.as_nanos());

#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const _: () = assert!(
    (outbox::BATCH.get() as usize + outbox::BATCH_IN_DATABASE.get() as usize) * 2
        <= CONNECTIONS_MAX.get()
);

const _: () = assert!(telemetry::EXPORT_TIMEOUT.as_nanos() < FLUSH_MAX.as_nanos());

#[tokio::main]
async fn main() -> Result<ExitCode, Box<dyn Error>> {
    let Settings {
        grpc_socket,
        rest_socket,
        database_url,
        cipher,
        indexes,
        drain_window,
        migrate_wait,
        telemetry,
    } = Settings::read()?;
    let (cipher, indexes) = (Arc::new(cipher), Arc::new(indexes));
    let schedule = Schedule::new(CRONS).map_err(|error| format!("crons: {error}"))?;
    let outbox = Outbox::new(HANDLERS).map_err(|error| format!("outbox: {error}"))?;

    let database = Database::build(database_url.expose(), CONNECTIONS_MAX, CONNECTION_WAIT_MAX)
        .map_err(|error| format!("DATABASE_URL: {error}"))?;

    let telemetry = telemetry::init(telemetry)?;
    let mut watches = Watches::new();
    let sample_watch = watches.hub::<Archival>();
    let state = AppState { database: database.clone(), cipher, indexes, sample_watch };
    let boot = Boot { grpc_socket, rest_socket, migrate_wait, schedule, outbox, watches };
    let (code, flush_by) = match run(state, boot, drain_window).await {
        Ran::Stopped { flush_by } => (ExitCode::SUCCESS, flush_by),
        Ran::Failed { flush_by } => (ExitCode::FAILURE, flush_by),
        Ran::Interrupted(signal) => {
            tracing::error!(signal = signal.name(), "a second signal, so the process exits now");
            std::process::exit(1);
        },
    };

    database.close();
    let within = flush_by.saturating_duration_since(Instant::now());
    if within.is_zero() {
        tracing::warn!("no time left to flush the telemetry");
    }
    flush_within(telemetry, within).await;
    Ok(code)
}

enum Ran {
    Stopped { flush_by: Instant },
    Failed { flush_by: Instant },
    Interrupted(Signal),
}

struct Boot {
    grpc_socket: SocketAddr,
    rest_socket: SocketAddr,
    migrate_wait: MigrateWait,
    schedule: Schedule,
    outbox: Outbox,
    watches: Watches,
}

async fn run(state: AppState, boot: Boot, drain_window: DrainWindow) -> Ran {
    let Boot { grpc_socket, rest_socket, migrate_wait, schedule, outbox, watches } = boot;
    let failed = |error: &dyn Display| {
        stopped(error);
        Ran::Failed { flush_by: Instant::now() + FLUSH_MAX }
    };

    let mut signals = match Signals::new() {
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
        bound = bind_both(grpc_socket, rest_socket) => bound,
    };
    let listeners = match bound {
        Ok(listeners) => listeners,
        Err(error) => return failed(&error),
    };

    let (drain, mut tasks) = ready(state, listeners, schedule, outbox, watches);

    let signal = tokio::select! {
        signal = signals.next() => signal,
        failure = tasks.failure() => return failed(&failure),
    };
    let signalled = Instant::now();
    let flush_by = signalled + SHUTDOWN_MAX;
    let drain_seconds = drain_window.get().as_secs();
    tracing::info!(signal = signal.name(), drain_seconds, "draining");
    drop(drain);
    assert!(drain_window.get() <= DRAIN_MAX, "{:?}", drain_window.get());
    let window = tokio::select! {
        () = sleep(drain_window.get()) => Window::RanItsCourse,
        signal = signals.next() => return Ran::Interrupted(signal),
        failure = tasks.failure() => {
            stopped(&failure);
            Window::CutShort
        },
    };

    let stopping = tasks.stop();

    let waited = tokio::select! {
        waited = stopping.wait(signalled + FINISHED_BY) => waited,
        signal = signals.next() => return Ran::Interrupted(signal),
    };
    ended(window, waited, flush_by)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Window {
    RanItsCourse,
    CutShort,
}

fn ended(window: Window, waited: Result<(), Failures>, flush_by: Instant) -> Ran {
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
    state: AppState,
    listeners: (TcpListener, TcpListener),
    schedule: Schedule,
    outbox: Outbox,
    watches: Watches,
) -> (Drain, Tasks) {
    let (grpc, rest) = listeners;
    let mut tasks = Tasks::new();
    let (draining, drain) = Draining::within(&tasks);
    let (grpc_state, grpc_draining) = (state.clone(), draining.clone());
    tasks.spawn("gRPC", |stop| grpc::serve(grpc, grpc_state, grpc_draining, stop.closed()));
    let (database, leader_draining) = (state.database.clone(), draining.clone());
    let (context, crons_draining) =
        (Context { database: state.database.clone() }, draining.clone());
    tasks.spawn("crons", |stop| cron::run(schedule, context, crons_draining, stop));
    let context = outbox::Context { database: state.database.clone() };
    let outbox_addresses = outbox.addresses();
    tasks.spawn("outbox", |stop| outbox::run(outbox, context, stop));
    let watch_database = state.database.clone();
    tasks.spawn("watch", |stop| watch::run(watches, watch_database, stop));
    tasks.spawn("REST", |stop| rest::serve(rest, state, draining, stop.closed()));
    tasks.spawn("leader", |stop| leader::lead(database, outbox_addresses, leader_draining, stop));
    (drain, tasks)
}

fn stopped(error: &dyn Display) {
    tracing::error!(%error, "stopped");
}

async fn bind_both(
    grpc_socket: SocketAddr,
    rest_socket: SocketAddr,
) -> Result<(TcpListener, TcpListener), Box<dyn Error>> {
    let grpc = bind("gRPC", "GRPC_SOCKET", grpc_socket).await?;
    let rest = bind("REST", "REST_SOCKET", rest_socket).await?;
    Ok((grpc, rest))
}

async fn bind(
    server: &str,
    variable: &str,
    address: SocketAddr,
) -> Result<TcpListener, Box<dyn Error>> {
    let listener = TcpListener::bind(address)
        .await
        .map_err(|error| format!("{variable}={address}: {error}"))?;
    let bound = listener.local_addr().map_err(|error| format!("{variable}={address}: {error}"))?;
    tracing::info!(address = %bound, "{server} listening");
    Ok(listener)
}

async fn flush_within(telemetry: Telemetry, within: Duration) {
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
    use std::time::Duration;

    use stop::{Failures, Tasks};
    use tokio::time::Instant;

    use super::{Ran, Window, ended};

    async fn failures() -> Failures {
        let mut tasks = Tasks::new();
        tasks.spawn("REST", |_| async { Err("refused".into()) });
        let deadline = Instant::now() + Duration::from_secs(10);
        tasks.stop().wait(deadline).await.unwrap_err()
    }

    #[tokio::test]
    async fn the_run_stops_well_only_if_the_window_ran_its_course_and_every_task_finished() {
        let flush_by = Instant::now();

        let ran = ended(Window::RanItsCourse, Ok(()), flush_by);
        assert!(matches!(ran, Ran::Stopped { flush_by: by } if by == flush_by));
        let ran = ended(Window::CutShort, Ok(()), flush_by);
        assert!(matches!(ran, Ran::Failed { flush_by: by } if by == flush_by));
        for window in [Window::RanItsCourse, Window::CutShort] {
            let ran = ended(window, Err(failures().await), flush_by);
            assert!(matches!(ran, Ran::Failed { flush_by: by } if by == flush_by), "{window:?}");
        }
    }
}
