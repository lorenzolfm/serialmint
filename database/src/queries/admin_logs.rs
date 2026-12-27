use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::JoinOnDsl as _;
use diesel::query_dsl::QueryDsl as _;

impl diesel::query_source::TableNotEqual<crate::schema::admin_log_answers::table>
    for crate::schema::admin_logs::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_logs::table>
    for crate::schema::admin_log_answers::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_sessions::table>
    for crate::schema::admin_logs::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_logs::table>
    for crate::schema::admin_sessions::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_sessions::table>
    for crate::schema::admin_log_answers::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_log_answers::table>
    for crate::schema::admin_sessions::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_sessions::table>
    for crate::schema::admin_users::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_users::table>
    for crate::schema::admin_sessions::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_logs::table>
    for crate::schema::admin_users::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_users::table>
    for crate::schema::admin_logs::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_log_answers::table>
    for crate::schema::admin_users::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_users::table>
    for crate::schema::admin_log_answers::table
{
}

pub type BodyClass = seal::AdminLog;

pub const PAGE_ROWS_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

pub const PAGE_ROWS_DEFAULT: std::num::NonZeroU16 = std::num::NonZeroU16::new(50).unwrap();

const _: () = assert!(PAGE_ROWS_DEFAULT.get() <= PAGE_ROWS_MAX.get());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSizeOutOfRange;

impl std::fmt::Display for PageSizeOutOfRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "must be between 1 and {PAGE_ROWS_MAX}")
    }
}

impl std::error::Error for PageSizeOutOfRange {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct PageSize(std::num::NonZeroU16);

impl PageSize {
    pub const DEFAULT: Self = Self(PAGE_ROWS_DEFAULT);

    pub const MAX: Self = Self(PAGE_ROWS_MAX);

    pub fn new(value: u32) -> Result<Self, PageSizeOutOfRange> {
        let Ok(narrow) = u16::try_from(value) else {
            return Err(PageSizeOutOfRange);
        };
        let Some(non_zero) = std::num::NonZeroU16::new(narrow) else {
            return Err(PageSizeOutOfRange);
        };
        if non_zero > PAGE_ROWS_MAX {
            return Err(PageSizeOutOfRange);
        }
        Ok(Self(non_zero))
    }

    #[must_use]
    pub const fn get(self) -> std::num::NonZeroU16 {
        self.0
    }
}

pub const SERVICE: &str = "serialmint.admin.v1.AdminService";

pub const LEGACY_SERVICE: &str = "cashu_mint.admin.v1.AdminService";

pub const METHOD_NAME_BYTES_MAX: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::AdminMethod)]
pub struct Method(&'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotAMethod {
    OtherService,
    Name,
}

impl std::fmt::Display for NotAMethod {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OtherService => write!(formatter, "a method of a service other than {SERVICE}"),
            Self::Name => write!(
                formatter,
                "a method's name is an ASCII capital and up to {} more ASCII letters and digits",
                METHOD_NAME_BYTES_MAX - 1
            ),
        }
    }
}

impl std::error::Error for NotAMethod {}

const SERVICE_BYTES: &[u8] = SERVICE.as_bytes();

const LEGACY_SERVICE_BYTES: &[u8] = LEGACY_SERVICE.as_bytes();

const _: () = assert!(!matches!(SERVICE_BYTES, []));
const _: () = assert!(!matches!(LEGACY_SERVICE_BYTES, []));
const _: () = assert!(
    !matches!(SERVICE_BYTES, LEGACY_SERVICE_BYTES),
    "current and legacy admin services are distinct"
);

impl Method {
    pub const fn new(service: &str, name: &'static str) -> Result<Self, NotAMethod> {
        match Self::check(service, name) {
            Ok(()) => Ok(Self(name)),
            Err(error) => Err(error),
        }
    }

    pub const fn check(service: &str, name: &str) -> Result<(), NotAMethod> {
        if !matches!(service.as_bytes(), SERVICE_BYTES) {
            return Err(NotAMethod::OtherService);
        }
        if name.len() > METHOD_NAME_BYTES_MAX {
            return Err(NotAMethod::Name);
        }
        let [first, rest @ ..] = name.as_bytes() else {
            return Err(NotAMethod::Name);
        };
        if !first.is_ascii_uppercase() {
            return Err(NotAMethod::Name);
        }
        let mut index = 0;
        while index < rest.len() {
            if !rest[index].is_ascii_alphanumeric() {
                return Err(NotAMethod::Name);
            }
            index += 1;
        }
        Ok(())
    }

    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.0
    }
}

fn strip_service_path<'path>(path: &'path str, service: &str) -> Option<&'path str> {
    path.strip_prefix('/')?.strip_prefix(service)?.strip_prefix('/')
}

impl Method {
    #[must_use]
    pub fn name_of_path(path: &str) -> Option<&str> {
        strip_service_path(path, SERVICE)
    }

    #[must_use]
    pub fn name_of_stored_path(path: &str) -> Option<&str> {
        strip_service_path(path, SERVICE).or_else(|| strip_service_path(path, LEGACY_SERVICE))
    }
}

impl std::fmt::Display for Method {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self(name) = self;
        write!(formatter, "/{SERVICE}/{name}")
    }
}

crate::types::sql::format_to_sql!(Method as crate::schema::sql_types::AdminMethod);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoredService {
    Current,
    Legacy,
}

impl StoredService {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Current => SERVICE,
            Self::Legacy => LEGACY_SERVICE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MethodName(String);

impl MethodName {
    pub fn parse(input: &str) -> Result<Self, NotAMethod> {
        let name = if input.starts_with('/') {
            StoredMethod::parse(input)?.name
        } else {
            Method::check(SERVICE, input)?;
            input.to_owned()
        };
        Ok(Self(name))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn stored_pair(&self) -> [StoredMethod; 2] {
        [
            StoredMethod { service: StoredService::Current, name: self.0.clone() },
            StoredMethod { service: StoredService::Legacy, name: self.0.clone() },
        ]
    }
}

impl From<Method> for MethodName {
    fn from(method: Method) -> Self {
        Self(method.name().to_owned())
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, diesel::expression::AsExpression, diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::AdminMethod)]
pub struct StoredMethod {
    service: StoredService,
    name: String,
}

impl StoredMethod {
    pub fn parse(path: &str) -> Result<Self, NotAMethod> {
        let (service, name) = if let Some(name) = strip_service_path(path, SERVICE) {
            (StoredService::Current, name)
        } else if let Some(name) = strip_service_path(path, LEGACY_SERVICE) {
            (StoredService::Legacy, name)
        } else {
            return Err(NotAMethod::OtherService);
        };
        Method::check(SERVICE, name)?;
        Ok(Self { service, name: name.to_owned() })
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl std::fmt::Display for StoredMethod {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "/{}/{}", self.service.as_str(), self.name)
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::AdminMethod, diesel::pg::Pg>
    for StoredMethod
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        std::io::Write::write_fmt(out, format_args!("{self}"))?;
        Ok(diesel::serialize::IsNull::No)
    }
}

crate::types::sql::delegate_from_sql!(
    StoredMethod as crate::schema::sql_types::AdminMethod => Text(String),
    |path| Self::parse(&path).map_err(|error| format!("{path}: {error}").into()),
);

pub const COMMIT_DIGITS: usize = 40;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::GitCommit)]
pub struct Commit([u8; COMMIT_DIGITS]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotACommit;

impl std::fmt::Display for NotACommit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "a commit is {COMMIT_DIGITS} lowercase hex digits")
    }
}

impl std::error::Error for NotACommit {}

impl Commit {
    pub const fn new(text: &str) -> Result<Self, NotACommit> {
        if text.len() != COMMIT_DIGITS {
            return Err(NotACommit);
        }
        let Some(digits) = text.as_bytes().first_chunk::<COMMIT_DIGITS>() else {
            return Err(NotACommit);
        };
        let mut index = 0;
        while index < COMMIT_DIGITS {
            if !matches!(digits[index], b'0'..=b'9' | b'a'..=b'f') {
                return Err(NotACommit);
            }
            index += 1;
        }
        Ok(Self(*digits))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        #[expect(clippy::expect_used, reason = "a commit's digits are ASCII")]
        std::str::from_utf8(&self.0).expect("a commit's digits are ASCII")
    }
}

crate::types::sql::delegate_to_sql!(
    Commit as crate::schema::sql_types::GitCommit => Text,
    |value| value.as_str(),
);

crate::types::sql::delegate_from_sql!(
    Commit as crate::schema::sql_types::GitCommit => Text(String),
    |text| Self::new(&text).map_err(|error| format!("{text}: {error}").into()),
);

pub const TRACE_ID_BYTES: usize = 16;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::TraceId)]
pub struct TraceId([u8; TRACE_ID_BYTES]);

impl TraceId {
    #[must_use]
    pub fn new(bytes: [u8; TRACE_ID_BYTES]) -> Option<Self> {
        (bytes != [0; TRACE_ID_BYTES]).then_some(Self(bytes))
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; TRACE_ID_BYTES] {
        &self.0
    }
}

crate::types::sql::delegate_to_sql!(
    TraceId as crate::schema::sql_types::TraceId => Binary,
    |value| value.0.as_slice(),
);

crate::types::sql::delegate_from_sql!(
    TraceId as crate::schema::sql_types::TraceId => Binary(Vec<u8>),
    |raw| {
        let bytes: [u8; TRACE_ID_BYTES] = raw
            .try_into()
            .map_err(|_| format!("a trace_id is {TRACE_ID_BYTES} bytes"))?;
        Self::new(bytes).ok_or_else(|| "a trace_id is not all zero".into())
    },
);

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::GrpcCode)]
pub enum Code {
    Ok,
    Cancelled,
    Unknown,
    InvalidArgument,
    DeadlineExceeded,
    NotFound,
    AlreadyExists,
    PermissionDenied,
    ResourceExhausted,
    FailedPrecondition,
    Aborted,
    OutOfRange,
    Unimplemented,
    Internal,
    Unavailable,
    DataLoss,
    Unauthenticated,
}

impl From<Code> for i16 {
    fn from(code: Code) -> Self {
        match code {
            Code::Ok => 0,
            Code::Cancelled => 1,
            Code::Unknown => 2,
            Code::InvalidArgument => 3,
            Code::DeadlineExceeded => 4,
            Code::NotFound => 5,
            Code::AlreadyExists => 6,
            Code::PermissionDenied => 7,
            Code::ResourceExhausted => 8,
            Code::FailedPrecondition => 9,
            Code::Aborted => 10,
            Code::OutOfRange => 11,
            Code::Unimplemented => 12,
            Code::Internal => 13,
            Code::Unavailable => 14,
            Code::DataLoss => 15,
            Code::Unauthenticated => 16,
        }
    }
}

crate::types::sql::delegate_to_sql!(
    Code as crate::schema::sql_types::GrpcCode => SmallInt,
    |value| &i16::from(*value),
);

impl TryFrom<i16> for Code {
    type Error = i16;

    fn try_from(value: i16) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Ok),
            1 => Ok(Self::Cancelled),
            2 => Ok(Self::Unknown),
            3 => Ok(Self::InvalidArgument),
            4 => Ok(Self::DeadlineExceeded),
            5 => Ok(Self::NotFound),
            6 => Ok(Self::AlreadyExists),
            7 => Ok(Self::PermissionDenied),
            8 => Ok(Self::ResourceExhausted),
            9 => Ok(Self::FailedPrecondition),
            10 => Ok(Self::Aborted),
            11 => Ok(Self::OutOfRange),
            12 => Ok(Self::Unimplemented),
            13 => Ok(Self::Internal),
            14 => Ok(Self::Unavailable),
            15 => Ok(Self::DataLoss),
            16 => Ok(Self::Unauthenticated),
            other => Err(other),
        }
    }
}

crate::types::sql::delegate_from_sql!(
    Code as crate::schema::sql_types::GrpcCode => SmallInt(i16),
    |value| Self::try_from(value).map_err(|raw| format!("{raw}: unknown grpc_code").into()),
);

pub struct NewLog<'a> {
    pub admin_session_id: Option<crate::types::AdminSessionId>,
    pub method: Method,
    pub body: Option<&'a seal::Ciphertext<BodyClass>>,
    pub commit: Option<Commit>,
    pub trace_id: Option<TraceId>,
}

pub async fn create(
    connection: &mut crate::WriteConnection<'_>,
    log: NewLog<'_>,
) -> Result<crate::types::AdminLogId, crate::Error> {
    let NewLog { admin_session_id, method, body, commit, trace_id } = log;
    let now = connection.now();
    diesel::insert_into(crate::schema::admin_logs::table)
        .values((
            crate::schema::admin_logs::admin_session_id.eq(admin_session_id),
            crate::schema::admin_logs::method.eq(method),
            crate::schema::admin_logs::body.eq(body.map(crate::types::SealedBytea::from)),
            crate::schema::admin_logs::commit.eq(commit),
            crate::schema::admin_logs::trace_id.eq(trace_id),
            crate::schema::admin_logs::at.eq(now),
        ))
        .returning(crate::schema::admin_logs::id)
        .get_one(connection)
        .await
}

pub async fn answer(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::AdminLogId,
    code: Code,
) -> Result<(), crate::Error> {
    diesel::insert_into(crate::schema::admin_log_answers::table)
        .values((
            crate::schema::admin_log_answers::admin_log_id.eq(id),
            crate::schema::admin_log_answers::code.eq(code),
        ))
        .execute_one(connection)
        .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoggedSession {
    pub id: crate::types::AdminSessionId,
    pub admin_public_id: crate::types::Uuidv7,
}

#[derive(Debug, Clone)]
pub struct LoggedRow {
    pub id: crate::types::AdminLogId,
    pub session: Option<LoggedSession>,
    pub method: StoredMethod,
    pub body: Option<crate::types::SealedBytea<BodyClass>>,
    pub commit: Option<Commit>,
    pub trace_id: Option<TraceId>,
    pub at: time::OffsetDateTime,
    pub code: Option<Code>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoggedMetadataRow {
    pub id: crate::types::AdminLogId,
    pub session: Option<LoggedSession>,
    pub method: StoredMethod,
    pub commit: Option<Commit>,
    pub trace_id: Option<TraceId>,
    pub at: time::OffsetDateTime,
    pub code: Option<Code>,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_logs, check_for_backend(diesel::pg::Pg))]
struct LogRow {
    #[diesel(embed)]
    metadata: LogMetadataRow,
    body: Option<crate::types::SealedBytea<BodyClass>>,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_logs, check_for_backend(diesel::pg::Pg))]
struct LogMetadataRow {
    id: crate::types::AdminLogId,
    admin_session_id: Option<crate::types::AdminSessionId>,
    method: StoredMethod,
    commit: Option<Commit>,
    trace_id: Option<TraceId>,
    at: time::OffsetDateTime,
    #[diesel(embed)]
    answer: Option<AnswerRow>,
    #[diesel(embed)]
    session: Option<SessionRow>,
}

impl LogMetadataRow {
    fn into_logged(self) -> LoggedMetadataRow {
        let session = self
            .session
            .map(|SessionRow { id, admin_public_id }| LoggedSession { id, admin_public_id });
        assert_eq!(
            session.map(|session| session.id),
            self.admin_session_id,
            "a log is joined to its own session",
        );
        LoggedMetadataRow {
            id: self.id,
            session,
            method: self.method,
            commit: self.commit,
            trace_id: self.trace_id,
            at: self.at,
            code: self.answer.map(|answer| answer.code),
        }
    }
}

impl LogRow {
    fn into_logged(self) -> LoggedRow {
        let LoggedMetadataRow { id, session, method, commit, trace_id, at, code } =
            self.metadata.into_logged();
        LoggedRow { id, session, method, body: self.body, commit, trace_id, at, code }
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_log_answers, check_for_backend(diesel::pg::Pg))]
struct AnswerRow {
    code: Code,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::admin_sessions, check_for_backend(diesel::pg::Pg))]
struct SessionRow {
    id: crate::types::AdminSessionId,
    #[diesel(select_expression = crate::schema::admin_users::public_id)]
    admin_public_id: crate::types::Uuidv7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Asc { after: Option<crate::types::AdminLogId> },
    Desc { before: Option<crate::types::AdminLogId> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimeRange {
    from: Option<time::OffsetDateTime>,
    to: Option<time::OffsetDateTime>,
}

impl TimeRange {
    #[must_use]
    pub fn new(
        from: Option<time::OffsetDateTime>,
        to: Option<time::OffsetDateTime>,
    ) -> Option<Self> {
        if let (Some(start), Some(end)) = (from, to)
            && start > end
        {
            return None;
        }
        Some(Self { from, to })
    }

    #[must_use]
    pub const fn from(self) -> Option<time::OffsetDateTime> {
        self.from
    }

    #[must_use]
    pub const fn to(self) -> Option<time::OffsetDateTime> {
        self.to
    }
}

pub(crate) fn microsecond_floor(at: time::OffsetDateTime) -> time::OffsetDateTime {
    let remainder = at.nanosecond() % 1_000;
    at - time::Duration::nanoseconds(i64::from(remainder))
}

#[derive(Debug, Clone, Copy, diesel::expression::ValidGrouping)]
pub(crate) struct PlannedForItsValues;

impl diesel::expression::Expression for PlannedForItsValues {
    type SqlType = diesel::sql_types::Bool;
}

impl<Source> diesel::expression::AppearsOnTable<Source> for PlannedForItsValues {}

impl<Source> diesel::expression::SelectableExpression<Source> for PlannedForItsValues {}

impl diesel::query_builder::QueryId for PlannedForItsValues {
    type QueryId = ();

    const HAS_STATIC_QUERY_ID: bool = false;
}

impl diesel::query_builder::QueryFragment<diesel::pg::Pg> for PlannedForItsValues {
    fn walk_ast<'query>(
        &'query self,
        mut out: diesel::query_builder::AstPass<'_, 'query, diesel::pg::Pg>,
    ) -> diesel::result::QueryResult<()> {
        out.unsafe_to_cache_prepared();
        out.push_sql("TRUE");
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ListQuery<'a> {
    pub order: Order,
    pub page_size: PageSize,
    pub methods: Option<&'a [StoredMethod]>,
    pub admin_public_id: Option<crate::types::Uuidv7>,
    pub codes: &'a [Code],
    pub time_range: TimeRange,
}

type SessionsWithUsers = diesel::dsl::InnerJoinOn<
    crate::schema::admin_sessions::table,
    crate::schema::admin_users::table,
    diesel::dsl::Eq<crate::schema::admin_users::id, crate::schema::admin_sessions::admin_user_id>,
>;

type ListSource = diesel::dsl::LeftJoin<
    diesel::dsl::LeftJoin<
        crate::schema::admin_logs::table,
        crate::schema::admin_log_answers::table,
    >,
    SessionsWithUsers,
>;

fn list_source() -> ListSource {
    crate::schema::admin_logs::table.left_join(crate::schema::admin_log_answers::table).left_join(
        crate::schema::admin_sessions::table.inner_join(
            crate::schema::admin_users::table.on(
                crate::schema::admin_users::id.eq(crate::schema::admin_sessions::admin_user_id),
            ),
        ),
    )
}

fn apply_list_filters<'a, SqlType, From>(
    query: diesel::query_builder::BoxedSelectStatement<
        'a,
        SqlType,
        diesel::query_builder::FromClause<From>,
        diesel::pg::Pg,
    >,
    list_query: ListQuery<'a>,
) -> diesel::query_builder::BoxedSelectStatement<
    'a,
    SqlType,
    diesel::query_builder::FromClause<From>,
    diesel::pg::Pg,
>
where
    From: diesel::query_source::QuerySource,
    crate::schema::admin_logs::id: diesel::expression::AppearsOnTable<From>,
    crate::schema::admin_logs::method: diesel::expression::AppearsOnTable<From>,
    crate::schema::admin_logs::at: diesel::expression::AppearsOnTable<From>,
    crate::schema::admin_users::public_id: diesel::expression::AppearsOnTable<From>,
    crate::schema::admin_log_answers::code: diesel::expression::AppearsOnTable<From>,
{
    let ListQuery { order, page_size: _, methods, admin_public_id, codes, time_range } = list_query;
    let mut query = query.filter(PlannedForItsValues);
    match order {
        Order::Asc { after } => {
            query = query.order(crate::schema::admin_logs::id.asc());
            if let Some(id) = after {
                query = query.filter(crate::schema::admin_logs::id.gt(id));
            }
        },
        Order::Desc { before } => {
            query = query.order(crate::schema::admin_logs::id.desc());
            if let Some(id) = before {
                query = query.filter(crate::schema::admin_logs::id.lt(id));
            }
        },
    }
    if let Some(methods) = methods {
        query = query.filter(crate::schema::admin_logs::method.eq_any(methods));
    }
    if let Some(public_id) = admin_public_id {
        query = query.filter(crate::schema::admin_users::public_id.eq(public_id));
    }
    if !codes.is_empty() {
        query = query.filter(crate::schema::admin_log_answers::code.eq_any(codes));
    }
    if let Some(from) = time_range.from {
        let floor = microsecond_floor(from);
        query = if from == floor {
            query.filter(crate::schema::admin_logs::at.ge(from))
        } else {
            query.filter(crate::schema::admin_logs::at.gt(floor))
        };
    }
    if let Some(to) = time_range.to {
        query = query.filter(crate::schema::admin_logs::at.le(microsecond_floor(to)));
    }
    query
}

struct RowInvariants<'a> {
    id: crate::types::AdminLogId,
    session: Option<LoggedSession>,
    method: &'a StoredMethod,
    at: time::OffsetDateTime,
    code: Option<Code>,
}

fn check_list_invariants<Row, F>(rows: &[Row], has_more: bool, list_query: ListQuery<'_>, fields: F)
where
    F: Fn(&Row) -> RowInvariants<'_>,
{
    let ListQuery { order, page_size, methods, admin_public_id, codes, time_range } = list_query;
    let page_rows_max = usize::from(page_size.get().get());
    assert!(rows.len() <= page_rows_max);
    if has_more {
        assert_eq!(rows.len(), page_rows_max);
    }
    let mut previous = match order {
        Order::Asc { after } => after,
        Order::Desc { before } => before,
    };
    for row in rows {
        let RowInvariants { id: row_id, session, method, at, code } = fields(row);
        if let Some(id) = previous {
            match order {
                Order::Asc { .. } => assert!(*row_id > *id),
                Order::Desc { .. } => assert!(*row_id < *id),
            }
        }
        if let Some(methods) = methods {
            assert!(methods.contains(method));
        }
        if let Some(public_id) = admin_public_id {
            assert!(session.is_some_and(|session| session.admin_public_id == public_id));
        }
        if !codes.is_empty() {
            assert!(code.is_some_and(|code| codes.contains(&code)));
        }
        if let Some(from) = time_range.from {
            assert!(at >= from);
        }
        if let Some(to) = time_range.to {
            assert!(at <= to);
        }
        previous = Some(row_id);
    }
}

type BoxedListQuery<'a, Row> = diesel::dsl::IntoBoxed<
    'a,
    diesel::dsl::Select<ListSource, diesel::dsl::AsSelect<Row, diesel::pg::Pg>>,
    diesel::pg::Pg,
>;

fn list_query(list_query: ListQuery<'_>) -> BoxedListQuery<'_, LogRow> {
    apply_list_filters(list_source().select(LogRow::as_select()).into_boxed(), list_query)
}

fn list_without_bodies_query(list_query: ListQuery<'_>) -> BoxedListQuery<'_, LogMetadataRow> {
    apply_list_filters(list_source().select(LogMetadataRow::as_select()).into_boxed(), list_query)
}

pub async fn list(
    connection: &mut crate::ReadConnection<'_>,
    query: ListQuery<'_>,
) -> Result<crate::Page<LoggedRow>, crate::Error> {
    let page: crate::Page<LogRow> =
        list_query(query).load_page(connection, query.page_size.get()).await?;
    let page = page.map(LogRow::into_logged);
    check_list_invariants(page.rows(), page.more_after().is_some(), query, |row| RowInvariants {
        id: row.id,
        session: row.session,
        method: &row.method,
        at: row.at,
        code: row.code,
    });
    Ok(page)
}

pub async fn list_without_bodies(
    connection: &mut crate::ReadConnection<'_>,
    query: ListQuery<'_>,
) -> Result<crate::Page<LoggedMetadataRow>, crate::Error> {
    let page: crate::Page<LogMetadataRow> =
        list_without_bodies_query(query).load_page(connection, query.page_size.get()).await?;
    let page = page.map(LogMetadataRow::into_logged);
    check_list_invariants(page.rows(), page.more_after().is_some(), query, |row| RowInvariants {
        id: row.id,
        session: row.session,
        method: &row.method,
        at: row.at,
        code: row.code,
    });
    Ok(page)
}

#[cfg(test)]
mod tests {
    #[test]
    fn stored_method_parses_canonical_and_legacy_paths_and_rejects_others() {
        let canonical = "/serialmint.admin.v1.AdminService/ListAdminLogs";
        let legacy = format!("/{}/ListAdminLogs", crate::queries::admin_logs::LEGACY_SERVICE);
        let parsed_canonical = crate::queries::admin_logs::StoredMethod::parse(canonical).unwrap();
        assert_eq!(parsed_canonical.name(), "ListAdminLogs");
        assert_eq!(parsed_canonical.to_string(), canonical);

        let parsed_legacy = crate::queries::admin_logs::StoredMethod::parse(&legacy).unwrap();
        assert_eq!(parsed_legacy.name(), "ListAdminLogs");
        assert_eq!(parsed_legacy.to_string(), legacy);

        assert_eq!(
            crate::queries::admin_logs::StoredMethod::parse("/other/Method"),
            Err(crate::queries::admin_logs::NotAMethod::OtherService),
        );
        assert_eq!(
            crate::queries::admin_logs::StoredMethod::parse(
                "/serialmint.admin.v1.AdminService/lowercase"
            ),
            Err(crate::queries::admin_logs::NotAMethod::Name),
        );
    }

    #[test]
    fn page_size_accepts_only_values_within_bounds() {
        assert_eq!(
            crate::queries::admin_logs::PageSize::new(0),
            Err(crate::queries::admin_logs::PageSizeOutOfRange),
        );
        assert_eq!(crate::queries::admin_logs::PageSize::new(1).unwrap().get().get(), 1,);
        assert_eq!(
            crate::queries::admin_logs::PageSize::new(100).unwrap(),
            crate::queries::admin_logs::PageSize::MAX,
        );
        assert_eq!(
            crate::queries::admin_logs::PageSize::new(101),
            Err(crate::queries::admin_logs::PageSizeOutOfRange),
        );
        assert_eq!(
            crate::queries::admin_logs::PageSize::new(u32::from(u16::MAX) + 1),
            Err(crate::queries::admin_logs::PageSizeOutOfRange),
        );
        assert_eq!(
            crate::queries::admin_logs::PageSizeOutOfRange.to_string(),
            "must be between 1 and 100",
        );
    }

    #[test]
    fn method_name_parses_short_canonical_and_legacy_and_expands_both_services() {
        let short = crate::queries::admin_logs::MethodName::parse("SetCronEnabled").unwrap();
        let canonical = crate::queries::admin_logs::MethodName::parse(
            "/serialmint.admin.v1.AdminService/SetCronEnabled",
        )
        .unwrap();
        let legacy = crate::queries::admin_logs::MethodName::parse(
            "/cashu_mint.admin.v1.AdminService/SetCronEnabled",
        )
        .unwrap();
        assert_eq!(short, canonical);
        assert_eq!(short, legacy);
        assert_eq!(short.as_str(), "SetCronEnabled");
        let [current, old] = short.stored_pair();
        assert_eq!(current.to_string(), "/serialmint.admin.v1.AdminService/SetCronEnabled");
        assert_eq!(old.to_string(), "/cashu_mint.admin.v1.AdminService/SetCronEnabled");

        assert_eq!(
            crate::queries::admin_logs::MethodName::parse("lowercase"),
            Err(crate::queries::admin_logs::NotAMethod::Name),
        );
        assert_eq!(
            crate::queries::admin_logs::MethodName::parse("/other.Service/SetCronEnabled"),
            Err(crate::queries::admin_logs::NotAMethod::OtherService),
        );
    }

    #[test]
    fn list_without_bodies_omits_body_column_from_sql_projection() {
        let query = super::ListQuery {
            order: super::Order::Desc { before: None },
            page_size: super::PageSize::DEFAULT,
            methods: None,
            admin_public_id: None,
            codes: &[],
            time_range: super::TimeRange::default(),
        };
        let metadata_sql =
            diesel::debug_query::<diesel::pg::Pg, _>(&super::list_without_bodies_query(query))
                .to_string();
        assert!(
            !metadata_sql.contains("\"body\""),
            "unexpected body column in SQL: {metadata_sql}"
        );
        for expected in [
            "\"admin_logs\".\"id\"",
            "\"admin_logs\".\"admin_session_id\"",
            "\"admin_logs\".\"method\"",
            "\"admin_logs\".\"commit\"",
            "\"admin_logs\".\"trace_id\"",
            "\"admin_logs\".\"at\"",
            "\"admin_log_answers\".\"code\"",
            "\"admin_sessions\".\"id\"",
            "\"admin_users\".\"public_id\"",
        ] {
            assert!(metadata_sql.contains(expected), "missing {expected} in SQL: {metadata_sql}");
        }

        let full_sql =
            diesel::debug_query::<diesel::pg::Pg, _>(&super::list_query(query)).to_string();
        assert!(full_sql.contains("\"admin_logs\".\"body\""), "{full_sql}");
    }

    fn invariant_row(id: i64, unix_seconds: i64) -> super::LoggedMetadataRow {
        super::LoggedMetadataRow {
            id: crate::types::AdminLogId::from_positive(id).unwrap(),
            session: None,
            method: super::StoredMethod::parse("/serialmint.admin.v1.AdminService/WhoAmI").unwrap(),
            commit: None,
            trace_id: None,
            at: time::OffsetDateTime::from_unix_timestamp(unix_seconds).unwrap(),
            code: Some(super::Code::Ok),
        }
    }

    fn row_invariants(row: &super::LoggedMetadataRow) -> super::RowInvariants<'_> {
        super::RowInvariants {
            id: row.id,
            session: row.session,
            method: &row.method,
            at: row.at,
            code: row.code,
        }
    }

    fn base_list_query(order: super::Order, page_size: u32) -> super::ListQuery<'static> {
        super::ListQuery {
            order,
            page_size: super::PageSize::new(page_size).unwrap(),
            methods: None,
            admin_public_id: None,
            codes: &[],
            time_range: super::TimeRange::default(),
        }
    }

    #[test]
    fn check_list_invariants_accepts_valid_asc_and_desc_pages() {
        let methods =
            [super::StoredMethod::parse("/serialmint.admin.v1.AdminService/WhoAmI").unwrap()];
        let codes = [super::Code::Ok];
        let asc_rows = [invariant_row(2, 1_700_000_010), invariant_row(3, 1_700_000_020)];
        let mut asc_query = base_list_query(
            super::Order::Asc { after: Some(crate::types::AdminLogId::from_positive(1).unwrap()) },
            2,
        );
        asc_query.methods = Some(&methods);
        asc_query.codes = &codes;
        asc_query.time_range = super::TimeRange {
            from: Some(time::OffsetDateTime::from_unix_timestamp(1_700_000_010).unwrap()),
            to: Some(time::OffsetDateTime::from_unix_timestamp(1_700_000_020).unwrap()),
        };
        super::check_list_invariants(&asc_rows, true, asc_query, row_invariants);

        let desc_rows = [invariant_row(3, 1_700_000_020), invariant_row(2, 1_700_000_010)];
        let desc_query = base_list_query(
            super::Order::Desc {
                before: Some(crate::types::AdminLogId::from_positive(4).unwrap()),
            },
            2,
        );
        super::check_list_invariants(&desc_rows, false, desc_query, row_invariants);
    }

    #[test]
    #[should_panic(expected = "rows.len() <= page_rows_max")]
    fn check_list_invariants_rejects_rows_exceeding_page_size() {
        let rows = [invariant_row(1, 1_700_000_010), invariant_row(2, 1_700_000_020)];
        let query = base_list_query(super::Order::Asc { after: None }, 1);
        super::check_list_invariants(&rows, false, query, row_invariants);
    }

    #[test]
    #[should_panic(expected = "assertion `left == right` failed")]
    fn check_list_invariants_rejects_more_after_on_short_page() {
        let rows = [invariant_row(1, 1_700_000_010)];
        let query = base_list_query(super::Order::Asc { after: None }, 2);
        super::check_list_invariants(&rows, true, query, row_invariants);
    }

    #[test]
    #[should_panic(expected = "*row_id > *id")]
    fn check_list_invariants_rejects_non_ascending_ids() {
        let rows = [invariant_row(2, 1_700_000_010), invariant_row(2, 1_700_000_020)];
        let query = base_list_query(super::Order::Asc { after: None }, 2);
        super::check_list_invariants(&rows, false, query, row_invariants);
    }

    #[test]
    #[should_panic(expected = "*row_id < *id")]
    fn check_list_invariants_rejects_non_descending_ids() {
        let rows = [invariant_row(2, 1_700_000_010), invariant_row(3, 1_700_000_020)];
        let query = base_list_query(super::Order::Desc { before: None }, 2);
        super::check_list_invariants(&rows, false, query, row_invariants);
    }

    #[test]
    #[should_panic(expected = "methods.contains(method)")]
    fn check_list_invariants_rejects_unmatched_method() {
        let allowed =
            [super::StoredMethod::parse("/serialmint.admin.v1.AdminService/SetCronEnabled")
                .unwrap()];
        let rows = [invariant_row(1, 1_700_000_010)];
        let mut query = base_list_query(super::Order::Asc { after: None }, 1);
        query.methods = Some(&allowed);
        super::check_list_invariants(&rows, false, query, row_invariants);
    }

    #[test]
    #[should_panic(expected = "session.admin_public_id == public_id")]
    fn check_list_invariants_rejects_missing_admin_session_for_admin_filter() {
        let at = database_runtime::testing::transaction_at(
            time::OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap(),
        );
        let expected = crate::types::Uuidv7::new(at);
        let rows = [invariant_row(1, 1_700_000_010)];
        let mut query = base_list_query(super::Order::Asc { after: None }, 1);
        query.admin_public_id = Some(expected);
        super::check_list_invariants(&rows, false, query, row_invariants);
    }

    #[test]
    #[should_panic(expected = "codes.contains(&code)")]
    fn check_list_invariants_rejects_unmatched_code() {
        let allowed = [super::Code::PermissionDenied];
        let rows = [invariant_row(1, 1_700_000_010)];
        let mut query = base_list_query(super::Order::Asc { after: None }, 1);
        query.codes = &allowed;
        super::check_list_invariants(&rows, false, query, row_invariants);
    }

    #[test]
    #[should_panic(expected = "at >= from")]
    fn check_list_invariants_rejects_timestamp_before_from() {
        let rows = [invariant_row(1, 1_700_000_009)];
        let mut query = base_list_query(super::Order::Asc { after: None }, 1);
        query.time_range.from =
            Some(time::OffsetDateTime::from_unix_timestamp(1_700_000_010).unwrap());
        super::check_list_invariants(&rows, false, query, row_invariants);
    }

    #[test]
    #[should_panic(expected = "at <= to")]
    fn check_list_invariants_rejects_timestamp_after_to() {
        let rows = [invariant_row(1, 1_700_000_021)];
        let mut query = base_list_query(super::Order::Asc { after: None }, 1);
        query.time_range.to =
            Some(time::OffsetDateTime::from_unix_timestamp(1_700_000_020).unwrap());
        super::check_list_invariants(&rows, false, query, row_invariants);
    }
}
