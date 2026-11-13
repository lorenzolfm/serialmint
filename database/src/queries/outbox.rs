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

pub const TRIES_MAX: i16 = 12;

pub const HANDLING_MAX: std::time::Duration = std::time::Duration::from_secs(10);

pub const CLAIM_FOR: std::time::Duration =
    std::time::Duration::from_secs(HANDLING_MAX.as_secs() + 60);

#[expect(clippy::as_conversions, reason = "a u8 to a u64, which widens, as `From` isn't const")]
const _: () = assert!(
    CLAIM_FOR.as_secs()
        > HANDLING_MAX.as_secs()
            + crate::TRANSACTION_TIMEOUT.as_secs() * (crate::ATTEMPTS_MAX as u64)
);

pub const BACKOFF_FIRST: std::time::Duration = std::time::Duration::from_secs(1);

pub const BACKOFF_MAX: std::time::Duration = std::time::Duration::from_mins(10);

pub const ADDRESSES_MAX: usize = 64;

pub const EXPIRED_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(64).unwrap();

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Try(i16);

impl Try {
    #[must_use]
    pub fn new(tries: i16) -> Option<Self> {
        (1..=TRIES_MAX).contains(&tries).then_some(Self(tries))
    }

    #[must_use]
    pub const fn get(self) -> i16 {
        self.0
    }

    #[must_use]
    pub fn pause(self) -> Option<std::time::Duration> {
        if self.0 == TRIES_MAX {
            return None;
        }
        let doublings = u32::from(self.0.unsigned_abs() - 1);
        let pause = 2_u32.checked_pow(doublings).and_then(|times| BACKOFF_FIRST.checked_mul(times));
        let pause = pause.map_or(BACKOFF_MAX, |pause| pause.min(BACKOFF_MAX));
        assert!(pause >= BACKOFF_FIRST && pause <= BACKOFF_MAX, "{pause:?}");
        Some(pause)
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

impl diesel::serialize::ToSql<crate::schema::sql_types::OutboxAddress, diesel::pg::Pg> for Address {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Text, diesel::pg::Pg>::to_sql(
            self.0,
            &mut out.reborrow(),
        )
    }
}

#[derive(Debug, diesel::deserialize::FromSqlRow)]
struct AddressText(String);

impl diesel::deserialize::FromSql<crate::schema::sql_types::OutboxAddress, diesel::pg::Pg>
    for AddressText
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        diesel::deserialize::FromSql::<diesel::sql_types::Text, diesel::pg::Pg>::from_sql(bytes)
            .map(Self)
    }
}

#[derive(
    Debug, Clone, PartialEq, diesel::expression::AsExpression, diesel::deserialize::FromSqlRow,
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

    #[must_use]
    pub fn into_value(self) -> serde_json::Value {
        self.0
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

impl diesel::serialize::ToSql<diesel::sql_types::Jsonb, diesel::pg::Pg> for Payload {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Jsonb, diesel::pg::Pg>::to_sql(
            &self.0,
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<diesel::sql_types::Jsonb, diesel::pg::Pg> for Payload {
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        diesel::deserialize::FromSql::<diesel::sql_types::Jsonb, diesel::pg::Pg>::from_sql(bytes)
            .map(Self)
    }
}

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
pub struct MessageId(i64);

impl std::ops::Deref for MessageId {
    type Target = i64;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl diesel::deserialize::FromSql<diesel::sql_types::BigInt, diesel::pg::Pg> for MessageId {
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        diesel::deserialize::FromSql::<diesel::sql_types::BigInt, diesel::pg::Pg>::from_sql(bytes)
            .map(Self)
    }
}

impl diesel::serialize::ToSql<diesel::sql_types::BigInt, diesel::pg::Pg> for MessageId {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::BigInt, diesel::pg::Pg>::to_sql(
            &self.0,
            &mut out.reborrow(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, diesel::expression::AsExpression)]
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

impl diesel::serialize::ToSql<crate::schema::sql_types::OutboxError, diesel::pg::Pg>
    for OutboxError
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Text, diesel::pg::Pg>::to_sql(
            self.0.as_str(),
            &mut out.reborrow(),
        )
    }
}

diesel::infix_operator!(
    Plus,
    " + ",
    crate::schema::sql_types::NonNegativeSmallint,
    backend: diesel::pg::Pg
);

fn tries_max() -> crate::types::NonNegativeSmallint {
    crate::types::NonNegativeSmallint::try_from(TRIES_MAX)
        .unwrap_or_else(|_| unreachable!("{TRIES_MAX}"))
}

pub async fn send(
    connection: &mut crate::WriteConnection<'_>,
    address: Address,
    payload: &Payload,
    time_to_live: Option<TimeToLive>,
) -> Result<MessageId, crate::Error> {
    let now = connection.now();
    let none_yet =
        crate::types::NonNegativeSmallint::try_from(0).unwrap_or_else(|_| unreachable!());
    let expires_at = time_to_live.map(|time_to_live| now.get() + time_to_live.get());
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
    ));
    insert.returning(crate::schema::outbox::id).get_one(connection).await
}

#[derive(Debug, Clone, PartialEq)]
pub struct Claimed {
    id: MessageId,
    address: Address,
    payload: Payload,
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
    pub const fn hold(&self) -> Hold {
        self.hold
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hold {
    id: MessageId,
    token: crate::types::Uuidv7,
    tries: Try,
    expires_at: Option<time::OffsetDateTime>,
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
    expires_at: Option<time::OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub now: time::OffsetDateTime,
    pub messages: Vec<Claimed>,
    pub expired: Vec<Expired>,
    pub buried: usize,
    pub next_due: Option<time::OffsetDateTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expired {
    pub id: MessageId,
    pub address: Address,
}

pub async fn claim(
    connection: &mut crate::WriteConnection<'_>,
    addresses: &[Address],
    batch: std::num::NonZeroU16,
) -> Result<Claim, crate::Error> {
    assert!(!addresses.is_empty(), "a claim of no address claims nothing");
    assert!(addresses.len() <= ADDRESSES_MAX, "{} addresses", addresses.len());
    let now = connection.now();
    let expired = expire(connection, addresses).await?;
    let buried = bury_lapsed(connection, addresses, batch).await?;

    let token = crate::types::Uuidv7::new(now);
    let due = diesel::alias!(crate::schema::outbox as due);
    let available_at = due.field(crate::schema::outbox::available_at);
    let ids = due
        .select(due.field(crate::schema::outbox::id))
        .filter(due.field(crate::schema::outbox::dead_at).is_null())
        .filter(due.field(crate::schema::outbox::expired_at).is_null())
        .filter(available_at.le(now))
        .filter(
            due.field(crate::schema::outbox::expires_at)
                .is_null()
                .or(due.field(crate::schema::outbox::expires_at).gt(now)),
        )
        .filter(due.field(crate::schema::outbox::attempts).lt(tries_max()))
        .filter(due.field(crate::schema::outbox::address).eq_any(addresses))
        .order(available_at)
        .limit(i64::from(batch.get()))
        .for_update()
        .skip_locked();
    let one = crate::types::NonNegativeSmallint::try_from(1).unwrap_or_else(|_| unreachable!());
    let take =
        diesel::update(crate::schema::outbox::table.filter(crate::schema::outbox::id.eq_any(ids)))
            .set((
                crate::schema::outbox::attempts.eq(Plus::new(
                    crate::schema::outbox::attempts,
                    one.into_sql::<crate::schema::sql_types::NonNegativeSmallint>(),
                )),
                crate::schema::outbox::available_at.eq(now.get() + CLAIM_FOR),
                crate::schema::outbox::claim.eq(Some(token)),
            ));
    let rows: Vec<ClaimedRow> =
        take.returning(ClaimedRow::as_returning()).get_at_most(connection, batch.get()).await?;
    let messages = rows.into_iter().map(|row| claimed(row, addresses, token)).collect();

    let next_due = first_due(connection, addresses).await?;
    Ok(Claim { now: now.get(), messages, expired, buried, next_due })
}

fn claimed(row: ClaimedRow, addresses: &[Address], token: crate::types::Uuidv7) -> Claimed {
    let ClaimedRow { id, address, payload, attempts, expires_at } = row;
    let address = named(id, &address, addresses);
    let Some(tries) = Try::new(*attempts) else {
        unreachable!("{id:?}: try {}", *attempts);
    };
    Claimed { id, address, payload, hold: Hold { id, token, tries, expires_at } }
}

fn named(id: MessageId, address: &AddressText, addresses: &[Address]) -> Address {
    let Some(named) = addresses.iter().copied().find(|named| named.get() == address.0) else {
        unreachable!("{id:?}: a statement of {addresses:?} took a message to {:?}", address.0);
    };
    named
}

async fn expire(
    connection: &mut crate::WriteConnection<'_>,
    addresses: &[Address],
) -> Result<Vec<Expired>, crate::Error> {
    let now = connection.now();
    let stale = diesel::alias!(crate::schema::outbox as stale);
    let ids = stale
        .select(stale.field(crate::schema::outbox::id))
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
    let rows: Vec<ExpiredRow> = end
        .returning(ExpiredRow::as_returning())
        .get_at_most(connection, EXPIRED_MAX.get())
        .await?;
    let expired = rows
        .into_iter()
        .map(|ExpiredRow { id, address }| Expired { id, address: named(id, &address, addresses) });
    Ok(expired.collect())
}

#[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::outbox, check_for_backend(diesel::pg::Pg))]
struct ExpiredRow {
    id: MessageId,
    address: AddressText,
}

async fn bury_lapsed(
    connection: &mut crate::WriteConnection<'_>,
    addresses: &[Address],
    batch: std::num::NonZeroU16,
) -> Result<usize, crate::Error> {
    let now = connection.now();
    let lapsed = diesel::alias!(crate::schema::outbox as lapsed);
    let ids = lapsed
        .select(lapsed.field(crate::schema::outbox::id))
        .filter(lapsed.field(crate::schema::outbox::dead_at).is_null())
        .filter(lapsed.field(crate::schema::outbox::expired_at).is_null())
        .filter(lapsed.field(crate::schema::outbox::available_at).le(now))
        .filter(
            lapsed
                .field(crate::schema::outbox::expires_at)
                .is_null()
                .or(lapsed.field(crate::schema::outbox::expires_at).gt(now)),
        )
        .filter(lapsed.field(crate::schema::outbox::attempts).ge(tries_max()))
        .filter(lapsed.field(crate::schema::outbox::address).eq_any(addresses))
        .limit(i64::from(batch.get()))
        .for_update()
        .skip_locked();
    let error =
        OutboxError::cut("the claim of its last try lapsed, as its worker died or ran past it");
    let bury =
        diesel::update(crate::schema::outbox::table.filter(crate::schema::outbox::id.eq_any(ids)))
            .set((
                crate::schema::outbox::dead_at.eq(Some(now)),
                crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
                crate::schema::outbox::last_error.eq(Some(error)),
            ));
    bury.execute_at_most(connection, usize::from(batch.get())).await
}

async fn first_due(
    connection: &mut crate::WriteConnection<'_>,
    addresses: &[Address],
) -> Result<Option<time::OffsetDateTime>, crate::Error> {
    let now = connection.now();
    let never_expires = || crate::schema::outbox::expires_at.is_null();
    let first = crate::schema::outbox::table
        .select(crate::schema::outbox::available_at)
        .filter(crate::schema::outbox::dead_at.is_null())
        .filter(crate::schema::outbox::expired_at.is_null())
        .filter(never_expires().or(
            crate::schema::outbox::expires_at.gt(crate::schema::outbox::available_at.nullable()),
        ))
        .filter(never_expires().or(crate::schema::outbox::expires_at.gt(now)))
        .filter(crate::schema::outbox::address.eq_any(addresses))
        .order(crate::schema::outbox::available_at)
        .load_page(connection, std::num::NonZeroU16::MIN)
        .await?;
    Ok(first.into_rows().into_iter().next())
}

pub async fn finish(
    connection: &mut crate::WriteConnection<'_>,
    hold: Hold,
) -> Result<bool, crate::Error> {
    let ours = crate::schema::outbox::table
        .find(hold.id)
        .filter(crate::schema::outbox::claim.eq(hold.token));
    diesel::delete(ours).execute_at_most_one(connection).await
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
    Expired,
}

fn after_failure(
    tries: Try,
    expires_at: Option<time::OffsetDateTime>,
    now: time::OffsetDateTime,
) -> AfterFailure {
    let next = tries.pause().map(|pause| now + pause);
    let ends_at = next.unwrap_or(now);
    let before_expiry = expires_at.is_none_or(|expires_at| ends_at < expires_at);
    let after = if before_expiry {
        next.map_or(AfterFailure::Dead, |at| AfterFailure::Retry { at })
    } else {
        AfterFailure::Expired
    };
    if let AfterFailure::Retry { at } = after {
        assert!(at > now, "a retry at {at}, at {now}");
        if let Some(expires_at) = expires_at {
            assert!(at < expires_at, "a retry at {at}, past its expiry at {expires_at}");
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
        .filter(crate::schema::outbox::claim.eq(hold.token));
    let (put, ended) = match after_failure(hold.tries, hold.expires_at, now.get()) {
        AfterFailure::Retry { at } => {
            let back = diesel::update(ours).set((
                crate::schema::outbox::available_at.eq(at),
                crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
                crate::schema::outbox::last_error.eq(Some(error)),
            ));
            (back.execute_at_most_one(connection).await?, PutBack::Retry { at })
        },
        AfterFailure::Dead => {
            let bury = diesel::update(ours).set((
                crate::schema::outbox::dead_at.eq(Some(now)),
                crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
                crate::schema::outbox::last_error.eq(Some(error)),
            ));
            (bury.execute_at_most_one(connection).await?, PutBack::Dead)
        },
        AfterFailure::Expired => {
            let end = diesel::update(ours).set((
                crate::schema::outbox::expired_at.eq(Some(now)),
                crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
                crate::schema::outbox::last_error.eq(Some(error)),
            ));
            (end.execute_at_most_one(connection).await?, PutBack::Expired)
        },
    };
    Ok(if put { ended } else { PutBack::Lost })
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
    let live = || {
        crate::schema::outbox::table
            .filter(crate::schema::outbox::dead_at.is_null())
            .filter(crate::schema::outbox::expired_at.is_null())
    };
    let most_first = || (diesel::dsl::count_star().desc(), crate::schema::outbox::address);
    let waiting = live()
        .filter(crate::schema::outbox::address.eq_any(addresses))
        .group_by(crate::schema::outbox::address);
    let waiting = waiting.select(AddressCountRow::as_select()).order(most_first());
    let waiting = waiting.load_page(connection, COUNTED_ADDRESSES_MAX).await?;
    assert!(waiting.more_after().is_none(), "{} addresses waiting", waiting.rows().len());
    let unhandled = live()
        .filter(crate::schema::outbox::address.ne_all(addresses))
        .group_by(crate::schema::outbox::address);
    let unhandled = unhandled.select(AddressCountRow::as_select()).order(most_first());
    let unhandled = unhandled.load_page(connection, COUNTED_ADDRESSES_MAX).await?;
    let dead = crate::schema::outbox::table
        .filter(crate::schema::outbox::dead_at.is_not_null())
        .group_by(crate::schema::outbox::address);
    let dead = dead.select(AddressCountRow::as_select()).order(most_first());
    let dead = dead.load_page(connection, COUNTED_ADDRESSES_MAX).await?;
    let expired = crate::schema::outbox::table
        .filter(crate::schema::outbox::expired_at.is_not_null())
        .group_by(crate::schema::outbox::address);
    let expired = expired.select(AddressCountRow::as_select()).order(most_first());
    let expired = expired.load_page(connection, COUNTED_ADDRESSES_MAX).await?;

    let more = [&unhandled, &dead, &expired].iter().any(|page| page.more_after().is_some());
    let counted = |page: crate::Page<AddressCountRow>| {
        page.into_rows().into_iter().map(address_count).collect()
    };
    Ok(Counts {
        waiting: counted(waiting),
        unhandled: counted(unhandled),
        dead: counted(dead),
        expired: counted(expired),
        more,
    })
}

fn address_count(row: AddressCountRow) -> AddressCount {
    let AddressCountRow { address, messages } = row;
    let messages = u64::try_from(messages).unwrap_or_else(|_| unreachable!("{messages}"));
    AddressCount { address: address.0, messages }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_pause_doubles_from_a_second_to_ten_minutes_and_none_follows_the_last() {
        let pauses: Vec<_> = (1..=crate::queries::outbox::TRIES_MAX)
            .map(|tries| {
                crate::queries::outbox::Try::new(tries)
                    .unwrap()
                    .pause()
                    .map(|pause| pause.as_secs())
            })
            .collect();
        let doubling = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 600].map(Some);
        assert_eq!(pauses, [&doubling[..], &[None]].concat());
        assert_eq!(crate::queries::outbox::BACKOFF_MAX, std::time::Duration::from_secs(600));
        assert_eq!(crate::queries::outbox::TRIES_MAX, 12);
    }

    #[test]
    fn a_try_is_one_to_the_last() {
        let tries = [
            i16::MIN,
            -1,
            0,
            1,
            crate::queries::outbox::TRIES_MAX,
            crate::queries::outbox::TRIES_MAX + 1,
            i16::MAX,
        ];
        let made = tries.map(|tries| {
            crate::queries::outbox::Try::new(tries).map(crate::queries::outbox::Try::get)
        });
        assert_eq!(
            made,
            [None, None, None, Some(1), Some(crate::queries::outbox::TRIES_MAX), None, None]
        );
    }

    #[test]
    fn a_claim_expires_sixty_four_at_most() {
        assert_eq!(crate::queries::outbox::EXPIRED_MAX.get(), 64);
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
            crate::queries::outbox::Try::new(1).unwrap(),
            crate::queries::outbox::Try::new(crate::queries::outbox::TRIES_MAX).unwrap(),
        );
        let next = now + time::Duration::SECOND;
        let micro = time::Duration::MICROSECOND;

        assert_eq!(
            crate::queries::outbox::after_failure(first, None, now),
            crate::queries::outbox::AfterFailure::Retry { at: next }
        );
        assert_eq!(
            crate::queries::outbox::after_failure(last, None, now),
            crate::queries::outbox::AfterFailure::Dead
        );
        let retried = crate::queries::outbox::after_failure(first, Some(next + micro), now);
        assert_eq!(retried, crate::queries::outbox::AfterFailure::Retry { at: next });
        assert_eq!(
            crate::queries::outbox::after_failure(first, Some(next), now),
            crate::queries::outbox::AfterFailure::Expired
        );
        assert_eq!(
            crate::queries::outbox::after_failure(first, Some(now - micro), now),
            crate::queries::outbox::AfterFailure::Expired
        );
        assert_eq!(
            crate::queries::outbox::after_failure(last, Some(now + micro), now),
            crate::queries::outbox::AfterFailure::Dead
        );
        assert_eq!(
            crate::queries::outbox::after_failure(last, Some(now), now),
            crate::queries::outbox::AfterFailure::Expired
        );
    }

    #[test]
    fn a_claim_holds_for_seventy_seconds() {
        assert_eq!(crate::queries::outbox::CLAIM_FOR, std::time::Duration::from_secs(70));
    }

    #[test]
    fn a_payload_is_64_kib_of_json_at_most() {
        assert_eq!(crate::queries::outbox::PAYLOAD_SIZE_MAX, 65_536);
        let most = serde_json::Value::String("x".repeat(65_534));
        assert_eq!(crate::queries::outbox::Payload::new(most.clone()).unwrap().into_value(), most);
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
