//! The server wiring.

mod ping;
mod samples;

use prost::Message as _;
use prost_types::{FileDescriptorSet, ServiceDescriptorProto};
use telemetry::Requests;
use tokio::net::TcpListener;
use tonic::{
    Request, Response, Status,
    transport::{self, server::TcpIncoming},
};
use tonic_health::{
    ServingStatus,
    pb::health_server::HealthServer,
    server::{HealthReporter, HealthService},
};

use crate::{
    failure::DbFailure,
    parse::FieldError,
    proto::{
        self,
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
fn methods() -> Vec<String> {
    let mut methods = Vec::new();
    let all = REFLECTED.into_iter().chain([tonic_reflection::pb::v1::FILE_DESCRIPTOR_SET]);
    for descriptors in all {
        for (service_name, service) in services(descriptors) {
            let named =
                service.method.iter().map(|method| format!("{service_name}/{}", method.name()));
            methods.extend(named);
        }
    }
    methods
}

/// Each service in `descriptors`, which the build embeds, by its name, as `package.Service`.
fn services(descriptors: &'static [u8]) -> Vec<(String, ServiceDescriptorProto)> {
    // What the build wrote, and so a bug of the build's if it doesn't decode, which no deployment
    // can cause or mend, and which every process test meets at the boot.
    #[expect(clippy::expect_used, reason = "the descriptors that the build embeds decode")]
    let set = FileDescriptorSet::decode(descriptors)
        .expect("the descriptors that the build embeds decode");
    let mut services = Vec::new();
    for file in set.file {
        let package = file.package().to_owned();
        services.extend(file.service.into_iter().map(|service| {
            let name = format!("{package}.{}", service.name());
            (name, service)
        }));
    }
    services
}

/// What gRPC's health says: `SERVING` for the server and for each of its services, until
/// [`Health::not_serving`], which is for good, and nothing once [`serve`] stops, as
/// [`HealthServed`] says.
pub(crate) struct Health {
    reporter: HealthReporter,
    /// Each service whose health is reported, besides the server's own, `""`: each of this
    /// project's, from the descriptors that reflection answers from, so that a service added to
    /// the protos is reported with the rest. Not health's nor reflection's, which answer for the
    /// server.
    services: Vec<String>,
}

impl Health {
    /// The health, serving, and the service that answers for it, which [`serve`] serves.
    pub(crate) async fn serving() -> (Self, HealthServed) {
        let services: Vec<_> =
            services(proto::FILE_DESCRIPTOR_SET).into_iter().map(|(name, _)| name).collect();
        // With none, health would answer only for `""`, and a client that asks for a service by
        // its name would be told that it isn't known.
        assert!(!services.is_empty(), "the protos define this project's services");
        // The server's own, `""`, starts serving.
        let reporter = HealthReporter::new();
        for name in &services {
            reporter.set_service_status(name, ServingStatus::Serving).await;
        }
        let service = HealthServer::new(HealthService::from_health_reporter(reporter.clone()));
        let statuses = Self { reporter: reporter.clone(), services: services.clone() };
        (Self { reporter, services }, HealthServed { service, statuses })
    }

    /// `NOT_SERVING` for the server and for each of its services, which a check made after this
    /// returns sees.
    pub(crate) async fn not_serving(self) {
        let Self { reporter, services } = self;
        for name in names(&services) {
            reporter.set_service_status(name, ServingStatus::NotServing).await;
        }
    }

    /// No status, for the server or for any of its services, so that each watch of one ends, and
    /// a check or a watch made after this returns is told that the service isn't known.
    async fn end(self) {
        let Self { mut reporter, services } = self;
        for name in names(&services) {
            reporter.clear_service_status(name).await;
        }
    }
}

/// The server's own, `""`, then each of `services`.
fn names(services: &[String]) -> impl Iterator<Item = &str> {
    [""].into_iter().chain(services.iter().map(String::as_str))
}

/// gRPC's health service as [`serve`] serves it, with the statuses that it ends at the stop. A
/// watch is a stream that runs until its status goes, and the server finishes only once every
/// stream on it has, so with a status left, one client's watch would keep it running to the
/// deadline.
pub(crate) struct HealthServed {
    service: HealthServer<HealthService>,
    statuses: Health,
}

/// Serves, with `health` answering for it, until `shutdown` resolves, then ends every watch of
/// the health and finishes what is in flight.
pub(crate) async fn serve(
    listener: TcpListener,
    state: AppState,
    health: HealthServed,
    shutdown: impl Future<Output = ()>,
) -> Result<(), stop::Error> {
    let HealthServed { service: health, statuses } = health;
    // Before tonic sees the stop, and so before it waits on the streams that it has.
    let shutdown = async move {
        shutdown.await;
        statuses.end().await;
    };

    let mut reflection = tonic_reflection::server::Builder::configure();
    for descriptors in REFLECTED {
        reflection = reflection.register_encoded_file_descriptor_set(descriptors);
    }
    let reflection = reflection.build_v1()?;

    // tonic's default, which it applies only to a socket that it binds itself.
    let incoming = TcpIncoming::from(listener).with_nodelay(Some(true));

    transport::Server::builder()
        .layer(Requests::grpc(&telemetry::meter(), methods()))
        .add_service(health)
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
