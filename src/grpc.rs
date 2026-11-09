//! The server wiring.

mod ping;
mod samples;

use std::error::Error;

use tokio::net::TcpListener;
use tonic::{
    Request, Response, Status,
    transport::{self, server::TcpIncoming},
};

use crate::{
    failure::DbFailure,
    parse::FieldError,
    proto::{
        self,
        samples_server::SamplesServer,
        scaffold_server::{Scaffold, ScaffoldServer},
    },
    state::AppState,
};

struct ScaffoldService;

#[tonic::async_trait]
impl Scaffold for ScaffoldService {
    async fn ping(&self, _: Request<()>) -> Result<Response<proto::PingResponse>, Status> {
        Ok(Response::new(ping::ping()))
    }
}

/// A field that breaks its rule is the client's to fix, and the message names it.
impl From<FieldError> for Status {
    fn from(error: FieldError) -> Self {
        Self::invalid_argument(error.to_string())
    }
}

/// What a client gets for a failure of the database: the code for what the client can do about
/// it, with [`DbFailure`]'s message. The error itself goes to stderr.
fn db_status(error: &db::Error) -> Status {
    eprintln!("database error: {error}");
    let failure = DbFailure::of(error);
    let message = failure.message();
    match failure {
        DbFailure::Unavailable => Status::unavailable(message),
        DbFailure::Conflicted => Status::aborted(message),
        DbFailure::CommitUnknown => Status::unknown(message),
        DbFailure::Internal => Status::internal(message),
    }
}

/// Serves until `shutdown` resolves, then finishes what is in flight.
pub async fn serve(
    listener: TcpListener,
    state: AppState,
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
        .add_service(samples::server(state))
        .serve_with_incoming_shutdown(incoming, shutdown)
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use db::Found;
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
            (db::Error::Aborted(UniqueViolation), Code::Internal),
            (db::Error::RowCount { expected: 1..=1, found: Found::Exactly(0) }, Code::Internal),
            (db::Error::RowCount { expected: 0..=1, found: Found::PastMax }, Code::Internal),
        ];

        for (error, code) in cases {
            let status = db_status(&error);

            assert_eq!(status.code(), code, "{error}");
            assert!(!status.message().contains("samples"), "{error}: {}", status.message());
            assert!(status.details().is_empty(), "{error}");
        }
    }
}
