//! The server wiring.

mod parse;
mod ping;
mod samples;

use std::error::Error;

use db::Db;
use tokio::net::TcpListener;
use tonic::{
    Request, Response, Status,
    transport::{self, server::TcpIncoming},
};

use crate::proto::{
    self,
    samples_server::SamplesServer,
    scaffold_server::{Scaffold, ScaffoldServer},
};

struct ScaffoldService;

#[tonic::async_trait]
impl Scaffold for ScaffoldService {
    async fn ping(&self, _: Request<()>) -> Result<Response<proto::PingResponse>, Status> {
        Ok(Response::new(ping::ping()))
    }
}

/// What a client gets for a failure of the database: a code for what the client can do about it,
/// and a message that says no more. The error can name the schema and the values in a statement, so
/// it goes to stderr. Each variant by name, and no wildcard, so that one added to `db::Error` fails
/// to compile here until it has a code.
fn db_status(error: &db::Error) -> Status {
    eprintln!("database error: {error}");
    match error {
        // No connection, so nothing ran, and the same request can come again.
        db::Error::Pool(_) => Status::unavailable("the database is unavailable, try again"),
        // Every attempt failed to serialize, so nothing committed, and the same request can get
        // through once the others have.
        db::Error::Query(_) | db::Error::Aborted(_) if error.is_serialization_failure() => {
            Status::aborted("the request conflicted with others, try again")
        },
        // The change may have committed, so a request that makes one again may make it twice.
        db::Error::CommitUnknown(_) => Status::unknown("the change may or may not have been made"),
        // A statement that failed, or that touched other rows than it should: the server's own.
        db::Error::Query(_)
        | db::Error::Aborted(_)
        | db::Error::TooManyRows
        | db::Error::WrongRowCount { .. } => Status::internal("internal error"),
    }
}

/// Serves until `shutdown` resolves, then finishes what is in flight.
pub async fn serve(
    listener: TcpListener,
    db: Db,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Box<dyn Error>> {
    let (health_reporter, health_service) = tonic_health::server::health_reporter();
    health_reporter.set_serving::<ScaffoldServer<ScaffoldService>>().await;
    health_reporter.set_serving::<SamplesServer<samples::SamplesService>>().await;

    let reflection = tonic_reflection::server::Builder::configure()
        .register_encoded_file_descriptor_set(proto::FILE_DESCRIPTOR_SET)
        .register_encoded_file_descriptor_set(tonic_health::pb::FILE_DESCRIPTOR_SET)
        .build_v1()?;

    // tonic's default, which it applies only to a socket that it binds itself.
    let incoming = TcpIncoming::from(listener).with_nodelay(Some(true));

    transport::Server::builder()
        .add_service(health_service)
        .add_service(reflection)
        .add_service(ScaffoldServer::new(ScaffoldService))
        .add_service(samples::server(db))
        .serve_with_incoming_shutdown(incoming, shutdown)
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use deadpool::managed::TimeoutType;
    use diesel::result::{DatabaseErrorKind, Error as DieselError};
    use tonic::Code;

    use super::db_status;

    /// The SQLSTATE of each refusal that a statement can fail with, and its text, which names a
    /// table, so that a status that carried it would show.
    fn refused(kind: DatabaseErrorKind) -> DieselError {
        DieselError::DatabaseError(kind, Box::new("refused on table samples".to_owned()))
    }

    #[test]
    fn a_database_error_is_a_code_for_what_the_client_can_do_and_says_no_more() {
        use DatabaseErrorKind::{SerializationFailure, UniqueViolation};
        let cases = [
            (db::Error::Pool(db::PoolError::Timeout(TimeoutType::Wait)), Code::Unavailable),
            (db::Error::Query(refused(SerializationFailure)), Code::Aborted),
            (db::Error::Aborted(SerializationFailure), Code::Aborted),
            (db::Error::CommitUnknown(refused(UniqueViolation)), Code::Unknown),
            (db::Error::Query(refused(UniqueViolation)), Code::Internal),
            (db::Error::Query(DieselError::NotFound), Code::Internal),
            (db::Error::Aborted(UniqueViolation), Code::Internal),
            (db::Error::TooManyRows, Code::Internal),
            (db::Error::WrongRowCount { expected: 1, affected: 2 }, Code::Internal),
        ];

        for (error, code) in cases {
            let status = db_status(&error);

            assert_eq!(status.code(), code, "{error}");
            assert!(!status.message().contains("samples"), "{error}: {}", status.message());
            assert!(status.details().is_empty(), "{error}");
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::{error::Error, future, net::SocketAddr, num::NonZeroUsize, time::Duration};

    use db::{Db, WaitTimeout, testing::Database};
    use tokio::net::TcpListener;
    use tokio_postgres::{Client, NoTls};

    /// Far more than a test waits for a connection.
    const WAIT_MAX: Duration = Duration::from_secs(10);

    /// The server, on loopback, over a database of its own, as a client reaches it.
    pub(crate) struct Served {
        /// Holds the database for as long as the test does.
        pub(crate) database: Database,
        pub(crate) url: String,
    }

    impl Served {
        pub(crate) async fn start() -> Result<Self, Box<dyn Error>> {
            let database = db::testing::database().await;
            let wait = WaitTimeout::new(WAIT_MAX).ok_or("a wait of zero")?;
            let db = Db::build(database.url(), NonZeroUsize::MIN, wait)?;

            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let address: SocketAddr = listener.local_addr()?;
            // As text, as the error isn't `Send`. A server that fails leaves the test's client
            // nothing to connect to.
            let serve = super::serve(listener, db, future::pending());
            tokio::spawn(async move { serve.await.map_err(|error| error.to_string()) });

            Ok(Self { database, url: format!("http://{address}") })
        }

        /// A client to the database under the server, which looks at it from outside.
        pub(crate) async fn look(&self) -> Result<Client, tokio_postgres::Error> {
            let (client, connection) = tokio_postgres::connect(self.database.url(), NoTls).await?;
            tokio::spawn(connection);
            Ok(client)
        }
    }
}
