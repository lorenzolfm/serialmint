//! What each statement that runs through [`crate::Run`] records when its answer comes back: an
//! event on the current span, which is its attempt's, and a point of the
//! `db.client.operation.duration` histogram. Each names the statement's kind and the line that
//! called its method, which is a line in `queries`, where each query is named by its lookup key, so
//! the line names the query. One that failed adds the kind of its error, its own and not the
//! first refusal's where the transaction was aborted before it, and one that came to a number of
//! rows outside what its method takes adds `row_count`, as the closure gets
//! [`crate::Error::RowCount`] for it. Each is an [`ErrorType`], so the label has no other value.
//!
//! The time is taken when the answer comes back, and recorded once the method has counted the
//! rows, so that the count is in what is recorded and not in the time.
//!
//! The event goes onto the span through `tracing-opentelemetry`, and not as a `tracing` event, so
//! that it is no line on stdout nor a log record, which would double the output for every
//! statement, and so that it carries only this call site, where the layer would add the macro's,
//! which is this file. With no OpenTelemetry layer in the subscriber, and no meter provider, both
//! record nothing.
//!
//! The statement's text stays out: the call site names the query, and a value formatted into the
//! text would be in the trace. A statement whose future was dropped before its answer came records
//! nothing, as there is no answer to time.

use std::{panic::Location, time::Instant};

use diesel::result::{DatabaseErrorKind, Error as DieselError};
use opentelemetry::KeyValue;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

use crate::{error::Refusal, metrics::Metrics};

// `pub` in a module that is the crate's own, as the sealed `Runnable` gives it, and so names it.
/// The kind of a statement, which its telemetry is named by. A session runs no other, so the
/// series of `db.operation.name` are these four.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Select,
    Insert,
    Update,
    Delete,
}

impl Operation {
    /// Its name as SQL writes it, which is what the conventions' `db.operation.name` takes.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Select => "SELECT",
            Self::Insert => "INSERT",
            Self::Update => "UPDATE",
            Self::Delete => "DELETE",
        }
    }
}

/// How a statement failed, as its `error.type` names it, so that the label has these values and no
/// others: Postgres's name of each refusal that diesel tells apart, diesel's own failures in
/// writing the statement or in reading its rows, and a count outside what the method takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// Refused as the transaction was aborted before it, SQLSTATE 25P02.
    InFailedSqlTransaction,
    /// A refusal that diesel names no kind of, as its error holds no SQLSTATE: a deadlock, a
    /// statement timeout or a lock timeout among them, and 25P02 where the transaction was only in
    /// doubt before it, as the refusal may then be the statement's own.
    Unknown,
    QueryBuilder,
    Serialization,
    Deserialization,
    /// A number of rows outside what the method takes, as the closure gets
    /// [`crate::Error::RowCount`] for.
    RowCount,
    /// What no statement fails with, as the conventions name it.
    Other,
}

impl ErrorType {
    /// The kind of `refusal`, the statement's own, and not the first refusal's that the closure
    /// gets after the transaction was aborted.
    pub(crate) fn of(refusal: &Refusal) -> Self {
        match refusal {
            Refusal::Query(DieselError::DatabaseError(kind, _)) => Self::refused(*kind),
            Refusal::Query(DieselError::QueryBuilderError(_)) => Self::QueryBuilder,
            Refusal::Query(DieselError::SerializationError(_)) => Self::Serialization,
            Refusal::Query(DieselError::DeserializationError(_)) => Self::Deserialization,
            Refusal::Query(_) => Self::Other,
            // Once aborted, the server refuses each statement with 25P02, which diesel names no
            // kind of. What failed on the socket says so.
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
            // `Unknown`, and any kind that a later diesel adds.
            _ => Self::Unknown,
        }
    }

    /// Its value of `error.type`.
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

/// A statement, as a method of [`crate::Run`] was called for it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Call {
    operation: Operation,
    site: &'static Location<'static>,
}

impl Call {
    /// A statement of `operation`, called from the line that called the method of `Run` that this
    /// is in, as each method between is `#[track_caller]`. In the body of the method and not in its
    /// `async move`, where the caller is lost.
    #[track_caller]
    pub(crate) fn here(operation: Operation) -> Self {
        Self { operation, site: Location::caller() }
    }

    pub(crate) const fn operation(self) -> Operation {
        self.operation
    }

    /// The statement, sent at `sent`, whose answer came back just now. From the sending to the
    /// answer, read in full: a statement's first run on a connection includes preparing it, so it
    /// reads higher than those after it.
    pub(crate) fn answered(self, sent: Instant) -> Answered {
        Answered { call: self, seconds: sent.elapsed().as_secs_f64() }
    }

    /// What its event and its point both carry: the line that called it, and how it failed, if it
    /// did. Each is from a set compiled into the binary, so the series stay bounded.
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

/// A statement whose answer came back, timed then, and recorded once its method has counted the
/// rows, as [`Answered::record`].
#[must_use = "a statement records nothing until its method's outcome is recorded"]
pub(crate) struct Answered {
    call: Call,
    /// From the sending to the answer.
    seconds: f64,
}

impl Answered {
    /// Records the statement, whose method came to `refusal`, or to its rows where none: its own
    /// error, or the count's, which is what the closure gets, and never both.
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

    /// Each kind by its name, as the set is closed, and a statement's error is one of these. After
    /// an abort, the statement's own kind and not the first's.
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
