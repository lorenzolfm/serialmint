use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::JoinOnDsl as _;
use diesel::query_dsl::QueryDsl as _;

impl diesel::query_source::TableNotEqual<crate::schema::mcp_call_answers::table>
    for crate::schema::mcp_calls::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::mcp_calls::table>
    for crate::schema::mcp_call_answers::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::mcp_tokens::table>
    for crate::schema::mcp_calls::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::mcp_calls::table>
    for crate::schema::mcp_tokens::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::mcp_tokens::table>
    for crate::schema::mcp_call_answers::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::mcp_call_answers::table>
    for crate::schema::mcp_tokens::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::mcp_tokens::table>
    for crate::schema::admin_users::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_users::table>
    for crate::schema::mcp_tokens::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::mcp_calls::table>
    for crate::schema::admin_users::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_users::table>
    for crate::schema::mcp_calls::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::mcp_call_answers::table>
    for crate::schema::admin_users::table
{
}

impl diesel::query_source::TableNotEqual<crate::schema::admin_users::table>
    for crate::schema::mcp_call_answers::table
{
}

pub type ArgumentsClass = crate::queries::admin_logs::BodyClass;

pub const TOOL_BYTES_MAX: usize = 64;

const _: () = assert!(TOOL_BYTES_MAX >= 1);

const fn is_valid_tool(name: &str) -> bool {
    let [first, rest @ ..] = name.as_bytes() else {
        return false;
    };
    if !first.is_ascii_lowercase() || rest.len() > TOOL_BYTES_MAX - 1 {
        return false;
    }
    let mut index = 0;
    while index < rest.len() {
        if !matches!(rest[index], b'a'..=b'z' | b'0'..=b'9' | b'_') {
            return false;
        }
        index += 1;
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::McpTool)]
pub struct Tool(&'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotATool;

impl std::fmt::Display for NotATool {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "a tool's name is a lowercase ASCII letter and up to {} more lowercase ASCII letters, \
             digits and '_'",
            TOOL_BYTES_MAX - 1
        )
    }
}

impl std::error::Error for NotATool {}

impl Tool {
    pub const fn new(name: &'static str) -> Result<Self, NotATool> {
        if is_valid_tool(name) { Ok(Self(name)) } else { Err(NotATool) }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        self.0
    }
}

crate::types::sql::enum_to_sql!(Tool as crate::schema::sql_types::McpTool, |tool| tool.0);

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::McpTool)]
pub struct ToolName(String);

impl ToolName {
    pub fn parse(name: &str) -> Result<Self, NotATool> {
        if is_valid_tool(name) { Ok(Self(name.to_owned())) } else { Err(NotATool) }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<Tool> for ToolName {
    fn from(tool: Tool) -> Self {
        Self(tool.0.to_owned())
    }
}

impl TryFrom<String> for ToolName {
    type Error = NotATool;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        if is_valid_tool(&name) { Ok(Self(name)) } else { Err(NotATool) }
    }
}

impl std::fmt::Display for ToolName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

crate::types::sql::delegate_to_sql!(
    ToolName as crate::schema::sql_types::McpTool => Text,
    |value| value.0.as_str(),
);

crate::types::sql::delegate_from_sql!(
    ToolName as crate::schema::sql_types::McpTool => Text(String),
    try_from "an mcp_tool:",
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
#[diesel(sql_type = crate::schema::sql_types::McpCallOutcome)]
pub enum Outcome {
    Answered,
    InvalidArguments,
    Refused,
    Forbidden,
    Failed,
}

impl Outcome {
    pub const ALL: [Self; 5] =
        [Self::Answered, Self::InvalidArguments, Self::Refused, Self::Forbidden, Self::Failed];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Answered => "answered",
            Self::InvalidArguments => "invalid_arguments",
            Self::Refused => "refused",
            Self::Forbidden => "forbidden",
            Self::Failed => "failed",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|outcome| outcome.label() == text)
    }
}

crate::types::sql::enum_to_sql!(Outcome as crate::schema::sql_types::McpCallOutcome, |outcome| {
    outcome.label()
},);

crate::types::sql::enum_from_sql!(
    Outcome as crate::schema::sql_types::McpCallOutcome,
    [
        Outcome::Answered,
        Outcome::InvalidArguments,
        Outcome::Refused,
        Outcome::Forbidden,
        Outcome::Failed,
    ],
    |outcome| outcome.label(),
    "an mcp_call_outcome:",
);

pub struct NewCall<'a> {
    pub token: crate::types::McpTokenId,
    pub tool: Tool,
    pub arguments: &'a seal::Ciphertext<ArgumentsClass>,
    pub commit: Option<crate::queries::admin_logs::Commit>,
    pub trace_id: Option<crate::queries::admin_logs::TraceId>,
}

pub async fn create(
    connection: &mut crate::WriteConnection<'_>,
    call: NewCall<'_>,
) -> Result<crate::types::McpCallId, crate::Error> {
    let NewCall { token, tool, arguments, commit, trace_id } = call;
    let now = connection.now();
    diesel::insert_into(crate::schema::mcp_calls::table)
        .values((
            crate::schema::mcp_calls::mcp_token_id.eq(token),
            crate::schema::mcp_calls::tool.eq(tool),
            crate::schema::mcp_calls::arguments.eq(crate::types::SealedBytea::from(arguments)),
            crate::schema::mcp_calls::commit.eq(commit),
            crate::schema::mcp_calls::trace_id.eq(trace_id),
            crate::schema::mcp_calls::at.eq(now),
        ))
        .returning(crate::schema::mcp_calls::id)
        .get_one(connection)
        .await
}

pub async fn answer(
    connection: &mut crate::WriteConnection<'_>,
    id: crate::types::McpCallId,
    outcome: Outcome,
) -> Result<(), crate::Error> {
    diesel::insert_into(crate::schema::mcp_call_answers::table)
        .values((
            crate::schema::mcp_call_answers::mcp_call_id.eq(id),
            crate::schema::mcp_call_answers::outcome.eq(outcome),
        ))
        .execute_one(connection)
        .await
}

#[derive(Debug, Clone)]
pub struct LoggedCall {
    pub id: crate::types::McpCallId,
    pub token_public_id: crate::types::Uuidv7,
    pub token_name: crate::queries::mcp_tokens::Name,
    pub admin_public_id: crate::types::Uuidv7,
    pub tool: ToolName,
    pub arguments: crate::types::SealedBytea<ArgumentsClass>,
    pub commit: Option<crate::queries::admin_logs::Commit>,
    pub trace_id: Option<crate::queries::admin_logs::TraceId>,
    pub at: time::OffsetDateTime,
    pub outcome: Option<Outcome>,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::mcp_calls, check_for_backend(diesel::pg::Pg))]
struct CallRow {
    id: crate::types::McpCallId,
    tool: ToolName,
    arguments: crate::types::SealedBytea<ArgumentsClass>,
    commit: Option<crate::queries::admin_logs::Commit>,
    trace_id: Option<crate::queries::admin_logs::TraceId>,
    at: time::OffsetDateTime,
    #[diesel(embed)]
    answer: Option<AnswerRow>,
    #[diesel(embed)]
    token: TokenRow,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::mcp_call_answers, check_for_backend(diesel::pg::Pg))]
struct AnswerRow {
    outcome: Outcome,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::mcp_tokens, check_for_backend(diesel::pg::Pg))]
struct TokenRow {
    public_id: crate::types::Uuidv7,
    name: crate::queries::mcp_tokens::Name,
    #[diesel(select_expression = crate::schema::admin_users::public_id)]
    admin_public_id: crate::types::Uuidv7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Asc { after: Option<crate::types::McpCallId> },
    Desc { before: Option<crate::types::McpCallId> },
}

#[derive(Debug, Clone, Copy)]
pub struct ListQuery<'a> {
    pub order: Order,
    pub page_size: crate::queries::admin_logs::PageSize,
    pub token_public_id: Option<crate::types::Uuidv7>,
    pub tools: &'a [ToolName],
    pub outcomes: &'a [Outcome],
    pub time_range: crate::queries::admin_logs::TimeRange,
}

pub async fn list(
    connection: &mut crate::ReadConnection<'_>,
    list_query: ListQuery<'_>,
) -> Result<crate::Page<LoggedCall>, crate::Error> {
    let ListQuery { order, page_size, token_public_id, tools, outcomes, time_range } = list_query;
    let mut query = crate::schema::mcp_calls::table
        .left_join(crate::schema::mcp_call_answers::table)
        .inner_join(
            crate::schema::mcp_tokens::table.inner_join(
                crate::schema::admin_users::table.on(crate::schema::admin_users::id
                    .eq(crate::schema::mcp_tokens::created_by_admin_user_id)),
            ),
        )
        .select(CallRow::as_select())
        .filter(crate::queries::admin_logs::PlannedForItsValues)
        .into_boxed();
    match order {
        Order::Asc { after } => {
            query = query.order(crate::schema::mcp_calls::id.asc());
            if let Some(id) = after {
                query = query.filter(crate::schema::mcp_calls::id.gt(id));
            }
        },
        Order::Desc { before } => {
            query = query.order(crate::schema::mcp_calls::id.desc());
            if let Some(id) = before {
                query = query.filter(crate::schema::mcp_calls::id.lt(id));
            }
        },
    }
    if let Some(public_id) = token_public_id {
        query = query.filter(crate::schema::mcp_tokens::public_id.eq(public_id));
    }
    if !tools.is_empty() {
        query = query.filter(crate::schema::mcp_calls::tool.eq_any(tools));
    }
    if !outcomes.is_empty() {
        query = query.filter(crate::schema::mcp_call_answers::outcome.eq_any(outcomes));
    }
    assert!(time_range.from().zip(time_range.to()).is_none_or(|(from, to)| from <= to));
    if let Some(from) = time_range.from() {
        let floor = crate::queries::admin_logs::microsecond_floor(from);
        query = if from == floor {
            query.filter(crate::schema::mcp_calls::at.ge(from))
        } else {
            query.filter(crate::schema::mcp_calls::at.gt(floor))
        };
    }
    if let Some(to) = time_range.to() {
        let floor = crate::queries::admin_logs::microsecond_floor(to);
        query = query.filter(crate::schema::mcp_calls::at.le(floor));
    }
    let page: crate::Page<CallRow> = query.load_page(connection, page_size.get()).await?;
    let page = page.map(|call| LoggedCall {
        id: call.id,
        token_public_id: call.token.public_id,
        token_name: call.token.name,
        admin_public_id: call.token.admin_public_id,
        tool: call.tool,
        arguments: call.arguments,
        commit: call.commit,
        trace_id: call.trace_id,
        at: call.at,
        outcome: call.answer.map(|answer| answer.outcome),
    });
    check_list_invariants(page.rows(), page.more_after().is_some(), list_query);
    Ok(page)
}

fn check_list_invariants(rows: &[LoggedCall], more: bool, list_query: ListQuery<'_>) {
    let ListQuery { order, page_size, token_public_id, tools, outcomes, time_range } = list_query;
    let page_rows_max = usize::from(page_size.get().get());
    assert!(rows.len() <= page_rows_max);
    if more {
        assert_eq!(rows.len(), page_rows_max);
    }
    assert!(time_range.from().zip(time_range.to()).is_none_or(|(from, to)| from <= to));
    let mut previous = match order {
        Order::Asc { after } => after,
        Order::Desc { before } => before,
    };
    for row in rows {
        if let Some(id) = previous {
            match order {
                Order::Asc { .. } => assert!(*row.id > *id),
                Order::Desc { .. } => assert!(*row.id < *id),
            }
        }
        assert!(token_public_id.is_none_or(|public_id| row.token_public_id == public_id));
        assert!(tools.is_empty() || tools.contains(&row.tool));
        assert!(outcomes.is_empty() || row.outcome.is_some_and(|out| outcomes.contains(&out)));
        assert!(time_range.from().is_none_or(|from| row.at >= from));
        assert!(time_range.to().is_none_or(|to| row.at <= to));
        previous = Some(row.id);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tool_name_and_outcome_parse_valid_values_and_reject_others() {
        let parsed = crate::queries::mcp_calls::ToolName::parse("get_solvency").unwrap();
        assert_eq!(parsed.as_str(), "get_solvency");
        assert_eq!(parsed.to_string(), "get_solvency");
        let max_len = "a".repeat(crate::queries::mcp_calls::TOOL_BYTES_MAX);
        assert_eq!(crate::queries::mcp_calls::ToolName::parse(&max_len).unwrap().as_str(), max_len);
        assert_eq!(crate::queries::mcp_calls::ToolName::parse("a0_z").unwrap().as_str(), "a0_z");
        assert_eq!(
            crate::queries::mcp_calls::ToolName::from(
                crate::queries::mcp_calls::Tool::new("get_solvency").unwrap()
            ),
            parsed,
        );
        assert_eq!(
            crate::queries::mcp_calls::ToolName::try_from("get_solvency".to_owned()),
            Ok(parsed),
        );
        assert_eq!(
            crate::queries::mcp_calls::ToolName::try_from("BAD".to_owned()),
            Err(crate::queries::mcp_calls::NotATool),
        );
        assert_eq!(
            crate::queries::mcp_calls::ToolName::parse(""),
            Err(crate::queries::mcp_calls::NotATool),
        );
        assert_eq!(
            crate::queries::mcp_calls::ToolName::parse("GetSolvency"),
            Err(crate::queries::mcp_calls::NotATool),
        );
        assert_eq!(
            crate::queries::mcp_calls::ToolName::parse("a-b"),
            Err(crate::queries::mcp_calls::NotATool),
        );
        assert_eq!(
            crate::queries::mcp_calls::ToolName::parse(&"a".repeat(65)),
            Err(crate::queries::mcp_calls::NotATool),
        );
        for outcome in crate::queries::mcp_calls::Outcome::ALL {
            assert_eq!(crate::queries::mcp_calls::Outcome::parse(outcome.label()), Some(outcome));
        }
        assert_eq!(crate::queries::mcp_calls::Outcome::parse("unknown"), None);
    }

    fn invariant_row(
        id: i64,
        token_public_id: crate::types::Uuidv7,
        tool: &str,
        unix_seconds: i64,
        outcome: Option<crate::queries::mcp_calls::Outcome>,
    ) -> crate::queries::mcp_calls::LoggedCall {
        use seal::Seal as _;
        let sealed: seal::Ciphertext<crate::queries::mcp_calls::ArgumentsClass> =
            seal::testing::cipher().seal(b"{}").unwrap();
        let admin_public_id = crate::types::Uuidv7::try_from(
            uuid::Uuid::try_parse("01966666-6666-7666-8666-666666666666").unwrap(),
        )
        .unwrap();
        crate::queries::mcp_calls::LoggedCall {
            id: crate::types::McpCallId::from_positive(id).unwrap(),
            token_public_id,
            token_name: crate::queries::mcp_tokens::Name::try_from("ops".to_owned()).unwrap(),
            admin_public_id,
            tool: crate::queries::mcp_calls::ToolName::parse(tool).unwrap(),
            arguments: crate::types::SealedBytea::from(&sealed),
            commit: None,
            trace_id: None,
            at: time::OffsetDateTime::from_unix_timestamp(unix_seconds).unwrap(),
            outcome,
        }
    }

    fn base_list_query(
        order: crate::queries::mcp_calls::Order,
        page_size: u32,
    ) -> crate::queries::mcp_calls::ListQuery<'static> {
        crate::queries::mcp_calls::ListQuery {
            order,
            page_size: crate::queries::admin_logs::PageSize::new(page_size).unwrap(),
            token_public_id: None,
            tools: &[],
            outcomes: &[],
            time_range: crate::queries::admin_logs::TimeRange::default(),
        }
    }

    fn token_uuid(text: &str) -> crate::types::Uuidv7 {
        crate::types::Uuidv7::try_from(uuid::Uuid::try_parse(text).unwrap()).unwrap()
    }

    #[test]
    fn check_list_invariants_accepts_valid_asc_and_desc_pages() {
        let token = token_uuid("01955555-5555-7555-8555-555555555555");
        let tools = [crate::queries::mcp_calls::ToolName::parse("get_solvency").unwrap()];
        let outcomes = [crate::queries::mcp_calls::Outcome::Answered];
        let asc_rows = [
            invariant_row(
                2,
                token,
                "get_solvency",
                1_700_000_010,
                Some(crate::queries::mcp_calls::Outcome::Answered),
            ),
            invariant_row(
                3,
                token,
                "get_solvency",
                1_700_000_020,
                Some(crate::queries::mcp_calls::Outcome::Answered),
            ),
        ];
        let mut asc_query = base_list_query(
            crate::queries::mcp_calls::Order::Asc {
                after: Some(crate::types::McpCallId::from_positive(1).unwrap()),
            },
            2,
        );
        asc_query.token_public_id = Some(token);
        asc_query.tools = &tools;
        asc_query.outcomes = &outcomes;
        asc_query.time_range = crate::queries::admin_logs::TimeRange::new(
            Some(time::OffsetDateTime::from_unix_timestamp(1_700_000_010).unwrap()),
            Some(time::OffsetDateTime::from_unix_timestamp(1_700_000_020).unwrap()),
        )
        .unwrap();
        crate::queries::mcp_calls::check_list_invariants(&asc_rows, true, asc_query);

        let desc_rows = [
            invariant_row(3, token, "get_controls", 1_700_000_020, None),
            invariant_row(2, token, "get_controls", 1_700_000_010, None),
        ];
        let desc_query = base_list_query(
            crate::queries::mcp_calls::Order::Desc {
                before: Some(crate::types::McpCallId::from_positive(4).unwrap()),
            },
            2,
        );
        crate::queries::mcp_calls::check_list_invariants(&desc_rows, false, desc_query);
    }

    #[test]
    #[should_panic(expected = "rows.len() <= page_rows_max")]
    fn check_list_invariants_rejects_rows_exceeding_page_size() {
        let token = token_uuid("01955555-5555-7555-8555-555555555555");
        let rows = [
            invariant_row(1, token, "get_solvency", 1_700_000_010, None),
            invariant_row(2, token, "get_solvency", 1_700_000_020, None),
        ];
        let query = base_list_query(crate::queries::mcp_calls::Order::Asc { after: None }, 1);
        crate::queries::mcp_calls::check_list_invariants(&rows, false, query);
    }

    #[test]
    #[should_panic(expected = "assertion `left == right` failed")]
    fn check_list_invariants_rejects_more_after_on_short_page() {
        let token = token_uuid("01955555-5555-7555-8555-555555555555");
        let rows = [invariant_row(1, token, "get_solvency", 1_700_000_010, None)];
        let query = base_list_query(crate::queries::mcp_calls::Order::Asc { after: None }, 2);
        crate::queries::mcp_calls::check_list_invariants(&rows, true, query);
    }

    #[test]
    #[should_panic(expected = "*row.id > *id")]
    fn check_list_invariants_rejects_non_ascending_ids() {
        let token = token_uuid("01955555-5555-7555-8555-555555555555");
        let rows = [
            invariant_row(2, token, "get_solvency", 1_700_000_010, None),
            invariant_row(2, token, "get_solvency", 1_700_000_020, None),
        ];
        let query = base_list_query(crate::queries::mcp_calls::Order::Asc { after: None }, 2);
        crate::queries::mcp_calls::check_list_invariants(&rows, false, query);
    }

    #[test]
    #[should_panic(expected = "*row.id < *id")]
    fn check_list_invariants_rejects_non_descending_ids() {
        let token = token_uuid("01955555-5555-7555-8555-555555555555");
        let rows = [
            invariant_row(2, token, "get_solvency", 1_700_000_010, None),
            invariant_row(3, token, "get_solvency", 1_700_000_020, None),
        ];
        let query = base_list_query(crate::queries::mcp_calls::Order::Desc { before: None }, 2);
        crate::queries::mcp_calls::check_list_invariants(&rows, false, query);
    }

    #[test]
    #[should_panic(expected = "row.token_public_id == public_id")]
    fn check_list_invariants_rejects_unmatched_token() {
        let token = token_uuid("01955555-5555-7555-8555-555555555555");
        let other = token_uuid("01955555-5555-7555-8555-555555555556");
        let rows = [invariant_row(1, token, "get_solvency", 1_700_000_010, None)];
        let mut query = base_list_query(crate::queries::mcp_calls::Order::Asc { after: None }, 1);
        query.token_public_id = Some(other);
        crate::queries::mcp_calls::check_list_invariants(&rows, false, query);
    }

    #[test]
    #[should_panic(expected = "tools.contains(&row.tool)")]
    fn check_list_invariants_rejects_unmatched_tool() {
        let token = token_uuid("01955555-5555-7555-8555-555555555555");
        let allowed = [crate::queries::mcp_calls::ToolName::parse("get_controls").unwrap()];
        let rows = [invariant_row(1, token, "get_solvency", 1_700_000_010, None)];
        let mut query = base_list_query(crate::queries::mcp_calls::Order::Asc { after: None }, 1);
        query.tools = &allowed;
        crate::queries::mcp_calls::check_list_invariants(&rows, false, query);
    }

    #[test]
    #[should_panic(expected = "outcomes.contains(&out)")]
    fn check_list_invariants_rejects_unmatched_or_missing_outcome() {
        let token = token_uuid("01955555-5555-7555-8555-555555555555");
        let allowed = [crate::queries::mcp_calls::Outcome::Forbidden];
        let rows = [invariant_row(1, token, "get_solvency", 1_700_000_010, None)];
        let mut query = base_list_query(crate::queries::mcp_calls::Order::Asc { after: None }, 1);
        query.outcomes = &allowed;
        crate::queries::mcp_calls::check_list_invariants(&rows, false, query);
    }

    #[test]
    #[should_panic(expected = "row.at >= from")]
    fn check_list_invariants_rejects_timestamp_before_from() {
        let token = token_uuid("01955555-5555-7555-8555-555555555555");
        let rows = [invariant_row(1, token, "get_solvency", 1_700_000_009, None)];
        let mut query = base_list_query(crate::queries::mcp_calls::Order::Asc { after: None }, 1);
        query.time_range = crate::queries::admin_logs::TimeRange::new(
            Some(time::OffsetDateTime::from_unix_timestamp(1_700_000_010).unwrap()),
            None,
        )
        .unwrap();
        crate::queries::mcp_calls::check_list_invariants(&rows, false, query);
    }

    #[test]
    #[should_panic(expected = "row.at <= to")]
    fn check_list_invariants_rejects_timestamp_after_to() {
        let token = token_uuid("01955555-5555-7555-8555-555555555555");
        let rows = [invariant_row(1, token, "get_solvency", 1_700_000_021, None)];
        let mut query = base_list_query(crate::queries::mcp_calls::Order::Asc { after: None }, 1);
        query.time_range = crate::queries::admin_logs::TimeRange::new(
            None,
            Some(time::OffsetDateTime::from_unix_timestamp(1_700_000_020).unwrap()),
        )
        .unwrap();
        crate::queries::mcp_calls::check_list_invariants(&rows, false, query);
    }
}
