//! The process: config, servers, shutdown.

mod env;
mod failure;
mod grpc;
mod parse;
mod proto;
mod rest;
mod state;
#[cfg(test)]
mod testing;

use std::{error::Error, net::SocketAddr, num::NonZeroUsize, pin::pin, time::Duration};

use db::{Db, WaitTimeout};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    sync::watch,
    time::timeout,
};

use crate::{env::Settings, state::AppState};

/// The connections that the pool holds at most, out of the server's `max_connections`, which is 100
/// by default.
const CONNECTIONS_MAX: NonZeroUsize = NonZeroUsize::new(10).unwrap();

/// How long each step of taking a connection may wait, as `Db::build` says, before the request
/// fails.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(5)).unwrap();

/// How long the servers have, once a signal comes, to finish what they have in flight, before the
/// process ends without them. Under the 30 seconds that Kubernetes waits by default before it kills
/// a container, so that the process ends itself and says why. A client that never finishes its
/// request would otherwise keep it from ending at all.
const SHUTDOWN_MAX: Duration = Duration::from_secs(20);

// Each of the three steps of taking a connection can wait its most, and a request that waits on
// every one still has time to run.
const _: () = assert!(SHUTDOWN_MAX.as_secs() > 3 * CONNECTION_WAIT_MAX.get().as_secs());

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let settings = Settings::read()?;

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;

    // `Db::build` reaches no server, so a database that is down fails each request and not the
    // start. Its error never holds the URL, which can hold a password.
    let db = Db::build(settings.database_url.expose(), CONNECTIONS_MAX, CONNECTION_WAIT_MAX)
        .map_err(|error| format!("DATABASE_URL: {error}"))?;
    let state = AppState { db };

    // Both bound before either serves, so a socket that can't be bound stops the start.
    let grpc = bind("gRPC", "GRPC_SOCKET", settings.grpc_socket).await?;
    let rest = bind("REST", "REST_SOCKET", settings.rest_socket).await?;

    // One stop for both servers: each finishes what it has in flight once a signal comes. Nothing
    // is ever sent, and the stop is the sender gone, which is when `changed` returns, as an error.
    let (stop, stopping) = watch::channel(());
    let stopped = |mut stopping: watch::Receiver<()>| async move {
        let changed = stopping.changed().await;
        assert!(changed.is_err(), "nothing is sent on the stop, which is only dropped");
    };
    let grpc = grpc::serve(grpc, state.clone(), stopped(stopping.clone()));
    let rest = rest::serve(rest, state, stopped(stopping));
    let signalled = async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    };

    // A server that fails ends the process, and the other with it.
    let servers = async { tokio::try_join!(grpc, rest).map(|((), ())| ()) };
    serve_until(servers, signalled, stop, SHUTDOWN_MAX).await
}

/// Runs `servers` until `signal`, then drops `stop`, and gives them `deadline` to finish what they
/// have in flight. Each way that they end before the signal is an error: they serve until stopped.
async fn serve_until(
    servers: impl Future<Output = Result<(), Box<dyn Error>>>,
    signal: impl Future<Output = ()>,
    stop: watch::Sender<()>,
    deadline: Duration,
) -> Result<(), Box<dyn Error>> {
    let mut servers = pin!(servers);
    tokio::select! {
        served = &mut servers => {
            served?;
            return Err("a server stopped with no signal".into());
        },
        () = signal => {},
    }

    drop(stop);
    match timeout(deadline, servers).await {
        Ok(served) => served,
        Err(_elapsed) => {
            Err(format!("still serving {}s after the signal", deadline.as_secs()).into())
        },
    }
}

/// A socket bound to `address`, the setting `variable`, for the server `server`.
async fn bind(
    server: &str,
    variable: &str,
    address: SocketAddr,
) -> Result<TcpListener, Box<dyn Error>> {
    let listener = TcpListener::bind(address)
        .await
        .map_err(|error| format!("{variable}={address}: {error}"))?;
    println!("{server} on {address}");
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use std::{error::Error, future, time::Duration};

    use tokio::sync::watch;

    use super::serve_until;

    /// A deadline that the tests' paused clock reaches at once, where nothing else is left to run.
    const DEADLINE: Duration = Duration::from_secs(20);

    /// Servers that serve until the stop, then take `rest` more to finish.
    async fn finishing(
        mut stopping: watch::Receiver<()>,
        rest: Duration,
    ) -> Result<(), Box<dyn Error>> {
        assert!(stopping.changed().await.is_err());
        tokio::time::sleep(rest).await;
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn servers_that_finish_by_the_deadline_end_well() {
        let (stop, stopping) = watch::channel(());
        let servers = finishing(stopping, DEADLINE.checked_sub(Duration::from_millis(1)).unwrap());

        serve_until(servers, future::ready(()), stop, DEADLINE).await.unwrap();
    }

    /// As a client that never finishes its request keeps a server from finishing.
    #[tokio::test(start_paused = true)]
    async fn servers_still_serving_at_the_deadline_are_an_error() {
        let (stop, stopping) = watch::channel(());
        let servers = finishing(stopping, DEADLINE + Duration::from_millis(1));

        let error = serve_until(servers, future::ready(()), stop, DEADLINE).await.unwrap_err();
        assert_eq!(error.to_string(), "still serving 20s after the signal");
    }

    /// The stop comes only with the signal, so servers that wait for it wait for the signal too.
    #[tokio::test(start_paused = true)]
    async fn the_stop_waits_for_the_signal() {
        let (stop, stopping) = watch::channel(());
        let servers = finishing(stopping, Duration::ZERO);
        let signal = tokio::time::sleep(DEADLINE * 2);

        let started = tokio::time::Instant::now();
        serve_until(servers, signal, stop, DEADLINE).await.unwrap();
        assert_eq!(started.elapsed(), DEADLINE * 2);
    }

    #[tokio::test(start_paused = true)]
    async fn servers_that_end_before_the_signal_are_an_error() {
        let failed = async { Err::<(), Box<dyn Error>>("bind".into()) };
        let (stop, _stopping) = watch::channel(());
        let error = serve_until(failed, future::pending(), stop, DEADLINE).await.unwrap_err();
        assert_eq!(error.to_string(), "bind");

        let ended = async { Ok::<(), Box<dyn Error>>(()) };
        let (stop, _stopping) = watch::channel(());
        let error = serve_until(ended, future::pending(), stop, DEADLINE).await.unwrap_err();
        assert_eq!(error.to_string(), "a server stopped with no signal");
    }
}
