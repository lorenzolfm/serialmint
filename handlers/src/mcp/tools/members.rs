pub(crate) const PUBLIC_ID_PATTERN: &str =
    "^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublicId(pub(crate) database::types::Uuidv7);

impl mcp::schema::Member for PublicId {
    fn schema() -> serde_json::Value {
        serde_json::json!({ "type": "string", "pattern": PUBLIC_ID_PATTERN })
    }

    fn write(self) -> serde_json::Value {
        serde_json::Value::from(self.0.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowId(database::types::PositiveBigint);

impl RowId {
    pub(crate) const fn new(id: database::types::PositiveBigint) -> Self {
        Self(id)
    }

    pub(crate) fn of(id: i64) -> Option<Self> {
        database::types::PositiveBigint::try_from(id).ok().map(Self)
    }

    pub(crate) const fn get(self) -> database::types::PositiveBigint {
        self.0
    }

    fn schema() -> serde_json::Value {
        serde_json::json!({ "type": "string", "pattern": "^[1-9][0-9]{0,17}$" })
    }

    fn parse(text: &str) -> Option<Self> {
        let id: i64 = text.parse().ok()?;
        let id = Self::of(id)?;
        (text.len() <= 18 && id.0.to_string() == text).then_some(id)
    }
}

impl mcp::schema::Argument for RowId {
    fn schema() -> serde_json::Value {
        Self::schema()
    }

    fn read(value: &serde_json::Value) -> Result<Self, mcp::schema::Invalid> {
        value.as_str().and_then(Self::parse).ok_or_else(|| {
            mcp::schema::Invalid::new("is not an id, in 1 to 18 decimal digits without a leading 0")
        })
    }
}

impl mcp::schema::Member for RowId {
    fn schema() -> serde_json::Value {
        Self::schema()
    }

    fn write(self) -> serde_json::Value {
        serde_json::Value::from(self.0.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeltCursor(pub(crate) database::queries::melt_quotes::PendingMeltCursor);

impl MeltCursor {
    fn schema() -> serde_json::Value {
        serde_json::json!({ "type": "string", "pattern": "^[0-9]{1,16}:[1-9][0-9]{0,17}$" })
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (microseconds, id) = text.split_once(':')?;
        let digits = microseconds.bytes().all(|byte| byte.is_ascii_digit());
        if !digits || !(1..=16).contains(&microseconds.len()) {
            return None;
        }
        let microseconds: i64 = microseconds.parse().ok()?;
        let id = RowId::parse(id)?.get();
        let pending_at =
            time::OffsetDateTime::UNIX_EPOCH + time::Duration::microseconds(microseconds);
        Some(Self(database::queries::melt_quotes::PendingMeltCursor { pending_at, id }))
    }
}

impl mcp::schema::Argument for MeltCursor {
    fn schema() -> serde_json::Value {
        Self::schema()
    }

    fn read(value: &serde_json::Value) -> Result<Self, mcp::schema::Invalid> {
        value
            .as_str()
            .and_then(Self::parse)
            .ok_or_else(|| mcp::schema::Invalid::new("is not the next_after of a page before"))
    }
}

impl mcp::schema::Member for MeltCursor {
    fn schema() -> serde_json::Value {
        Self::schema()
    }

    fn write(self) -> serde_json::Value {
        let Self(database::queries::melt_quotes::PendingMeltCursor { pending_at, id }) = self;
        let since = pending_at - time::OffsetDateTime::UNIX_EPOCH;
        serde_json::Value::from(format!("{}:{}", since.whole_microseconds(), *id))
    }
}

macro_rules! wholes {
    ($($name:ident,)+) => {
        $(
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub struct $name(pub(crate) u64);

            impl mcp::schema::Member for $name {
                fn schema() -> serde_json::Value {
                    serde_json::json!({ "type": "integer", "minimum": 0 })
                }

                fn write(self) -> serde_json::Value {
                    serde_json::Value::from(self.0)
                }
            }
        )+
    };
}

wholes! {
    Satoshis,
    Count,
    Milliseconds,
}

impl Milliseconds {
    pub(crate) fn of(duration: std::time::Duration) -> Option<Self> {
        u64::try_from(duration.as_millis()).ok().map(Self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timestamp(String);

impl Timestamp {
    pub(crate) fn of(at: time::OffsetDateTime) -> Option<Self> {
        crate::timestamp::rfc3339(at).map(Self)
    }
}

impl mcp::schema::Member for Timestamp {
    fn schema() -> serde_json::Value {
        serde_json::json!({ "type": "string", "format": "date-time" })
    }

    fn write(self) -> serde_json::Value {
        serde_json::Value::from(self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hex<const DIGITS: usize>(String);

impl<const DIGITS: usize> Hex<DIGITS> {
    pub(crate) fn of(text: String) -> Self {
        assert_eq!(text.len(), DIGITS, "{text}: hex of its length");
        assert!(text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')), "{text}: hex");
        Self(text)
    }
}

impl<const DIGITS: usize> mcp::schema::Member for Hex<DIGITS> {
    fn schema() -> serde_json::Value {
        serde_json::json!({ "type": "string", "pattern": format!("^[0-9a-f]{{{DIGITS}}}$") })
    }

    fn write(self) -> serde_json::Value {
        serde_json::Value::from(self.0)
    }
}

macro_rules! choices {
    ($($name:ident { $($choice:ident = $label:literal,)+ })+) => {
        $(
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub enum $name {
                $($choice,)+
            }

            impl mcp::schema::Member for $name {
                fn schema() -> serde_json::Value {
                    serde_json::json!({ "type": "string", "enum": [$($label),+] })
                }

                fn write(self) -> serde_json::Value {
                    serde_json::Value::from(match self {
                        $(Self::$choice => $label,)+
                    })
                }
            }
        )+
    };
}

choices! {
    Unit {
        Sat = "sat",
    }
    ReservesStatus {
        Available = "available",
        ChannelOnly = "channel_only",
        Unavailable = "unavailable",
    }
    Verdict {
        Solvent = "solvent",
        LimboCovered = "limbo_covered",
        Insolvent = "insolvent",
    }
    PayingAccountState {
        Unset = "unset",
        Available = "available",
        Unavailable = "unavailable",
    }
    OutboxState {
        Live = "live",
        Dead = "dead",
        Expired = "expired",
        Finished = "finished",
    }
    KeysetStatus {
        Active = "active",
        Deactivated = "deactivated",
    }
    CronOutcome {
        Running = "running",
        Success = "success",
        Failure = "failure",
        Interrupted = "interrupted",
        Abandoned = "abandoned",
    }
    ResponseCode {
        Ok = "OK",
        Cancelled = "CANCELLED",
        Unknown = "UNKNOWN",
        InvalidArgument = "INVALID_ARGUMENT",
        DeadlineExceeded = "DEADLINE_EXCEEDED",
        NotFound = "NOT_FOUND",
        AlreadyExists = "ALREADY_EXISTS",
        PermissionDenied = "PERMISSION_DENIED",
        ResourceExhausted = "RESOURCE_EXHAUSTED",
        FailedPrecondition = "FAILED_PRECONDITION",
        Aborted = "ABORTED",
        OutOfRange = "OUT_OF_RANGE",
        Unimplemented = "UNIMPLEMENTED",
        Internal = "INTERNAL",
        Unavailable = "UNAVAILABLE",
        DataLoss = "DATA_LOSS",
        Unauthenticated = "UNAUTHENTICATED",
    }
}

impl From<database::queries::keysets::MintUnit> for Unit {
    fn from(unit: database::queries::keysets::MintUnit) -> Self {
        match unit {
            database::queries::keysets::MintUnit::Sat => Self::Sat,
        }
    }
}

impl From<database::queries::admin_logs::Code> for ResponseCode {
    fn from(code: database::queries::admin_logs::Code) -> Self {
        match code {
            database::queries::admin_logs::Code::Ok => Self::Ok,
            database::queries::admin_logs::Code::Cancelled => Self::Cancelled,
            database::queries::admin_logs::Code::Unknown => Self::Unknown,
            database::queries::admin_logs::Code::InvalidArgument => Self::InvalidArgument,
            database::queries::admin_logs::Code::DeadlineExceeded => Self::DeadlineExceeded,
            database::queries::admin_logs::Code::NotFound => Self::NotFound,
            database::queries::admin_logs::Code::AlreadyExists => Self::AlreadyExists,
            database::queries::admin_logs::Code::PermissionDenied => Self::PermissionDenied,
            database::queries::admin_logs::Code::ResourceExhausted => Self::ResourceExhausted,
            database::queries::admin_logs::Code::FailedPrecondition => Self::FailedPrecondition,
            database::queries::admin_logs::Code::Aborted => Self::Aborted,
            database::queries::admin_logs::Code::OutOfRange => Self::OutOfRange,
            database::queries::admin_logs::Code::Unimplemented => Self::Unimplemented,
            database::queries::admin_logs::Code::Internal => Self::Internal,
            database::queries::admin_logs::Code::Unavailable => Self::Unavailable,
            database::queries::admin_logs::Code::DataLoss => Self::DataLoss,
            database::queries::admin_logs::Code::Unauthenticated => Self::Unauthenticated,
        }
    }
}
