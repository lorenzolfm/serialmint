mod ping;
mod samples;

use std::{
    pin::Pin,
    task::{self, Poll},
};

use prost::Message as _;
use prost_types::{FileDescriptorSet, ServiceDescriptorProto};
use scaffold::watch::{End, Refused, Watch, Watcher};
use stop::Draining;
use telemetry::Requests;
use tokio::net::TcpListener;
use tonic::{
    Request, Response, Status,
    codegen::{
        BoxStream,
        tokio_stream::{self, Stream, StreamExt as _},
    },
    transport::{self, server::TcpIncoming},
};
use tonic_health::{
    ServingStatus,
    pb::health_server::HealthServer,
    server::{HealthReporter, HealthService},
};

use crate::{
    failure::DatabaseFailure,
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

impl From<FieldError> for Status {
    fn from(error: FieldError) -> Self {
        Self::invalid_argument(error.to_string())
    }
}

fn database_status(error: &database::Error) -> Status {
    tracing::error!(%error, "database error");
    let failure = DatabaseFailure::of(error);
    let message = failure.message();
    match failure {
        DatabaseFailure::Unavailable => Status::unavailable(message),
        DatabaseFailure::Conflicted => Status::aborted(message),
        DatabaseFailure::CommitUnknown => Status::unknown(message),
        DatabaseFailure::Internal => Status::internal(message),
    }
}

fn refused_status(refused: Refused) -> Status {
    match refused {
        Refused::Full => Status::resource_exhausted("the server holds as many watches as it can"),
        Refused::Stopping => Status::unavailable("the server is stopping: open the watch again"),
    }
}

fn end_status(end: End) -> Option<Status> {
    match end {
        End::Last => None,
        End::Idle => {
            Some(Status::unavailable("the watch went too long without a change: open it again"))
        },
        End::Stopped => Some(Status::unavailable("the server is stopping: open the watch again")),
        End::Gone => Some(Status::not_found("what the watch watched is gone")),
    }
}

fn watched<W: Watch, M: Send + 'static>(
    first: W::Value,
    watcher: Watcher<W>,
    message: fn(W::Value) -> M,
) -> BoxStream<M> {
    let after = WatchStream { next: Some(Box::pin(watched_next(watcher))), message };
    Box::pin(tokio_stream::once(Ok(message(first))).chain(after))
}

type Next<W> = Pin<Box<dyn Future<Output = (Watcher<W>, Result<<W as Watch>::Value, End>)> + Send>>;

async fn watched_next<W: Watch>(mut watcher: Watcher<W>) -> (Watcher<W>, Result<W::Value, End>) {
    let next = watcher.next().await;
    (watcher, next)
}

struct WatchStream<W: Watch, M> {
    next: Option<Next<W>>,
    message: fn(W::Value) -> M,
}

impl<W: Watch, M: Send + 'static> Stream for WatchStream<W, M> {
    type Item = Result<M, Status>;

    fn poll_next(
        self: Pin<&mut Self>,
        context: &mut task::Context<'_>,
    ) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        let Some(pending) = this.next.as_mut() else {
            return Poll::Ready(None);
        };
        let Poll::Ready((watcher, next)) = pending.as_mut().poll(context) else {
            return Poll::Pending;
        };
        match next {
            Ok(value) => {
                this.next = Some(Box::pin(watched_next(watcher)));
                Poll::Ready(Some(Ok((this.message)(value))))
            },
            Err(end) => {
                this.next = None;
                Poll::Ready(end_status(end).map(Err))
            },
        }
    }
}

const REFLECTED: [&[u8]; 2] = [proto::FILE_DESCRIPTOR_SET, tonic_health::pb::FILE_DESCRIPTOR_SET];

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

fn services(descriptors: &'static [u8]) -> Vec<(String, ServiceDescriptorProto)> {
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

struct Health {
    reporter: HealthReporter,
    services: Vec<String>,
}

impl Health {
    async fn serving() -> (Self, HealthServer<HealthService>) {
        let services: Vec<_> =
            services(proto::FILE_DESCRIPTOR_SET).into_iter().map(|(name, _)| name).collect();
        assert!(!services.is_empty(), "the protos define this project's services");
        let reporter = HealthReporter::new();
        for name in &services {
            reporter.set_service_status(name, ServingStatus::Serving).await;
        }
        let service = HealthServer::new(HealthService::from_health_reporter(reporter.clone()));
        (Self { reporter, services }, service)
    }

    async fn not_serving(&self) {
        for name in names(&self.services) {
            self.reporter.set_service_status(name, ServingStatus::NotServing).await;
        }
    }

    async fn end(self) {
        let Self { mut reporter, services } = self;
        for name in names(&services) {
            reporter.clear_service_status(name).await;
        }
    }
}

fn names(services: &[String]) -> impl Iterator<Item = &str> {
    [""].into_iter().chain(services.iter().map(String::as_str))
}

pub(crate) async fn serve(
    listener: TcpListener,
    state: AppState,
    draining: Draining,
    shutdown: impl Future<Output = ()>,
) -> Result<(), stop::Error> {
    let (health, health_service) = Health::serving().await;
    let shutdown = async move {
        draining.begun().await;
        health.not_serving().await;
        shutdown.await;
        health.end().await;
    };

    let mut reflection = tonic_reflection::server::Builder::configure();
    for descriptors in REFLECTED {
        reflection = reflection.register_encoded_file_descriptor_set(descriptors);
    }
    let reflection = reflection.build_v1()?;

    let incoming = TcpIncoming::from(listener).with_nodelay(Some(true));

    transport::Server::builder()
        .layer(Requests::grpc(&telemetry::meter(), methods()))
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
    use database::Found;
    use deadpool::managed::TimeoutType;
    use diesel::result::{DatabaseErrorKind, Error as DieselError};
    use tonic::Code;

    use super::database_status;

    fn refused(kind: DatabaseErrorKind) -> DieselError {
        DieselError::DatabaseError(kind, Box::new("refused on table samples".to_owned()))
    }

    #[test]
    fn a_database_error_is_a_code_for_what_the_client_can_do_and_says_no_more() {
        use DatabaseErrorKind::{SerializationFailure, UniqueViolation};
        let cases = [
            (
                database::Error::Pool(database::PoolError::Timeout(TimeoutType::Wait)),
                Code::Unavailable,
            ),
            (database::Error::Query(refused(SerializationFailure)), Code::Aborted),
            (database::Error::Aborted(SerializationFailure), Code::Aborted),
            (database::Error::CommitUnknown(refused(UniqueViolation)), Code::Unknown),
            (database::Error::Query(refused(UniqueViolation)), Code::Internal),
            (database::Error::Aborted(UniqueViolation), Code::Internal),
            (
                database::Error::RowCount { expected: 1..=1, found: Found::Exactly(0) },
                Code::Internal,
            ),
            (database::Error::RowCount { expected: 0..=1, found: Found::PastMax }, Code::Internal),
        ];

        for (error, code) in cases {
            let status = database_status(&error);

            assert_eq!(status.code(), code, "{error}");
            assert!(!status.message().contains("samples"), "{error}: {}", status.message());
            assert!(status.details().is_empty(), "{error}");
        }
    }
}
