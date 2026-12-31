#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Accepted,
    BadRequest,
    NotFound,
    Internal,
}

impl Status {
    #[must_use]
    pub const fn code(self) -> u16 {
        match self {
            Self::Ok => 200,
            Self::Accepted => 202,
            Self::BadRequest => 400,
            Self::NotFound => 404,
            Self::Internal => 500,
        }
    }
}

const PARSE_ERROR: i32 = -32700;

const INVALID_REQUEST: i32 = -32600;

const METHOD_NOT_FOUND: i32 = -32601;

const INVALID_PARAMETERS: i32 = -32602;

const INTERNAL_ERROR: i32 = -32603;

const HEADER_MISMATCH: i32 = -32020;

const UNSUPPORTED_REVISION: i32 = -32022;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: Status,
    pub body: Option<String>,
    pub error: Option<i32>,
}

impl Reply {
    fn result(id: &crate::id::Id, result: serde_json::Value) -> Self {
        let body = crate::json::object([
            ("jsonrpc", serde_json::Value::from("2.0")),
            ("id", id.write()),
            ("result", result),
        ]);
        Self { status: Status::Ok, body: Some(body.to_string()), error: None }
    }

    fn error(
        id: Option<&crate::id::Id>,
        status: Status,
        code: i32,
        message: &str,
        data: Option<serde_json::Value>,
    ) -> Self {
        let mut error = serde_json::Map::new();
        error.extend([
            ("code".to_owned(), serde_json::Value::from(code)),
            ("message".to_owned(), serde_json::Value::from(message)),
        ]);
        error.extend(data.map(|data| ("data".to_owned(), data)));
        let mut body = serde_json::Map::new();
        body.extend([
            ("jsonrpc".to_owned(), serde_json::Value::from("2.0")),
            ("error".to_owned(), serde_json::Value::Object(error)),
        ]);
        body.extend(id.map(|id| ("id".to_owned(), id.write())));
        let body = serde_json::Value::Object(body).to_string();
        Self { status, body: Some(body), error: Some(code) }
    }
}

const fn refused_status(revision: crate::era::Revision, modern: Status) -> Status {
    match revision {
        crate::era::Revision::Modern(_) => modern,
        crate::era::Revision::Legacy(_) => Status::Ok,
    }
}

impl crate::message::Refusal {
    #[must_use]
    pub fn reply(&self) -> Reply {
        let id = self.id.as_ref();
        match &self.refused {
            crate::message::Refused::NotJson => {
                let message = "Parse error: the body is one JSON value, each member named once";
                Reply::error(id, Status::BadRequest, PARSE_ERROR, message, None)
            },
            crate::message::Refused::NotARequest => {
                let message = "Invalid Request: the body is one JSON-RPC 2.0 request or \
                               notification, its id a string or an integer";
                Reply::error(id, Status::BadRequest, INVALID_REQUEST, message, None)
            },
            crate::message::Refused::HeaderMismatch(header) => {
                let header = header.name();
                let message =
                    format!("Header mismatch: {header} is given once and agrees with the body");
                Reply::error(id, Status::BadRequest, HEADER_MISMATCH, &message, None)
            },
            crate::message::Refused::UnsupportedRevision { requested } => {
                let data = crate::json::object([
                    ("supported", crate::era::Revision::supported()),
                    ("requested", serde_json::Value::from(requested.as_str())),
                ]);
                let message = "Unsupported protocol version";
                let status = Status::BadRequest;
                Reply::error(id, status, UNSUPPORTED_REVISION, message, Some(data))
            },
            crate::message::Refused::UnknownMethod { revision } => {
                let status = refused_status(*revision, Status::NotFound);
                Reply::error(id, status, METHOD_NOT_FOUND, "Method not found", None)
            },
            crate::message::Refused::InvalidParameters { revision, what } => {
                let status = refused_status(*revision, Status::BadRequest);
                let message = format!("Invalid params: {what}");
                Reply::error(id, status, INVALID_PARAMETERS, &message, None)
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Server {
    pub name: &'static str,
    pub version: &'static str,
    pub instructions: &'static str,
    pub tools_fresh_for: std::time::Duration,
}

impl Server {
    fn info(&self) -> serde_json::Value {
        crate::json::object([
            ("name", serde_json::Value::from(self.name)),
            ("version", serde_json::Value::from(self.version)),
        ])
    }

    fn meta(&self) -> serde_json::Value {
        crate::json::object([("io.modelcontextprotocol/serverInfo", self.info())])
    }

    fn fresh_for_milliseconds(&self) -> serde_json::Value {
        let milliseconds = u64::try_from(self.tools_fresh_for.as_millis())
            .unwrap_or_else(|_| unreachable!("the tools are fresh for less than eons"));
        serde_json::Value::from(milliseconds)
    }
}

fn capabilities() -> serde_json::Value {
    crate::json::object([("tools", crate::json::object([]))])
}

#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub input: serde_json::Value,
    pub output: serde_json::Value,
    pub reads_only: bool,
}

impl Listed {
    fn write(self) -> serde_json::Value {
        let Self { name, title, description, input, output, reads_only } = self;
        let annotations = crate::json::object([
            ("readOnlyHint", serde_json::Value::from(reads_only)),
            ("destructiveHint", serde_json::Value::from(!reads_only)),
            ("idempotentHint", serde_json::Value::from(reads_only)),
            ("openWorldHint", serde_json::Value::from(false)),
        ]);
        crate::json::object([
            ("name", serde_json::Value::from(name)),
            ("title", serde_json::Value::from(title)),
            ("description", serde_json::Value::from(description)),
            ("inputSchema", input),
            ("outputSchema", output),
            ("annotations", annotations),
        ])
    }
}

fn tools(listed: Vec<Listed>) -> serde_json::Value {
    listed.into_iter().map(Listed::write).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolAnswer {
    Answered(serde_json::Value),
    Erred(String),
}

impl ToolAnswer {
    fn members(self) -> serde_json::Map<String, serde_json::Value> {
        let (text, structured, erred) = match self {
            Self::Answered(answer) => (answer.to_string(), Some(answer), false),
            Self::Erred(message) => (message, None, true),
        };
        let content = crate::json::object([
            ("type", serde_json::Value::from("text")),
            ("text", serde_json::Value::from(text)),
        ]);
        let mut members = serde_json::Map::new();
        members.extend([
            ("content".to_owned(), serde_json::Value::Array(vec![content])),
            ("isError".to_owned(), serde_json::Value::from(erred)),
        ]);
        members.extend(structured.map(|answer| ("structuredContent".to_owned(), answer)));
        members
    }
}

fn unknown_tool(id: &crate::id::Id, status: Status, name: &crate::message::ToolName) -> Reply {
    let message =
        format!("Unknown tool '{}': call tools/list to see available tools", name.bounded());
    Reply::error(Some(id), status, INVALID_PARAMETERS, &message, None)
}

impl crate::era::Asked<crate::era::Modern> {
    #[must_use]
    pub fn discovered(&self, server: &Server) -> Reply {
        let result = crate::json::object([
            ("resultType", serde_json::Value::from("complete")),
            ("supportedVersions", crate::era::Revision::supported()),
            ("capabilities", capabilities()),
            ("instructions", serde_json::Value::from(server.instructions)),
            ("ttlMs", server.fresh_for_milliseconds()),
            ("cacheScope", serde_json::Value::from("private")),
            ("_meta", server.meta()),
        ]);
        Reply::result(&self.id, result)
    }

    #[must_use]
    pub fn listed(&self, server: &Server, listed: Vec<Listed>) -> Reply {
        let result = crate::json::object([
            ("resultType", serde_json::Value::from("complete")),
            ("tools", tools(listed)),
            ("ttlMs", server.fresh_for_milliseconds()),
            ("cacheScope", serde_json::Value::from("private")),
            ("_meta", server.meta()),
        ]);
        Reply::result(&self.id, result)
    }

    #[must_use]
    pub fn called(&self, server: &Server, answer: ToolAnswer) -> Reply {
        let mut result = answer.members();
        result.extend([
            ("resultType".to_owned(), serde_json::Value::from("complete")),
            ("_meta".to_owned(), server.meta()),
        ]);
        Reply::result(&self.id, serde_json::Value::Object(result))
    }
}

impl crate::message::Initialize {
    #[must_use]
    pub fn initialized(&self, server: &Server) -> Reply {
        let result = crate::json::object([
            ("protocolVersion", serde_json::Value::from(self.revision().name())),
            ("capabilities", capabilities()),
            ("serverInfo", server.info()),
            ("instructions", serde_json::Value::from(server.instructions)),
        ]);
        Reply::result(&self.id, result)
    }
}

impl crate::era::Asked<crate::era::Legacy> {
    #[must_use]
    pub fn ponged(&self) -> Reply {
        Reply::result(&self.id, crate::json::object([]))
    }

    #[must_use]
    pub fn listed(&self, listed: Vec<Listed>) -> Reply {
        Reply::result(&self.id, crate::json::object([("tools", tools(listed))]))
    }

    #[must_use]
    pub fn called(&self, answer: ToolAnswer) -> Reply {
        Reply::result(&self.id, serde_json::Value::Object(answer.members()))
    }
}

impl crate::era::Asking {
    pub(crate) const fn id(&self) -> &crate::id::Id {
        match self {
            Self::Modern(asked) => &asked.id,
            Self::Legacy(asked) => &asked.id,
        }
    }

    #[must_use]
    pub fn listed(&self, server: &Server, listed: Vec<Listed>) -> Reply {
        match self {
            Self::Modern(asked) => asked.listed(server, listed),
            Self::Legacy(asked) => asked.listed(listed),
        }
    }

    #[must_use]
    pub fn called(&self, server: &Server, answer: ToolAnswer) -> Reply {
        match self {
            Self::Modern(asked) => asked.called(server, answer),
            Self::Legacy(asked) => asked.called(answer),
        }
    }

    #[must_use]
    pub fn unknown_tool(&self, name: &crate::message::ToolName) -> Reply {
        unknown_tool(self.id(), refused_status(self.revision(), Status::BadRequest), name)
    }

    #[must_use]
    pub fn failed(&self, message: &str) -> Reply {
        Reply::error(Some(self.id()), Status::Internal, INTERNAL_ERROR, message, None)
    }
}

impl crate::message::Notification {
    #[must_use]
    pub const fn accepted(self) -> Reply {
        Reply { status: Status::Accepted, body: None, error: None }
    }
}
