use std::{num::NonZeroU16, ops::Deref, time::Duration};

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    pg::{Pg, PgValue},
    serialize::{self, Output, ToSql},
    sql_types::{BigInt, Jsonb, Text},
};
use time::OffsetDateTime;

use crate::{
    ATTEMPTS_MAX, Error, ReadConnection, TRANSACTION_TIMEOUT, TransactionAt, WriteConnection,
    prelude::*,
    schema::{outbox, sql_types},
    types::{NonNegativeSmallint, Uuidv7},
};

pub const ADDRESS_SIZE_MAX: usize = 64;

pub const ERROR_SIZE_MAX: usize = 1024;

pub const PAYLOAD_SIZE_MAX: usize = 64 * 1024;

pub const TRIES_MAX: i16 = 12;

pub const HANDLING_MAX: Duration = Duration::from_secs(10);

pub const CLAIM_FOR: Duration = Duration::from_secs(HANDLING_MAX.as_secs() + 60);

#[expect(clippy::as_conversions, reason = "a u8 to a u64, which widens, as `From` isn't const")]
const _: () = assert!(
    CLAIM_FOR.as_secs()
        > HANDLING_MAX.as_secs() + TRANSACTION_TIMEOUT.as_secs() * (ATTEMPTS_MAX as u64)
);

pub const BACKOFF_FIRST: Duration = Duration::from_secs(1);

pub const BACKOFF_MAX: Duration = Duration::from_mins(10);

pub const ADDRESSES_MAX: usize = 64;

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
    pub fn pause(self) -> Option<Duration> {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression)]
#[diesel(sql_type = sql_types::OutboxAddress)]
pub struct Address(&'static str);

impl Address {
    #[must_use]
    pub const fn new(address: &'static str) -> Self {
        assert!(Self::is_valid(address), "a message's address is lowercase words joined by '-'");
        Self(address)
    }

    #[must_use]
    pub const fn is_valid(address: &str) -> bool {
        super::is_words(address, ADDRESS_SIZE_MAX)
    }

    #[must_use]
    pub const fn get(self) -> &'static str {
        self.0
    }
}

impl ToSql<sql_types::OutboxAddress, Pg> for Address {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Text, Pg>::to_sql(self.0, &mut out.reborrow())
    }
}

#[derive(Debug, FromSqlRow)]
struct AddressText(String);

impl FromSql<sql_types::OutboxAddress, Pg> for AddressText {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        FromSql::<Text, Pg>::from_sql(bytes).map(Self)
    }
}

#[derive(Debug, Clone, PartialEq, AsExpression, FromSqlRow)]
#[diesel(sql_type = Jsonb)]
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

impl Deref for Payload {
    type Target = serde_json::Value;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ToSql<Jsonb, Pg> for Payload {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Jsonb, Pg>::to_sql(&self.0, &mut out.reborrow())
    }
}

impl FromSql<Jsonb, Pg> for Payload {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        FromSql::<Jsonb, Pg>::from_sql(bytes).map(Self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, AsExpression, FromSqlRow)]
#[diesel(sql_type = BigInt)]
pub struct MessageId(i64);

impl Deref for MessageId {
    type Target = i64;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl FromSql<BigInt, Pg> for MessageId {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        FromSql::<BigInt, Pg>::from_sql(bytes).map(Self)
    }
}

impl ToSql<BigInt, Pg> for MessageId {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<BigInt, Pg>::to_sql(&self.0, &mut out.reborrow())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, AsExpression)]
#[diesel(sql_type = sql_types::OutboxError)]
pub struct OutboxError(String);

impl OutboxError {
    #[must_use]
    pub fn cut(text: &str) -> Self {
        Self(super::cut(text, ERROR_SIZE_MAX))
    }
}

impl Deref for OutboxError {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ToSql<sql_types::OutboxError, Pg> for OutboxError {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Text, Pg>::to_sql(self.0.as_str(), &mut out.reborrow())
    }
}

diesel::infix_operator!(Plus, " + ", sql_types::NonNegativeSmallint, backend: Pg);

fn tries_max() -> NonNegativeSmallint {
    NonNegativeSmallint::try_from(TRIES_MAX).unwrap_or_else(|_| unreachable!("{TRIES_MAX}"))
}

pub async fn send(
    connection: &mut WriteConnection<'_>,
    address: Address,
    payload: &Payload,
) -> Result<MessageId, Error> {
    let now = connection.now();
    let none_yet = NonNegativeSmallint::try_from(0).unwrap_or_else(|_| unreachable!());
    let insert = diesel::insert_into(outbox::table).values((
        outbox::address.eq(address),
        outbox::payload.eq(payload),
        outbox::created_at.eq(now),
        outbox::attempts.eq(none_yet),
        outbox::available_at.eq(now),
        outbox::claim.eq(None::<Uuidv7>),
        outbox::last_error.eq(None::<OutboxError>),
        outbox::dead_at.eq(None::<TransactionAt>),
    ));
    insert.returning(outbox::id).get_one(connection).await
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
    token: Uuidv7,
    tries: Try,
}

impl Hold {
    #[must_use]
    pub const fn id(self) -> MessageId {
        self.id
    }
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = outbox, check_for_backend(diesel::pg::Pg))]
struct ClaimedRow {
    id: MessageId,
    address: AddressText,
    payload: Payload,
    attempts: NonNegativeSmallint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub now: OffsetDateTime,
    pub messages: Vec<Claimed>,
    pub buried: usize,
    pub next_due: Option<OffsetDateTime>,
}

pub async fn claim(
    connection: &mut WriteConnection<'_>,
    addresses: &[Address],
    batch: NonZeroU16,
) -> Result<Claim, Error> {
    assert!(!addresses.is_empty(), "a claim of no address claims nothing");
    assert!(addresses.len() <= ADDRESSES_MAX, "{} addresses", addresses.len());
    let now = connection.now();
    let buried = bury_expired(connection, addresses, batch).await?;

    let token = Uuidv7::new(now);
    let due = diesel::alias!(outbox as due);
    let available_at = due.field(outbox::available_at);
    let ids = due
        .select(due.field(outbox::id))
        .filter(due.field(outbox::dead_at).is_null())
        .filter(available_at.le(now))
        .filter(due.field(outbox::attempts).lt(tries_max()))
        .filter(due.field(outbox::address).eq_any(addresses))
        .order(available_at)
        .limit(i64::from(batch.get()))
        .for_update()
        .skip_locked();
    let one = NonNegativeSmallint::try_from(1).unwrap_or_else(|_| unreachable!());
    let take = diesel::update(outbox::table.filter(outbox::id.eq_any(ids))).set((
        outbox::attempts
            .eq(Plus::new(outbox::attempts, one.into_sql::<sql_types::NonNegativeSmallint>())),
        outbox::available_at.eq(now.get() + CLAIM_FOR),
        outbox::claim.eq(Some(token)),
    ));
    let rows: Vec<ClaimedRow> =
        take.returning(ClaimedRow::as_returning()).get_at_most(connection, batch.get()).await?;
    let messages = rows.into_iter().map(|row| claimed(row, addresses, token)).collect();

    let next_due = first_due(connection, addresses).await?;
    Ok(Claim { now: now.get(), messages, buried, next_due })
}

fn claimed(row: ClaimedRow, addresses: &[Address], token: Uuidv7) -> Claimed {
    let ClaimedRow { id, address, payload, attempts } = row;
    let Some(address) = addresses.iter().copied().find(|named| named.get() == address.0) else {
        unreachable!("{id:?}: a claim of {addresses:?} took a message to {:?}", address.0);
    };
    let Some(tries) = Try::new(*attempts) else {
        unreachable!("{id:?}: try {}", *attempts);
    };
    Claimed { id, address, payload, hold: Hold { id, token, tries } }
}

async fn bury_expired(
    connection: &mut WriteConnection<'_>,
    addresses: &[Address],
    batch: NonZeroU16,
) -> Result<usize, Error> {
    let now = connection.now();
    let expired = diesel::alias!(outbox as expired);
    let ids = expired
        .select(expired.field(outbox::id))
        .filter(expired.field(outbox::dead_at).is_null())
        .filter(expired.field(outbox::available_at).le(now))
        .filter(expired.field(outbox::attempts).ge(tries_max()))
        .filter(expired.field(outbox::address).eq_any(addresses))
        .limit(i64::from(batch.get()))
        .for_update()
        .skip_locked();
    let error =
        OutboxError::cut("the claim of its last try expired, as its worker died or ran past it");
    let bury = diesel::update(outbox::table.filter(outbox::id.eq_any(ids))).set((
        outbox::dead_at.eq(Some(now)),
        outbox::claim.eq(None::<Uuidv7>),
        outbox::last_error.eq(Some(error)),
    ));
    bury.execute_at_most(connection, usize::from(batch.get())).await
}

async fn first_due(
    connection: &mut WriteConnection<'_>,
    addresses: &[Address],
) -> Result<Option<OffsetDateTime>, Error> {
    let first = outbox::table
        .select(outbox::available_at)
        .filter(outbox::dead_at.is_null())
        .filter(outbox::address.eq_any(addresses))
        .order(outbox::available_at)
        .load_page(connection, NonZeroU16::MIN)
        .await?;
    Ok(first.into_rows().into_iter().next())
}

pub async fn finish(connection: &mut WriteConnection<'_>, hold: Hold) -> Result<bool, Error> {
    let ours = outbox::table.find(hold.id).filter(outbox::claim.eq(hold.token));
    diesel::delete(ours).execute_at_most_one(connection).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutBack {
    Retry { at: OffsetDateTime },
    Dead,
    Lost,
}

pub async fn fail(
    connection: &mut WriteConnection<'_>,
    hold: Hold,
    error: &OutboxError,
) -> Result<PutBack, Error> {
    let now = connection.now();
    let ours = outbox::table.find(hold.id).filter(outbox::claim.eq(hold.token));
    if let Some(pause) = hold.tries.pause() {
        let at = now.get() + pause;
        let back = diesel::update(ours).set((
            outbox::available_at.eq(at),
            outbox::claim.eq(None::<Uuidv7>),
            outbox::last_error.eq(Some(error)),
        ));
        let put = back.execute_at_most_one(connection).await?;
        Ok(if put { PutBack::Retry { at } } else { PutBack::Lost })
    } else {
        let bury = diesel::update(ours).set((
            outbox::dead_at.eq(Some(now)),
            outbox::claim.eq(None::<Uuidv7>),
            outbox::last_error.eq(Some(error)),
        ));
        let buried = bury.execute_at_most_one(connection).await?;
        Ok(if buried { PutBack::Dead } else { PutBack::Lost })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub waiting: u64,
    pub unhandled: u64,
    pub dead: u64,
}

pub async fn count_by_state(
    connection: &mut ReadConnection<'_>,
    addresses: &[Address],
) -> Result<Counts, Error> {
    assert!(addresses.len() <= ADDRESSES_MAX, "{} addresses", addresses.len());
    let live = || outbox::table.filter(outbox::dead_at.is_null());
    let waiting = live().filter(outbox::address.eq_any(addresses)).count();
    let waiting: i64 = waiting.load_one(connection).await?;
    let unhandled = live().filter(outbox::address.ne_all(addresses)).count();
    let unhandled: i64 = unhandled.load_one(connection).await?;
    let dead = outbox::table.filter(outbox::dead_at.is_not_null()).count();
    let dead: i64 = dead.load_one(connection).await?;
    let count = |counted: i64| u64::try_from(counted).unwrap_or_else(|_| unreachable!("{counted}"));
    Ok(Counts { waiting: count(waiting), unhandled: count(unhandled), dead: count(dead) })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        BACKOFF_MAX, CLAIM_FOR, ERROR_SIZE_MAX, OutboxError, PAYLOAD_SIZE_MAX, Payload,
        PayloadTooLarge, TRIES_MAX, Try,
    };

    #[test]
    fn the_pause_doubles_from_a_second_to_ten_minutes_and_none_follows_the_last() {
        let pauses: Vec<_> = (1..=TRIES_MAX)
            .map(|tries| Try::new(tries).unwrap().pause().map(|pause| pause.as_secs()))
            .collect();
        let doubling = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 600].map(Some);
        assert_eq!(pauses, [&doubling[..], &[None]].concat());
        assert_eq!(BACKOFF_MAX, Duration::from_secs(600));
        assert_eq!(TRIES_MAX, 12);
    }

    #[test]
    fn a_try_is_one_to_the_last() {
        let tries = [i16::MIN, -1, 0, 1, TRIES_MAX, TRIES_MAX + 1, i16::MAX];
        let made = tries.map(|tries| Try::new(tries).map(Try::get));
        assert_eq!(made, [None, None, None, Some(1), Some(TRIES_MAX), None, None]);
    }

    #[test]
    fn a_claim_holds_for_seventy_seconds() {
        assert_eq!(CLAIM_FOR, Duration::from_secs(70));
    }

    #[test]
    fn a_payload_is_64_kib_of_json_at_most() {
        assert_eq!(PAYLOAD_SIZE_MAX, 65_536);
        let most = serde_json::Value::String("x".repeat(65_534));
        assert_eq!(Payload::new(most.clone()).unwrap().into_value(), most);
        let past = serde_json::Value::String("x".repeat(65_535));
        let past = Payload::new(past).unwrap_err();
        assert_eq!(past, PayloadTooLarge(65_537));
        assert_eq!(past.to_string(), "a payload of 65537 bytes, past the 65536 at most");
    }

    #[test]
    fn a_cut_is_text_that_the_column_takes() {
        assert_eq!(&*OutboxError::cut("refused"), "refused");
        assert_eq!(&*OutboxError::cut("a\0b"), "a\u{FFFD}b");
        assert_eq!(&*OutboxError::cut(""), "an error with no message");
        let long = "x".repeat(ERROR_SIZE_MAX + 1);
        assert_eq!(&*OutboxError::cut(&long), &long[..ERROR_SIZE_MAX]);
        let across = format!("{}é", "x".repeat(ERROR_SIZE_MAX - 1));
        assert_eq!(&*OutboxError::cut(&across), &across[..ERROR_SIZE_MAX - 1]);
    }
}
