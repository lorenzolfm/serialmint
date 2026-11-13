use std::{panic::Location, time::Instant};

use diesel::result::{DatabaseErrorKind, Error as DieselError};
use opentelemetry::KeyValue;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

use crate::{error::Refusal, metrics::Metrics};

#[derive(Clone, Copy)]
pub enum Operation {
    Select,
    Insert,
    Update,
    Delete,
}

impl Operation {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Select => "SELECT",
            Self::Insert => "INSERT",
            Self::Update => "UPDATE",
            Self::Delete => "DELETE",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ErrorType {
    UniqueViolation,
    ForeignKeyViolation,
    UnableToSendCommand,
    SerializationFailure,
    ReadOnlyTransaction,
    RestrictViolation,
    NotNullViolation,
    CheckViolation,
    ExclusionViolation,
    ClosedConnection,
    InFailedSqlTransaction,
    Unknown,
    QueryBuilder,
    Serialization,
    Deserialization,
    RowCount,
    Other,
}

impl ErrorType {
    pub(crate) fn of(refusal: &Refusal) -> Self {
        match refusal {
            Refusal::Query(DieselError::DatabaseError(kind, _)) => Self::refused(*kind),
            Refusal::Query(DieselError::QueryBuilderError(_)) => Self::QueryBuilder,
            Refusal::Query(DieselError::SerializationError(_)) => Self::Serialization,
            Refusal::Query(DieselError::DeserializationError(_)) => Self::Deserialization,
            Refusal::Query(_) => Self::Other,
            Refusal::Aborted { first: _, own: DatabaseErrorKind::Unknown } => {
                Self::InFailedSqlTransaction
            },
            Refusal::Aborted { first: _, own } => Self::refused(*own),
            Refusal::RowCount { .. } => Self::RowCount,
        }
    }

    fn refused(kind: DatabaseErrorKind) -> Self {
        use DatabaseErrorKind as Kind;
        match kind {
            Kind::UniqueViolation => Self::UniqueViolation,
            Kind::ForeignKeyViolation => Self::ForeignKeyViolation,
            Kind::UnableToSendCommand => Self::UnableToSendCommand,
            Kind::SerializationFailure => Self::SerializationFailure,
            Kind::ReadOnlyTransaction => Self::ReadOnlyTransaction,
            Kind::RestrictViolation => Self::RestrictViolation,
            Kind::NotNullViolation => Self::NotNullViolation,
            Kind::CheckViolation => Self::CheckViolation,
            Kind::ExclusionViolation => Self::ExclusionViolation,
            Kind::ClosedConnection => Self::ClosedConnection,
            _ => Self::Unknown,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::UniqueViolation => "unique_violation",
            Self::ForeignKeyViolation => "foreign_key_violation",
            Self::UnableToSendCommand => "unable_to_send_command",
            Self::SerializationFailure => "serialization_failure",
            Self::ReadOnlyTransaction => "read_only_transaction",
            Self::RestrictViolation => "restrict_violation",
            Self::NotNullViolation => "not_null_violation",
            Self::CheckViolation => "check_violation",
            Self::ExclusionViolation => "exclusion_violation",
            Self::ClosedConnection => "closed_connection",
            Self::InFailedSqlTransaction => "in_failed_sql_transaction",
            Self::Unknown => "unknown",
            Self::QueryBuilder => "query_builder",
            Self::Serialization => "serialization",
            Self::Deserialization => "deserialization",
            Self::RowCount => "row_count",
            Self::Other => "_OTHER",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Call {
    operation: Operation,
    site: &'static Location<'static>,
}

impl Call {
    #[track_caller]
    pub(crate) fn here(operation: Operation) -> Self {
        Self { operation, site: Location::caller() }
    }

    pub(crate) const fn operation(self) -> Operation {
        self.operation
    }

    pub(crate) fn answered(self, sent: Instant) -> Answered {
        Answered { call: self, seconds: sent.elapsed().as_secs_f64() }
    }

    pub(crate) fn attributes(self, failure: Option<ErrorType>) -> Vec<KeyValue> {
        let mut attributes = Vec::with_capacity(5);
        attributes.extend([
            KeyValue::new("code.file.path", self.site.file()),
            KeyValue::new("code.line.number", i64::from(self.site.line())),
            KeyValue::new("code.column.number", i64::from(self.site.column())),
        ]);
        if let Some(failure) = failure {
            attributes.push(KeyValue::new("error.type", failure.name()));
        }
        attributes
    }
}

#[must_use = "a statement records nothing until its method's outcome is recorded"]
pub(crate) struct Answered {
    call: Call,
    seconds: f64,
}

impl Answered {
    pub(crate) fn record(self, metrics: &Metrics, refusal: Option<&Refusal>) {
        let failure = refusal.map(ErrorType::of);
        metrics.operation(self.call, self.seconds, failure);
        let mut attributes = self.call.attributes(failure);
        attributes.push(KeyValue::new("db.client.operation.duration", self.seconds));
        tracing::Span::current().add_event(self.call.operation.name(), attributes);
    }
}

#[cfg(test)]
mod tests {
    use diesel::result::{DatabaseErrorKind as Kind, Error as DieselError};

    use super::ErrorType;
    use crate::{Found, error::Refusal};

    #[test]
    fn an_error_is_typed_by_its_kind() {
        let refused =
            |kind| Refusal::Query(DieselError::DatabaseError(kind, Box::new(String::new())));
        let own = || Box::<dyn std::error::Error + Send + Sync>::from("diesel's own");
        let aborted = |own| Refusal::Aborted { first: Kind::UniqueViolation, own };
        for (refusal, kind) in [
            (refused(Kind::UniqueViolation), "unique_violation"),
            (refused(Kind::ForeignKeyViolation), "foreign_key_violation"),
            (refused(Kind::UnableToSendCommand), "unable_to_send_command"),
            (refused(Kind::SerializationFailure), "serialization_failure"),
            (refused(Kind::ReadOnlyTransaction), "read_only_transaction"),
            (refused(Kind::RestrictViolation), "restrict_violation"),
            (refused(Kind::NotNullViolation), "not_null_violation"),
            (refused(Kind::CheckViolation), "check_violation"),
            (refused(Kind::ExclusionViolation), "exclusion_violation"),
            (refused(Kind::ClosedConnection), "closed_connection"),
            (refused(Kind::Unknown), "unknown"),
            (Refusal::Query(DieselError::QueryBuilderError(own())), "query_builder"),
            (Refusal::Query(DieselError::SerializationError(own())), "serialization"),
            (Refusal::Query(DieselError::DeserializationError(own())), "deserialization"),
            (Refusal::Query(DieselError::NotFound), "_OTHER"),
            (aborted(Kind::Unknown), "in_failed_sql_transaction"),
            (aborted(Kind::UnableToSendCommand), "unable_to_send_command"),
            (Refusal::RowCount { expected: 1..=1, found: Found::Exactly(0) }, "row_count"),
        ] {
            assert_eq!(ErrorType::of(&refusal).name(), kind, "{refusal:?}");
        }
    }
}
