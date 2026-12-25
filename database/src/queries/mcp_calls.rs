use crate::Run as _;
use diesel::expression_methods::ExpressionMethods as _;

pub type ArgumentsClass = crate::queries::admin_logs::BodyClass;

pub const TOOL_BYTES_MAX: usize = 64;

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
        let [first, rest @ ..] = name.as_bytes() else {
            return Err(NotATool);
        };
        if !first.is_ascii_lowercase() || rest.len() > TOOL_BYTES_MAX - 1 {
            return Err(NotATool);
        }
        let mut index = 0;
        while index < rest.len() {
            if !matches!(rest[index], b'a'..=b'z' | b'0'..=b'9' | b'_') {
                return Err(NotATool);
            }
            index += 1;
        }
        Ok(Self(name))
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        self.0
    }
}

crate::types::sql::enum_to_sql!(Tool as crate::schema::sql_types::McpTool, |tool| tool.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::McpCallOutcome)]
pub enum Outcome {
    Answered,
    InvalidArguments,
    Refused,
    Forbidden,
    Failed,
}

impl Outcome {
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
}

crate::types::sql::enum_to_sql!(Outcome as crate::schema::sql_types::McpCallOutcome, |outcome| {
    outcome.label()
},);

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
