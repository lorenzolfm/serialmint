pub(crate) const PUBLIC_ID_PATTERN: &str =
    "^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublicId(pub(crate) database::types::Uuidv7);

impl PublicId {
    fn schema() -> serde_json::Value {
        serde_json::json!({ "type": "string", "pattern": PUBLIC_ID_PATTERN })
    }

    fn parse(text: &str) -> Option<Self> {
        let uuid = uuid::Uuid::try_parse(text).ok()?;
        let uuidv7 = database::types::Uuidv7::try_from(uuid).ok()?;
        assert_eq!(uuidv7.get_version_num(), 7);
        (uuidv7.to_string() == text).then_some(Self(uuidv7))
    }
}

impl mcp::schema::Argument for PublicId {
    fn schema() -> serde_json::Value {
        Self::schema()
    }

    fn read(value: &serde_json::Value) -> Result<Self, mcp::schema::Invalid> {
        value
            .as_str()
            .and_then(Self::parse)
            .ok_or_else(|| mcp::schema::Invalid::new("is not a lowercase version 7 uuid"))
    }
}

impl mcp::schema::Member for PublicId {
    fn schema() -> serde_json::Value {
        Self::schema()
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

const TIMESTAMP_SECONDS_BYTES: usize = 19;

const FRACTION_DIGITS_MAX: usize = 9;

const NANOSECONDS_PER_SECOND: u32 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamp(time::OffsetDateTime);

const OFFSET_BYTES: usize = 6;

fn parse_offset(text: &str) -> Option<time::UtcOffset> {
    let [sign, h1, h2, b':', m1, m2] = text.as_bytes() else {
        return None;
    };
    let positive = match sign {
        b'+' => true,
        b'-' => false,
        _ => return None,
    };
    if ![h1, h2, m1, m2].into_iter().all(u8::is_ascii_digit) {
        return None;
    }
    let hours = i8::try_from((h1 - b'0') * 10 + (h2 - b'0')).ok()?;
    let minutes = i8::try_from((m1 - b'0') * 10 + (m2 - b'0')).ok()?;
    if hours > 23 || minutes > 59 {
        return None;
    }
    if positive {
        time::UtcOffset::from_hms(hours, minutes, 0).ok()
    } else {
        time::UtcOffset::from_hms(-hours, -minutes, 0).ok()
    }
}

fn split_fraction_and_offset(rest: &str) -> Option<(&str, time::UtcOffset)> {
    if let Some(fraction) = rest.strip_suffix(['Z', 'z']) {
        return Some((fraction, time::UtcOffset::UTC));
    }
    let offset_start = rest.len().checked_sub(OFFSET_BYTES)?;
    let (fraction, offset_text) = rest.split_at_checked(offset_start)?;
    Some((fraction, parse_offset(offset_text)?))
}

fn parse_utc_rfc3339(text: &str) -> Option<time::OffsetDateTime> {
    let (seconds, rest) = text.split_at_checked(TIMESTAMP_SECONDS_BYTES)?;
    let (fraction, offset) = split_fraction_and_offset(rest)?;
    let bytes = seconds.as_bytes();
    assert_eq!(bytes.len(), TIMESTAMP_SECONDS_BYTES);
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| {
        let part = &seconds[range];
        part.bytes().all(|byte| byte.is_ascii_digit()).then_some(part)
    };
    let year: i32 = digits(0..4)?.parse().ok()?;
    if year < 1 {
        return None;
    }
    assert!(year <= 9999);
    let month: u8 = digits(5..7)?.parse().ok()?;
    let month = time::Month::try_from(month).ok()?;
    let day: u8 = digits(8..10)?.parse().ok()?;
    let hour: u8 = digits(11..13)?.parse().ok()?;
    let minute: u8 = digits(14..16)?.parse().ok()?;
    let second: u8 = digits(17..19)?.parse().ok()?;
    let nanosecond = if fraction.is_empty() {
        0_u32
    } else {
        let fractional = fraction.strip_prefix('.')?;
        if !(1..=FRACTION_DIGITS_MAX).contains(&fractional.len())
            || !fractional.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let mut nanos = 0_u32;
        let mut scale = 100_000_000_u32;
        for byte in fractional.bytes() {
            nanos += u32::from(byte - b'0') * scale;
            scale /= 10;
        }
        assert!(nanos < NANOSECONDS_PER_SECOND);
        nanos
    };
    let date = time::Date::from_calendar_date(year, month, day).ok()?;
    let clock = time::Time::from_hms_nano(hour, minute, second, nanosecond).ok()?;
    let at = date.with_time(clock).assume_offset(offset).checked_to_offset(time::UtcOffset::UTC)?;
    if !(1..=9999).contains(&at.year()) {
        return None;
    }
    assert_eq!(at.offset(), time::UtcOffset::UTC);
    Some(at)
}

impl Timestamp {
    pub(crate) fn of(at: time::OffsetDateTime) -> Option<Self> {
        let Some(utc) = at.checked_to_offset(time::UtcOffset::UTC) else {
            tracing::error!(%at, "a time that UTC can't hold");
            return None;
        };
        if utc.year() < 1 {
            tracing::error!(%at, "a time before year 1");
            return None;
        }
        assert!(utc.year() <= 9999);
        assert_eq!(utc.offset(), time::UtcOffset::UTC);
        Some(Self(utc))
    }

    pub(crate) const fn at(self) -> time::OffsetDateTime {
        self.0
    }

    fn schema() -> serde_json::Value {
        serde_json::json!({ "type": "string", "format": "date-time" })
    }

    fn parse(text: &str) -> Option<Self> {
        parse_utc_rfc3339(text).map(Self)
    }
}

impl mcp::schema::Argument for Timestamp {
    fn schema() -> serde_json::Value {
        Self::schema()
    }

    fn read(value: &serde_json::Value) -> Result<Self, mcp::schema::Invalid> {
        value.as_str().and_then(Self::parse).ok_or_else(|| {
            mcp::schema::Invalid::new(
                "is not an RFC 3339 timestamp (e.g. 2026-01-01T00:00:00Z) in UTC years 1 to 9999",
            )
        })
    }
}

impl mcp::schema::Member for Timestamp {
    fn schema() -> serde_json::Value {
        Self::schema()
    }

    fn write(self) -> serde_json::Value {
        assert_eq!(self.0.offset(), time::UtcOffset::UTC);
        assert!((1..=9999).contains(&self.0.year()));
        let text = crate::timestamp::rfc3339(self.0)
            .unwrap_or_else(|| unreachable!("{}: a UTC time in years 1 to 9999 formats", self.0));
        serde_json::Value::from(text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminMethod(database::queries::admin_logs::MethodName);

impl AdminMethod {
    pub(crate) fn into_inner(self) -> database::queries::admin_logs::MethodName {
        self.0
    }
}

impl mcp::schema::Argument for AdminMethod {
    fn schema() -> serde_json::Value {
        let bare: Vec<_> = features::admin_permissions::Rpc::ALL
            .into_iter()
            .map(features::admin_permissions::Rpc::name)
            .collect();
        let current: Vec<_> = features::admin_permissions::Rpc::ALL
            .into_iter()
            .map(|rpc| format!("/{}/{}", database::queries::admin_logs::SERVICE, rpc.name()))
            .collect();
        let legacy: Vec<_> = features::admin_permissions::Rpc::ALL
            .into_iter()
            .map(|rpc| format!("/{}/{}", database::queries::admin_logs::LEGACY_SERVICE, rpc.name()))
            .collect();
        serde_json::json!({
            "anyOf": [
                { "type": "string", "enum": bare },
                { "type": "string", "enum": current },
                { "type": "string", "enum": legacy },
            ]
        })
    }

    fn read(value: &serde_json::Value) -> Result<Self, mcp::schema::Invalid> {
        let text = value.as_str().ok_or_else(|| {
            mcp::schema::Invalid::new("is not an admin RPC method name or full service path")
        })?;
        let parsed = database::queries::admin_logs::MethodName::parse(text).map_err(|error| {
            let message = match error {
                database::queries::admin_logs::NotAMethod::OtherService => format!(
                    "is not a method of {} or {}",
                    database::queries::admin_logs::SERVICE,
                    database::queries::admin_logs::LEGACY_SERVICE,
                ),
                database::queries::admin_logs::NotAMethod::Name => format!(
                    "is not a method name: an ASCII capital and up to {} more ASCII letters and \
                     digits",
                    database::queries::admin_logs::METHOD_NAME_BYTES_MAX - 1,
                ),
            };
            mcp::schema::Invalid::new(message)
        })?;
        if features::admin_permissions::Rpc::named(parsed.as_str()).is_none() {
            return Err(mcp::schema::Invalid::new(format!(
                "is not a known admin RPC: {}",
                parsed.as_str(),
            )));
        }
        Ok(Self(parsed))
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

            impl $name {
                pub(crate) const ALL: [Self; [$($label),+].len()] = [$(Self::$choice),+];

                const fn label(self) -> &'static str {
                    match self {
                        $(Self::$choice => $label,)+
                    }
                }
            }

            impl mcp::schema::Member for $name {
                fn schema() -> serde_json::Value {
                    serde_json::json!({ "type": "string", "enum": Self::ALL.map(Self::label) })
                }

                fn write(self) -> serde_json::Value {
                    serde_json::Value::from(self.label())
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

impl From<ResponseCode> for database::queries::admin_logs::Code {
    fn from(code: ResponseCode) -> Self {
        match code {
            ResponseCode::Ok => Self::Ok,
            ResponseCode::Cancelled => Self::Cancelled,
            ResponseCode::Unknown => Self::Unknown,
            ResponseCode::InvalidArgument => Self::InvalidArgument,
            ResponseCode::DeadlineExceeded => Self::DeadlineExceeded,
            ResponseCode::NotFound => Self::NotFound,
            ResponseCode::AlreadyExists => Self::AlreadyExists,
            ResponseCode::PermissionDenied => Self::PermissionDenied,
            ResponseCode::ResourceExhausted => Self::ResourceExhausted,
            ResponseCode::FailedPrecondition => Self::FailedPrecondition,
            ResponseCode::Aborted => Self::Aborted,
            ResponseCode::OutOfRange => Self::OutOfRange,
            ResponseCode::Unimplemented => Self::Unimplemented,
            ResponseCode::Internal => Self::Internal,
            ResponseCode::Unavailable => Self::Unavailable,
            ResponseCode::DataLoss => Self::DataLoss,
            ResponseCode::Unauthenticated => Self::Unauthenticated,
        }
    }
}

impl mcp::schema::Argument for ResponseCode {
    fn schema() -> serde_json::Value {
        <Self as mcp::schema::Member>::schema()
    }

    fn read(value: &serde_json::Value) -> Result<Self, mcp::schema::Invalid> {
        value
            .as_str()
            .and_then(|text| Self::ALL.into_iter().find(|choice| choice.label() == text))
            .ok_or_else(|| mcp::schema::Invalid::new("is not a gRPC status code"))
    }
}
