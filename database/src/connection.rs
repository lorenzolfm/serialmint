//! What a transaction's closure holds: a connection that is already inside the transaction, and
//! the one time of that attempt. The statements it runs go through [`Run`], which marks the
//! transaction aborted when the server refuses one, in doubt when this side didn't read all of the
//! server's answer, so the closure can't report success over a refusal it never saw, and miscounted
//! when a write touched or gave back other rows than its method takes, so the closure can't commit
//! one. Each statement records the line that called its method, as `call` says.

use std::{
    future::poll_fn,
    num::NonZeroU16,
    ops::RangeInclusive,
    pin::{Pin, pin},
    time::Instant,
};

use diesel::{
    dsl::Limit,
    pg::Pg,
    query_builder::{
        AsQuery, BoxedSelectStatement, DeleteStatement, InsertStatement, ReturningClause,
        SelectStatement, UpdateStatement,
    },
    query_dsl::methods::LimitDsl,
    query_source::QuerySource,
    result::{DatabaseErrorKind, Error as DieselError},
    serialize::{Output, ToSql},
    sql_types::Timestamptz,
};
use diesel_async::methods::{ExecuteDsl, LoadQuery};
use futures_core::Stream;
use time::{Duration, OffsetDateTime, UtcOffset};

use crate::{
    Connection, Error, Found,
    call::{Answered, Call, Operation},
    error::Refusal,
    metrics::Metrics,
};

/// The time of one attempt at a transaction, read from the clock once when the attempt begins.
/// Every statement of the attempt that asks for the time gets this one, and a retry gets a new
/// one, as it is a new transaction.
///
/// In UTC and in whole microseconds, as that is what a `timestamptz` holds. So a row written with
/// it reads back as equal to it, and a filter on it finds that row.
#[derive(Debug, Clone, Copy, PartialEq, diesel::expression::AsExpression)]
#[diesel(sql_type = Timestamptz)]
pub struct TransactionAt(OffsetDateTime);

/// What Postgres keeps of a time.
const NANOSECONDS_PER_MICROSECOND: u32 = 1_000;

impl TransactionAt {
    pub(crate) fn new(at: OffsetDateTime) -> Self {
        let at = at.to_offset(UtcOffset::UTC);
        // Down to the microsecond. diesel rounds toward 2000-01-01 as it writes, which is up for an
        // earlier time, but a whole number of microseconds leaves it nothing to round.
        let surplus = at.nanosecond() % NANOSECONDS_PER_MICROSECOND;
        let at = at - Duration::nanoseconds(i64::from(surplus));

        assert_eq!(at.nanosecond() % NANOSECONDS_PER_MICROSECOND, 0, "{at}");
        assert_eq!(at.offset(), UtcOffset::UTC, "{at}");
        Self(at)
    }

    #[must_use]
    pub const fn get(self) -> OffsetDateTime {
        self.0
    }
}

impl ToSql<Timestamptz, Pg> for TransactionAt {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> diesel::serialize::Result {
        // What makes diesel write this exactly.
        assert_eq!(self.0.nanosecond() % NANOSECONDS_PER_MICROSECOND, 0, "{}", self.0);
        ToSql::<Timestamptz, Pg>::to_sql(&self.0, &mut out.reborrow())
    }
}

pub(crate) mod sealed {
    use super::{Connection, DatabaseErrorKind, DieselError, Found, Metrics, Operation, Refusal};

    /// A connection inside one of this crate's transactions. Only [`crate::ReadConnection`] and
    /// [`crate::WriteConnection`] are one, and only this crate makes them.
    pub trait Session: Send {
        fn raw(&mut self) -> &mut Connection;

        /// Notes that a statement is on its way, whose answer this side hasn't read yet.
        fn sent(&mut self);

        /// Notes that the server ran a statement and this side read all of its answer, which
        /// settles whatever was in doubt before it, as the server answers in order.
        fn answered(&mut self);

        /// Notes that a statement failed, and gives what its error becomes.
        fn record_failure(&mut self, error: DieselError) -> Refusal;

        /// Where the transaction stands, as far as this side has seen.
        fn standing(&self) -> Standing;

        /// What each statement's duration is recorded to.
        fn metrics(&self) -> &Metrics;
    }

    /// Where a transaction stands, from what the server's answers have said.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Standing {
        /// Every statement sent has been answered, and none was refused.
        Alive,

        /// None was refused, as far as this side read, but a statement's answer went unread: the
        /// closure dropped its future, or rows stopped being read when one didn't decode. The
        /// server may have refused it after that, and aborted the transaction, and a `COMMIT`
        /// would then roll it back and say nothing of it.
        InDoubt,

        /// A write touched or gave back a number of rows outside `least..=most`, the counts that
        /// its method takes, and none was refused before it. The first such: what the statement
        /// did is other than its query said, so the transaction rolls back, with
        /// [`crate::Error::RowCount`] of these where the closure went on and returned `Ok`. A
        /// refusal after it takes its place, as the server has aborted the transaction for a reason
        /// of its own, which may be one to retry.
        Miscounted { least: usize, most: usize, found: Found },

        /// The server refused a statement, with this kind, and so aborted the transaction. The
        /// first refusal, as the server refuses each after it with "current transaction is
        /// aborted", which names no cause.
        Aborted(DatabaseErrorKind),
    }

    impl Standing {
        /// The kind the server aborted the transaction with, where it may have. One in doubt
        /// counts as aborted, with no kind known, as a `COMMIT` on it could report success over a
        /// refusal.
        pub const fn aborted(self) -> Option<DatabaseErrorKind> {
            match self {
                Self::Alive | Self::Miscounted { .. } => None,
                Self::InDoubt => Some(DatabaseErrorKind::Unknown),
                Self::Aborted(kind) => Some(kind),
            }
        }
    }

    /// A session that may write.
    pub trait Writable: Session {
        /// Notes that a write touched or gave back `found` rows, outside `expected`.
        fn miscounted(&mut self, expected: &std::ops::RangeInclusive<usize>, found: Found);
    }

    /// A statement that a session of type `S` may run.
    pub trait Runnable<S> {
        /// What kind of statement it is, which its telemetry is named by.
        const OPERATION: Operation;
    }

    /// A statement that reads and writes nothing, so that a [`crate::ReadConnection`] takes it.
    pub trait ReadOnly {}

    /// An insert, update or delete with a `RETURNING` clause, so that [`crate::Run::get_one`] and
    /// the other `get_*` methods take it.
    pub trait Returning {}

    /// The SQL type of a statement that [`crate::Run`] gives rows of: a struct's
    /// `as_select()` or `as_returning()`, or one value, and no tuple of columns. `shape.rs` says
    /// why, and lists each.
    #[diagnostic::on_unimplemented(
        message = "`{Self}` is no shape that `database::Run` gives rows of",
        label = "a tuple of columns, the default select, or a value of a type that `shape.rs` \
                 doesn't list",
        note = "select a `#[derive(Queryable, Selectable)]` struct with `T::as_select()` or \
                `T::as_returning()`, or one value, as `database::queries` says",
        note = "a type of one value that `database::Run` should give rows of goes in \
                `database/src/shape.rs`"
    )]
    pub trait Shape {}
}

impl<From, Select, Distinct, Where, Order, LimitOffset, GroupBy, Having> sealed::ReadOnly
    for SelectStatement<From, Select, Distinct, Where, Order, LimitOffset, GroupBy, Having>
{
}

impl<SqlType, QuerySource, Backend, GroupBy> sealed::ReadOnly
    for BoxedSelectStatement<'_, SqlType, QuerySource, Backend, GroupBy>
{
}

impl<Table: QuerySource, Values, Op, Expression> sealed::Returning
    for InsertStatement<Table, Values, Op, ReturningClause<Expression>>
{
}

impl<Table: QuerySource, Where, Values, Expression> sealed::Returning
    for UpdateStatement<Table, Where, Values, ReturningClause<Expression>>
{
}

impl<Table: QuerySource, Where, Expression> sealed::Returning
    for DeleteStatement<Table, Where, ReturningClause<Expression>>
{
}

/// Inside a transaction that only reads: `READ ONLY` for the server, and select statements only
/// for the compiler. So a write through one is an error at compile time, and the server would
/// refuse one that got past that.
///
/// A `union`, `intersect` or `except` of two selects isn't one, though the server would run it
/// read only. diesel names its type only behind a feature that opts into breaking changes, so here
/// it is two loads.
///
/// ```compile_fail,E0308
/// use database::prelude::*;
///
/// diesel::table! {
///     notes (id) {
///         id -> Int4,
///         body -> Text,
///     }
/// }
///
/// async fn clear(
///     connection: &mut database::ReadConnection<'_>,
/// ) -> Result<usize, database::Error> {
///     diesel::update(notes::table).set(notes::body.eq("")).execute_any(connection).await
/// }
/// ```
///
/// The same statement through a [`WriteConnection`] compiles, so the error above is about the
/// connection and not something else in the example:
///
/// ```
/// use database::prelude::*;
///
/// diesel::table! {
///     notes (id) {
///         id -> Int4,
///         body -> Text,
///     }
/// }
///
/// async fn clear(
///     connection: &mut database::WriteConnection<'_>,
/// ) -> Result<usize, database::Error> {
///     diesel::update(notes::table).set(notes::body.eq("")).execute_any(connection).await
/// }
/// ```
pub struct ReadConnection<'connection> {
    connection: &'connection mut Connection,
    now: TransactionAt,
    standing: sealed::Standing,
    metrics: &'connection Metrics,
}

impl<'connection> ReadConnection<'connection> {
    pub(crate) const fn new(
        connection: &'connection mut Connection,
        now: TransactionAt,
        metrics: &'connection Metrics,
    ) -> Self {
        Self { connection, now, standing: sealed::Standing::Alive, metrics }
    }

    /// The same for each call in an attempt.
    #[must_use]
    pub const fn now(&self) -> TransactionAt {
        self.now
    }
}

/// Inside a transaction that may write. Derefs to a [`ReadConnection`], so what takes one takes
/// this.
///
/// It takes diesel's select, insert, update and delete statements, and no SQL written out. That
/// could be `COMMIT`, which would end the transaction early and leave what follows to commit on
/// its own, `SET TRANSACTION ISOLATION LEVEL READ COMMITTED`, which the server takes before the
/// first query, or `RESET ALL`, which takes the limits off the session for as long as the pool
/// keeps it. A fragment of SQL inside one of diesel's statements, through `diesel::dsl::sql`,
/// still makes one statement of that kind, as a prepared statement holds one command.
///
/// ```compile_fail,E0599
/// use database::prelude::*;
///
/// async fn commit_early(
///     connection: &mut database::WriteConnection<'_>,
/// ) -> Result<(), database::Error> {
///     diesel::sql_query("COMMIT").execute_command(connection).await
/// }
/// ```
pub struct WriteConnection<'connection> {
    read: ReadConnection<'connection>,
}

impl<'connection> WriteConnection<'connection> {
    pub(crate) const fn new(
        connection: &'connection mut Connection,
        now: TransactionAt,
        metrics: &'connection Metrics,
    ) -> Self {
        Self { read: ReadConnection::new(connection, now, metrics) }
    }
}

impl<'connection> std::ops::Deref for WriteConnection<'connection> {
    type Target = ReadConnection<'connection>;

    fn deref(&self) -> &Self::Target {
        &self.read
    }
}

impl std::ops::DerefMut for WriteConnection<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.read
    }
}

impl sealed::Session for ReadConnection<'_> {
    fn raw(&mut self) -> &mut Connection {
        self.connection
    }

    fn sent(&mut self) {
        if self.standing == sealed::Standing::Alive {
            self.standing = sealed::Standing::InDoubt;
        }
    }

    fn answered(&mut self) {
        if self.standing == sealed::Standing::InDoubt {
            self.standing = sealed::Standing::Alive;
        }
    }

    /// diesel-async gives every error of tokio-postgres as a `DatabaseError`: what the server
    /// refused, which aborts the transaction, and what failed on the socket, which leaves nothing
    /// to commit on. The other kinds are diesel's own, in writing a statement or in reading its
    /// rows, and change nothing here: the statement stays in doubt, as reading its rows may have
    /// stopped before the server's answer did.
    ///
    /// After the first, the server refuses every statement with 25P02, "current transaction is
    /// aborted", which names no cause. So each of those fails with the first's kind, and keeps its
    /// own for its telemetry.
    fn record_failure(&mut self, error: DieselError) -> Refusal {
        let DieselError::DatabaseError(kind, _) = &error else {
            return Refusal::Query(error);
        };
        if let sealed::Standing::Aborted(first) = self.standing {
            return Refusal::Aborted { first, own: *kind };
        }
        self.standing = sealed::Standing::Aborted(*kind);
        Refusal::Query(error)
    }

    fn standing(&self) -> sealed::Standing {
        self.standing
    }

    fn metrics(&self) -> &Metrics {
        self.metrics
    }
}

impl sealed::Session for WriteConnection<'_> {
    fn raw(&mut self) -> &mut Connection {
        self.read.raw()
    }

    fn sent(&mut self) {
        self.read.sent();
    }

    fn answered(&mut self) {
        self.read.answered();
    }

    fn record_failure(&mut self, error: DieselError) -> Refusal {
        self.read.record_failure(error)
    }

    fn standing(&self) -> sealed::Standing {
        self.read.standing()
    }

    fn metrics(&self) -> &Metrics {
        self.read.metrics()
    }
}

impl sealed::Writable for WriteConnection<'_> {
    /// Only from a transaction that the server hasn't aborted, where the first miscount stays. One
    /// in doubt was a `get_*` that stopped one row past its count, whose statement is this one.
    fn miscounted(&mut self, expected: &RangeInclusive<usize>, found: Found) {
        let within = matches!(found, Found::Exactly(rows) if expected.contains(&rows));
        assert!(!within, "{expected:?} {found:?}");
        if matches!(self.read.standing, sealed::Standing::Alive | sealed::Standing::InDoubt) {
            let (least, most) = (*expected.start(), *expected.end());
            self.read.standing = sealed::Standing::Miscounted { least, most, found };
        }
    }
}

// `ReadOnly` is a select's and no other's.
impl<Statement> sealed::Runnable<ReadConnection<'_>> for Statement
where
    Statement: AsQuery,
    Statement::Query: sealed::ReadOnly,
{
    const OPERATION: Operation = Operation::Select;
}

// What a write takes, which is diesel's statements and nothing written out in SQL, as
// `WriteConnection` says. A select here takes `FOR UPDATE`, as these name its locking clause too.
// The boxed update and delete are these with a boxed where clause.
impl<From, Select, Distinct, Where, Order, LimitOffset, GroupBy, Having, Locking>
    sealed::Runnable<WriteConnection<'_>>
    for SelectStatement<From, Select, Distinct, Where, Order, LimitOffset, GroupBy, Having, Locking>
{
    const OPERATION: Operation = Operation::Select;
}

impl<SqlType, QuerySource, Backend, GroupBy> sealed::Runnable<WriteConnection<'_>>
    for BoxedSelectStatement<'_, SqlType, QuerySource, Backend, GroupBy>
{
    const OPERATION: Operation = Operation::Select;
}

impl<Table: QuerySource, Values, Op, Returning> sealed::Runnable<WriteConnection<'_>>
    for InsertStatement<Table, Values, Op, Returning>
{
    const OPERATION: Operation = Operation::Insert;
}

impl<Table: QuerySource, Where, Values, Returning> sealed::Runnable<WriteConnection<'_>>
    for UpdateStatement<Table, Where, Values, Returning>
{
    const OPERATION: Operation = Operation::Update;
}

impl<Table: QuerySource, Where, Returning> sealed::Runnable<WriteConnection<'_>>
    for DeleteStatement<Table, Where, Returning>
{
    const OPERATION: Operation = Operation::Delete;
}

/// What [`Run::load_at_most_one`] and [`Run::get_at_most_one`] give: the row, if there is one.
/// Named so that their signatures fit on a line, which rustfmt can't break.
type AtMostOne<Row> = Result<Option<Row>, Error>;

/// How a statement runs, and the only way: the prelude has no `RunQueryDsl`, and nothing outside
/// this crate can reach the connection under a [`ReadConnection`] or a [`WriteConnection`].
///
/// Each method says how many rows its statement may read, return or touch, and fails with
/// [`Error::RowCount`] when the server does something else. So a query states its cardinality where
/// it runs. A write whose `WHERE` matches the wrong rows can't commit, whatever the closure does
/// with the error: the transaction rolls back. A read's error leaves the transaction as it is.
///
/// - A select: [`Run::load_one`], [`Run::load_at_most_one`], [`Run::load_exact`] and
///   [`Run::load_at_most`], each of which reads one row past its count, so that it can see one row
///   too many and no more. And [`Run::load_page`], which reads one row past its count too, and
///   gives back whether it was there, for a page whose query matches more rows than the page holds.
///   Each sends a `LIMIT`, which takes the place of one the statement had, so no read is unbounded.
/// - A write's `RETURNING`: [`Run::get_one`], [`Run::get_at_most_one`], [`Run::get_exact`] and
///   [`Run::get_at_most`]. None reads every row back, as a write takes no `LIMIT`: a sweep that
///   wants its rows back takes them in batches, `DELETE ... WHERE id IN (SELECT ... LIMIT n)` with
///   [`Run::get_at_most`].
/// - A write, by the rows it touches: [`Run::execute_one`], [`Run::execute_at_most_one`],
///   [`Run::execute_exact`], [`Run::execute_at_most`] and [`Run::execute_interval`], which the
///   others are built on. [`Run::execute_command`] for one that touches no row, and
///   [`Run::execute_any`] for a sweep that has no bound, such as `DELETE WHERE expires_at < $1`.
///
/// A read's count is a `u16`, as its rows are held here, so a read holds 65,536 at most. A write's
/// is a `usize`, as diesel counts the rows it touched, and none of them come here.
///
/// Each method that gives rows takes a struct selected with `as_select()` or `as_returning()`, or
/// one value, and no tuple of columns, as [`crate::queries`] says. That is its SQL type's
/// `Shape`, a sealed trait.
///
/// Each method is `#[track_caller]`, and returns its future from a plain `fn`, so that the
/// statement records the line that called it, and not one here.
pub trait Run<S>: sealed::Runnable<S> + Sized
where
    S: sealed::Session,
{
    /// Exactly one row.
    #[track_caller]
    fn load_one<'session, 'query, Row>(
        self,
        connection: &'session mut S,
    ) -> impl Future<Output = Result<Row, Error>> + Send + use<'session, 'query, Self, S, Row>
    where
        Self: LimitDsl,
        Limit<Self>: Run<S>
            + AsQuery<SqlType: sealed::Shape>
            + LoadQuery<'query, Connection, Row>
            + Send
            + 'query,
        Row: Send,
    {
        let loaded = load_counted(
            self,
            connection,
            1..=1,
            Call::here(<Self as sealed::Runnable<S>>::OPERATION),
        );
        async move { Ok(one(loaded.await?)) }
    }

    /// The row, if there is one, and an error if there are more.
    #[track_caller]
    fn load_at_most_one<'session, 'query, Row>(
        self,
        connection: &'session mut S,
    ) -> impl Future<Output = AtMostOne<Row>> + Send + use<'session, 'query, Self, S, Row>
    where
        Self: LimitDsl,
        Limit<Self>: Run<S>
            + AsQuery<SqlType: sealed::Shape>
            + LoadQuery<'query, Connection, Row>
            + Send
            + 'query,
        Row: Send,
    {
        let loaded = load_counted(
            self,
            connection,
            0..=1,
            Call::here(<Self as sealed::Runnable<S>>::OPERATION),
        );
        async move { Ok(at_most_one(loaded.await?)) }
    }

    /// Exactly `n` rows.
    #[track_caller]
    fn load_exact<'session, 'query, Row>(
        self,
        connection: &'session mut S,
        n: u16,
    ) -> impl Future<Output = Result<Vec<Row>, Error>> + Send + use<'session, 'query, Self, S, Row>
    where
        Self: LimitDsl,
        Limit<Self>: Run<S>
            + AsQuery<SqlType: sealed::Shape>
            + LoadQuery<'query, Connection, Row>
            + Send
            + 'query,
        Row: Send,
    {
        load_counted(self, connection, n..=n, Call::here(<Self as sealed::Runnable<S>>::OPERATION))
    }

    /// `n` rows or fewer.
    #[track_caller]
    fn load_at_most<'session, 'query, Row>(
        self,
        connection: &'session mut S,
        n: u16,
    ) -> impl Future<Output = Result<Vec<Row>, Error>> + Send + use<'session, 'query, Self, S, Row>
    where
        Self: LimitDsl,
        Limit<Self>: Run<S>
            + AsQuery<SqlType: sealed::Shape>
            + LoadQuery<'query, Connection, Row>
            + Send
            + 'query,
        Row: Send,
    {
        load_counted(self, connection, 0..=n, Call::here(<Self as sealed::Runnable<S>>::OPERATION))
    }

    /// The first `n` rows, or all of them if there are fewer, and whether the query matched more
    /// past those, which it reads one of and doesn't give back. For a page, whose query orders its
    /// rows: one that doesn't gets whichever `n` the server reads first. Not zero, so that a page
    /// with more after it holds a row to start the next one after.
    #[track_caller]
    fn load_page<'session, 'query, Row>(
        self,
        connection: &'session mut S,
        n: NonZeroU16,
    ) -> impl Future<Output = Result<Page<Row>, Error>> + Send + use<'session, 'query, Self, S, Row>
    where
        Self: LimitDsl,
        Limit<Self>: Run<S>
            + AsQuery<SqlType: sealed::Shape>
            + LoadQuery<'query, Connection, Row>
            + Send
            + 'query,
        Row: Send,
    {
        let call = Call::here(<Self as sealed::Runnable<S>>::OPERATION);
        let rows_max = usize::from(n.get());
        let limited = LimitDsl::limit(self, i64::from(n.get()) + 1);
        async move {
            let (answered, loaded) = load_limited(limited, connection, call).await;
            answered.record(connection.metrics(), loaded.as_ref().err());
            let mut rows = loaded?;
            assert!(rows.len() <= rows_max + 1, "{} rows", rows.len());
            let more = rows.len() > rows_max;
            rows.truncate(rows_max);
            Ok(Page { rows, more })
        }
    }

    /// Exactly one row of what a write gave back through its `RETURNING`, such as the row that an
    /// insert made.
    ///
    /// A write takes no `LIMIT`, so the server sends every row that the statement returns, and the
    /// statement has written each of them. Each of the `get_*` methods reads one row past its count
    /// at most, and leaves the rest of the answer unread. That is a write that went past its count,
    /// and so a transaction that rolls back.
    ///
    /// ```
    /// use database::prelude::*;
    ///
    /// diesel::table! {
    ///     notes (id) {
    ///         id -> Int4,
    ///         body -> Text,
    ///     }
    /// }
    ///
    /// async fn create(
    ///     connection: &mut database::WriteConnection<'_>,
    ///     body: String,
    /// ) -> Result<i32, database::Error> {
    ///     let insert = diesel::insert_into(notes::table).values(notes::body.eq(body));
    ///     insert.returning(notes::id).get_one(connection).await
    /// }
    /// ```
    ///
    /// It takes a write with a `RETURNING` and nothing else. A write without one returns no row:
    ///
    /// ```compile_fail,E0277
    /// # use database::prelude::*;
    /// #
    /// # diesel::table! {
    /// #     notes (id) {
    /// #         id -> Int4,
    /// #         body -> Text,
    /// #     }
    /// # }
    /// #
    /// async fn create(
    ///     connection: &mut database::WriteConnection<'_>,
    ///     body: String,
    /// ) -> Result<i32, database::Error> {
    ///     let insert = diesel::insert_into(notes::table).values(notes::body.eq(body));
    ///     insert.get_one(connection).await
    /// }
    /// ```
    ///
    /// and a select is [`Run::load_one`]'s, as it can take a `LIMIT`:
    ///
    /// ```compile_fail,E0277
    /// # use database::prelude::*;
    /// #
    /// # diesel::table! {
    /// #     notes (id) {
    /// #         id -> Int4,
    /// #         body -> Text,
    /// #     }
    /// # }
    /// #
    /// async fn first(
    ///     connection: &mut database::WriteConnection<'_>,
    /// ) -> Result<i32, database::Error> {
    ///     notes::table.select(notes::id).get_one(connection).await
    /// }
    /// ```
    #[track_caller]
    fn get_one<'session, 'query, Row>(
        self,
        connection: &'session mut S,
    ) -> impl Future<Output = Result<Row, Error>> + Send + use<'session, 'query, Self, S, Row>
    where
        S: sealed::Writable,
        Self: sealed::Returning
            + AsQuery<SqlType: sealed::Shape>
            + LoadQuery<'query, Connection, Row>
            + Send
            + 'query,
        Row: Send,
    {
        let returned = get_counted(
            self,
            connection,
            1..=1,
            Call::here(<Self as sealed::Runnable<S>>::OPERATION),
        );
        async move { Ok(one(returned.await?)) }
    }

    /// The row a write gave back, if it gave one, and an error if it gave more. As
    /// [`Run::get_one`].
    #[track_caller]
    fn get_at_most_one<'session, 'query, Row>(
        self,
        connection: &'session mut S,
    ) -> impl Future<Output = AtMostOne<Row>> + Send + use<'session, 'query, Self, S, Row>
    where
        S: sealed::Writable,
        Self: sealed::Returning
            + AsQuery<SqlType: sealed::Shape>
            + LoadQuery<'query, Connection, Row>
            + Send
            + 'query,
        Row: Send,
    {
        let returned = get_counted(
            self,
            connection,
            0..=1,
            Call::here(<Self as sealed::Runnable<S>>::OPERATION),
        );
        async move { Ok(at_most_one(returned.await?)) }
    }

    /// Exactly `n` rows back. As [`Run::get_one`].
    #[track_caller]
    fn get_exact<'session, 'query, Row>(
        self,
        connection: &'session mut S,
        n: u16,
    ) -> impl Future<Output = Result<Vec<Row>, Error>> + Send + use<'session, 'query, Self, S, Row>
    where
        S: sealed::Writable,
        Self: sealed::Returning
            + AsQuery<SqlType: sealed::Shape>
            + LoadQuery<'query, Connection, Row>
            + Send
            + 'query,
        Row: Send,
    {
        get_counted(self, connection, n..=n, Call::here(<Self as sealed::Runnable<S>>::OPERATION))
    }

    /// `n` rows back or fewer. As [`Run::get_one`].
    #[track_caller]
    fn get_at_most<'session, 'query, Row>(
        self,
        connection: &'session mut S,
        n: u16,
    ) -> impl Future<Output = Result<Vec<Row>, Error>> + Send + use<'session, 'query, Self, S, Row>
    where
        S: sealed::Writable,
        Self: sealed::Returning
            + AsQuery<SqlType: sealed::Shape>
            + LoadQuery<'query, Connection, Row>
            + Send
            + 'query,
        Row: Send,
    {
        get_counted(self, connection, 0..=n, Call::here(<Self as sealed::Runnable<S>>::OPERATION))
    }

    /// Touches a number of rows in `expected`, which it gives back. Not empty, as no count would
    /// be in it.
    #[track_caller]
    fn execute_interval<'session, 'query>(
        self,
        connection: &'session mut S,
        expected: RangeInclusive<usize>,
    ) -> impl Future<Output = Result<usize, Error>> + Send + use<'session, 'query, Self, S>
    where
        'session: 'query,
        S: sealed::Writable,
        Self: ExecuteDsl<Connection> + Send + 'query,
    {
        assert!(!expected.is_empty(), "{expected:?}");
        let call = Call::here(<Self as sealed::Runnable<S>>::OPERATION);
        async move {
            connection.sent();
            let sent = Instant::now();
            #[expect(
                clippy::disallowed_methods,
                reason = "`Run` is built on it, and counts its rows"
            )]
            let executed = diesel_async::RunQueryDsl::execute(self, connection.raw()).await;
            let answered = call.answered(sent);
            let outcome = settled(connection, executed).and_then(|affected| {
                write_counted(connection, expected, Found::Exactly(affected)).map(|()| affected)
            });
            answered.record(connection.metrics(), outcome.as_ref().err());
            outcome.map_err(Error::from)
        }
    }

    /// Touches exactly one row.
    #[track_caller]
    fn execute_one<'session, 'query>(
        self,
        connection: &'session mut S,
    ) -> impl Future<Output = Result<(), Error>> + Send + use<'session, 'query, Self, S>
    where
        'session: 'query,
        S: sealed::Writable,
        Self: ExecuteDsl<Connection> + Send + 'query,
    {
        let executed = Run::execute_interval(self, connection, 1..=1);
        async move { executed.await.map(drop) }
    }

    /// Touches one row or none, and says whether it touched one.
    #[track_caller]
    fn execute_at_most_one<'session, 'query>(
        self,
        connection: &'session mut S,
    ) -> impl Future<Output = Result<bool, Error>> + Send + use<'session, 'query, Self, S>
    where
        'session: 'query,
        S: sealed::Writable,
        Self: ExecuteDsl<Connection> + Send + 'query,
    {
        let executed = Run::execute_interval(self, connection, 0..=1);
        async move {
            let affected = executed.await?;
            // One past would read as none touched.
            assert!(affected <= 1, "{affected} rows");
            Ok(affected == 1)
        }
    }

    /// Touches exactly `n` rows.
    #[track_caller]
    fn execute_exact<'session, 'query>(
        self,
        connection: &'session mut S,
        n: usize,
    ) -> impl Future<Output = Result<(), Error>> + Send + use<'session, 'query, Self, S>
    where
        'session: 'query,
        S: sealed::Writable,
        Self: ExecuteDsl<Connection> + Send + 'query,
    {
        let executed = Run::execute_interval(self, connection, n..=n);
        async move { executed.await.map(drop) }
    }

    /// Touches `n` rows or fewer, and gives back how many.
    #[track_caller]
    fn execute_at_most<'session, 'query>(
        self,
        connection: &'session mut S,
        n: usize,
    ) -> impl Future<Output = Result<usize, Error>> + Send + use<'session, 'query, Self, S>
    where
        'session: 'query,
        S: sealed::Writable,
        Self: ExecuteDsl<Connection> + Send + 'query,
    {
        Run::execute_interval(self, connection, 0..=n)
    }

    /// Touches no row: a write whose `WHERE` should match nothing, so that one that matches a row
    /// fails.
    #[track_caller]
    fn execute_command<'session, 'query>(
        self,
        connection: &'session mut S,
    ) -> impl Future<Output = Result<(), Error>> + Send + use<'session, 'query, Self, S>
    where
        'session: 'query,
        S: sealed::Writable,
        Self: ExecuteDsl<Connection> + Send + 'query,
    {
        let executed = Run::execute_interval(self, connection, 0..=0);
        async move { executed.await.map(drop) }
    }

    /// Touches any number of rows, and gives back how many: unchecked, for a sweep that has no
    /// bound. One that has a bound is [`Run::execute_at_most`].
    #[track_caller]
    fn execute_any<'session, 'query>(
        self,
        connection: &'session mut S,
    ) -> impl Future<Output = Result<usize, Error>> + Send + use<'session, 'query, Self, S>
    where
        'session: 'query,
        S: sealed::Writable,
        Self: ExecuteDsl<Connection> + Send + 'query,
    {
        Run::execute_interval(self, connection, 0..=usize::MAX)
    }
}

/// The one row of rows that were counted as one.
fn one<Row>(mut rows: Vec<Row>) -> Row {
    assert_eq!(rows.len(), 1);
    #[expect(clippy::expect_used, reason = "the assertion above")]
    rows.pop().expect("one row")
}

/// The row of rows that were counted as one or none, if there was one.
fn at_most_one<Row>(mut rows: Vec<Row>) -> Option<Row> {
    assert!(rows.len() <= 1, "{} rows", rows.len());
    rows.pop()
}

/// `expected` as the error gives it.
fn widened(expected: &RangeInclusive<u16>) -> RangeInclusive<usize> {
    usize::from(*expected.start())..=usize::from(*expected.end())
}

/// `Ok` where the statement came to a count in `expected`, and [`Error::RowCount`] where it didn't.
fn counted(expected: RangeInclusive<usize>, found: Found) -> Result<(), Refusal> {
    match found {
        Found::Exactly(rows) if expected.contains(&rows) => Ok(()),
        Found::Exactly(_) | Found::PastMax => Err(Refusal::RowCount { expected, found }),
    }
}

/// As [`counted`], for a write, which a count outside `expected` also marks miscounted, so that its
/// transaction rolls back whatever the closure does with the error.
fn write_counted<S: sealed::Writable>(
    connection: &mut S,
    expected: RangeInclusive<usize>,
    found: Found,
) -> Result<(), Refusal> {
    let checked = counted(expected, found);
    if let Err(Refusal::RowCount { expected, found }) = &checked {
        connection.miscounted(expected, *found);
    }
    checked
}

/// Runs `statement`, the one of `call`, with a `LIMIT` one past the end of `expected`, so that it
/// can see one row too many and no more, and checks that the rows it read are a count in
/// `expected`.
fn load_counted<'session, 'query, S, Statement, Row>(
    statement: Statement,
    connection: &'session mut S,
    expected: RangeInclusive<u16>,
    call: Call,
) -> impl Future<Output = Result<Vec<Row>, Error>> + Send + use<'session, 'query, S, Statement, Row>
where
    S: sealed::Session,
    Statement: LimitDsl,
    Limit<Statement>: LoadQuery<'query, Connection, Row> + Send + 'query,
    Row: Send,
{
    assert!(!expected.is_empty(), "{expected:?}");
    let limit = i64::from(*expected.end()) + 1;
    let limited = LimitDsl::limit(statement, limit);
    async move {
        let (answered, loaded) = load_limited(limited, connection, call).await;
        let outcome = loaded.and_then(|rows| {
            let rows_max = usize::from(*expected.end());
            assert!(rows.len() <= rows_max + 1, "{} rows", rows.len());
            let found =
                if rows.len() > rows_max { Found::PastMax } else { Found::Exactly(rows.len()) };
            counted(widened(&expected), found).map(|()| rows)
        });
        answered.record(connection.metrics(), outcome.as_ref().err());
        outcome.map_err(Error::from)
    }
}

/// Every row that `statement`, the one of `call`, gives, which its `LIMIT` bounds, and the
/// statement as answered, for the caller to record once it has counted the rows.
async fn load_limited<'query, S, Statement, Row>(
    statement: Statement,
    connection: &mut S,
    call: Call,
) -> (Answered, Result<Vec<Row>, Refusal>)
where
    S: sealed::Session,
    Statement: LoadQuery<'query, Connection, Row> + Send + 'query,
    Row: Send,
{
    connection.sent();
    let sent = Instant::now();
    #[expect(clippy::disallowed_methods, reason = "`Run` is built on it, and counts its rows")]
    let loaded = diesel_async::RunQueryDsl::load(statement, connection.raw()).await;
    let answered = call.answered(sent);
    (answered, settled(connection, loaded))
}

/// Reads what a write gave back up to one row past the end of `expected`, and no further, and
/// checks that the rows that came are a count in `expected`. Where it stopped there, the rest of
/// the answer is unread, and the write went past its count, so the transaction is miscounted, which
/// takes the place of the statement's being in doubt: it rolls back either way.
///
/// A row that doesn't decode is a row all the same, so it counts, and the reading goes on past it:
/// the count is what the write did, and it decides whether the transaction can commit, whatever
/// the closure makes of the error. The error the closure gets is the first row's that didn't
/// decode, as that is what the rows it asked for came to, and where the count is in `expected` the
/// transaction goes on, as after a select's row that doesn't decode.
///
/// The statement of `call` is answered where the reading stops, and recorded with the error the
/// closure gets, the count's included.
fn get_counted<'session, 'query, S, Statement, Row>(
    statement: Statement,
    connection: &'session mut S,
    expected: RangeInclusive<u16>,
    call: Call,
) -> impl Future<Output = Result<Vec<Row>, Error>> + Send + use<'session, 'query, S, Statement, Row>
where
    S: sealed::Writable,
    Statement: sealed::Returning + LoadQuery<'query, Connection, Row> + Send + 'query,
    Row: Send,
{
    assert!(!expected.is_empty(), "{expected:?}");
    async move {
        connection.sent();
        let sent = Instant::now();
        #[expect(clippy::disallowed_methods, reason = "`Run` is built on it, and counts its rows")]
        let returned =
            match diesel_async::RunQueryDsl::load_stream(statement, connection.raw()).await {
                Ok(stream) => read_returned(pin!(stream), *expected.end()).await,
                Err(error) => Err(error),
            };
        let answered = call.answered(sent);
        let Returned { rows, found, undecoded } = match returned {
            Ok(returned) => returned,
            Err(error) => {
                let refusal = connection.record_failure(error);
                answered.record(connection.metrics(), Some(&refusal));
                return Err(refusal.into());
            },
        };
        // Past the most, the rest of the answer is unread, and stays so, as the transaction rolls
        // back. Otherwise the answer came to its end.
        if matches!(found, Found::Exactly(_)) {
            connection.answered();
        }
        let counted = write_counted(connection, widened(&expected), found);
        let outcome = match undecoded {
            Some(error) => Err(Refusal::Query(error)),
            None => counted.map(|()| rows),
        };
        answered.record(connection.metrics(), outcome.as_ref().err());
        outcome.map_err(Error::from)
    }
}

/// The rows of one page, from [`Run::load_page`]: at most the `n` it asked for, and whether the
/// query matched more past them. Only `load_page` makes one, and [`Page::try_map`] one of as many
/// rows from it, so a page with more after it always holds its `n` rows, and at least one.
#[derive(Debug, Clone, PartialEq)]
pub struct Page<Row> {
    rows: Vec<Row>,
    more: bool,
}

impl<Row> Page<Row> {
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The last row, where the query matched more past it: where the next page starts after.
    /// `None` on the last page.
    #[must_use]
    pub fn more_after(&self) -> Option<&Row> {
        self.rows.last().filter(|_| self.more)
    }

    #[must_use]
    pub fn into_rows(self) -> Vec<Row> {
        self.rows
    }

    /// Each row through `map`, in order, as a page of what it gives, which has more after it where
    /// this one does: so its last row is still where the next page starts. The first error, if
    /// `map` gives one, and no page.
    pub fn try_map<Mapped, E>(
        self,
        map: impl FnMut(Row) -> Result<Mapped, E>,
    ) -> Result<Page<Mapped>, E> {
        let count = self.rows.len();
        let rows = self.rows.into_iter().map(map).collect::<Result<Vec<_>, _>>()?;
        // The rows that `load_page` counted, each mapped, so the page holds what it said it did.
        assert_eq!(rows.len(), count);
        Ok(Page { rows, more: self.more })
    }
}

/// What a write gave back, as far as [`get_counted`] reads.
struct Returned<Row> {
    /// The rows that came and decoded.
    rows: Vec<Row>,
    /// How many rows came, those that didn't decode too: all of them, where the answer ended, or
    /// past the most that was asked for, where it is unread from the row after that.
    found: Found,
    /// The first row's error that didn't decode, if one didn't.
    undecoded: Option<DieselError>,
}

/// Reads `stream` up to the row after its `rows_max`th, and no further, so that a write that
/// returned many costs `rows_max + 1` of them here. diesel-async gives every error of
/// tokio-postgres as a `DatabaseError`, which ends the answer, and any other error is diesel's
/// own, in decoding a row that came, after which the rows go on.
async fn read_returned<Row, Rows>(
    mut stream: Pin<&mut Rows>,
    rows_max: u16,
) -> Result<Returned<Row>, DieselError>
where
    Rows: Stream<Item = Result<Row, DieselError>>,
{
    let mut rows = Vec::new();
    let mut came: usize = 0;
    let mut undecoded = None;
    for _ in 0..=rows_max {
        let Some(row) = poll_fn(|context| stream.as_mut().poll_next(context)).await else {
            return Ok(Returned { rows, found: Found::Exactly(came), undecoded });
        };
        match row {
            Ok(row) => rows.push(row),
            Err(error @ DieselError::DatabaseError(..)) => return Err(error),
            Err(error) => {
                if undecoded.is_none() {
                    undecoded = Some(error);
                }
            },
        }
        came += 1;
    }
    assert_eq!(came, usize::from(rows_max) + 1);
    Ok(Returned { rows, found: Found::PastMax, undecoded })
}

/// What a statement that came back gives, and what it says of the transaction. Only an `Ok` shows
/// that the server answered it in full: an error of diesel's own may have come before the statement
/// was sent, or stopped the reading of its rows, so it leaves the statement in doubt.
pub(crate) fn settled<S: sealed::Session, T>(
    session: &mut S,
    result: Result<T, DieselError>,
) -> Result<T, Refusal> {
    match result {
        Ok(value) => {
            session.answered();
            Ok(value)
        },
        Err(error) => Err(session.record_failure(error)),
    }
}

impl<Statement, S> Run<S> for Statement
where
    Statement: sealed::Runnable<S>,
    S: sealed::Session,
{
}
