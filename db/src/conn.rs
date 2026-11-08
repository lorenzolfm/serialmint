//! What a transaction's closure holds: a connection that is already inside the transaction, and
//! the one time of that attempt. The statements it runs go through [`Run`], which marks the
//! transaction aborted when the server refuses one, and in doubt when this side didn't read all of
//! the server's answer, so the closure can't report success over a refusal it never saw.

use std::{
    future::poll_fn,
    pin::{Pin, pin},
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

use crate::{Conn, Error};

/// The time of one attempt at a transaction, read from the clock once when the attempt begins.
/// Every statement of the attempt that asks for the time gets this one, and a retry gets a new
/// one, as it is a new transaction.
///
/// In UTC and in whole microseconds, as that is what a `timestamptz` holds. So a row written with
/// it reads back as equal to it, and a filter on it finds that row.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, diesel::expression::AsExpression,
)]
#[diesel(sql_type = Timestamptz)]
pub struct TxnAt(OffsetDateTime);

/// What Postgres keeps of a time.
const NANOSECONDS_PER_MICROSECOND: u32 = 1_000;

impl TxnAt {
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

impl ToSql<Timestamptz, Pg> for TxnAt {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> diesel::serialize::Result {
        // What makes diesel write this exactly.
        assert_eq!(self.0.nanosecond() % NANOSECONDS_PER_MICROSECOND, 0, "{}", self.0);
        ToSql::<Timestamptz, Pg>::to_sql(&self.0, &mut out.reborrow())
    }
}

pub(crate) mod sealed {
    use super::{Conn, DatabaseErrorKind, DieselError, Error};

    /// A connection inside one of this crate's transactions. Only [`crate::ReadConn`] and
    /// [`crate::WriteConn`] are one, and only this crate makes them.
    pub trait Session: Send {
        fn raw(&mut self) -> &mut Conn;

        /// Notes that a statement is on its way, whose answer this side hasn't read yet.
        fn sent(&mut self);

        /// Notes that the server ran a statement and this side read all of its answer, which
        /// settles whatever was in doubt before it, as the server answers in order.
        fn answered(&mut self);

        /// Notes that a statement failed, and gives what its error becomes.
        fn record_failure(&mut self, error: DieselError) -> Error;

        /// Where the transaction stands, as far as this side has seen.
        fn standing(&self) -> Standing;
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
                Self::Alive => None,
                Self::InDoubt => Some(DatabaseErrorKind::Unknown),
                Self::Aborted(kind) => Some(kind),
            }
        }
    }

    /// A session that may write.
    pub trait Writable: Session {}

    /// A statement that a session of type `S` may run.
    pub trait Runnable<S> {}

    /// A statement that reads and writes nothing, so that a [`crate::ReadConn`] takes it.
    pub trait ReadOnly {}

    /// An insert, update or delete with a `RETURNING` clause, so that [`crate::Run::get_returned`]
    /// takes it.
    pub trait Returning {}

    /// The SQL type of a statement that [`crate::Run`] gives rows of: a struct's
    /// `as_select()` or `as_returning()`, or one value, and no tuple of columns. `shape.rs` says
    /// why, and lists each.
    #[diagnostic::on_unimplemented(
        message = "`{Self}` is no shape that `db::Run` gives rows of",
        label = "a tuple of columns, the default select, or a value of a type that `shape.rs` \
                 doesn't list",
        note = "select a `#[derive(Queryable, Selectable)]` struct with `T::as_select()` or \
                `T::as_returning()`, or one value, as `db::queries` says",
        note = "a type of one value that `db::Run` should give rows of goes in `db/src/shape.rs`"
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
/// use db::prelude::*;
///
/// diesel::table! {
///     notes (id) {
///         id -> Int4,
///         body -> Text,
///     }
/// }
///
/// async fn clear(conn: &mut db::ReadConn<'_>) -> Result<usize, db::Error> {
///     diesel::update(notes::table).set(notes::body.eq("")).execute(conn).await
/// }
/// ```
///
/// The same statement through a [`WriteConn`] compiles, so the error above is about the
/// connection and not something else in the example:
///
/// ```
/// use db::prelude::*;
///
/// diesel::table! {
///     notes (id) {
///         id -> Int4,
///         body -> Text,
///     }
/// }
///
/// async fn clear(conn: &mut db::WriteConn<'_>) -> Result<usize, db::Error> {
///     diesel::update(notes::table).set(notes::body.eq("")).execute(conn).await
/// }
/// ```
pub struct ReadConn<'conn> {
    conn: &'conn mut Conn,
    now: TxnAt,
    standing: sealed::Standing,
}

impl<'conn> ReadConn<'conn> {
    pub(crate) const fn new(conn: &'conn mut Conn, now: TxnAt) -> Self {
        Self { conn, now, standing: sealed::Standing::Alive }
    }

    /// The same for each call in an attempt.
    #[must_use]
    pub const fn now(&self) -> TxnAt {
        self.now
    }
}

/// Inside a transaction that may write. Derefs to a [`ReadConn`], so what takes one takes this.
///
/// It takes diesel's select, insert, update and delete statements, and no SQL written out. That
/// could be `COMMIT`, which would end the transaction early and leave what follows to commit on
/// its own, `SET TRANSACTION ISOLATION LEVEL READ COMMITTED`, which the server takes before the
/// first query, or `RESET ALL`, which takes the limits off the session for as long as the pool
/// keeps it. A fragment of SQL inside one of diesel's statements, through `diesel::dsl::sql`,
/// still makes one statement of that kind, as a prepared statement holds one command.
///
/// ```compile_fail,E0599
/// use db::prelude::*;
///
/// async fn commit_early(conn: &mut db::WriteConn<'_>) -> Result<usize, db::Error> {
///     diesel::sql_query("COMMIT").execute(conn).await
/// }
/// ```
pub struct WriteConn<'conn> {
    read: ReadConn<'conn>,
}

impl<'conn> WriteConn<'conn> {
    pub(crate) const fn new(conn: &'conn mut Conn, now: TxnAt) -> Self {
        Self { read: ReadConn::new(conn, now) }
    }
}

impl<'conn> std::ops::Deref for WriteConn<'conn> {
    type Target = ReadConn<'conn>;

    fn deref(&self) -> &Self::Target {
        &self.read
    }
}

impl std::ops::DerefMut for WriteConn<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.read
    }
}

impl sealed::Session for ReadConn<'_> {
    fn raw(&mut self) -> &mut Conn {
        self.conn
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
    /// aborted", which names no cause. So each of those fails with the first's kind.
    fn record_failure(&mut self, error: DieselError) -> Error {
        let DieselError::DatabaseError(kind, _) = &error else {
            return Error::Query(error);
        };
        if let sealed::Standing::Aborted(first) = self.standing {
            return Error::Aborted(first);
        }
        self.standing = sealed::Standing::Aborted(*kind);
        Error::Query(error)
    }

    fn standing(&self) -> sealed::Standing {
        self.standing
    }
}

impl sealed::Session for WriteConn<'_> {
    fn raw(&mut self) -> &mut Conn {
        self.read.raw()
    }

    fn sent(&mut self) {
        self.read.sent();
    }

    fn answered(&mut self) {
        self.read.answered();
    }

    fn record_failure(&mut self, error: DieselError) -> Error {
        self.read.record_failure(error)
    }

    fn standing(&self) -> sealed::Standing {
        self.read.standing()
    }
}

impl sealed::Writable for WriteConn<'_> {}

impl<Statement> sealed::Runnable<ReadConn<'_>> for Statement
where
    Statement: AsQuery,
    Statement::Query: sealed::ReadOnly,
{
}

// What a write takes, which is diesel's statements and nothing written out in SQL, as
// `WriteConn` says. A select here takes `FOR UPDATE`, as these name its locking clause too. The
// boxed update and delete are these with a boxed where clause.
impl<From, Select, Distinct, Where, Order, LimitOffset, GroupBy, Having, Locking>
    sealed::Runnable<WriteConn<'_>>
    for SelectStatement<From, Select, Distinct, Where, Order, LimitOffset, GroupBy, Having, Locking>
{
}

impl<SqlType, QuerySource, Backend, GroupBy> sealed::Runnable<WriteConn<'_>>
    for BoxedSelectStatement<'_, SqlType, QuerySource, Backend, GroupBy>
{
}

impl<Table: QuerySource, Values, Op, Returning> sealed::Runnable<WriteConn<'_>>
    for InsertStatement<Table, Values, Op, Returning>
{
}

impl<Table: QuerySource, Where, Values, Returning> sealed::Runnable<WriteConn<'_>>
    for UpdateStatement<Table, Where, Values, Returning>
{
}

impl<Table: QuerySource, Where, Returning> sealed::Runnable<WriteConn<'_>>
    for DeleteStatement<Table, Where, Returning>
{
}

/// What [`Run::get_one`] reads at most: one row more than it takes, so that it can tell one row
/// from many.
const GET_ONE_ROWS_MAX: u8 = 2;

/// How a statement runs, and the only way: the prelude has no `RunQueryDsl`, and nothing outside
/// this crate can reach the connection under a [`ReadConn`] or a [`WriteConn`].
///
/// Each method that gives rows takes a struct selected with `as_select()` or `as_returning()`, or
/// one value, and no tuple of columns, as [`crate::queries`] says. That is its SQL type's
/// `Shape`, a sealed trait.
pub trait Run<S>: sealed::Runnable<S> + Sized
where
    S: sealed::Session,
{
    fn load<'conn, 'query, Row>(
        self,
        conn: &'conn mut S,
    ) -> impl Future<Output = Result<Vec<Row>, Error>> + Send + use<'conn, 'query, Self, S, Row>
    where
        Self: AsQuery<SqlType: sealed::Shape> + LoadQuery<'query, Conn, Row> + Send + 'query,
        Row: Send,
    {
        async move {
            conn.sent();
            let loaded = diesel_async::RunQueryDsl::load(self, conn.raw()).await;
            settled(conn, loaded)
        }
    }

    /// Exactly one row. None is `NotFound`, which [`crate::Optional`] turns into `None`, and more
    /// than one is [`Error::TooManyRows`].
    ///
    /// It runs the statement with `LIMIT 2`, so a query that matches many rows costs two of them.
    /// So it takes select statements only, and its limit takes the place of one the statement had:
    /// a statement that should stop at its first row loads it with [`Run::load`]. The row that a
    /// write gives back is [`Run::get_returned`].
    fn get_one<'conn, 'query, Row>(
        self,
        conn: &'conn mut S,
    ) -> impl Future<Output = Result<Row, Error>> + Send + use<'conn, 'query, Self, S, Row>
    where
        Self: LimitDsl,
        Limit<Self>:
            Run<S> + AsQuery<SqlType: sealed::Shape> + LoadQuery<'query, Conn, Row> + Send + 'query,
        Row: Send,
    {
        let limited = LimitDsl::limit(self, i64::from(GET_ONE_ROWS_MAX));
        async move {
            let mut rows = Run::load(limited, conn).await?;
            assert!(rows.len() <= usize::from(GET_ONE_ROWS_MAX), "{} rows", rows.len());
            if rows.len() > 1 {
                return Err(Error::TooManyRows);
            }
            rows.pop().ok_or(Error::Query(DieselError::NotFound))
        }
    }

    /// Exactly one row of what a write gave back through its `RETURNING`, such as the row that an
    /// insert made. None is `NotFound`, which [`crate::Optional`] turns into `None`, and more than
    /// one is [`Error::TooManyRows`].
    ///
    /// A write takes no `LIMIT`, so the server sends every row that the statement returns, and the
    /// statement has written each of them. This reads two at most, as [`Run::get_one`] does, and
    /// leaves the rest of the answer unread, so the statement stays in doubt, which the transaction
    /// settles before it commits. A closure that passes the error up with `?` rolls them back.
    ///
    /// ```
    /// use db::prelude::*;
    ///
    /// diesel::table! {
    ///     notes (id) {
    ///         id -> Int4,
    ///         body -> Text,
    ///     }
    /// }
    ///
    /// async fn create(conn: &mut db::WriteConn<'_>, body: String) -> Result<i32, db::Error> {
    ///     let insert = diesel::insert_into(notes::table).values(notes::body.eq(body));
    ///     insert.returning(notes::id).get_returned(conn).await
    /// }
    /// ```
    ///
    /// It takes a write with a `RETURNING` and nothing else. A write without one returns no row:
    ///
    /// ```compile_fail,E0277
    /// # use db::prelude::*;
    /// #
    /// # diesel::table! {
    /// #     notes (id) {
    /// #         id -> Int4,
    /// #         body -> Text,
    /// #     }
    /// # }
    /// #
    /// async fn create(conn: &mut db::WriteConn<'_>, body: String) -> Result<i32, db::Error> {
    ///     let insert = diesel::insert_into(notes::table).values(notes::body.eq(body));
    ///     insert.get_returned(conn).await
    /// }
    /// ```
    ///
    /// and a select is [`Run::get_one`]'s, as it can take a `LIMIT`:
    ///
    /// ```compile_fail,E0277
    /// # use db::prelude::*;
    /// #
    /// # diesel::table! {
    /// #     notes (id) {
    /// #         id -> Int4,
    /// #         body -> Text,
    /// #     }
    /// # }
    /// #
    /// async fn first(conn: &mut db::WriteConn<'_>) -> Result<i32, db::Error> {
    ///     notes::table.select(notes::id).get_returned(conn).await
    /// }
    /// ```
    fn get_returned<'conn, 'query, Row>(
        self,
        conn: &'conn mut S,
    ) -> impl Future<Output = Result<Row, Error>> + Send + use<'conn, 'query, Self, S, Row>
    where
        S: sealed::Writable,
        Self: sealed::Returning
            + AsQuery<SqlType: sealed::Shape>
            + LoadQuery<'query, Conn, Row>
            + Send
            + 'query,
        Row: Send,
    {
        async move {
            conn.sent();
            let returned = match diesel_async::RunQueryDsl::load_stream(self, conn.raw()).await {
                Ok(stream) => get_returned_rows(pin!(stream)).await,
                Err(error) => Err(error),
            };
            match returned {
                Ok(Returned::None) => {
                    conn.answered();
                    Err(Error::Query(DieselError::NotFound))
                },
                Ok(Returned::One(row)) => {
                    conn.answered();
                    Ok(row)
                },
                // In doubt, as the rows after the second are unread.
                Ok(Returned::More) => Err(Error::TooManyRows),
                Err(error) => Err(conn.record_failure(error)),
            }
        }
    }

    /// The number of rows the statement touched.
    fn execute<'conn, 'query>(
        self,
        conn: &'conn mut S,
    ) -> impl Future<Output = Result<usize, Error>> + Send + use<'conn, 'query, Self, S>
    where
        'conn: 'query,
        S: sealed::Writable,
        Self: ExecuteDsl<Conn> + Send + 'query,
    {
        async move {
            conn.sent();
            let executed = diesel_async::RunQueryDsl::execute(self, conn.raw()).await;
            settled(conn, executed)
        }
    }

    /// Touches exactly `expected` rows, or is [`Error::WrongRowCount`]. That error leaves the
    /// transaction as it is, as the server ran the statement: the closure decides, and if it
    /// returns `Ok` anyway, what the statement did commits.
    fn execute_exact<'conn, 'query>(
        self,
        conn: &'conn mut S,
        expected: usize,
    ) -> impl Future<Output = Result<(), Error>> + Send + use<'conn, 'query, Self, S>
    where
        'conn: 'query,
        S: sealed::Writable,
        Self: ExecuteDsl<Conn> + Send + 'query,
    {
        async move {
            let affected = Run::execute(self, conn).await?;
            if affected == expected {
                Ok(())
            } else {
                Err(Error::WrongRowCount { expected, affected })
            }
        }
    }
}

/// How many rows a write gave back, as far as [`Run::get_returned`] reads.
enum Returned<Row> {
    /// The answer ended with no row.
    None,
    /// The answer ended after this row.
    One(Row),
    /// A second row came, and the answer is unread from there.
    More,
}

/// Reads `stream` up to its second row, and no further, so that a write that returned many costs
/// two of them here. Two reads, and no loop: the bound is [`GET_ONE_ROWS_MAX`].
async fn get_returned_rows<Row, Rows>(
    mut stream: Pin<&mut Rows>,
) -> Result<Returned<Row>, DieselError>
where
    Rows: Stream<Item = Result<Row, DieselError>>,
{
    const _: () = assert!(GET_ONE_ROWS_MAX == 2);

    let Some(first) = poll_fn(|context| stream.as_mut().poll_next(context)).await else {
        return Ok(Returned::None);
    };
    let first = first?;
    match poll_fn(|context| stream.as_mut().poll_next(context)).await {
        None => Ok(Returned::One(first)),
        Some(second) => second.map(|_| Returned::More),
    }
}

/// What a statement that came back gives, and what it says of the transaction. Only an `Ok` shows
/// that the server answered it in full: an error of diesel's own may have come before the statement
/// was sent, or stopped the reading of its rows, so it leaves the statement in doubt.
pub(crate) fn settled<S: sealed::Session, T>(
    session: &mut S,
    result: Result<T, DieselError>,
) -> Result<T, Error> {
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
