//! The process: config, servers, shutdown.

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

/// The connections that the pool holds at most, out of the server's `max_connections`, which is 100
/// by default. Each process has four more of its own, for the leader's lock, the outbox's listener,
/// the outbox's turns to claim and the watches' listener, and one for the migrations' while it
/// boots.
const CONNECTIONS_MAX: NonZeroUsize = NonZeroUsize::new(10).unwrap();

/// How long each step of taking a connection may wait, as `Database::build` says, before the
/// request fails.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(5)).unwrap();

// A request in flight at the stop can wait its most on each of the three steps of taking a
// connection, whatever the drain window. Not also run its transaction to the end in every case:
// `database` lets each of its `ATTEMPTS_MAX` attempts run to `transaction_timeout`, 10s, which this
// doesn't count. One that takes that long is still running at the deadline, which names its
// server, and the process ends with 1. It runs on until the exit, as phase 5 says, and can commit
// in that time, or Postgres rolls it back as the exit ends its session. #67 is for making the
// whole of it fit.
// In nanoseconds, as whole seconds would round a part of one away.
const _: () =
    assert!(WAIT_MIN.as_nanos() > CONNECTION_WAIT_MAX.get().checked_mul(3).unwrap().as_nanos());

// The crons' task ends, each run's end written, in the wait after the longest drain window.
const _: () = assert!(cron::FINISHED_WITHIN.as_secs() < WAIT_MIN.as_secs());

// So does the outbox's, each message it holds handled or put back.
const _: () = assert!(outbox::FINISHED_WITHIN.as_nanos() < WAIT_MIN.as_nanos());

// The outbox's handlers of a batch hold a connection each at most, and leave the pool most of its
// connections for the requests.
#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const _: () = assert!(
    (outbox::BATCH.get() as usize + outbox::BATCH_IN_DATABASE.get() as usize) * 2
        <= CONNECTIONS_MAX.get()
);

// An export that waits its most still ends within what the flush is given.
const _: () = assert!(telemetry::EXPORT_TIMEOUT.as_nanos() < FLUSH_MAX.as_nanos());

/// The phases of the process, in order:
///
/// 1. **Boot:** the settings, the crons, the outbox's handlers, the pool, the telemetry, the
///    signals, the migrations, the keys held to the database's, as `keys` says, and both sockets
///    bound. Two crons of one key fail the boot here, as `cron::Schedule` says, and so do two
///    handlers of one address, as `outbox::Outbox` says. The migrations run under their lock, which
///    the boot waits for for at most `MIGRATE_WAIT_SECONDS`, as `migrate` says. An error, or a
///    signal, ends the process here, with 1.
/// 2. **Ready:** gRPC's health says `SERVING` and `/readyz` 200, and both servers serve, each a
///    task that runs until the stop. So does the leader's, which waits for the leader's lock, and
///    runs the leader's tasks once it holds it, as `leader` says. Readiness doesn't wait for it. So
///    do the crons, each of which claims the slot it is in at once, and each after it as it starts,
///    as `cron` says. So does the outbox's worker, which listens, claims what is there already, and
///    hands each message to its handler, as `outbox` says. So does the watches' one listener, which
///    wakes each watch of a row that changed, as `watch` says.
/// 3. **Signal:** at the first SIGTERM or SIGINT, the drain begins: gRPC's health says
///    `NOT_SERVING` and `/readyz` 503, and both serve on for the drain window, so that a load
///    balancer sees it. A standby gives up its wait for the leader's lock here, so that it never
///    takes the lock in its drain. No cron claims again either, and a job that runs runs on.
/// 4. **Stop:** the set's stop comes. Each server stops accepting and finishes what it has in
///    flight. gRPC's health first ends each watch of it, a stream that would otherwise run on, and
///    the watches' listener ends, which ends each watch of a row, `UNAVAILABLE`, and refuses a new
///    one, so that its client opens it again on another pod. The leader's tasks finish too, and
///    then the leader lets its lock go, for the next to take. A cron's job that runs sees the stop,
///    and its run's end is written. The outbox claims nothing more, and finishes the messages that
///    it holds.
/// 5. **Wait:** every task, by [`FINISHED_BY`] after the signal, one that fails leaving the rest
///    their time. Each failure, and each task that still runs then, is named in the log, and the
///    process ends with 1. One that fails in the drain window cuts the window short, and the rest
///    still have their time here. A server still running then is aborted, and its requests in
///    flight aren't: tonic and axum each spawn a connection as a task of its own, outside the set.
///    So such a request runs on through the Done phase, and can still answer and commit, until the
///    process exits. #67 is for bounding a request, so that none is left by then.
/// 6. **Done:** the pool closes and what is left of the telemetry is exported, within what is left
///    of [`SHUTDOWN_MAX`], and the process ends with 0.
///
/// A task that ends before the stop, or fails at any point, ends the process with 1, so that it
/// can't sit half alive. Before the signal, that is at once, as nothing was asked to finish. A
/// second signal ends it with 1 too, at once. An error before the telemetry, which is a setting's,
/// is what `main` returns, which Rust prints to stderr as its last words. Once the telemetry is
/// set up, an error goes through it, at `error`.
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
    // A bug of the code's, and no setting's, but the process can't run both crons of a key, nor
    // hand a message to two handlers.
    let schedule = Schedule::new(CRONS).map_err(|error| format!("crons: {error}"))?;
    let outbox = Outbox::new(HANDLERS).map_err(|error| format!("outbox: {error}"))?;

    // `Database::build` reaches no server, so what it refuses is the setting, before any
    // connection. The first is the migrations', once the signals are taken, and a database that is
    // down then fails the boot. Its error never holds the URL, which can hold a password.
    let database = Database::build(database_url.expose(), CONNECTIONS_MAX, CONNECTION_WAIT_MAX)
        .map_err(|error| format!("DATABASE_URL: {error}"))?;

    let telemetry = telemetry::init(telemetry)?;
    // One hub for each watch, each of a topic of its own, which the one listener wakes.
    let mut watches = Watches::new();
    let sample_watch = watches.hub::<Archival>();
    let state = AppState { database: database.clone(), cipher, indexes, sample_watch };
    let boot = Boot { grpc_socket, rest_socket, migrate_wait, schedule, outbox, watches };
    let (code, flush_by) = match run(state, boot, drain_window).await {
        Ran::Stopped { flush_by } => (ExitCode::SUCCESS, flush_by),
        Ran::Failed { flush_by } => (ExitCode::FAILURE, flush_by),
        Ran::Interrupted(signal) => {
            tracing::error!(signal = signal.name(), "a second signal, so the process exits now");
            // 1, as every way that the process ends badly is, so that a supervisor reads one
            // code for all of them, and the line above says which. Not 128 and the signal's
            // number, which says that the signal killed it, where the process chose to end.
            // Nothing more runs: no drop, which would flush the telemetry, and no wait for a
            // task.
            std::process::exit(1);
        },
    };

    // 6. Done.
    database.close();
    let within = flush_by.saturating_duration_since(Instant::now());
    // The wait ends by `FINISHED_BY`, which leaves `FLUSH_MAX`, so none left is a runtime that
    // stalled past it. Said, and not an assertion, as the code is decided, and a stall is no bug
    // here, but the line would be the one sign of it, as the flush that follows gets nothing.
    if within.is_zero() {
        tracing::warn!("no time left to flush the telemetry");
    }
    flush_within(telemetry, within).await;
    Ok(code)
}

/// How the phases up to the wait ended, and when the flush is to be done by: what is left of
/// [`SHUTDOWN_MAX`] after a signal, and [`FLUSH_MAX`] from a failure that came before one.
enum Ran {
    /// Every task finished in its time.
    Stopped { flush_by: Instant },
    /// The boot failed, or a task did, before the signal or after it, each error logged as it
    /// came.
    Failed { flush_by: Instant },
    /// The signal that came after the first.
    Interrupted(Signal),
}

/// What the rest of the boot takes besides the state: the sockets, how long the migrations' lock
/// is waited for, the crons, the outbox's handlers and the watches.
struct Boot {
    grpc_socket: SocketAddr,
    rest_socket: SocketAddr,
    migrate_wait: MigrateWait,
    schedule: Schedule,
    outbox: Outbox,
    watches: Watches,
}

/// The phases from the boot's signals, migrations and sockets to the wait, as [`main`] says, with
/// the migrations and both servers over `state`, and `drain_window`.
async fn run(state: AppState, boot: Boot, drain_window: DrainWindow) -> Ran {
    let Boot { grpc_socket, rest_socket, migrate_wait, schedule, outbox, watches } = boot;
    let failed = |error: &dyn Display| {
        stopped(error);
        Ran::Failed { flush_by: Instant::now() + FLUSH_MAX }
    };

    // 1. Boot, the rest of it. The signals first, so that one that comes while the migrations' lock
    // is waited for, or the sockets are bound, is taken, and ends the boot with 1. One that came
    // before them ended the process as the system's default does. That matters most for the wait:
    // as PID 1 in a container, the process with no handler would never see a SIGTERM, and would
    // wait on until the kill.
    let mut signals = match Signals::new() {
        Ok(signals) => signals,
        Err(error) => return failed(&format!("signals: {error}")),
    };
    if let Err(error) = migrate::migrate(&state.database, migrate_wait, &mut signals).await {
        return failed(&error);
    }
    // After the migrations, which make the table, and before either server, so that no request
    // seals or tags under keys that aren't the data's.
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

    // 2. Ready.
    let (drain, mut tasks) = ready(state, listeners, schedule, outbox, watches);

    // 3. Signal.
    let signal = tokio::select! {
        signal = signals.next() => signal,
        failure = tasks.failure() => return failed(&failure),
    };
    let signalled = Instant::now();
    let flush_by = signalled + SHUTDOWN_MAX;
    let drain_seconds = drain_window.get().as_secs();
    tracing::info!(signal = signal.name(), drain_seconds, "draining");
    // Begins the drain, which both servers, the leader and the crons see.
    drop(drain);
    // As `DrainWindow` parses it, so that the wait after it has at least `WAIT_MIN`.
    assert!(drain_window.get() <= DRAIN_MAX, "{:?}", drain_window.get());
    // A task that fails cuts the window short, and not the others, which still finish in the
    // wait.
    let window = tokio::select! {
        () = sleep(drain_window.get()) => Window::RanItsCourse,
        signal = signals.next() => return Ran::Interrupted(signal),
        failure = tasks.failure() => {
            stopped(&failure);
            Window::CutShort
        },
    };

    // 4. Stop.
    let stopping = tasks.stop();

    // 5. Wait.
    let waited = tokio::select! {
        waited = stopping.wait(signalled + FINISHED_BY) => waited,
        signal = signals.next() => return Ran::Interrupted(signal),
    };
    ended(window, waited, flush_by)
}

/// How the drain window ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Window {
    /// It ran for as long as `DRAIN_SECONDS` says.
    RanItsCourse,
    /// A task failed within it.
    CutShort,
}

/// How the run ended, from the drain's `window` and the wait's `waited`: well only if the window
/// ran its course and the wait found no failure. Each failure that the wait names is logged here,
/// and one that cut the window short was logged as it came.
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

/// The second phase: both servers, the leader's task, the crons of `schedule`, the worker of
/// `outbox` and the listener of `watches` over `state`, the servers on `listeners` as [`bind_both`]
/// gives them, each a task that runs until the stop, and ready, as each server says until the
/// [`Drain`] begins.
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

/// Logs `error` as what stops the process, which ends with 1.
fn stopped(error: &dyn Display) {
    tracing::error!(%error, "stopped");
}

/// Both sockets, bound before either serves, so that one that can't be bound stops the boot.
async fn bind_both(
    grpc_socket: SocketAddr,
    rest_socket: SocketAddr,
) -> Result<(TcpListener, TcpListener), Box<dyn Error>> {
    let grpc = bind("gRPC", "GRPC_SOCKET", grpc_socket).await?;
    let rest = bind("REST", "REST_SOCKET", rest_socket).await?;
    Ok((grpc, rest))
}

/// A socket bound to `address`, the setting `variable`, for the server `server`, which says where.
async fn bind(
    server: &str,
    variable: &str,
    address: SocketAddr,
) -> Result<TcpListener, Box<dyn Error>> {
    let listener = TcpListener::bind(address)
        .await
        .map_err(|error| format!("{variable}={address}: {error}"))?;
    // What it bound, which for port 0 is the port that the system chose.
    let bound = listener.local_addr().map_err(|error| format!("{variable}={address}: {error}"))?;
    tracing::info!(address = %bound, "{server} listening");
    Ok(listener)
}

/// Exports what is left, for at most `within`. Off the async workers, as the SDK's shutdown blocks,
/// and its exports run on them. A failure is said on stdout alone, as the exporter is gone, and
/// doesn't change how the process ends.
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

    /// What a wait gives when its one task, `REST`, fails, which it does at once, far before the
    /// deadline.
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
        // A task failed in the window, and the rest finished in the wait.
        let ran = ended(Window::CutShort, Ok(()), flush_by);
        assert!(matches!(ran, Ran::Failed { flush_by: by } if by == flush_by));
        for window in [Window::RanItsCourse, Window::CutShort] {
            let ran = ended(window, Err(failures().await), flush_by);
            assert!(matches!(ran, Ran::Failed { flush_by: by } if by == flush_by), "{window:?}");
        }
    }
}
