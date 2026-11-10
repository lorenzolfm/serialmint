//! The server wiring.

mod ping;
mod samples;

use std::error::Error;

use prost::Message as _;
use prost_types::FileDescriptorSet;
use telemetry::Requests;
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
        samples_service_server::SamplesServiceServer,
        scaffold_service_server::{ScaffoldService, ScaffoldServiceServer},
    },
    state::AppState,
};

struct Scaffold;

#[tonic::async_trait]
impl ScaffoldService for Scaffold {
    async fn ping(
        &self,
        _: Request<proto::PingRequest>,
    ) -> Result<Response<proto::PingResponse>, Status> {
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
/// it, with [`DbFailure`]'s message. The error itself goes to the log.
fn db_status(error: &db::Error) -> Status {
    tracing::error!(%error, "database error");
    let failure = DbFailure::of(error);
    let message = failure.message();
    match failure {
        DbFailure::Unavailable => Status::unavailable(message),
        DbFailure::Conflicted => Status::aborted(message),
        DbFailure::CommitUnknown => Status::unknown(message),
        DbFailure::Internal => Status::internal(message),
    }
}

/// The descriptors that reflection answers from, besides its own, which it adds.
const REFLECTED: [&[u8]; 2] = [proto::FILE_DESCRIPTOR_SET, tonic_health::pb::FILE_DESCRIPTOR_SET];

/// Every method that the server serves, as `package.Service/Method`, from the descriptors of each
/// service, reflection's too. So the request layer records a call to any other by a constant, and
/// not by what the client sent.
fn methods() -> Result<Vec<String>, prost::DecodeError> {
    let mut methods = Vec::new();
    let all = REFLECTED.into_iter().chain([tonic_reflection::pb::v1::FILE_DESCRIPTOR_SET]);
    for descriptors in all {
        for file in FileDescriptorSet::decode(descriptors)?.file {
            for service in &file.service {
                let service_name = format!("{}.{}", file.package(), service.name());
                let named =
                    service.method.iter().map(|method| format!("{service_name}/{}", method.name()));
                methods.extend(named);
            }
        }
    }
    Ok(methods)
}

/// Serves until `shutdown` resolves, then finishes what is in flight.
pub async fn serve(
    listener: TcpListener,
    state: AppState,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Box<dyn Error>> {
    let (health_reporter, health_service) = tonic_health::server::health_reporter();
    health_reporter.set_serving::<ScaffoldServiceServer<Scaffold>>().await;
    health_reporter.set_serving::<SamplesServiceServer<samples::Samples>>().await;

    let mut reflection = tonic_reflection::server::Builder::configure();
    for descriptors in REFLECTED {
        reflection = reflection.register_encoded_file_descriptor_set(descriptors);
    }
    let reflection = reflection.build_v1()?;

    // tonic's default, which it applies only to a socket that it binds itself.
    let incoming = TcpIncoming::from(listener).with_nodelay(Some(true));

    transport::Server::builder()
        .layer(Requests::grpc(&telemetry::meter(), methods()?))
        .add_service(health_service)
        .add_service(reflection)
        .add_service(ScaffoldServiceServer::new(Scaffold))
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
