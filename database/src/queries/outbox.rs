use crate::Run as _;
use diesel::expression::IntoSql as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::BoolExpressionMethods as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::expression_methods::NullableExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

pub const ADDRESS_SIZE_MAX: usize = 64;

pub const ERROR_SIZE_MAX: usize = 1024;

pub const PAYLOAD_SIZE_MAX: usize = 64 * 1024;

pub const POLICY_TRIES_MAX: u16 = 100;

pub const PAUSE_MIN: std::time::Duration = std::time::Duration::from_millis(1);

pub const PAUSE_MAX: std::time::Duration = std::time::Duration::from_hours(24);

pub const HANDLING_MAX: std::time::Duration = std::time::Duration::from_secs(10);

pub const CLAIM_FOR: std::time::Duration =
    std::time::Duration::from_secs(HANDLING_MAX.as_secs() + 120);

const _: () = assert!(
    CLAIM_FOR.as_micros()
        > HANDLING_MAX.as_micros() + database_runtime::ATTEMPTS_END_WITHIN.as_micros()
);

pub const ADDRESSES_MAX: usize = 64;

pub const EXPIRED_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(64).unwrap();

pub const BURIED_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(64).unwrap();

pub const RELEASED_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(64).unwrap();

pub const CLAIMED_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(64).unwrap();

#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const _: () = assert!(CLAIMED_MAX.get() as usize >= ADDRESSES_MAX);

const TIME_TO_LIVE_MIN: std::time::Duration = std::time::Duration::from_secs(1);

const TIME_TO_LIVE_MAX: std::time::Duration = std::time::Duration::from_hours(24 * 7);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TimeToLive(std::time::Duration);

impl TimeToLive {
    #[must_use]
    pub const fn new(duration: std::time::Duration) -> Self {
        assert!(duration.subsec_nanos() == 0, "a time to live is whole seconds");
        assert!(
            duration.as_secs() >= TIME_TO_LIVE_MIN.as_secs(),
            "a time to live of a second at least"
        );
        assert!(
            duration.as_secs() <= TIME_TO_LIVE_MAX.as_secs(),
            "a time to live of a week at most"
        );
        Self(duration)
    }

    #[must_use]
    pub const fn get(self) -> std::time::Duration {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Expiring(TimeToLive),
    Lasting,
}

impl Kind {
    const fn stored(self) -> StoredKind {
        match self {
            Self::Expiring(_) => StoredKind::Expiring,
            Self::Lasting => StoredKind::Lasting,
        }
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::OutboxKind)]
enum StoredKind {
    Expiring,
    Lasting,
}

impl StoredKind {
    const fn label(self) -> &'static str {
        match self {
            Self::Expiring => "expiring",
            Self::Lasting => "lasting",
        }
    }
}

crate::types::sql::enum_to_sql!(StoredKind as crate::schema::sql_types::OutboxKind, |kind| kind
    .label(),);

crate::types::sql::enum_from_sql!(
    StoredKind as crate::schema::sql_types::OutboxKind,
    [Self::Expiring, Self::Lasting],
    |kind| kind.label(),
    "an outbox_kind of",
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expiry {
    Expiring(time::OffsetDateTime),
    Lasting,
}

impl Expiry {
    fn from_columns(
        id: MessageId,
        kind: StoredKind,
        expires_at: Option<time::OffsetDateTime>,
    ) -> Self {
        match (kind, expires_at) {
            (StoredKind::Expiring, Some(at)) => Self::Expiring(at),
            (StoredKind::Lasting, None) => Self::Lasting,
            (StoredKind::Lasting, Some(at)) => {
                unreachable!("{id:?}: an expiry at {at} on a lasting message")
            },
            (StoredKind::Expiring, None) => {
                unreachable!("{id:?}: an expiring message with no expiry")
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    tries_max: i16,
    pause_first: std::time::Duration,
    pause_max: std::time::Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyError {
    TriesMax(u16),
    PartOfAMillisecond(std::time::Duration),
    PauseFirstTooShort(std::time::Duration),
    PauseMaxTooLong(std::time::Duration),
    PauseFirstPastMax { first: std::time::Duration, max: std::time::Duration },
}

impl std::fmt::Display for PolicyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TriesMax(tries_max) => {
                write!(formatter, "{tries_max} tries, where a policy takes 1 to {POLICY_TRIES_MAX}")
            },
            Self::PartOfAMillisecond(pause) => {
                write!(formatter, "a pause of {pause:?}, which isn't whole milliseconds")
            },
            Self::PauseFirstTooShort(pause) => {
                write!(formatter, "a first pause of {pause:?}, short of the {PAUSE_MIN:?} at least")
            },
            Self::PauseMaxTooLong(pause) => {
                write!(formatter, "a longest pause of {pause:?}, past the {PAUSE_MAX:?} at most")
            },
            Self::PauseFirstPastMax { first, max } => {
                write!(formatter, "a first pause of {first:?}, past the longest of {max:?}")
            },
        }
    }
}

impl std::error::Error for PolicyError {}

impl Policy {
    pub const DEFAULT: Self = Self::new_or_panic(
        12,
        std::time::Duration::from_secs(1),
        std::time::Duration::from_mins(10),
    );

    #[must_use]
    pub const fn new_or_panic(
        tries_max: u16,
        pause_first: std::time::Duration,
        pause_max: std::time::Duration,
    ) -> Self {
        let made = Self::new(tries_max, pause_first, pause_max);
        assert!(made.is_ok(), "a retry policy within the outbox's bounds");
        match made {
            Ok(policy) => policy,
            Err(_) => unreachable!(),
        }
    }

    pub const fn new(
        tries_max: u16,
        pause_first: std::time::Duration,
        pause_max: std::time::Duration,
    ) -> Result<Self, PolicyError> {
        if tries_max == 0 || tries_max > POLICY_TRIES_MAX {
            return Err(PolicyError::TriesMax(tries_max));
        }
        if !whole_milliseconds(pause_first) {
            return Err(PolicyError::PartOfAMillisecond(pause_first));
        }
        if !whole_milliseconds(pause_max) {
            return Err(PolicyError::PartOfAMillisecond(pause_max));
        }
        if pause_first.as_nanos() < PAUSE_MIN.as_nanos() {
            return Err(PolicyError::PauseFirstTooShort(pause_first));
        }
        if pause_max.as_nanos() > PAUSE_MAX.as_nanos() {
            return Err(PolicyError::PauseMaxTooLong(pause_max));
        }
        if pause_first.as_nanos() > pause_max.as_nanos() {
            return Err(PolicyError::PauseFirstPastMax { first: pause_first, max: pause_max });
        }
        Ok(Self { tries_max: tries_max.cast_signed(), pause_first, pause_max })
    }

    #[must_use]
    pub const fn tries_max(self) -> u16 {
        self.tries_max.unsigned_abs()
    }

    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub const fn pause_first(self) -> std::time::Duration {
        self.pause_first
    }

    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub const fn pause_max(self) -> std::time::Duration {
        self.pause_max
    }

    fn columns(
        self,
    ) -> (
        crate::types::PositiveSmallint,
        crate::types::PositiveInteger,
        crate::types::PositiveInteger,
    ) {
        let tries_max = crate::types::PositiveSmallint::try_from(self.tries_max)
            .unwrap_or_else(|_| unreachable!("{self:?}"));
        let milliseconds = |pause: std::time::Duration| {
            let milliseconds =
                i32::try_from(pause.as_millis()).unwrap_or_else(|_| unreachable!("{self:?}"));
            crate::types::PositiveInteger::try_from(milliseconds)
                .unwrap_or_else(|_| unreachable!("{self:?}"))
        };
        (tries_max, milliseconds(self.pause_first), milliseconds(self.pause_max))
    }

    fn from_columns(
        id: MessageId,
        tries_max: crate::types::PositiveSmallint,
        pause_first: crate::types::PositiveInteger,
        pause_max: crate::types::PositiveInteger,
    ) -> Self {
        let duration = |milliseconds: crate::types::PositiveInteger| {
            std::time::Duration::from_millis(u64::from((*milliseconds).unsigned_abs()))
        };
        let tries_max = (*tries_max).unsigned_abs();
        let policy = Self::new(tries_max, duration(pause_first), duration(pause_max));
        policy
            .unwrap_or_else(|error| unreachable!("{id:?}: a row's policy that is refused: {error}"))
    }
}

const fn whole_milliseconds(pause: std::time::Duration) -> bool {
    pause.subsec_nanos() % 1_000_000 == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Try {
    tries: i16,
    policy: Policy,
}

impl Try {
    #[must_use]
    pub fn new(tries: i16, policy: Policy) -> Option<Self> {
        (1..=policy.tries_max).contains(&tries).then_some(Self { tries, policy })
    }

    #[must_use]
    pub const fn get(self) -> i16 {
        self.tries
    }

    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub const fn policy(self) -> Policy {
        self.policy
    }

    #[must_use]
    pub fn pause(self) -> Option<std::time::Duration> {
        let Policy { tries_max, pause_first, pause_max } = self.policy;
        if self.tries == tries_max {
            return None;
        }
        let doublings = u32::from(self.tries.unsigned_abs() - 1);
        let pause = 2_u32.checked_pow(doublings).and_then(|times| pause_first.checked_mul(times));
        let pause = pause.map_or(pause_max, |pause| pause.min(pause_max));
        assert!(pause >= pause_first && pause <= pause_max, "{pause:?}");
        Some(pause)
    }

    #[must_use]
    pub fn pause_before(self) -> Option<std::time::Duration> {
        let previous = Self::new(self.tries - 1, self.policy)?;
        let pause = previous.pause();
        assert!(pause.is_some(), "{previous:?} is the last, and {self:?} follows it");
        pause
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, diesel::expression::AsExpression,
)]
#[diesel(sql_type = crate::schema::sql_types::OutboxAddress)]
pub struct Address(&'static str);

impl Address {
    #[must_use]
    pub const fn new(address: &'static str) -> Self {
        assert!(Self::is_valid(address), "a message's address is lowercase words joined by '-'");
        Self(address)
    }

    #[must_use]
    pub const fn is_valid(address: &str) -> bool {
        crate::queries::is_words(address, ADDRESS_SIZE_MAX)
    }

    #[must_use]
    pub const fn get(self) -> &'static str {
        self.0
    }
}

crate::types::sql::delegate_to_sql!(
    Address as crate::schema::sql_types::OutboxAddress => Text,
    |value| value.0,
);

#[derive(Debug, diesel::deserialize::FromSqlRow)]
struct AddressText(String);

crate::types::sql::delegate_from_sql!(
    AddressText as crate::schema::sql_types::OutboxAddress => Text,
);

#[derive(
    Debug, Clone, PartialEq, Eq, diesel::expression::AsExpression, diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = diesel::sql_types::Jsonb)]
pub struct Payload(serde_json::Value);

#[derive(Debug, PartialEq, Eq)]
pub struct PayloadTooLarge(pub usize);

impl std::fmt::Display for PayloadTooLarge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "a payload of {} bytes, past the {PAYLOAD_SIZE_MAX} at most", self.0)
    }
}

impl std::error::Error for PayloadTooLarge {}

impl Payload {
    pub fn new(value: serde_json::Value) -> Result<Self, PayloadTooLarge> {
        let mut counted = Counted { size: 0 };
        let written = serde_json::to_writer(&mut counted, &value);
        written.unwrap_or_else(|error| {
            unreachable!("a `Value` is JSON, to a writer that can't fail: {error}")
        });
        if counted.size > PAYLOAD_SIZE_MAX {
            return Err(PayloadTooLarge(counted.size));
        }
        Ok(Self(value))
    }
}

struct Counted {
    size: usize,
}

impl std::io::Write for Counted {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.size += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::ops::Deref for Payload {
    type Target = serde_json::Value;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

crate::types::sql::delegate_to_sql!(
    Payload as diesel::sql_types::Jsonb => Jsonb,
    |value| &value.0,
);

crate::types::sql::delegate_from_sql!(Payload as diesel::sql_types::Jsonb => Jsonb);

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = diesel::sql_types::BigInt)]
pub struct MessageId(crate::types::PositiveBigint);

impl MessageId {
    #[must_use]
    pub const fn new(id: crate::types::PositiveBigint) -> Self {
        Self(id)
    }

    #[must_use]
    pub const fn as_positive_bigint(self) -> crate::types::PositiveBigint {
        self.0
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        let id: i64 = text.parse().ok().filter(|_| digits)?;
        crate::types::PositiveBigint::try_from(id).ok().map(Self)
    }
}

impl std::ops::Deref for MessageId {
    type Target = i64;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

crate::types::sql::delegate_from_sql!(
    MessageId as diesel::sql_types::BigInt => BigInt(i64),
    |id| {
        crate::types::PositiveBigint::try_from(id)
            .map(Self)
            .map_err(|error| format!("an outbox id that {error}").into())
    },
);

crate::types::sql::delegate_to_sql!(
    MessageId as diesel::sql_types::BigInt => BigInt,
    |value| &*value.0,
);

#[derive(
    Debug, Clone, PartialEq, Eq, diesel::expression::AsExpression, diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::OutboxError)]
pub struct OutboxError(String);

impl OutboxError {
    #[must_use]
    pub fn cut(text: &str) -> Self {
        Self(crate::queries::cut(text, ERROR_SIZE_MAX))
    }
}

impl std::ops::Deref for OutboxError {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

crate::types::sql::delegate_to_sql!(
    OutboxError as crate::schema::sql_types::OutboxError => Text,
    |value| value.0.as_str(),
);

crate::types::sql::delegate_from_sql!(
    OutboxError as crate::schema::sql_types::OutboxError => Text,
);

diesel::infix_operator!(
    PlusSmallint,
    " + ",
    crate::schema::sql_types::NonNegativeSmallint,
    backend: diesel::pg::Pg
);

diesel::infix_operator!(ShortOf, " < ", backend: diesel::pg::Pg);

diesel::infix_operator!(NotShortOf, " >= ", backend: diesel::pg::Pg);

diesel::infix_operator!(
    PlusInteger,
    " + ",
    crate::schema::sql_types::NonNegativeInteger,
    backend: diesel::pg::Pg
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, diesel::expression::AsExpression)]
#[diesel(sql_type = crate::schema::sql_types::OutboxConcurrency)]
pub enum Concurrency {
    Concurrent,
    Serial,
}

crate::types::sql::enum_to_sql!(
    Concurrency as crate::schema::sql_types::OutboxConcurrency,
    {
        Self::Concurrent => "concurrent",
        Self::Serial => "serial",
    },
);

pub async fn send(
    connection: &mut crate::WriteConnection<'_>,
    address: Address,
    payload: &Payload,
    kind: Kind,
    policy: Policy,
    concurrency: Concurrency,
) -> Result<MessageId, crate::Error> {
    let now = connection.now();
    let none_yet =
        crate::types::NonNegativeSmallint::try_from(0).unwrap_or_else(|_| unreachable!());
    let never_revived =
        crate::types::NonNegativeInteger::try_from(0).unwrap_or_else(|_| unreachable!());
    let expires_at = match kind {
        Kind::Expiring(time_to_live) => {
            let at = now.get() + time_to_live.get();
            assert!(at >= now.get() + TIME_TO_LIVE_MIN, "expires at {at}, sent at {}", now.get());
            assert!(at <= now.get() + TIME_TO_LIVE_MAX, "expires at {at}, sent at {}", now.get());
            Some(at)
        },
        Kind::Lasting => None,
    };
    let (tries_max, pause_first, pause_max) = policy.columns();
    let insert = diesel::insert_into(crate::schema::outbox::table).values((
        crate::schema::outbox::address.eq(address),
        crate::schema::outbox::payload.eq(payload),
        crate::schema::outbox::created_at.eq(now),
        crate::schema::outbox::attempts.eq(none_yet),
        crate::schema::outbox::available_at.eq(now),
        crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
        crate::schema::outbox::last_error.eq(None::<OutboxError>),
        crate::schema::outbox::dead_at.eq(None::<crate::TransactionAt>),
        crate::schema::outbox::expires_at.eq(expires_at),
        crate::schema::outbox::expired_at.eq(None::<crate::TransactionAt>),
        crate::schema::outbox::tries_max.eq(tries_max),
        crate::schema::outbox::pause_first_ms.eq(pause_first),
        crate::schema::outbox::pause_max_ms.eq(pause_max),
        crate::schema::outbox::revivals.eq(never_revived),
        crate::schema::outbox::kind.eq(kind.stored()),
        crate::schema::outbox::concurrency.eq(concurrency),
    ));
    let id: MessageId = insert.returning(crate::schema::outbox::id).get_one(connection).await?;
    crate::listen::notify(connection, crate::listen::Channel::Outbox, "").await?;
    Ok(id)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Claimed {
    id: MessageId,
    address: Address,
    payload: Payload,
    revivals: u32,
    hold: Hold,
}

impl Claimed {
    #[must_use]
    pub const fn id(&self) -> MessageId {
        self.id
    }

    #[must_use]
    pub const fn address(&self) -> Address {
        self.address
    }

    #[must_use]
    pub const fn payload(&self) -> &Payload {
        &self.payload
    }

    #[must_use]
    pub const fn tries(&self) -> Try {
        self.hold.tries
    }

    #[must_use]
    pub const fn revivals(&self) -> u32 {
        self.revivals
    }

    #[must_use]
    pub const fn hold(&self) -> Hold {
        self.hold
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hold {
    id: MessageId,
    token: crate::types::Uuidv7,
    tries: Try,
    expiry: Expiry,
}

impl Hold {
    #[must_use]
    pub const fn id(self) -> MessageId {
        self.id
    }
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::outbox, check_for_backend(diesel::pg::Pg))]
struct ClaimedRow {
    id: MessageId,
    address: AddressText,
    payload: Payload,
    attempts: crate::types::NonNegativeSmallint,
    revivals: crate::types::NonNegativeInteger,
    expires_at: Option<time::OffsetDateTime>,
    tries_max: crate::types::PositiveSmallint,
    pause_first_ms: crate::types::PositiveInteger,
    pause_max_ms: crate::types::PositiveInteger,
    kind: StoredKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub now: time::OffsetDateTime,
    pub messages: Vec<Claimed>,
    pub next_due: Option<time::OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Maintenance {
    pub expired: Vec<Expired>,
    pub buried: Vec<Address>,
    pub released: usize,
}

impl Maintenance {
    #[must_use]
    pub const fn swept_any(&self) -> bool {
        !self.expired.is_empty() || !self.buried.is_empty() || self.released > 0
    }

    #[must_use]
    pub fn reached_a_cap(&self) -> bool {
        self.expired.len() == usize::from(EXPIRED_MAX.get())
            || self.buried.len() == usize::from(BURIED_MAX.get())
            || self.released == usize::from(RELEASED_MAX.get())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expired {
    pub id: MessageId,
    pub address: Address,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenRoom {
    Concurrent(std::num::NonZeroU16),
    Serial,
}

impl OpenRoom {
    const fn rows_max(self) -> std::num::NonZeroU16 {
        match self {
            Self::Concurrent(rows_max) => rows_max,
            Self::Serial => std::num::NonZeroU16::MIN,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Room {
    Full,
    Open(OpenRoom),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddressRoom {
    pub address: Address,
    pub room: Room,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomsError {
    Empty,
    TooManyAddresses(usize),
    SameAddress(Address),
    TooManyRows(usize),
    AllFull,
}

impl std::fmt::Display for RoomsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("a claim of no address claims nothing"),
            Self::TooManyAddresses(count) => {
                write!(formatter, "{count} addresses, past {ADDRESSES_MAX}")
            },
            Self::SameAddress(address) => write!(formatter, "{} named twice", address.get()),
            Self::TooManyRows(requested) => {
                write!(formatter, "{requested} rows requested, past {}", CLAIMED_MAX.get())
            },
            Self::AllFull => formatter.write_str("a claim with no room claims nothing"),
        }
    }
}

impl std::error::Error for RoomsError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rooms {
    entries: Vec<AddressRoom>,
    addresses: Vec<Address>,
    requested: usize,
}

impl Rooms {
    pub fn new(mut entries: Vec<AddressRoom>) -> Result<Self, RoomsError> {
        if entries.is_empty() {
            return Err(RoomsError::Empty);
        }
        if entries.len() > ADDRESSES_MAX {
            return Err(RoomsError::TooManyAddresses(entries.len()));
        }
        let mut requested = 0_usize;
        let mut seen = Vec::with_capacity(entries.len());
        for entry in &entries {
            if seen.contains(&entry.address) {
                return Err(RoomsError::SameAddress(entry.address));
            }
            seen.push(entry.address);
            match entry.room {
                Room::Full => {},
                Room::Open(open) => requested += usize::from(open.rows_max().get()),
            }
        }
        if requested == 0 {
            return Err(RoomsError::AllFull);
        }
        if requested > usize::from(CLAIMED_MAX.get()) {
            return Err(RoomsError::TooManyRows(requested));
        }
        entries.sort_unstable_by_key(|entry| entry.address.get());
        let addresses = entries.iter().map(|entry| entry.address).collect();
        Ok(Self { entries, addresses, requested })
    }
}

fn live() -> diesel::dsl::And<
    diesel::dsl::IsNull<crate::schema::outbox::dead_at>,
    diesel::dsl::IsNull<crate::schema::outbox::expired_at>,
> {
    crate::schema::outbox::dead_at.is_null().and(crate::schema::outbox::expired_at.is_null())
}

fn dead() -> diesel::dsl::IsNotNull<crate::schema::outbox::dead_at> {
    crate::schema::outbox::dead_at.is_not_null()
}

type Unexpired = diesel::dsl::Or<
    diesel::dsl::Eq<crate::schema::outbox::kind, StoredKind>,
    diesel::dsl::Gt<crate::schema::outbox::expires_at, crate::TransactionAt>,
>;

fn unexpired(now: crate::TransactionAt) -> Unexpired {
    crate::schema::outbox::kind
        .eq(StoredKind::Lasting)
        .or(crate::schema::outbox::expires_at.gt(now))
}

pub async fn claim(
    connection: &mut crate::WriteConnection<'_>,
    rooms: &Rooms,
) -> Result<Claim, crate::Error> {
    let addresses = &rooms.addresses[..];
    let requested = rooms.requested;
    let now = connection.now();
    let token = crate::types::Uuidv7::new(now);
    let mut messages = Vec::with_capacity(requested);
    let due = diesel::alias!(crate::schema::outbox as due);
    let due_base = || {
        let available_at = due.field(crate::schema::outbox::available_at);
        due.select(due.field(crate::schema::outbox::id))
            .filter(due.field(crate::schema::outbox::dead_at).is_null())
            .filter(due.field(crate::schema::outbox::expired_at).is_null())
            .filter(due.field(crate::schema::outbox::claim).is_null())
            .filter(available_at.le(now))
            .filter(
                due.field(crate::schema::outbox::kind)
                    .eq(StoredKind::Lasting)
                    .or(due.field(crate::schema::outbox::expires_at).gt(now)),
            )
            .filter(ShortOf::new(
                due.field(crate::schema::outbox::attempts),
                due.field(crate::schema::outbox::tries_max),
            ))
            .order((available_at, due.field(crate::schema::outbox::id)))
    };
    for &AddressRoom { address, room } in &rooms.entries {
        let Room::Open(open) = room else {
            continue;
        };
        let rows_max = open.rows_max();
        let due_ids = due_base()
            .filter(due.field(crate::schema::outbox::address).eq(address))
            .limit(i64::from(rows_max.get()));
        let claimed: Vec<ClaimedRow> = match open {
            OpenRoom::Concurrent(_) => {
                let ids = due_ids.for_update().skip_locked();
                let target =
                    crate::schema::outbox::table.filter(crate::schema::outbox::id.eq_any(ids));
                let take =
                    diesel::update(target).set(claim_update(now, token, Concurrency::Concurrent));
                take.returning(ClaimedRow::as_returning())
                    .get_at_most(connection, rows_max.get())
                    .await?
            },
            OpenRoom::Serial => {
                let ids = due_ids.for_update();
                let held = diesel::alias!(crate::schema::outbox as held);
                let held = held
                    .select(held.field(crate::schema::outbox::id))
                    .filter(held.field(crate::schema::outbox::address).eq(address))
                    .filter(held.field(crate::schema::outbox::claim).is_not_null())
                    .filter(held.field(crate::schema::outbox::dead_at).is_null())
                    .filter(held.field(crate::schema::outbox::expired_at).is_null());
                let target = crate::schema::outbox::table
                    .filter(crate::schema::outbox::id.eq_any(ids))
                    .filter(diesel::dsl::not(diesel::dsl::exists(held)));
                let take =
                    diesel::update(target).set(claim_update(now, token, Concurrency::Serial));
                take.returning(ClaimedRow::as_returning())
                    .get_at_most(connection, rows_max.get())
                    .await
                    .map_err(map_serial_claim_conflict)?
            },
        };
        messages.extend(claimed.into_iter().map(|row| claimed_message(row, token, address)));
    }

    let next_due = {
        let lasting = || crate::schema::outbox::kind.eq(StoredKind::Lasting);
        let first = crate::schema::outbox::table
            .select(crate::schema::outbox::available_at)
            .filter(live())
            .filter(crate::schema::outbox::available_at.gt(now))
            .filter(
                lasting().or(crate::schema::outbox::expires_at
                    .gt(crate::schema::outbox::available_at.nullable())),
            )
            .filter(crate::schema::outbox::address.eq_any(addresses))
            .order(crate::schema::outbox::available_at)
            .load_page(connection, std::num::NonZeroU16::MIN)
            .await?;
        first.into_rows().into_iter().next()
    };
    assert!(messages.len() <= requested, "{} claimed of {requested} requested", messages.len());
    if let Some(at) = next_due {
        assert!(at > now.get(), "next_due {at} is not after {}", now.get());
    }
    Ok(Claim { now: now.get(), messages, next_due })
}

pub async fn maintain(
    connection: &mut crate::WriteConnection<'_>,
    addresses: &[Address],
) -> Result<Maintenance, crate::Error> {
    assert!(!addresses.is_empty(), "maintenance of no address sweeps nothing");
    assert!(addresses.len() <= ADDRESSES_MAX, "{} addresses", addresses.len());
    let now = connection.now();
    let expired = maintain_expire(connection, now, addresses).await?;
    let LapsedRecovery { buried, released } =
        maintain_recover_lapsed(connection, now, addresses).await?;
    assert!(expired.len() <= usize::from(EXPIRED_MAX.get()), "{} expired", expired.len());
    Ok(Maintenance { expired, buried, released })
}

async fn maintain_expire(
    connection: &mut crate::WriteConnection<'_>,
    now: crate::TransactionAt,
    addresses: &[Address],
) -> Result<Vec<Expired>, crate::Error> {
    let stale = diesel::alias!(crate::schema::outbox as stale);
    let ids = stale
        .select(stale.field(crate::schema::outbox::id))
        .filter(stale.field(crate::schema::outbox::kind).eq(StoredKind::Expiring))
        .filter(stale.field(crate::schema::outbox::dead_at).is_null())
        .filter(stale.field(crate::schema::outbox::expired_at).is_null())
        .filter(stale.field(crate::schema::outbox::available_at).le(now))
        .filter(stale.field(crate::schema::outbox::expires_at).le(now))
        .filter(stale.field(crate::schema::outbox::address).eq_any(addresses))
        .limit(i64::from(EXPIRED_MAX.get()))
        .for_update()
        .skip_locked();
    let lapsed = OutboxError::cut(
        "the claim of its try lapsed past its expiry, as its worker died or ran past it",
    );
    let last_error =
        diesel::dsl::case_when(crate::schema::outbox::claim.is_not_null(), Some(lapsed))
            .otherwise(crate::schema::outbox::last_error);
    let end =
        diesel::update(crate::schema::outbox::table.filter(crate::schema::outbox::id.eq_any(ids)))
            .set((
                crate::schema::outbox::expired_at.eq(Some(now)),
                crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
                crate::schema::outbox::last_error.eq(last_error),
            ));
    let expired_rows: Vec<EndedRow> =
        end.returning(EndedRow::as_returning()).get_at_most(connection, EXPIRED_MAX.get()).await?;
    let expired = expired_rows
        .into_iter()
        .map(|EndedRow { id, address }| Expired { id, address: named(id, &address, addresses) });
    Ok(expired.collect())
}

struct LapsedRecovery {
    buried: Vec<Address>,
    released: usize,
}

async fn maintain_recover_lapsed(
    connection: &mut crate::WriteConnection<'_>,
    now: crate::TransactionAt,
    addresses: &[Address],
) -> Result<LapsedRecovery, crate::Error> {
    let lapsed = diesel::alias!(crate::schema::outbox as lapsed);
    let attempts = lapsed.field(crate::schema::outbox::attempts);
    let tries_max = lapsed.field(crate::schema::outbox::tries_max);
    let base = || {
        lapsed
            .select(lapsed.field(crate::schema::outbox::id))
            .filter(lapsed.field(crate::schema::outbox::dead_at).is_null())
            .filter(lapsed.field(crate::schema::outbox::expired_at).is_null())
            .filter(lapsed.field(crate::schema::outbox::claim).is_not_null())
            .filter(lapsed.field(crate::schema::outbox::available_at).le(now))
            .filter(
                lapsed
                    .field(crate::schema::outbox::kind)
                    .eq(StoredKind::Lasting)
                    .or(lapsed.field(crate::schema::outbox::expires_at).gt(now)),
            )
            .filter(lapsed.field(crate::schema::outbox::address).eq_any(addresses))
            .for_update()
            .skip_locked()
    };
    let buried_rows: Vec<EndedRow> = {
        let ids =
            base().filter(NotShortOf::new(attempts, tries_max)).limit(i64::from(BURIED_MAX.get()));
        let error =
            OutboxError::cut("the claim of its last try lapsed, as its worker died or ran past it");
        diesel::update(crate::schema::outbox::table.filter(crate::schema::outbox::id.eq_any(ids)))
            .set((
                crate::schema::outbox::dead_at.eq(Some(now)),
                crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
                crate::schema::outbox::last_error.eq(Some(error)),
            ))
            .returning(EndedRow::as_returning())
            .get_at_most(connection, BURIED_MAX.get())
            .await?
    };
    let buried: Vec<_> = buried_rows
        .into_iter()
        .map(|EndedRow { id, address }| named(id, &address, addresses))
        .collect();
    let released = {
        let ids =
            base().filter(ShortOf::new(attempts, tries_max)).limit(i64::from(RELEASED_MAX.get()));
        let error =
            OutboxError::cut("the claim of its try lapsed, as its worker died or ran past it");
        diesel::update(crate::schema::outbox::table.filter(crate::schema::outbox::id.eq_any(ids)))
            .set((
                crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
                crate::schema::outbox::last_error.eq(Some(error)),
            ))
            .execute_at_most(connection, usize::from(RELEASED_MAX.get()))
            .await?
    };
    assert!(buried.len() <= usize::from(BURIED_MAX.get()), "{} buried", buried.len());
    assert!(released <= usize::from(RELEASED_MAX.get()), "{released} released");
    Ok(LapsedRecovery { buried, released })
}

type ClaimUpdate = (
    diesel::dsl::Eq<
        crate::schema::outbox::attempts,
        PlusSmallint<
            crate::schema::outbox::attempts,
            diesel::dsl::AsExprOf<
                crate::types::NonNegativeSmallint,
                crate::schema::sql_types::NonNegativeSmallint,
            >,
        >,
    >,
    diesel::dsl::Eq<crate::schema::outbox::available_at, time::OffsetDateTime>,
    diesel::dsl::Eq<crate::schema::outbox::claim, Option<crate::types::Uuidv7>>,
    diesel::dsl::Eq<crate::schema::outbox::concurrency, Concurrency>,
);

fn claim_update(
    now: crate::TransactionAt,
    token: crate::types::Uuidv7,
    concurrency: Concurrency,
) -> ClaimUpdate {
    assert!(token.holds_millisecond_of(now.get()), "claim token {token:?} is not at {}", now.get());
    let one = crate::types::NonNegativeSmallint::try_from(1).unwrap_or_else(|_| unreachable!());
    let until = now.get() + CLAIM_FOR;
    assert!(until > now.get(), "claim until {until} is not after {}", now.get());
    (
        crate::schema::outbox::attempts.eq(PlusSmallint::new(
            crate::schema::outbox::attempts,
            one.into_sql::<crate::schema::sql_types::NonNegativeSmallint>(),
        )),
        crate::schema::outbox::available_at.eq(until),
        crate::schema::outbox::claim.eq(Some(token)),
        crate::schema::outbox::concurrency.eq(concurrency),
    )
}

fn claimed_message(row: ClaimedRow, token: crate::types::Uuidv7, address: Address) -> Claimed {
    let ClaimedRow {
        id,
        address: text,
        payload,
        attempts,
        revivals,
        expires_at,
        tries_max,
        pause_first_ms,
        pause_max_ms,
        kind,
    } = row;
    let expiry = Expiry::from_columns(id, kind, expires_at);
    assert_eq!(text.0, address.get(), "{id:?}: a claim of one address took another's message");
    let policy = Policy::from_columns(id, tries_max, pause_first_ms, pause_max_ms);
    let Some(tries) = Try::new(*attempts, policy) else {
        unreachable!("{id:?}: try {}", *attempts);
    };
    let revivals = (*revivals).unsigned_abs();
    Claimed { id, address, payload, revivals, hold: Hold { id, token, tries, expiry } }
}

fn map_serial_claim_conflict(error: crate::Error) -> crate::Error {
    match error {
        crate::Error::Query(diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::UniqueViolation,
            info,
        )) if info.constraint_name() == Some("outbox_serial_claimed") => {
            crate::Error::Query(diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::SerializationFailure,
                info,
            ))
        },
        other => other,
    }
}

fn named(id: MessageId, address: &AddressText, addresses: &[Address]) -> Address {
    let Some(named) = addresses.iter().copied().find(|named| named.get() == address.0) else {
        unreachable!("{id:?}: a statement of {addresses:?} took a message to {:?}", address.0);
    };
    named
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::outbox, check_for_backend(diesel::pg::Pg))]
struct EndedRow {
    id: MessageId,
    address: AddressText,
}

pub async fn finish(
    connection: &mut crate::WriteConnection<'_>,
    hold: Hold,
) -> Result<bool, crate::Error> {
    let now = connection.now();
    let ours = crate::schema::outbox::table
        .find(hold.id)
        .filter(crate::schema::outbox::claim.eq(hold.token))
        .filter(crate::schema::outbox::available_at.gt(now));
    diesel::delete(ours).execute_at_most_one(connection).await
}

pub async fn delete_dead(
    connection: &mut crate::WriteConnection<'_>,
    id: MessageId,
) -> Result<bool, crate::Error> {
    let target = crate::schema::outbox::table.find(id).filter(dead());
    diesel::delete(target).execute_at_most_one(connection).await
}

pub async fn delete_inactive(
    connection: &mut crate::WriteConnection<'_>,
    id: MessageId,
) -> Result<bool, crate::Error> {
    let inactive = crate::schema::outbox::table
        .find(id)
        .filter(dead().or(crate::schema::outbox::expired_at.is_not_null()));
    diesel::delete(inactive).execute_at_most_one(connection).await
}

pub async fn delete_expired_before(
    connection: &mut crate::WriteConnection<'_>,
    before: time::OffsetDateTime,
    batch: std::num::NonZeroU16,
) -> Result<usize, crate::Error> {
    let expired_rows = diesel::alias!(crate::schema::outbox as expired_outbox_rows);
    let expired_at = expired_rows.field(crate::schema::outbox::expired_at);
    let oldest = expired_rows
        .select(expired_rows.field(crate::schema::outbox::id))
        .filter(expired_at.is_not_null())
        .filter(expired_at.lt(before))
        .order((expired_at, expired_rows.field(crate::schema::outbox::id)))
        .limit(i64::from(batch.get()));
    let targets = crate::schema::outbox::table
        .filter(crate::schema::outbox::id.eq_any(oldest))
        .filter(crate::schema::outbox::expired_at.is_not_null())
        .filter(crate::schema::outbox::expired_at.lt(before));
    diesel::delete(targets).execute_at_most(connection, usize::from(batch.get())).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutBack {
    Retry { at: time::OffsetDateTime },
    Dead,
    Expired,
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterFailure {
    Retry { at: time::OffsetDateTime },
    Dead,
    Expired { by: time::OffsetDateTime },
}

fn after_failure(tries: Try, expiry: Expiry, now: time::OffsetDateTime) -> AfterFailure {
    let next = tries.pause().map(|pause| now + pause);
    let after = match expiry {
        Expiry::Lasting => next.map_or(AfterFailure::Dead, |at| AfterFailure::Retry { at }),
        Expiry::Expiring(expires_at) => {
            let ends_at = next.unwrap_or(now);
            if ends_at < expires_at {
                next.map_or(AfterFailure::Dead, |at| AfterFailure::Retry { at })
            } else {
                AfterFailure::Expired { by: ends_at }
            }
        },
    };
    if let AfterFailure::Retry { at } = after {
        assert!(at > now, "a retry at {at}, at {now}");
        if let Expiry::Expiring(expires_at) = expiry {
            assert!(at < expires_at, "a retry at {at}, past its expiry at {expires_at}");
        }
    }
    if let AfterFailure::Expired { by } = after {
        assert!(by >= now, "expired by {by}, at {now}");
        if let Expiry::Expiring(expires_at) = expiry {
            assert!(by >= expires_at, "expired by {by}, before its expiry at {expires_at}");
        }
    }
    after
}

pub async fn fail(
    connection: &mut crate::WriteConnection<'_>,
    hold: Hold,
    error: &OutboxError,
) -> Result<PutBack, crate::Error> {
    let now = connection.now();
    let ours = crate::schema::outbox::table
        .find(hold.id)
        .filter(crate::schema::outbox::claim.eq(hold.token))
        .filter(crate::schema::outbox::available_at.gt(now));
    let (put, ended) = match after_failure(hold.tries, hold.expiry, now.get()) {
        AfterFailure::Retry { at } => {
            let living = crate::schema::outbox::kind
                .eq(StoredKind::Lasting)
                .or(crate::schema::outbox::expires_at.gt(at));
            let back = diesel::update(ours.filter(living)).set((
                crate::schema::outbox::available_at.eq(at),
                crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
                crate::schema::outbox::last_error.eq(Some(error)),
            ));
            (back.execute_at_most_one(connection).await?, PutBack::Retry { at })
        },
        AfterFailure::Dead => {
            let bury = diesel::update(ours.filter(unexpired(now))).set((
                crate::schema::outbox::dead_at.eq(Some(now)),
                crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
                crate::schema::outbox::last_error.eq(Some(error)),
            ));
            (bury.execute_at_most_one(connection).await?, PutBack::Dead)
        },
        AfterFailure::Expired { by } => {
            let expired = crate::schema::outbox::kind
                .eq(StoredKind::Expiring)
                .and(crate::schema::outbox::expires_at.le(by));
            let end = diesel::update(ours.filter(expired)).set((
                crate::schema::outbox::expired_at.eq(Some(now)),
                crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
                crate::schema::outbox::last_error.eq(Some(error)),
            ));
            (end.execute_at_most_one(connection).await?, PutBack::Expired)
        },
    };
    Ok(if put { ended } else { PutBack::Lost })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revival {
    Revived,
    PastItsExpiry { expires_at: time::OffsetDateTime },
    NoneDead,
}

pub async fn revive(
    connection: &mut crate::WriteConnection<'_>,
    id: MessageId,
    addresses: &[Address],
) -> Result<Revival, crate::Error> {
    assert!(addresses.len() <= ADDRESSES_MAX, "{} addresses", addresses.len());
    let now = connection.now();
    let dead_message = || {
        crate::schema::outbox::table
            .find(id)
            .filter(dead())
            .filter(crate::schema::outbox::address.eq_any(addresses))
    };
    let revivable = dead_message().filter(unexpired(now));
    if diesel::update(revivable).set(revived(now)).execute_at_most_one(connection).await? {
        crate::listen::notify(connection, crate::listen::Channel::Outbox, "").await?;
        return Ok(Revival::Revived);
    }
    let past = dead_message()
        .select(crate::schema::outbox::expires_at.assume_not_null())
        .filter(crate::schema::outbox::kind.eq(StoredKind::Expiring))
        .filter(crate::schema::outbox::expires_at.le(now));
    let past = past.load_at_most_one(connection).await?;
    Ok(past.map_or(Revival::NoneDead, |expires_at| Revival::PastItsExpiry { expires_at }))
}

type Revived = (
    diesel::dsl::Eq<crate::schema::outbox::dead_at, Option<crate::TransactionAt>>,
    diesel::dsl::Eq<crate::schema::outbox::attempts, crate::types::NonNegativeSmallint>,
    diesel::dsl::Eq<crate::schema::outbox::available_at, crate::TransactionAt>,
    diesel::dsl::Eq<
        crate::schema::outbox::revivals,
        PlusInteger<
            crate::schema::outbox::revivals,
            diesel::dsl::AsExprOf<
                crate::types::NonNegativeInteger,
                crate::schema::sql_types::NonNegativeInteger,
            >,
        >,
    >,
);

fn revived(now: crate::TransactionAt) -> Revived {
    let none_yet =
        crate::types::NonNegativeSmallint::try_from(0).unwrap_or_else(|_| unreachable!());
    let one = crate::types::NonNegativeInteger::try_from(1).unwrap_or_else(|_| unreachable!());
    (
        crate::schema::outbox::dead_at.eq(None::<crate::TransactionAt>),
        crate::schema::outbox::attempts.eq(none_yet),
        crate::schema::outbox::available_at.eq(now),
        crate::schema::outbox::revivals.eq(PlusInteger::new(
            crate::schema::outbox::revivals,
            one.into_sql::<crate::schema::sql_types::NonNegativeInteger>(),
        )),
    )
}

pub const DEAD_LISTED_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dead {
    pub id: MessageId,
    pub address: String,
    pub payload: Payload,
    pub created_at: time::OffsetDateTime,
    pub dead_at: time::OffsetDateTime,
    pub attempts: u16,
    pub revivals: u32,
    pub last_error: OutboxError,
    pub expiry: Expiry,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadPage {
    pub now: time::OffsetDateTime,
    pub messages: Vec<Dead>,
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadMetadata {
    pub id: MessageId,
    pub address: String,
    pub created_at: time::OffsetDateTime,
    pub dead_at: time::OffsetDateTime,
    pub attempts: std::num::NonZeroU16,
    pub revivals: u32,
    pub expiry: Expiry,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::outbox, check_for_backend(diesel::pg::Pg))]
struct DeadMetadataRow {
    id: MessageId,
    address: AddressText,
    created_at: time::OffsetDateTime,
    #[diesel(
        select_expression = crate::schema::outbox::dead_at.assume_not_null(),
        select_expression_type = diesel::dsl::AssumeNotNull<crate::schema::outbox::dead_at>,
    )]
    dead_at: time::OffsetDateTime,
    attempts: crate::types::NonNegativeSmallint,
    tries_max: crate::types::PositiveSmallint,
    revivals: crate::types::NonNegativeInteger,
    expires_at: Option<time::OffsetDateTime>,
    kind: StoredKind,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::outbox, check_for_backend(diesel::pg::Pg))]
struct DeadRow {
    #[diesel(embed)]
    metadata: DeadMetadataRow,
    payload: Payload,
    #[diesel(
        select_expression = crate::schema::outbox::last_error.assume_not_null(),
        select_expression_type = diesel::dsl::AssumeNotNull<crate::schema::outbox::last_error>,
    )]
    last_error: OutboxError,
}

impl DeadMetadataRow {
    fn into_dead_metadata(self) -> DeadMetadata {
        let Self {
            id,
            address,
            created_at,
            dead_at,
            attempts,
            tries_max,
            revivals,
            expires_at,
            kind,
        } = self;
        assert!(Address::is_valid(&address.0), "{id:?}: invalid outbox address {:?}", address.0);
        assert_eq!(*attempts, *tries_max, "{id:?}: a dead message short of its last try");
        let attempts = (*attempts).unsigned_abs();
        assert!(
            attempts <= POLICY_TRIES_MAX,
            "{id:?}: attempts {attempts} past {POLICY_TRIES_MAX}",
        );
        assert!(dead_at >= created_at, "{id:?}: dead_at {dead_at} before created_at {created_at}");
        let expiry = Expiry::from_columns(id, kind, expires_at);
        if let Expiry::Expiring(expires_at) = expiry {
            assert!(
                dead_at < expires_at,
                "{id:?}: dead_at {dead_at} not before expires_at {expires_at}",
            );
        }
        let Some(attempts) = std::num::NonZeroU16::new(attempts) else {
            unreachable!("{id:?}: positive tries_max gave zero attempts");
        };
        DeadMetadata {
            id,
            address: address.0,
            created_at,
            dead_at,
            attempts,
            revivals: (*revivals).unsigned_abs(),
            expiry,
        }
    }
}

impl DeadRow {
    fn into_dead(self) -> Dead {
        let Self { metadata, payload, last_error } = self;
        let DeadMetadata { id, address, created_at, dead_at, attempts, revivals, expiry } =
            metadata.into_dead_metadata();
        Dead {
            id,
            address,
            payload,
            created_at,
            dead_at,
            attempts: attempts.get(),
            revivals,
            last_error,
            expiry,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageState {
    Live,
    Dead { revivals: u32 },
    Expired,
    Finished,
}

pub const MESSAGE_STATES_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::outbox, check_for_backend(diesel::pg::Pg))]
struct MessageStateRow {
    id: MessageId,
    dead_at: Option<time::OffsetDateTime>,
    expired_at: Option<time::OffsetDateTime>,
    revivals: crate::types::NonNegativeInteger,
}

impl MessageStateRow {
    fn state(&self) -> MessageState {
        match (self.dead_at, self.expired_at) {
            (None, None) => MessageState::Live,
            (Some(_), None) => MessageState::Dead { revivals: (*self.revivals).unsigned_abs() },
            (None, Some(_)) => MessageState::Expired,
            (Some(_), Some(_)) => {
                unreachable!("{:?}: outbox_state forbids dead_at and expired_at together", self.id)
            },
        }
    }
}

pub async fn message_state_for_update(
    connection: &mut crate::WriteConnection<'_>,
    id: MessageId,
) -> Result<MessageState, crate::Error> {
    let found: Option<MessageStateRow> = crate::schema::outbox::table
        .find(id)
        .for_update()
        .select(MessageStateRow::as_select())
        .load_at_most_one(connection)
        .await?;
    Ok(found.as_ref().map_or(MessageState::Finished, MessageStateRow::state))
}

pub async fn message_states(
    connection: &mut crate::ReadConnection<'_>,
    ids: &[MessageId],
) -> Result<std::collections::BTreeMap<MessageId, MessageState>, crate::Error> {
    assert!(
        ids.len() <= usize::from(MESSAGE_STATES_MAX.get()),
        "ids length {} exceeded MESSAGE_STATES_MAX",
        ids.len()
    );
    if ids.is_empty() {
        return Ok(std::collections::BTreeMap::new());
    }
    let mut states: std::collections::BTreeMap<MessageId, MessageState> =
        ids.iter().copied().map(|id| (id, MessageState::Finished)).collect();
    let rows: Vec<MessageStateRow> = crate::schema::outbox::table
        .filter(crate::schema::outbox::id.eq_any(ids))
        .select(MessageStateRow::as_select())
        .load_at_most(connection, MESSAGE_STATES_MAX.get())
        .await?;
    for row in rows {
        let state = row.state();
        let previous = states.insert(row.id, state);
        assert!(previous.is_some(), "{:?}: returned row was not requested", row.id);
    }
    Ok(states)
}

type BoxedDeadQuery<'a, Row> = diesel::dsl::IntoBoxed<
    'a,
    diesel::dsl::Select<crate::schema::outbox::table, diesel::dsl::AsSelect<Row, diesel::pg::Pg>>,
    diesel::pg::Pg,
>;

fn apply_dead_filters<SqlType>(
    query: diesel::query_builder::BoxedSelectStatement<
        '_,
        SqlType,
        diesel::query_builder::FromClause<crate::schema::outbox::table>,
        diesel::pg::Pg,
    >,
    address: Option<Address>,
    after: Option<MessageId>,
) -> diesel::query_builder::BoxedSelectStatement<
    '_,
    SqlType,
    diesel::query_builder::FromClause<crate::schema::outbox::table>,
    diesel::pg::Pg,
> {
    let after = after.map_or(0, |after| *after);
    let mut query = query
        .filter(dead())
        .filter(crate::schema::outbox::id.gt(after))
        .order(crate::schema::outbox::id);
    if let Some(address) = address {
        query = query.filter(crate::schema::outbox::address.eq(address));
    }
    query
}

fn list_dead_query(
    address: Option<Address>,
    after: Option<MessageId>,
) -> BoxedDeadQuery<'static, DeadRow> {
    apply_dead_filters(
        crate::schema::outbox::table.select(DeadRow::as_select()).into_boxed(),
        address,
        after,
    )
}

fn list_dead_metadata_query(
    address: Option<Address>,
    after: Option<MessageId>,
) -> BoxedDeadQuery<'static, DeadMetadataRow> {
    apply_dead_filters(
        crate::schema::outbox::table.select(DeadMetadataRow::as_select()).into_boxed(),
        address,
        after,
    )
}

fn check_dead_page_invariants<Row>(
    rows: &[Row],
    has_more: bool,
    address: Option<Address>,
    after: Option<MessageId>,
    fields: impl Fn(&Row) -> (MessageId, &str),
) {
    let page_rows_max = usize::from(DEAD_LISTED_MAX.get());
    assert!(rows.len() <= page_rows_max, "{} dead messages past {page_rows_max}", rows.len());
    if has_more {
        assert_eq!(
            rows.len(),
            page_rows_max,
            "has_more set on a short page of {} dead messages",
            rows.len(),
        );
    }
    let mut previous = after;
    for row in rows {
        let (id, row_address) = fields(row);
        if let Some(previous_id) = previous {
            assert!(*id > *previous_id, "{id:?} is not after {previous_id:?}");
        }
        if let Some(expected_address) = address {
            assert_eq!(
                row_address,
                expected_address.get(),
                "{id:?}: expected address {}, got {row_address:?}",
                expected_address.get(),
            );
        }
        previous = Some(id);
    }
}

pub async fn list_dead(
    connection: &mut crate::ReadConnection<'_>,
    address: Option<Address>,
    after: Option<MessageId>,
) -> Result<DeadPage, crate::Error> {
    let page = list_dead_query(address, after).load_page(connection, DEAD_LISTED_MAX).await?;
    let more = page.more_after().is_some();
    let messages: Vec<Dead> = page.into_rows().into_iter().map(DeadRow::into_dead).collect();
    check_dead_page_invariants(&messages, more, address, after, |dead| {
        (dead.id, dead.address.as_str())
    });
    Ok(DeadPage { now: connection.now().get(), messages, more })
}

pub async fn list_dead_metadata(
    connection: &mut crate::ReadConnection<'_>,
    address: Option<Address>,
    after: Option<MessageId>,
) -> Result<crate::Page<DeadMetadata>, crate::Error> {
    let page =
        list_dead_metadata_query(address, after).load_page(connection, DEAD_LISTED_MAX).await?;
    let page = page.map(DeadMetadataRow::into_dead_metadata);
    check_dead_page_invariants(page.rows(), page.more_after().is_some(), address, after, |dead| {
        (dead.id, dead.address.as_str())
    });
    Ok(page)
}

pub const COUNTED_ADDRESSES_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(64).unwrap();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressCount {
    pub address: String,
    pub messages: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counts {
    pub waiting: Vec<AddressCount>,
    pub unhandled: Vec<AddressCount>,
    pub dead: Vec<AddressCount>,
    pub expired: Vec<AddressCount>,
    pub more: bool,
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::outbox, check_for_backend(diesel::pg::Pg))]
struct AddressCountRow {
    address: AddressText,
    #[diesel(select_expression = diesel::dsl::count_star())]
    #[diesel(select_expression_type = diesel::dsl::count_star)]
    messages: i64,
}

pub async fn count_by_state(
    connection: &mut crate::ReadConnection<'_>,
    addresses: &[Address],
) -> Result<Counts, crate::Error> {
    assert!(addresses.len() <= ADDRESSES_MAX, "{} addresses", addresses.len());
    let most_first = || (diesel::dsl::count_star().desc(), crate::schema::outbox::address);
    let live_max = u16::try_from(addresses.len())
        .ok()
        .and_then(|handled| COUNTED_ADDRESSES_MAX.checked_add(handled))
        .unwrap_or_else(|| unreachable!("{} addresses", addresses.len()));
    let live_rows =
        crate::schema::outbox::table.filter(live()).group_by(crate::schema::outbox::address);
    let live_rows = live_rows
        .select(AddressCountRow::as_select())
        .order((crate::schema::outbox::address.eq_any(addresses).desc(), most_first()));
    let live_rows = live_rows.load_page(connection, live_max).await?;
    let dead_rows =
        crate::schema::outbox::table.filter(dead()).group_by(crate::schema::outbox::address);
    let dead_rows = dead_rows.select(AddressCountRow::as_select()).order(most_first());
    let dead_rows = dead_rows.load_page(connection, COUNTED_ADDRESSES_MAX).await?;
    let expired = crate::schema::outbox::table
        .filter(crate::schema::outbox::expired_at.is_not_null())
        .group_by(crate::schema::outbox::address);
    let expired = expired.select(AddressCountRow::as_select()).order(most_first());
    let expired = expired.load_page(connection, COUNTED_ADDRESSES_MAX).await?;

    let more = [&live_rows, &dead_rows, &expired].iter().any(|page| page.more_after().is_some());
    let handled =
        |row: &AddressCountRow| addresses.iter().any(|address| address.get() == row.address.0);
    assert!(
        live_rows.rows().is_sorted_by_key(|row| !handled(row)),
        "a handled address counted after an unhandled one"
    );
    let (waiting, mut unhandled): (Vec<_>, Vec<_>) =
        live_rows.into_rows().into_iter().partition(handled);
    assert!(waiting.len() <= addresses.len(), "{} addresses waiting", waiting.len());
    let unhandled_max = usize::from(COUNTED_ADDRESSES_MAX.get());
    let more = more || unhandled.len() > unhandled_max;
    unhandled.truncate(unhandled_max);
    let counted = |rows: Vec<AddressCountRow>| {
        rows.into_iter()
            .map(|row| {
                let AddressCountRow { address, messages } = row;
                let messages =
                    u64::try_from(messages).unwrap_or_else(|_| unreachable!("{messages}"));
                AddressCount { address: address.0, messages }
            })
            .collect()
    };
    Ok(Counts {
        waiting: counted(waiting),
        unhandled: counted(unhandled),
        dead: counted(dead_rows.into_rows()),
        expired: counted(expired.into_rows()),
        more,
    })
}

#[cfg(test)]
mod tests {
    fn policy(tries_max: u16, first_ms: u64, max_ms: u64) -> crate::queries::outbox::Policy {
        crate::queries::outbox::Policy::new(
            tries_max,
            std::time::Duration::from_millis(first_ms),
            std::time::Duration::from_millis(max_ms),
        )
        .unwrap()
    }

    fn pauses(policy: crate::queries::outbox::Policy) -> Vec<Option<u128>> {
        let last = i16::try_from(policy.tries_max()).unwrap();
        (1..=last)
            .map(|tries| {
                crate::queries::outbox::Try::new(tries, policy)
                    .unwrap()
                    .pause()
                    .map(|pause| pause.as_millis())
            })
            .collect()
    }

    #[test]
    fn the_default_pause_doubles_from_a_second_to_ten_minutes_and_none_follows_the_twelfth() {
        let default = crate::queries::outbox::Policy::DEFAULT;
        assert_eq!(default, policy(12, 1_000, 600_000));
        let doubling = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 600].map(|secs| Some(secs * 1_000));
        assert_eq!(pauses(default), [&doubling[..], &[None]].concat());
    }

    #[test]
    fn a_policy_s_pause_doubles_from_its_first_to_its_longest_and_none_follows_its_last() {
        assert_eq!(pauses(policy(1, 1, 1)), [None]);
        assert_eq!(pauses(policy(4, 3, 10)), [Some(3), Some(6), Some(10), None]);
        assert_eq!(pauses(policy(3, 7, 7)), [Some(7), Some(7), None]);
        let most = pauses(policy(100, 1, 86_400_000));
        assert_eq!(most.len(), 100);
        assert_eq!(most[..3], [Some(1), Some(2), Some(4)]);
        assert_eq!(most[98..], [Some(86_400_000), None]);
    }

    #[test]
    fn a_policy_is_of_one_to_a_hundred_tries_and_pauses_of_whole_milliseconds_up_to_a_day() {
        let millisecond = std::time::Duration::from_millis(1);
        let day = std::time::Duration::from_hours(24);
        let made =
            |tries_max, first, max| crate::queries::outbox::Policy::new(tries_max, first, max);
        assert_eq!(made(1, millisecond, day).map(crate::queries::outbox::Policy::tries_max), Ok(1));
        assert_eq!(made(100, day, day).map(crate::queries::outbox::Policy::tries_max), Ok(100));
        let refused = [
            (made(0, millisecond, day), "0 tries, where a policy takes 1 to 100"),
            (made(101, millisecond, day), "101 tries, where a policy takes 1 to 100"),
            (
                made(2, std::time::Duration::ZERO, day),
                "a first pause of 0ns, short of the 1ms at least",
            ),
            (
                made(2, millisecond, day + millisecond),
                "a longest pause of 86400.001s, past the 86400s at most",
            ),
            (
                made(2, millisecond * 3, millisecond * 2),
                "a first pause of 3ms, past the longest of 2ms",
            ),
            (
                made(2, std::time::Duration::from_micros(1_500), day),
                "a pause of 1.5ms, which isn't whole milliseconds",
            ),
            (
                made(2, millisecond, day.checked_sub(std::time::Duration::from_nanos(1)).unwrap()),
                "a pause of 86399.999999999s, which isn't whole milliseconds",
            ),
        ];
        for (made, said) in refused {
            assert_eq!(made.map_err(|error| error.to_string()), Err(said.to_owned()));
        }
    }

    #[test]
    fn a_policy_is_the_columns_it_is_written_as() {
        let id =
            crate::queries::outbox::MessageId(crate::types::PositiveBigint::try_from(1).unwrap());
        for policy in
            [crate::queries::outbox::Policy::DEFAULT, policy(1, 1, 1), policy(100, 1, 86_400_000)]
        {
            let (tries, first, max) = policy.columns();
            assert_eq!(
                (*tries, *first, *max),
                (
                    i16::try_from(policy.tries_max()).unwrap(),
                    i32::try_from(policy.pause_first().as_millis()).unwrap(),
                    i32::try_from(policy.pause_max().as_millis()).unwrap()
                )
            );
            assert_eq!(crate::queries::outbox::Policy::from_columns(id, tries, first, max), policy);
        }
    }

    #[test]
    fn the_pause_before_a_try_is_the_one_after_the_try_before_it() {
        for policy in [policy(1, 1, 1), policy(4, 3, 10), crate::queries::outbox::Policy::DEFAULT] {
            let last = i16::try_from(policy.tries_max()).unwrap();
            let before: Vec<_> = (1..=last)
                .map(|tries| {
                    crate::queries::outbox::Try::new(tries, policy)
                        .unwrap()
                        .pause_before()
                        .map(|pause| pause.as_millis())
                })
                .collect();
            let after = pauses(policy);
            assert_eq!(before, [&[None][..], &after[..after.len() - 1]].concat(), "{policy:?}");
        }
    }

    #[test]
    fn a_try_is_one_to_its_policy_s_last() {
        let three = policy(3, 1, 1);
        let tries = [i16::MIN, -1, 0, 1, 3, 4, i16::MAX];
        let made = tries.map(|tries| {
            crate::queries::outbox::Try::new(tries, three).map(crate::queries::outbox::Try::get)
        });
        assert_eq!(made, [None, None, None, Some(1), Some(3), None, None]);
        assert_eq!(crate::queries::outbox::Try::new(1, three).unwrap().policy(), three);
    }

    #[test]
    fn a_message_id_is_a_positive_integer_in_digits() {
        let parsed =
            ["1", "42", "9223372036854775807"].map(crate::queries::outbox::MessageId::parse);
        assert_eq!(parsed.map(|id| id.map(|id| *id)), [Some(1), Some(42), Some(i64::MAX)]);
        let refused = ["", "0", "-1", "+1", " 1", "1 ", "1.0", "9223372036854775808", "a"];
        for text in refused {
            assert_eq!(crate::queries::outbox::MessageId::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_claim_expires_buries_releases_and_claims_sixty_four_at_most() {
        assert_eq!(crate::queries::outbox::EXPIRED_MAX.get(), 64);
        assert_eq!(crate::queries::outbox::BURIED_MAX.get(), 64);
        assert_eq!(crate::queries::outbox::RELEASED_MAX.get(), 64);
        assert_eq!(crate::queries::outbox::CLAIMED_MAX.get(), 64);
    }

    #[test]
    fn rooms_are_unique_non_empty_addresses_with_room_within_the_claim_bounds() {
        let first = crate::queries::outbox::Address::new("first");
        let second = crate::queries::outbox::Address::new("second");
        let concurrent = |rows: u16| {
            crate::queries::outbox::Room::Open(crate::queries::outbox::OpenRoom::Concurrent(
                std::num::NonZeroU16::new(rows).unwrap(),
            ))
        };
        let serial = crate::queries::outbox::Room::Open(crate::queries::outbox::OpenRoom::Serial);
        let full = crate::queries::outbox::Room::Full;
        let entry = |address, room| crate::queries::outbox::AddressRoom { address, room };

        assert!(crate::queries::outbox::Rooms::new(vec![entry(first, concurrent(64))]).is_ok());
        assert!(
            crate::queries::outbox::Rooms::new(vec![entry(first, serial), entry(second, full)])
                .is_ok()
        );
        let refused = [
            (
                vec![],
                crate::queries::outbox::RoomsError::Empty,
                "a claim of no address claims nothing",
            ),
            (
                vec![entry(first, full)],
                crate::queries::outbox::RoomsError::AllFull,
                "a claim with no room claims nothing",
            ),
            (
                vec![entry(first, serial), entry(first, full)],
                crate::queries::outbox::RoomsError::SameAddress(first),
                "first named twice",
            ),
            (
                vec![entry(first, concurrent(65))],
                crate::queries::outbox::RoomsError::TooManyRows(65),
                "65 rows requested, past 64",
            ),
            (
                vec![entry(first, concurrent(64)), entry(second, serial)],
                crate::queries::outbox::RoomsError::TooManyRows(65),
                "65 rows requested, past 64",
            ),
        ];
        for (entries, expected, said) in refused {
            let error = crate::queries::outbox::Rooms::new(entries).unwrap_err();
            assert_eq!(error, expected);
            assert_eq!(error.to_string(), said);
        }
        let too_many: Vec<_> =
            (0..=crate::queries::outbox::ADDRESSES_MAX).map(|_| entry(first, serial)).collect();
        let error = crate::queries::outbox::Rooms::new(too_many).unwrap_err();
        assert_eq!(
            error,
            crate::queries::outbox::RoomsError::TooManyAddresses(
                crate::queries::outbox::ADDRESSES_MAX + 1
            )
        );
        assert_eq!(error.to_string(), "65 addresses, past 64");
    }

    #[test]
    fn only_a_unique_violation_on_outbox_serial_claimed_maps_to_a_serialization_failure() {
        #[derive(Debug)]
        struct Constraint {
            message: String,
            name: Option<&'static str>,
        }

        impl diesel::result::DatabaseErrorInformation for Constraint {
            fn message(&self) -> &str {
                &self.message
            }

            fn details(&self) -> Option<&str> {
                None
            }

            fn hint(&self) -> Option<&str> {
                None
            }

            fn table_name(&self) -> Option<&str> {
                Some("outbox")
            }

            fn column_name(&self) -> Option<&str> {
                None
            }

            fn constraint_name(&self) -> Option<&str> {
                self.name
            }

            fn statement_position(&self) -> Option<i32> {
                None
            }
        }

        let error = |kind, name| {
            crate::Error::Query(diesel::result::Error::DatabaseError(
                kind,
                Box::new(Constraint { message: String::from("conflict"), name }),
            ))
        };

        let serial = error(
            diesel::result::DatabaseErrorKind::UniqueViolation,
            Some("outbox_serial_claimed"),
        );
        assert!(
            crate::queries::outbox::map_serial_claim_conflict(serial).is_serialization_failure()
        );

        let other_unique =
            error(diesel::result::DatabaseErrorKind::UniqueViolation, Some("outbox_pkey"));
        assert!(
            !crate::queries::outbox::map_serial_claim_conflict(other_unique)
                .is_serialization_failure()
        );

        let check =
            error(diesel::result::DatabaseErrorKind::CheckViolation, Some("outbox_serial_claimed"));
        assert!(
            !crate::queries::outbox::map_serial_claim_conflict(check).is_serialization_failure()
        );
    }

    #[test]
    fn a_list_of_the_dead_takes_a_hundred_at_most() {
        assert_eq!(crate::queries::outbox::DEAD_LISTED_MAX.get(), 100);
    }

    #[test]
    fn list_dead_metadata_omits_payload_and_last_error_from_sql_projection() {
        let cursor = Some(crate::queries::outbox::MessageId::new(
            crate::types::PositiveBigint::try_from(42).unwrap(),
        ));
        for address in [None, Some(crate::queries::outbox::Address::new("melt-pay"))] {
            for after in [None, cursor] {
                let metadata_sql = diesel::debug_query::<diesel::pg::Pg, _>(
                    &super::list_dead_metadata_query(address, after),
                )
                .to_string();
                assert!(
                    !metadata_sql.contains("\"payload\""),
                    "unexpected payload column in SQL: {metadata_sql}"
                );
                assert!(
                    !metadata_sql.contains("\"last_error\""),
                    "unexpected last_error column in SQL: {metadata_sql}"
                );
                for expected in [
                    "\"outbox\".\"id\"",
                    "\"outbox\".\"address\"",
                    "\"outbox\".\"created_at\"",
                    "\"outbox\".\"dead_at\"",
                    "\"outbox\".\"attempts\"",
                    "\"outbox\".\"tries_max\"",
                    "\"outbox\".\"revivals\"",
                    "\"outbox\".\"expires_at\"",
                    "\"outbox\".\"kind\"",
                ] {
                    assert!(
                        metadata_sql.contains(expected),
                        "missing {expected} in SQL: {metadata_sql}"
                    );
                }

                let full_sql = diesel::debug_query::<diesel::pg::Pg, _>(&super::list_dead_query(
                    address, after,
                ))
                .to_string();
                assert!(full_sql.contains("\"outbox\".\"payload\""), "{full_sql}");
                assert!(full_sql.contains("\"outbox\".\"last_error\""), "{full_sql}");
            }
        }
    }

    fn dead_metadata_row(
        id: i64,
        address: &str,
        created_at: time::OffsetDateTime,
        dead_at: time::OffsetDateTime,
        attempts: i16,
        tries_max: i16,
        expires_at: Option<time::OffsetDateTime>,
    ) -> super::DeadMetadataRow {
        let kind = match expires_at {
            Some(_) => super::StoredKind::Expiring,
            None => super::StoredKind::Lasting,
        };
        super::DeadMetadataRow {
            id: super::MessageId::new(crate::types::PositiveBigint::try_from(id).unwrap()),
            address: super::AddressText(address.to_owned()),
            created_at,
            dead_at,
            attempts: crate::types::NonNegativeSmallint::try_from(attempts).unwrap(),
            tries_max: crate::types::PositiveSmallint::try_from(tries_max).unwrap(),
            revivals: crate::types::NonNegativeInteger::try_from(0).unwrap(),
            expires_at,
            kind,
        }
    }

    #[test]
    fn dead_metadata_row_maps_valid_lasting_and_expiring_rows() {
        let sent = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let dead = sent + time::Duration::seconds(5);
        let expires = dead + time::Duration::seconds(1);

        let lasting =
            dead_metadata_row(1, "melt-pay", sent, dead, 12, 12, None).into_dead_metadata();
        assert_eq!(lasting.attempts.get(), 12);
        assert_eq!(lasting.expiry, super::Expiry::Lasting);

        let expiring =
            dead_metadata_row(2, "melt-pay", sent, dead, 3, 3, Some(expires)).into_dead_metadata();
        assert_eq!(expiring.attempts.get(), 3);
        assert_eq!(expiring.expiry, super::Expiry::Expiring(expires));
    }

    #[test]
    #[should_panic = "a dead message short of its last try"]
    fn dead_metadata_row_refuses_attempts_short_of_tries_max() {
        let at = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let _ = dead_metadata_row(1, "melt-pay", at, at, 1, 2, None).into_dead_metadata();
    }

    #[test]
    #[should_panic = "before created_at"]
    fn dead_metadata_row_refuses_dead_at_before_created_at() {
        let sent = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let before = sent - time::Duration::seconds(1);
        let _ = dead_metadata_row(1, "melt-pay", sent, before, 1, 1, None).into_dead_metadata();
    }

    #[test]
    #[should_panic = "not before expires_at"]
    fn dead_metadata_row_refuses_dead_at_at_or_after_expires_at() {
        let sent = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let expires = sent + time::Duration::seconds(10);
        let _ = dead_metadata_row(1, "melt-pay", sent, expires, 1, 1, Some(expires))
            .into_dead_metadata();
    }

    #[test]
    #[should_panic = "invalid outbox address"]
    fn dead_metadata_row_refuses_invalid_address() {
        let at = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let _ = dead_metadata_row(1, "BAD_ADDRESS", at, at, 1, 1, None).into_dead_metadata();
    }

    #[test]
    fn check_dead_page_invariants_accepts_valid_pages() {
        let at = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let address = super::Address::new("melt-pay");
        let after = super::MessageId::new(crate::types::PositiveBigint::try_from(10).unwrap());
        let rows: Vec<_> = (11..=110)
            .map(|id| dead_metadata_row(id, "melt-pay", at, at, 1, 1, None).into_dead_metadata())
            .collect();
        super::check_dead_page_invariants(&rows, true, Some(address), Some(after), |dead| {
            (dead.id, dead.address.as_str())
        });
        super::check_dead_page_invariants(&rows[..2], false, None, None, |dead| {
            (dead.id, dead.address.as_str())
        });
        super::check_dead_page_invariants(&rows[..0], false, Some(address), Some(after), |dead| {
            (dead.id, dead.address.as_str())
        });
    }

    #[test]
    #[should_panic = "has_more set on a short page"]
    fn check_dead_page_invariants_refuses_has_more_on_short_page() {
        let at = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let rows = vec![dead_metadata_row(1, "melt-pay", at, at, 1, 1, None).into_dead_metadata()];
        super::check_dead_page_invariants(&rows, true, None, None, |dead| {
            (dead.id, dead.address.as_str())
        });
    }

    #[test]
    #[should_panic = "is not after"]
    fn check_dead_page_invariants_refuses_row_at_or_before_cursor() {
        let at = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let after = super::MessageId::new(crate::types::PositiveBigint::try_from(5).unwrap());
        let rows = vec![dead_metadata_row(5, "melt-pay", at, at, 1, 1, None).into_dead_metadata()];
        super::check_dead_page_invariants(&rows, false, None, Some(after), |dead| {
            (dead.id, dead.address.as_str())
        });
    }

    #[test]
    #[should_panic = "expected address"]
    fn check_dead_page_invariants_refuses_mismatched_address() {
        let at = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let expected = super::Address::new("melt-pay");
        let rows =
            vec![dead_metadata_row(1, "other-handler", at, at, 1, 1, None).into_dead_metadata()];
        super::check_dead_page_invariants(&rows, false, Some(expected), None, |dead| {
            (dead.id, dead.address.as_str())
        });
    }

    #[test]
    fn a_count_gives_as_many_addresses_as_a_release_takes() {
        assert_eq!(crate::queries::outbox::COUNTED_ADDRESSES_MAX.get(), 64);
        assert_eq!(
            usize::from(crate::queries::outbox::COUNTED_ADDRESSES_MAX.get()),
            crate::queries::outbox::ADDRESSES_MAX
        );
    }

    #[test]
    fn a_time_to_live_is_whole_seconds_from_a_second_to_a_week() {
        let least = std::time::Duration::from_secs(1);
        assert_eq!(crate::queries::outbox::TimeToLive::new(least).get(), least);
        let most = std::time::Duration::from_hours(168);
        assert_eq!(crate::queries::outbox::TimeToLive::new(most).get(), most);
    }

    #[test]
    #[should_panic = "a time to live of a second at least"]
    fn no_time_to_live_is_refused() {
        let _ = crate::queries::outbox::TimeToLive::new(std::time::Duration::ZERO);
    }

    #[test]
    #[should_panic = "a time to live of a week at most"]
    fn a_time_to_live_past_a_week_is_refused() {
        let _ = crate::queries::outbox::TimeToLive::new(
            std::time::Duration::from_hours(168) + std::time::Duration::from_secs(1),
        );
    }

    #[test]
    #[should_panic = "a time to live is whole seconds"]
    fn a_time_to_live_of_part_of_a_second_is_refused() {
        let _ = crate::queries::outbox::TimeToLive::new(
            std::time::Duration::from_secs(2) + std::time::Duration::from_nanos(1),
        );
    }

    #[test]
    fn a_failure_puts_back_until_the_expiry_or_the_last_try_whichever_comes_first() {
        let now = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        let (first, last) = (
            crate::queries::outbox::Try::new(1, crate::queries::outbox::Policy::DEFAULT).unwrap(),
            crate::queries::outbox::Try::new(12, crate::queries::outbox::Policy::DEFAULT).unwrap(),
        );
        let next = now + time::Duration::SECOND;
        let micro = time::Duration::MICROSECOND;
        let lasting = crate::queries::outbox::Expiry::Lasting;
        let expiring = crate::queries::outbox::Expiry::Expiring;

        assert_eq!(
            crate::queries::outbox::after_failure(first, lasting, now),
            crate::queries::outbox::AfterFailure::Retry { at: next }
        );
        assert_eq!(
            crate::queries::outbox::after_failure(last, lasting, now),
            crate::queries::outbox::AfterFailure::Dead
        );
        let retried = crate::queries::outbox::after_failure(first, expiring(next + micro), now);
        assert_eq!(retried, crate::queries::outbox::AfterFailure::Retry { at: next });
        assert_eq!(
            crate::queries::outbox::after_failure(first, expiring(next), now),
            crate::queries::outbox::AfterFailure::Expired { by: next }
        );
        assert_eq!(
            crate::queries::outbox::after_failure(first, expiring(now - micro), now),
            crate::queries::outbox::AfterFailure::Expired { by: next }
        );
        assert_eq!(
            crate::queries::outbox::after_failure(last, expiring(now + micro), now),
            crate::queries::outbox::AfterFailure::Dead
        );
        assert_eq!(
            crate::queries::outbox::after_failure(last, expiring(now), now),
            crate::queries::outbox::AfterFailure::Expired { by: now }
        );
    }

    #[test]
    fn an_expiry_comes_from_a_matching_kind_and_timestamp() {
        let id =
            crate::queries::outbox::MessageId(crate::types::PositiveBigint::try_from(1).unwrap());
        let at = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        assert_eq!(
            crate::queries::outbox::Expiry::from_columns(
                id,
                crate::queries::outbox::StoredKind::Lasting,
                None
            ),
            crate::queries::outbox::Expiry::Lasting
        );
        assert_eq!(
            crate::queries::outbox::Expiry::from_columns(
                id,
                crate::queries::outbox::StoredKind::Expiring,
                Some(at)
            ),
            crate::queries::outbox::Expiry::Expiring(at)
        );
    }

    #[test]
    #[should_panic = "an expiry at"]
    fn a_lasting_message_with_an_expiry_is_refused() {
        let id =
            crate::queries::outbox::MessageId(crate::types::PositiveBigint::try_from(1).unwrap());
        let _ = crate::queries::outbox::Expiry::from_columns(
            id,
            crate::queries::outbox::StoredKind::Lasting,
            Some(time::OffsetDateTime::UNIX_EPOCH),
        );
    }

    #[test]
    #[should_panic = "an expiring message with no expiry"]
    fn an_expiring_message_with_no_expiry_is_refused() {
        let id =
            crate::queries::outbox::MessageId(crate::types::PositiveBigint::try_from(1).unwrap());
        let _ = crate::queries::outbox::Expiry::from_columns(
            id,
            crate::queries::outbox::StoredKind::Expiring,
            None,
        );
    }

    #[test]
    fn a_stored_kind_reads_its_labels_and_refuses_others() {
        let lookup = || std::num::NonZeroU32::MIN;
        let read = |bytes: &'static [u8]| {
            let value = diesel::pg::PgValue::new(bytes, &lookup);
            <crate::queries::outbox::StoredKind as diesel::deserialize::FromSql<
                crate::schema::sql_types::OutboxKind,
                diesel::pg::Pg,
            >>::from_sql(value)
        };
        assert_eq!(read(b"expiring").unwrap(), crate::queries::outbox::StoredKind::Expiring);
        assert_eq!(read(b"lasting").unwrap(), crate::queries::outbox::StoredKind::Lasting);
        let error = read(b"forever").unwrap_err().to_string();
        assert_eq!(error, "an outbox_kind of \"forever\"");
    }

    #[test]
    fn a_message_id_from_sql_refuses_non_positive_values() {
        let lookup = || std::num::NonZeroU32::MIN;
        let read = |id: i64| {
            let bytes = id.to_be_bytes();
            let value = diesel::pg::PgValue::new(&bytes, &lookup);
            <crate::queries::outbox::MessageId as diesel::deserialize::FromSql<
                diesel::sql_types::BigInt,
                diesel::pg::Pg,
            >>::from_sql(value)
        };
        assert_eq!(*read(1).unwrap(), 1);
        for invalid in [0, -1, i64::MIN] {
            let error = read(invalid).unwrap_err().to_string();
            assert_eq!(error, "an outbox id that is not positive", "{invalid}");
        }
    }

    #[test]
    fn a_claim_holds_for_a_hundred_and_thirty_seconds() {
        assert_eq!(crate::queries::outbox::CLAIM_FOR, std::time::Duration::from_secs(130));
    }

    #[test]
    #[should_panic = "claim token"]
    fn a_claim_update_refuses_a_token_from_another_time() {
        let now = database_runtime::testing::transaction_at(
            time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1),
        );
        let earlier = database_runtime::testing::transaction_at(
            time::OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(59),
        );
        let token = crate::types::Uuidv7::new(earlier);
        let _ = crate::queries::outbox::claim_update(
            now,
            token,
            crate::queries::outbox::Concurrency::Concurrent,
        );
    }

    #[test]
    fn a_payload_is_64_kib_of_json_at_most() {
        assert_eq!(crate::queries::outbox::PAYLOAD_SIZE_MAX, 65_536);
        let most = serde_json::Value::String("x".repeat(65_534));
        assert_eq!(&*crate::queries::outbox::Payload::new(most.clone()).unwrap(), &most);
        let past = serde_json::Value::String("x".repeat(65_535));
        let past = crate::queries::outbox::Payload::new(past).unwrap_err();
        assert_eq!(past, crate::queries::outbox::PayloadTooLarge(65_537));
        assert_eq!(past.to_string(), "a payload of 65537 bytes, past the 65536 at most");
    }

    #[test]
    fn a_cut_is_text_that_the_column_takes() {
        assert_eq!(&*crate::queries::outbox::OutboxError::cut("refused"), "refused");
        assert_eq!(&*crate::queries::outbox::OutboxError::cut("a\0b"), "a\u{FFFD}b");
        assert_eq!(&*crate::queries::outbox::OutboxError::cut(""), "an error with no message");
        let long = "x".repeat(crate::queries::outbox::ERROR_SIZE_MAX + 1);
        assert_eq!(
            &*crate::queries::outbox::OutboxError::cut(&long),
            &long[..crate::queries::outbox::ERROR_SIZE_MAX]
        );
        let across = format!("{}é", "x".repeat(crate::queries::outbox::ERROR_SIZE_MAX - 1));
        assert_eq!(
            &*crate::queries::outbox::OutboxError::cut(&across),
            &across[..crate::queries::outbox::ERROR_SIZE_MAX - 1]
        );
    }
}
