pub(crate) mod admin;
mod ping;
mod samples;

use prost::Message as _;
use tonic::codegen::tokio_stream::StreamExt as _;

struct Scaffold;

#[tonic::async_trait]
impl crate::proto::scaffold_service_server::ScaffoldService for Scaffold {
    async fn ping(
        &self,
        _: tonic::Request<crate::proto::PingRequest>,
    ) -> Result<tonic::Response<crate::proto::PingResponse>, tonic::Status> {
        Ok(tonic::Response::new(ping::ping()))
    }
}

impl From<crate::parse::FieldError> for tonic::Status {
    fn from(error: crate::parse::FieldError) -> Self {
        Self::invalid_argument(error.to_string())
    }
}

fn database_status(error: &database::Error) -> tonic::Status {
    tracing::error!(%error, "database error");
    let failure = crate::failure::DatabaseFailure::of(error);
    let message = failure.message();
    match failure {
        crate::failure::DatabaseFailure::Unavailable => tonic::Status::unavailable(message),
        crate::failure::DatabaseFailure::Conflicted => tonic::Status::aborted(message),
        crate::failure::DatabaseFailure::CommitUnknown => tonic::Status::unknown(message),
        crate::failure::DatabaseFailure::Internal => tonic::Status::internal(message),
    }
}

fn refused_status(refused: scaffold::watch::Refused) -> tonic::Status {
    match refused {
        scaffold::watch::Refused::Full => {
            tonic::Status::resource_exhausted("the server holds as many watches as it can")
        },
        scaffold::watch::Refused::Stopping => {
            tonic::Status::unavailable("the server is stopping: open the watch again")
        },
    }
}

fn end_status(end: scaffold::watch::End) -> Option<tonic::Status> {
    match end {
        scaffold::watch::End::Last => None,
        scaffold::watch::End::Idle => Some(tonic::Status::unavailable(
            "the watch went too long without a change: open it again",
        )),
        scaffold::watch::End::Stopped => {
            Some(tonic::Status::unavailable("the server is stopping: open the watch again"))
        },
        scaffold::watch::End::Gone => {
            Some(tonic::Status::not_found("what the watch watched is gone"))
        },
    }
}

fn watched<W: scaffold::watch::Watch, M: Send + 'static>(
    first: W::Value,
    watcher: scaffold::watch::Watcher<W>,
    message: fn(W::Value) -> M,
) -> tonic::codegen::BoxStream<M> {
    let after = WatchStream { next: Some(Box::pin(watched_next(watcher))), message };
    Box::pin(tonic::codegen::tokio_stream::once(Ok(message(first))).chain(after))
}

type Next<W> = std::pin::Pin<
    Box<
        dyn Future<
                Output = (
                    scaffold::watch::Watcher<W>,
                    Result<<W as scaffold::watch::Watch>::Value, scaffold::watch::End>,
                ),
            > + Send,
    >,
>;

async fn watched_next<W: scaffold::watch::Watch>(
    mut watcher: scaffold::watch::Watcher<W>,
) -> (scaffold::watch::Watcher<W>, Result<W::Value, scaffold::watch::End>) {
    let next = watcher.next().await;
    (watcher, next)
}

struct WatchStream<W: scaffold::watch::Watch, M> {
    next: Option<Next<W>>,
    message: fn(W::Value) -> M,
}

impl<W: scaffold::watch::Watch, M: Send + 'static> tonic::codegen::tokio_stream::Stream
    for WatchStream<W, M>
{
    type Item = Result<M, tonic::Status>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        let Some(pending) = this.next.as_mut() else {
            return std::task::Poll::Ready(None);
        };
        let std::task::Poll::Ready((watcher, next)) = pending.as_mut().poll(context) else {
            return std::task::Poll::Pending;
        };
        match next {
            Ok(value) => {
                this.next = Some(Box::pin(watched_next(watcher)));
                std::task::Poll::Ready(Some(Ok((this.message)(value))))
            },
            Err(end) => {
                this.next = None;
                std::task::Poll::Ready(end_status(end).map(Err))
            },
        }
    }
}

fn methods(reflected: &[&'static [u8]]) -> Vec<String> {
    let mut methods = Vec::new();
    let all = reflected.iter().copied().chain([tonic_reflection::pb::v1::FILE_DESCRIPTOR_SET]);
    for descriptors in all {
        for (service_name, service) in services(descriptors) {
            let named =
                service.method.iter().map(|method| format!("{service_name}/{}", method.name()));
            methods.extend(named);
        }
    }
    methods
}

fn services(descriptors: &'static [u8]) -> Vec<(String, prost_types::ServiceDescriptorProto)> {
    #[expect(clippy::expect_used, reason = "the descriptors that the build embeds decode")]
    let set = prost_types::FileDescriptorSet::decode(descriptors)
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
    reporter: tonic_health::server::HealthReporter,
    services: Vec<String>,
}

impl Health {
    async fn serving(
        descriptors: &'static [u8],
    ) -> (Self, tonic_health::pb::health_server::HealthServer<tonic_health::server::HealthService>)
    {
        let services: Vec<_> = services(descriptors).into_iter().map(|(name, _)| name).collect();
        assert!(!services.is_empty(), "the protos define this project's services");
        let reporter = tonic_health::server::HealthReporter::new();
        for name in &services {
            reporter.set_service_status(name, tonic_health::ServingStatus::Serving).await;
        }
        let service = tonic_health::pb::health_server::HealthServer::new(
            tonic_health::server::HealthService::from_health_reporter(reporter.clone()),
        );
        (Self { reporter, services }, service)
    }

    async fn not_serving(&self) {
        for name in names(&self.services) {
            self.reporter.set_service_status(name, tonic_health::ServingStatus::NotServing).await;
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
    listener: tokio::net::TcpListener,
    state: crate::state::AppState,
    draining: stop::Draining,
    shutdown: impl Future<Output = ()>,
) -> Result<(), stop::Error> {
    let routes = tonic::service::Routes::new(
        crate::proto::scaffold_service_server::ScaffoldServiceServer::new(Scaffold),
    )
    .add_service(samples::server(state));
    serve_routes(listener, crate::proto::FILE_DESCRIPTOR_SET, routes, draining, shutdown).await
}

pub(crate) async fn serve_routes(
    listener: tokio::net::TcpListener,
    descriptors: &'static [u8],
    routes: tonic::service::Routes,
    draining: stop::Draining,
    shutdown: impl Future<Output = ()>,
) -> Result<(), stop::Error> {
    let reflected = [descriptors, tonic_health::pb::FILE_DESCRIPTOR_SET];
    let (health, health_service) = Health::serving(descriptors).await;
    let shutdown = async move {
        draining.begun().await;
        health.not_serving().await;
        shutdown.await;
        health.end().await;
    };

    let mut reflection = tonic_reflection::server::Builder::configure();
    for descriptors in reflected {
        reflection = reflection.register_encoded_file_descriptor_set(descriptors);
    }
    let reflection = reflection.build_v1()?;
    let routes = routes.add_service(health_service).add_service(reflection);

    let incoming = tonic::transport::server::TcpIncoming::from(listener).with_nodelay(Some(true));

    tonic::transport::Server::builder()
        .layer(telemetry::Requests::grpc(&telemetry::meter(), methods(&reflected)))
        .add_routes(routes)
        .serve_with_incoming_shutdown(incoming, shutdown)
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    fn refused(kind: diesel::result::DatabaseErrorKind) -> diesel::result::Error {
        diesel::result::Error::DatabaseError(kind, Box::new("refused on table samples".to_owned()))
    }

    #[test]
    fn a_database_error_is_a_code_for_what_the_client_can_do_and_says_no_more() {
        let cases = [
            (
                database::Error::Pool(database::PoolError::Timeout(
                    deadpool::managed::TimeoutType::Wait,
                )),
                tonic::Code::Unavailable,
            ),
            (
                database::Error::Query(refused(
                    diesel::result::DatabaseErrorKind::SerializationFailure,
                )),
                tonic::Code::Aborted,
            ),
            (
                database::Error::Aborted(diesel::result::DatabaseErrorKind::SerializationFailure),
                tonic::Code::Aborted,
            ),
            (
                database::Error::CommitUnknown(refused(
                    diesel::result::DatabaseErrorKind::UniqueViolation,
                )),
                tonic::Code::Unknown,
            ),
            (
                database::Error::Query(refused(diesel::result::DatabaseErrorKind::UniqueViolation)),
                tonic::Code::Internal,
            ),
            (
                database::Error::Aborted(diesel::result::DatabaseErrorKind::UniqueViolation),
                tonic::Code::Internal,
            ),
            (
                database::Error::RowCount { expected: 1..=1, found: database::Found::Exactly(0) },
                tonic::Code::Internal,
            ),
            (
                database::Error::RowCount { expected: 0..=1, found: database::Found::PastMax },
                tonic::Code::Internal,
            ),
        ];

        for (error, code) in cases {
            let status = crate::grpc::database_status(&error);

            assert_eq!(status.code(), code, "{error}");
            assert!(!status.message().contains("samples"), "{error}: {}", status.message());
            assert!(status.details().is_empty(), "{error}");
        }
    }
}
