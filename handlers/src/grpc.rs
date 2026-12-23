pub mod admin;
mod whole;

pub const MESSAGE_BYTES_MAX: std::num::NonZeroUsize = crate::rest::BODY_MAX;

struct Serialmint;

impl crate::grpc::whole::public::SerialmintService for Serialmint {
    const PING_TRANSACTIONS: database::Budget = database::Budget::of(0);

    fn ping(
        &self,
        _: tonic::Request<crate::grpc::whole::public::PingRequest>,
    ) -> impl Future<Output = Result<tonic::Response<crate::proto::PingResponse>, tonic::Status>>
    {
        std::future::ready(Ok(tonic::Response::new(crate::proto::PingResponse {
            message: features::ping::ping().to_owned(),
        })))
    }
}

impl From<crate::parse::FieldError> for tonic::Status {
    fn from(error: crate::parse::FieldError) -> Self {
        crate::grpc::admin::refusal::invalid_field(error.field(), &error.to_string())
    }
}

fn database_status(error: &database::Error) -> tonic::Status {
    tracing::error!(%error, "database error");
    let failure = crate::failure::DatabaseFailure::classify(error);
    let message = failure.message();
    match failure {
        crate::failure::DatabaseFailure::Unavailable => tonic::Status::unavailable(message),
        crate::failure::DatabaseFailure::Conflicted => tonic::Status::aborted(message),
        crate::failure::DatabaseFailure::CommitUnknown => tonic::Status::unknown(message),
        crate::failure::DatabaseFailure::Internal => tonic::Status::internal(message),
    }
}

#[must_use]
pub fn routes() -> tonic::service::Routes {
    crate::grpc::whole::public::routes(Serialmint)
}

#[cfg(test)]
mod tests {
    fn refused(kind: diesel::result::DatabaseErrorKind) -> diesel::result::Error {
        diesel::result::Error::DatabaseError(kind, Box::new("refused on table proofs".to_owned()))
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
            assert!(!status.message().contains("proofs"), "{error}: {}", status.message());
            assert!(status.details().is_empty(), "{error}");
        }
    }
}
