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

#[derive(Debug, Clone, Copy, PartialEq, diesel::expression::AsExpression)]
#[diesel(sql_type = Timestamptz)]
pub struct TransactionAt(OffsetDateTime);

const NANOSECONDS_PER_MICROSECOND: u32 = 1_000;

impl TransactionAt {
    pub(crate) fn new(at: OffsetDateTime) -> Self {
        let at = at.to_offset(UtcOffset::UTC);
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
        assert_eq!(self.0.nanosecond() % NANOSECONDS_PER_MICROSECOND, 0, "{}", self.0);
        ToSql::<Timestamptz, Pg>::to_sql(&self.0, &mut out.reborrow())
    }
}

pub(crate) mod sealed {
    use super::{Connection, DatabaseErrorKind, DieselError, Found, Metrics, Operation, Refusal};

    pub trait Session: Send {
        fn raw(&mut self) -> &mut Connection;

        fn sent(&mut self);

        fn answered(&mut self);

        fn record_failure(&mut self, error: DieselError) -> Refusal;

        fn standing(&self) -> Standing;

        fn metrics(&self) -> &Metrics;
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Standing {
        Alive,

        InDoubt,

        Miscounted { least: usize, most: usize, found: Found },

        Aborted(DatabaseErrorKind),
    }

    impl Standing {
        pub const fn aborted(self) -> Option<DatabaseErrorKind> {
            match self {
                Self::Alive | Self::Miscounted { .. } => None,
                Self::InDoubt => Some(DatabaseErrorKind::Unknown),
                Self::Aborted(kind) => Some(kind),
            }
        }
    }

    pub trait Writable: Session {
        fn miscounted(&mut self, expected: &std::ops::RangeInclusive<usize>, found: Found);
    }

    pub trait Runnable<S> {
        const OPERATION: Operation;
    }

    pub trait ReadOnly {}

    pub trait Returning {}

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

    #[must_use]
    pub const fn now(&self) -> TransactionAt {
        self.now
    }
}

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
    fn miscounted(&mut self, expected: &RangeInclusive<usize>, found: Found) {
        let within = matches!(found, Found::Exactly(rows) if expected.contains(&rows));
        assert!(!within, "{expected:?} {found:?}");
        if matches!(self.read.standing, sealed::Standing::Alive | sealed::Standing::InDoubt) {
            let (least, most) = (*expected.start(), *expected.end());
            self.read.standing = sealed::Standing::Miscounted { least, most, found };
        }
    }
}

impl<Statement> sealed::Runnable<ReadConnection<'_>> for Statement
where
    Statement: AsQuery,
    Statement::Query: sealed::ReadOnly,
{
    const OPERATION: Operation = Operation::Select;
}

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

type AtMostOne<Row> = Result<Option<Row>, Error>;

pub trait Run<S>: sealed::Runnable<S> + Sized
where
    S: sealed::Session,
{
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
            assert!(affected <= 1, "{affected} rows");
            Ok(affected == 1)
        }
    }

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

fn one<Row>(mut rows: Vec<Row>) -> Row {
    assert_eq!(rows.len(), 1);
    #[expect(clippy::expect_used, reason = "the assertion above")]
    rows.pop().expect("one row")
}

fn at_most_one<Row>(mut rows: Vec<Row>) -> Option<Row> {
    assert!(rows.len() <= 1, "{} rows", rows.len());
    rows.pop()
}

fn widened(expected: &RangeInclusive<u16>) -> RangeInclusive<usize> {
    usize::from(*expected.start())..=usize::from(*expected.end())
}

fn counted(expected: RangeInclusive<usize>, found: Found) -> Result<(), Refusal> {
    match found {
        Found::Exactly(rows) if expected.contains(&rows) => Ok(()),
        Found::Exactly(_) | Found::PastMax => Err(Refusal::RowCount { expected, found }),
    }
}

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

    #[must_use]
    pub fn more_after(&self) -> Option<&Row> {
        self.rows.last().filter(|_| self.more)
    }

    #[must_use]
    pub fn into_rows(self) -> Vec<Row> {
        self.rows
    }

    pub fn try_map<Mapped, E>(
        self,
        map: impl FnMut(Row) -> Result<Mapped, E>,
    ) -> Result<Page<Mapped>, E> {
        let count = self.rows.len();
        let rows = self.rows.into_iter().map(map).collect::<Result<Vec<_>, _>>()?;
        assert_eq!(rows.len(), count);
        Ok(Page { rows, more: self.more })
    }
}

struct Returned<Row> {
    rows: Vec<Row>,
    found: Found,
    undecoded: Option<DieselError>,
}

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
