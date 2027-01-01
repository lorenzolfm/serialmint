use base64::Engine as _;

const VERSION_META: &str = "io.modelcontextprotocol/protocolVersion";

const CAPABILITIES_META: &str = "io.modelcontextprotocol/clientCapabilities";

pub(crate) const BASE64_OPENS: &str = "=?base64?";

pub(crate) const BASE64_CLOSES: &str = "?=";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Header<'a> {
    Absent,
    Once(&'a [u8]),
    Repeated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Headers<'a> {
    pub protocol_version: Header<'a>,
    pub method: Header<'a>,
    pub name: Header<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandardHeader {
    ProtocolVersion,
    Method,
    Name,
}

impl StandardHeader {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ProtocolVersion => "MCP-Protocol-Version",
            Self::Method => "Mcp-Method",
            Self::Name => "Mcp-Name",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Discover,
    Initialize,
    Ping,
    ListTools,
    CallTool,
    Initialized,
    Cancelled,
    Other,
}

impl Method {
    const NAMED: [Self; 7] = [
        Self::Discover,
        Self::Initialize,
        Self::Ping,
        Self::ListTools,
        Self::CallTool,
        Self::Initialized,
        Self::Cancelled,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Discover => "server/discover",
            Self::Initialize => "initialize",
            Self::Ping => "ping",
            Self::ListTools => "tools/list",
            Self::CallTool => "tools/call",
            Self::Initialized => "notifications/initialized",
            Self::Cancelled => "notifications/cancelled",
            Self::Other => "_OTHER",
        }
    }

    fn named(name: &str) -> Self {
        Self::NAMED.into_iter().find(|method| method.name() == name).unwrap_or(Self::Other)
    }

    const fn notified(self) -> Option<Notified> {
        match self {
            Self::Discover | Self::Initialize | Self::Ping | Self::ListTools | Self::CallTool => {
                None
            },
            Self::Initialized => Some(Notified::Initialized),
            Self::Cancelled => Some(Notified::Cancelled),
            Self::Other => Some(Notified::Other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notified {
    Initialized,
    Cancelled,
    Other,
}

impl Notified {
    const fn method(self) -> Method {
        match self {
            Self::Initialized => Method::Initialized,
            Self::Cancelled => Method::Cancelled,
            Self::Other => Method::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    NotJson,
    NotARequest,
    HeaderMismatch(StandardHeader),
    UnsupportedRevision { requested: String },
    UnknownMethod { revision: crate::era::Revision },
    InvalidParameters { revision: crate::era::Revision, what: &'static str },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub(crate) id: Option<crate::id::Id>,
    method: Method,
    pub(crate) refused: Refused,
}

impl Refusal {
    #[must_use]
    pub const fn method(&self) -> Method {
        self.method
    }

    #[must_use]
    pub const fn refused(&self) -> &Refused {
        &self.refused
    }

    #[must_use]
    pub const fn revision(&self) -> Option<crate::era::Revision> {
        match self.refused {
            Refused::UnknownMethod { revision } | Refused::InvalidParameters { revision, .. } => {
                Some(revision)
            },
            Refused::NotJson
            | Refused::NotARequest
            | Refused::HeaderMismatch(_)
            | Refused::UnsupportedRevision { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Initialize {
    pub(crate) id: crate::id::Id,
    pub(crate) era: crate::era::Legacy,
}

impl Initialize {
    #[cfg(feature = "testing")]
    #[must_use]
    pub const fn new(id: crate::id::Id, era: crate::era::Legacy) -> Self {
        Self { id, era }
    }

    #[must_use]
    pub const fn revision(&self) -> crate::era::Revision {
        crate::era::Revision::Legacy(self.era)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notification {
    notified: Notified,
    revision: crate::era::Revision,
}

impl Notification {
    fn read(method: Method, revision: crate::era::Revision) -> Result<Self, Refused> {
        let notified = method.notified().ok_or(Refused::NotARequest)?;
        Ok(Self { notified, revision })
    }

    #[must_use]
    pub const fn revision(self) -> crate::era::Revision {
        self.revision
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolName(String);

impl ToolName {
    #[cfg(feature = "testing")]
    #[must_use]
    pub const fn new(name: String) -> Self {
        Self(name)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn bounded(&self) -> String {
        self.0
            .chars()
            .take(crate::TOOL_NAME_BYTES_MAX)
            .map(|character| {
                let plain =
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.');
                if plain { character } else { '?' }
            })
            .collect()
    }
}

#[derive(Clone, PartialEq)]
pub struct Arguments {
    members: serde_json::Map<String, serde_json::Value>,
}

impl std::fmt::Debug for Arguments {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Arguments(..)")
    }
}

impl Arguments {
    #[cfg(feature = "testing")]
    pub(crate) const fn of(members: serde_json::Map<String, serde_json::Value>) -> Self {
        Self { members }
    }

    #[must_use]
    pub fn to_json(&self) -> String {
        json_text(&self.members)
    }

    pub(crate) fn into_members(self) -> serde_json::Map<String, serde_json::Value> {
        self.members
    }
}

fn json_text(members: &serde_json::Map<String, serde_json::Value>) -> String {
    serde_json::to_string(members)
        .unwrap_or_else(|error| unreachable!("JSON that was read is written: {error}"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub asking: crate::era::Asking,
    pub name: ToolName,
    pub arguments: Arguments,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Discover(crate::era::Asked<crate::era::Modern>),
    Initialize(Initialize),
    Ping(crate::era::Asked<crate::era::Legacy>),
    ListTools(crate::era::Asking),
    CallTool(ToolCall),
    Notification(Notification),
}

impl Message {
    #[must_use]
    pub const fn method(&self) -> Method {
        match self {
            Self::Discover(_) => Method::Discover,
            Self::Initialize(_) => Method::Initialize,
            Self::Ping(_) => Method::Ping,
            Self::ListTools(_) => Method::ListTools,
            Self::CallTool(_) => Method::CallTool,
            Self::Notification(notification) => notification.notified.method(),
        }
    }

    #[must_use]
    pub fn revision(&self) -> crate::era::Revision {
        match self {
            Self::Discover(asked) => asked.revision(),
            Self::Initialize(initialize) => initialize.revision(),
            Self::Ping(asked) => asked.revision(),
            Self::ListTools(asking) => asking.revision(),
            Self::CallTool(call) => call.asking.revision(),
            Self::Notification(notification) => notification.revision(),
        }
    }
}

struct Envelope {
    id: Option<crate::id::Id>,
    method: String,
    params: Params,
}

enum Params {
    Absent,
    Object(serde_json::Map<String, serde_json::Value>),
}

impl Params {
    fn get(&self, name: &str) -> Option<&serde_json::Value> {
        match self {
            Self::Absent => None,
            Self::Object(members) => members.get(name),
        }
    }

    fn take(&mut self, name: &str) -> Option<serde_json::Value> {
        match self {
            Self::Absent => None,
            Self::Object(members) => members.remove(name),
        }
    }
}

pub fn parse(headers: &Headers<'_>, body: &[u8]) -> Result<Message, Refusal> {
    let Some(value) = crate::json::read(body) else {
        return Err(Refusal { id: None, method: Method::Other, refused: Refused::NotJson });
    };
    let envelope = envelope(value)?;
    let method = Method::named(&envelope.method);
    let id = envelope.id.clone();
    message(headers, envelope, method).map_err(|refused| Refusal { id, method, refused })
}

fn envelope(value: serde_json::Value) -> Result<Envelope, Refusal> {
    let not_a_request = |id| Refusal { id, method: Method::Other, refused: Refused::NotARequest };
    let serde_json::Value::Object(mut members) = value else {
        return Err(not_a_request(None));
    };
    let id = match members.remove("id") {
        None => None,
        Some(id) => Some(crate::id::Id::read(&id).ok_or_else(|| not_a_request(None))?),
    };
    if members.get("jsonrpc").and_then(serde_json::Value::as_str) != Some("2.0") {
        return Err(not_a_request(id));
    }
    let Some(serde_json::Value::String(method)) = members.remove("method") else {
        return Err(not_a_request(id));
    };
    let params = match members.remove("params") {
        None => Params::Absent,
        Some(serde_json::Value::Object(params)) => Params::Object(params),
        Some(_) => return Err(not_a_request(id)),
    };
    Ok(Envelope { id, method, params })
}

fn message(headers: &Headers<'_>, envelope: Envelope, method: Method) -> Result<Message, Refused> {
    let Envelope { id, method: method_text, params } = envelope;
    if method == Method::Initialize && !names_modern(headers.protocol_version) {
        let Some(id) = id else {
            return Err(Refused::NotARequest);
        };
        return initialize(id, &params).map(Message::Initialize);
    }
    match revision(headers.protocol_version, &params)? {
        crate::era::Revision::Modern(era) => modern(headers, id, method, &method_text, params, era),
        crate::era::Revision::Legacy(era) => legacy(id, method, params, era),
    }
}

fn names_modern(protocol_version: Header<'_>) -> bool {
    match protocol_version {
        Header::Absent | Header::Repeated => false,
        Header::Once(value) => crate::era::Revision::ALL.into_iter().any(|revision| {
            matches!(revision, crate::era::Revision::Modern(_))
                && revision.name().as_bytes() == value
        }),
    }
}

fn initialize(id: crate::id::Id, params: &Params) -> Result<Initialize, Refused> {
    let invalid = |what| Refused::InvalidParameters {
        revision: crate::era::Revision::Legacy(crate::era::Legacy::LATEST),
        what,
    };
    let Some(requested) = params.get("protocolVersion").and_then(serde_json::Value::as_str) else {
        return Err(invalid("initialize names a protocolVersion"));
    };
    if !matches!(params.get("capabilities"), Some(serde_json::Value::Object(_))) {
        return Err(invalid("initialize holds the client's capabilities"));
    }
    if !matches!(params.get("clientInfo"), Some(serde_json::Value::Object(_))) {
        return Err(invalid("initialize holds the client's clientInfo"));
    }
    let era = match crate::era::Revision::named(requested) {
        Some(crate::era::Revision::Legacy(era)) => era,
        Some(crate::era::Revision::Modern(_)) | None => crate::era::Legacy::LATEST,
    };
    Ok(Initialize { id, era })
}

fn revision(
    protocol_version: Header<'_>,
    params: &Params,
) -> Result<crate::era::Revision, Refused> {
    let mismatch = Refused::HeaderMismatch(StandardHeader::ProtocolVersion);
    let Header::Once(value) = protocol_version else {
        return Err(mismatch);
    };
    let Ok(value) = std::str::from_utf8(value) else {
        return Err(mismatch);
    };
    let meta = params.get("_meta").and_then(|meta| meta.get(VERSION_META));
    if let Some(serde_json::Value::String(in_body)) = meta
        && in_body != value
    {
        return Err(mismatch);
    }
    crate::era::Revision::named(value).ok_or_else(|| Refused::UnsupportedRevision {
        requested: value
            .chars()
            .filter(char::is_ascii_graphic)
            .take(crate::REVISION_BYTES_MAX)
            .collect(),
    })
}

fn agrees(header: Header<'_>, in_body: &str) -> bool {
    matches!(header, Header::Once(value) if value == in_body.as_bytes())
}

fn name_agrees(header: Header<'_>, in_body: &str) -> bool {
    let Header::Once(value) = header else {
        return false;
    };
    let Ok(value) = std::str::from_utf8(value) else {
        return false;
    };
    let encoded =
        value.strip_prefix(BASE64_OPENS).and_then(|encoded| encoded.strip_suffix(BASE64_CLOSES));
    encoded.map_or_else(
        || value == in_body,
        |encoded| {
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .is_ok_and(|decoded| decoded == in_body.as_bytes())
        },
    )
}

fn modern(
    headers: &Headers<'_>,
    id: Option<crate::id::Id>,
    method: Method,
    method_text: &str,
    params: Params,
    era: crate::era::Modern,
) -> Result<Message, Refused> {
    let revision = crate::era::Revision::Modern(era);
    let Some(id) = id else {
        let optional = headers.method == Header::Absent;
        if !optional && !agrees(headers.method, method_text) {
            return Err(Refused::HeaderMismatch(StandardHeader::Method));
        }
        return Notification::read(method, revision).map(Message::Notification);
    };
    if !agrees(headers.method, method_text) {
        return Err(Refused::HeaderMismatch(StandardHeader::Method));
    }
    let invalid = |what| Refused::InvalidParameters { revision, what };
    match method {
        Method::Discover | Method::ListTools | Method::CallTool => {},
        Method::Initialize
        | Method::Ping
        | Method::Initialized
        | Method::Cancelled
        | Method::Other => return Err(Refused::UnknownMethod { revision }),
    }
    let called = if method == Method::CallTool {
        let name = tool_name(&params, revision)?;
        if !name_agrees(headers.name, name.as_str()) {
            return Err(Refused::HeaderMismatch(StandardHeader::Name));
        }
        Some(name)
    } else {
        None
    };
    let meta = params.get("_meta");
    if !matches!(meta.and_then(|meta| meta.get(VERSION_META)), Some(serde_json::Value::String(_))) {
        return Err(invalid("_meta names the request's io.modelcontextprotocol/protocolVersion"));
    }
    let capabilities = meta.and_then(|meta| meta.get(CAPABILITIES_META));
    if !matches!(capabilities, Some(serde_json::Value::Object(_))) {
        return Err(invalid("_meta holds the client's io.modelcontextprotocol/clientCapabilities"));
    }
    let asked = crate::era::Asked { id, era };
    match called {
        Some(name) => {
            let arguments = tool_arguments(params, revision)?;
            let asking = crate::era::Asking::Modern(asked);
            Ok(Message::CallTool(ToolCall { asking, name, arguments }))
        },
        None if method == Method::Discover => Ok(Message::Discover(asked)),
        None => {
            no_cursor(&params, revision)?;
            Ok(Message::ListTools(crate::era::Asking::Modern(asked)))
        },
    }
}

fn legacy(
    id: Option<crate::id::Id>,
    method: Method,
    params: Params,
    era: crate::era::Legacy,
) -> Result<Message, Refused> {
    let revision = crate::era::Revision::Legacy(era);
    let Some(id) = id else {
        return Notification::read(method, revision).map(Message::Notification);
    };
    let asked = crate::era::Asked { id, era };
    match method {
        Method::Ping => Ok(Message::Ping(asked)),
        Method::ListTools => {
            no_cursor(&params, revision)?;
            Ok(Message::ListTools(crate::era::Asking::Legacy(asked)))
        },
        Method::CallTool => {
            let name = tool_name(&params, revision)?;
            let arguments = tool_arguments(params, revision)?;
            let asking = crate::era::Asking::Legacy(asked);
            Ok(Message::CallTool(ToolCall { asking, name, arguments }))
        },
        Method::Discover
        | Method::Initialize
        | Method::Initialized
        | Method::Cancelled
        | Method::Other => Err(Refused::UnknownMethod { revision }),
    }
}

fn no_cursor(params: &Params, revision: crate::era::Revision) -> Result<(), Refused> {
    match params.get("cursor") {
        None => Ok(()),
        Some(_) => Err(Refused::InvalidParameters {
            revision,
            what: "the tools fit one page, so no cursor was given out",
        }),
    }
}

fn tool_name(params: &Params, revision: crate::era::Revision) -> Result<ToolName, Refused> {
    match params.get("name") {
        Some(serde_json::Value::String(name)) => Ok(ToolName(name.clone())),
        Some(_) | None => {
            Err(Refused::InvalidParameters { revision, what: "a call names its tool" })
        },
    }
}

fn tool_arguments(
    mut params: Params,
    revision: crate::era::Revision,
) -> Result<Arguments, Refused> {
    let members = match params.take("arguments") {
        None => serde_json::Map::new(),
        Some(serde_json::Value::Object(members)) => members,
        Some(_) => {
            let what = "a call's arguments are an object";
            return Err(Refused::InvalidParameters { revision, what });
        },
    };
    if json_text(&members).len() > crate::ARGUMENTS_BYTES_MAX {
        let what = "a call's arguments are too many bytes";
        return Err(Refused::InvalidParameters { revision, what });
    }
    Ok(Arguments { members })
}
