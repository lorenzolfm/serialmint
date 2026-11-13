use crate::Run as _;
use diesel::expression::IntoSql as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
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
) -> Result<MessageId, crate::Error> {
    let now = connection.now();
    let none_yet =
        crate::types::NonNegativeSmallint::try_from(0).unwrap_or_else(|_| unreachable!());
    let insert = diesel::insert_into(crate::schema::outbox::table).values((
        crate::schema::outbox::address.eq(address),
        crate::schema::outbox::payload.eq(payload),
        crate::schema::outbox::created_at.eq(now),
        crate::schema::outbox::attempts.eq(none_yet),
        crate::schema::outbox::available_at.eq(now),
        crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
        crate::schema::outbox::last_error.eq(None::<OutboxError>),
        crate::schema::outbox::dead_at.eq(None::<crate::TransactionAt>),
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
}

#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub now: time::OffsetDateTime,
    pub messages: Vec<Claimed>,
    pub buried: usize,
    pub next_due: Option<time::OffsetDateTime>,
}

pub async fn claim(
    connection: &mut crate::WriteConnection<'_>,
    addresses: &[Address],
    batch: std::num::NonZeroU16,
) -> Result<Claim, crate::Error> {
    assert!(!addresses.is_empty(), "a claim of no address claims nothing");
    assert!(addresses.len() <= ADDRESSES_MAX, "{} addresses", addresses.len());
    let now = connection.now();
    let buried = bury_expired(connection, addresses, batch).await?;

    let token = crate::types::Uuidv7::new(now);
    let due = diesel::alias!(crate::schema::outbox as due);
    let available_at = due.field(crate::schema::outbox::available_at);
    let ids = due
        .select(due.field(crate::schema::outbox::id))
        .filter(due.field(crate::schema::outbox::dead_at).is_null())
        .filter(available_at.le(now))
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
    Ok(Claim { now: now.get(), messages, buried, next_due })
}

fn claimed(row: ClaimedRow, addresses: &[Address], token: crate::types::Uuidv7) -> Claimed {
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
    connection: &mut crate::WriteConnection<'_>,
    addresses: &[Address],
    batch: std::num::NonZeroU16,
) -> Result<usize, crate::Error> {
    let now = connection.now();
    let expired = diesel::alias!(crate::schema::outbox as expired);
    let ids = expired
        .select(expired.field(crate::schema::outbox::id))
        .filter(expired.field(crate::schema::outbox::dead_at).is_null())
        .filter(expired.field(crate::schema::outbox::available_at).le(now))
        .filter(expired.field(crate::schema::outbox::attempts).ge(tries_max()))
        .filter(expired.field(crate::schema::outbox::address).eq_any(addresses))
        .limit(i64::from(batch.get()))
        .for_update()
        .skip_locked();
    let error =
        OutboxError::cut("the claim of its last try expired, as its worker died or ran past it");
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
    let first = crate::schema::outbox::table
        .select(crate::schema::outbox::available_at)
        .filter(crate::schema::outbox::dead_at.is_null())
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
    Lost,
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
    if let Some(pause) = hold.tries.pause() {
        let at = now.get() + pause;
        let back = diesel::update(ours).set((
            crate::schema::outbox::available_at.eq(at),
            crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
            crate::schema::outbox::last_error.eq(Some(error)),
        ));
        let put = back.execute_at_most_one(connection).await?;
        Ok(if put { PutBack::Retry { at } } else { PutBack::Lost })
    } else {
        let bury = diesel::update(ours).set((
            crate::schema::outbox::dead_at.eq(Some(now)),
            crate::schema::outbox::claim.eq(None::<crate::types::Uuidv7>),
            crate::schema::outbox::last_error.eq(Some(error)),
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
    connection: &mut crate::ReadConnection<'_>,
    addresses: &[Address],
) -> Result<Counts, crate::Error> {
    assert!(addresses.len() <= ADDRESSES_MAX, "{} addresses", addresses.len());
    let live = || crate::schema::outbox::table.filter(crate::schema::outbox::dead_at.is_null());
    let waiting = live().filter(crate::schema::outbox::address.eq_any(addresses)).count();
    let waiting: i64 = waiting.load_one(connection).await?;
    let unhandled = live().filter(crate::schema::outbox::address.ne_all(addresses)).count();
    let unhandled: i64 = unhandled.load_one(connection).await?;
    let dead =
        crate::schema::outbox::table.filter(crate::schema::outbox::dead_at.is_not_null()).count();
    let dead: i64 = dead.load_one(connection).await?;
    let count = |counted: i64| u64::try_from(counted).unwrap_or_else(|_| unreachable!("{counted}"));
    Ok(Counts { waiting: count(waiting), unhandled: count(unhandled), dead: count(dead) })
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
