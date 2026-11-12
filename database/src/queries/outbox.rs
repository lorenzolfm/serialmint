//! The outbox: a message that a write sends in its own transaction, for a worker to hand to its
//! handler once that write has committed, as `src/outbox.rs` does. The table holds the truth, and
//! the notification that each send's statement makes, through the trigger `outbox_notify`, only
//! wakes a worker: [`crate::Database::listen`] says how.
//!
//! A message is sent with [`send`], which takes a [`WriteConnection`], so it is only ever written
//! inside a transaction that may roll back, and goes with it. A worker [`claim`]s a batch of what
//! is due, in a transaction of its own that commits before any handler runs. The claim gives each
//! message a new token and an expiry, [`CLAIM_FOR`] on, and its row locks keep it from any claim at
//! once. The worker then [`finish`]es each message, which deletes it, or [`fail`]s it, which puts
//! it back for a later try, its [`Try::pause`] on, or after its last try leaves it dead. Both are
//! guarded by the claim's token, so a worker whose claim expired, and passed to another, changes
//! nothing.
//!
//! Two claims at once, under SERIALIZABLE, fail each other to serialize, whatever `SKIP LOCKED`
//! skips: on a table this small, the rows that each reads share the pages that the other writes,
//! and the predicate locks of SSI are of pages, or of the table, where the planner scans it whole.
//! So a worker claims in a turn of [`crate::lock::Lock::OutboxClaim`], which no two hold at once,
//! as `database/tests/outbox.rs` shows.
//!
//! A message has [`TRIES_MAX`] tries, and each claim is one, so one whose handler kills its pod
//! each time also ends dead. A last try whose claim expires is buried by the next claim, as nothing
//! else would end it.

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

/// The most bytes that an address holds, as `outbox_address_words` does.
pub const ADDRESS_SIZE_MAX: usize = 64;

/// The most bytes that a message's `last_error` holds, as `outbox_error_size` does.
/// [`OutboxError::cut`] cuts an error to it.
pub const ERROR_SIZE_MAX: usize = 1024;

/// The most bytes of JSON that a payload holds, as [`Payload::new`] measures it: far past the 8000
/// that a notification could carry, as the payload travels in the row, and small enough that a
/// batch of them is a small read. A payload holds ids and the like, and a handler reads the rest.
pub const PAYLOAD_SIZE_MAX: usize = 64 * 1024;

/// The tries that a message has, each a claim, after which it is dead.
pub const TRIES_MAX: i16 = 12;

/// The most that a worker gives a message's handler, counted from the start of the claim's own
/// transaction, as the claim's time is, after which it drops the handler's future and puts the
/// message back. So no wait before that transaction, for the turn, a connection or a retry, takes
/// from it. Not more, as a pod's stop gives the worker a few seconds more than this to finish what
/// it holds.
pub const HANDLING_MAX: Duration = Duration::from_secs(10);

/// How long a claim holds a message: [`HANDLING_MAX`], and a minute for what the clocks of two pods
/// may differ by, for the `BEGIN` by which the worker counts its handlers' deadline after the
/// claim's time, and for the write that ends it, which has [`ATTEMPTS_MAX`] attempts of
/// [`TRANSACTION_TIMEOUT`] each at most, beside its waits for a connection. A live worker never
/// holds a message past it, so one that does is a dead worker's, and another takes it.
pub const CLAIM_FOR: Duration = Duration::from_secs(HANDLING_MAX.as_secs() + 60);

// The write that ends a message, each of its attempts taking its whole time, ends within the claim.
#[expect(clippy::as_conversions, reason = "a u8 to a u64, which widens, as `From` isn't const")]
const _: () = assert!(
    CLAIM_FOR.as_secs()
        > HANDLING_MAX.as_secs() + TRANSACTION_TIMEOUT.as_secs() * (ATTEMPTS_MAX as u64)
);

/// The pause after a message's first try failed, which doubles with each try after it.
pub const BACKOFF_FIRST: Duration = Duration::from_secs(1);

/// The longest pause between two tries.
pub const BACKOFF_MAX: Duration = Duration::from_mins(10);

/// The most addresses that a claim names, as each is a value that its statement sends.
pub const ADDRESSES_MAX: usize = 64;

/// A try of a message, as a claim counts it: 1 to [`TRIES_MAX`]. What follows one that failed is
/// its [`Try::pause`], or, after the last, nothing, so that a caller matches on the two, and never
/// asks for a pause after the last, or of a try that no claim makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Try(i16);

impl Try {
    /// `tries`, where it is 1 to [`TRIES_MAX`].
    #[must_use]
    pub fn new(tries: i16) -> Option<Self> {
        (1..=TRIES_MAX).contains(&tries).then_some(Self(tries))
    }

    #[must_use]
    pub const fn get(self) -> i16 {
        self.0
    }

    /// The pause after this try failed, before the next: [`BACKOFF_FIRST`], doubled for each try
    /// before it, and [`BACKOFF_MAX`] at most, or `None` after the last, which leaves the message
    /// dead. So, of 12 tries, 1s, 2s, 4s and on to 512s, then 600s: some 27 minutes from the first
    /// try to the last.
    #[must_use]
    pub fn pause(self) -> Option<Duration> {
        if self.0 == TRIES_MAX {
            return None;
        }
        // Of 0 to TRIES_MAX - 2, as a try is 1 at least.
        let doublings = u32::from(self.0.unsigned_abs() - 1);
        let pause = 2_u32.checked_pow(doublings).and_then(|times| BACKOFF_FIRST.checked_mul(times));
        let pause = pause.map_or(BACKOFF_MAX, |pause| pause.min(BACKOFF_MAX));
        assert!(pause >= BACKOFF_FIRST && pause <= BACKOFF_MAX, "{pause:?}");
        Some(pause)
    }
}

/// Where a message is sent to, which names the one handler that takes it: lowercase words, of
/// letters and digits, joined by `-`, of [`ADDRESS_SIZE_MAX`] bytes at most, the `outbox_address`
/// domain, which holds the table to the same rule, and a test holds the two together. Of a
/// `&'static str`, as each message type declares its own, and [`Address::new`] is `const`, so an
/// address that breaks the rule fails the build where it is declared:
///
/// ```compile_fail,E0080
/// const ADDRESS: database::queries::outbox::Address =
///     database::queries::outbox::Address::new("Sample.Made");
/// ```
///
/// where one that keeps it builds, so the error above is about the address:
///
/// ```
/// const ADDRESS: database::queries::outbox::Address =
///     database::queries::outbox::Address::new("sample-made");
/// ```
///
/// The column takes an `Address`, and no other text:
///
/// ```compile_fail,E0277
/// use database::{prelude::*, schema::outbox};
///
/// let _ = outbox::address.eq("sample-made");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, AsExpression)]
#[diesel(sql_type = sql_types::OutboxAddress)]
pub struct Address(&'static str);

impl Address {
    /// Panics where `address` breaks the rule, which [`Address::is_valid`] says, so a `const` that
    /// holds one fails to build.
    #[must_use]
    pub const fn new(address: &'static str) -> Self {
        assert!(Self::is_valid(address), "a message's address is lowercase words joined by '-'");
        Self(address)
    }

    /// Whether `address` keeps the rule: one word or more, each of `a` to `z` and `0` to `9`, a `-`
    /// between each two, and no more than [`ADDRESS_SIZE_MAX`] bytes in all.
    #[must_use]
    pub const fn is_valid(address: &str) -> bool {
        super::is_words(address, ADDRESS_SIZE_MAX)
    }

    #[must_use]
    pub const fn get(self) -> &'static str {
        self.0
    }
}

/// A domain's value goes over the wire as its base type's, text.
impl ToSql<sql_types::OutboxAddress, Pg> for Address {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Text, Pg>::to_sql(self.0, &mut out.reborrow())
    }
}

/// An address as a claimed row holds it, which [`claim`] gives back as the [`Address`] that it
/// named, as it claims only those.
#[derive(Debug, FromSqlRow)]
struct AddressText(String);

impl FromSql<sql_types::OutboxAddress, Pg> for AddressText {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        FromSql::<Text, Pg>::from_sql(bytes).map(Self)
    }
}

/// What a message holds, as JSON, of [`PAYLOAD_SIZE_MAX`] bytes at most as [`Payload::new`] takes
/// it. [`send`] takes this, so what it writes was measured. The column itself takes any JSON, as
/// diesel's `jsonb` does, so only a write here, which [`send`] is the one of, keeps to the bound.
///
/// A row's payload is read back as it is, of whatever size: a row that something other than
/// [`send`] wrote can hold more, and its handler takes it all the same.
#[derive(Debug, Clone, PartialEq, AsExpression, FromSqlRow)]
#[diesel(sql_type = Jsonb)]
pub struct Payload(serde_json::Value);

/// Why JSON isn't a [`Payload`]: it is this many bytes, past [`PAYLOAD_SIZE_MAX`].
#[derive(Debug, PartialEq, Eq)]
pub struct PayloadTooLarge(pub usize);

impl std::fmt::Display for PayloadTooLarge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "a payload of {} bytes, past the {PAYLOAD_SIZE_MAX} at most", self.0)
    }
}

impl std::error::Error for PayloadTooLarge {}

impl Payload {
    /// `value`, where its JSON, as compact as `serde_json` writes it, is [`PAYLOAD_SIZE_MAX`] bytes
    /// at most.
    pub fn new(value: serde_json::Value) -> Result<Self, PayloadTooLarge> {
        // Counted as it is written, and not as a `String`, which the measure alone would need.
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

/// A writer that keeps nothing, and counts the bytes written to it, as [`Payload::new`] measures.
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

/// The id of a message that the database holds, which only a row read from it makes: so a handler
/// that is given one is given a message that was sent. The table's sequence gives it as the send's
/// row is written, so each is greater than every one that a send gave before it, and the same each
/// time the message is tried. It only grows, with gaps: a send that rolled back took its number.
/// It is the order of the sends, and not of their commits: two writes at once may commit in the
/// other order, so a reader may see 6 before 5, and no id is a cursor that the next row is past.
///
/// ```compile_fail,E0603
/// let _ = database::queries::outbox::MessageId(1);
/// ```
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

/// What a handler failed with, the `outbox_error` domain: text with a character at least, no NUL,
/// and [`ERROR_SIZE_MAX`] bytes at most. [`OutboxError::cut`] is the only way to one, and makes one
/// of any text, so a failure is never refused for its error. Written only, as the worker reads no
/// error back.
///
/// The column takes an `OutboxError`, and no other text:
///
/// ```compile_fail,E0277
/// use database::{prelude::*, schema::outbox, types::NonEmptyText};
///
/// let text = NonEmptyText::try_from("refused".to_owned()).unwrap();
/// let _ = outbox::last_error.eq(text);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, AsExpression)]
#[diesel(sql_type = sql_types::OutboxError)]
pub struct OutboxError(String);

impl OutboxError {
    /// `text` as the domain takes it: each NUL, which Postgres can't store, as U+FFFD, cut at a
    /// character to [`ERROR_SIZE_MAX`] bytes at most, and something where it is empty.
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

/// A domain's value goes over the wire as its base type's, text.
impl ToSql<sql_types::OutboxError, Pg> for OutboxError {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Text, Pg>::to_sql(self.0.as_str(), &mut out.reborrow())
    }
}

// `attempts + 1`, as diesel's `+` is of the types that it knows, and not of a domain. In SQL the
// sum is its base type's, a `smallint`, which the column's domain checks as it is stored.
diesel::infix_operator!(Plus, " + ", sql_types::NonNegativeSmallint, backend: Pg);

/// [`TRIES_MAX`], as the column holds it.
fn tries_max() -> NonNegativeSmallint {
    NonNegativeSmallint::try_from(TRIES_MAX).unwrap_or_else(|_| unreachable!("{TRIES_MAX}"))
}

/// Sends a message to `address`, holding `payload`, as part of the transaction that `connection` is
/// in, and gives back its id, which the table's sequence gives: greater than that of every message
/// sent before it. Due at once, and the statement wakes the workers as its transaction
/// commits, through the trigger. A transaction that rolls back, or an attempt that a retry
/// replaces, leaves no row, and wakes nobody.
///
/// A [`crate::ReadConnection`] can't send one, so no read sends a message that nothing commits.
pub async fn send(
    connection: &mut WriteConnection<'_>,
    address: Address,
    payload: &Payload,
) -> Result<MessageId, Error> {
    let now = connection.now();
    let none_yet = NonNegativeSmallint::try_from(0).unwrap_or_else(|_| unreachable!());
    // Each column but the id, which the table's sequence gives, and refuses from the code.
    let insert = diesel::insert_into(outbox::table).values((
        outbox::address.eq(address),
        outbox::payload.eq(payload),
        outbox::created_at.eq(now),
        outbox::attempts.eq(none_yet),
        outbox::available_at.eq(now),
        // Written out, as each column is, though NULL is what a column left out would hold.
        outbox::claim.eq(None::<Uuidv7>),
        outbox::last_error.eq(None::<OutboxError>),
        outbox::dead_at.eq(None::<TransactionAt>),
    ));
    insert.returning(outbox::id).get_one(connection).await
}

/// A message that a claim holds: what its handler takes, and the claim's token, which its
/// [`Hold`] carries to [`finish`] or [`fail`]. Only [`claim`] makes one.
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

    /// Which try this claim is.
    #[must_use]
    pub const fn tries(&self) -> Try {
        self.hold.tries
    }

    /// What [`finish`] and [`fail`] take, which outlives the payload.
    #[must_use]
    pub const fn hold(&self) -> Hold {
        self.hold
    }
}

/// The claim on a message, by its token, which [`finish`] and [`fail`] are guarded by. Only a
/// [`Claimed`] gives one, so neither ends a message that a caller named some other way:
///
/// ```compile_fail,E0451
/// use database::queries::outbox::Hold;
///
/// let _ = Hold { id: todo!(), token: todo!(), tries: todo!() };
/// ```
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

/// A claimed row as its `RETURNING` gives it.
#[derive(Queryable, Selectable)]
#[diesel(table_name = outbox, check_for_backend(diesel::pg::Pg))]
struct ClaimedRow {
    id: MessageId,
    address: AddressText,
    payload: Payload,
    attempts: NonNegativeSmallint,
}

/// What a claim found, at its transaction's time.
#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    /// The transaction's time.
    pub now: OffsetDateTime,
    /// What this claimed, in no order that holds.
    pub messages: Vec<Claimed>,
    /// The messages whose last try's claim had expired, which this left dead.
    pub buried: usize,
    /// When the first message that a worker may claim next is due, of those that `addresses`
    /// names, these just claimed among them, at their claim's expiry: when to claim again, if
    /// nothing wakes the worker first. `None` where there is none.
    pub next_due: Option<OffsetDateTime>,
}

/// Claims up to `batch` of the messages to `addresses` that are due at the transaction's time, each
/// with a new token and until [`CLAIM_FOR`] on, as a try, and says when the next is due. First it
/// buries the messages whose last try's claim expired.
///
/// The rows that another transaction has locked, such as another worker's put back, are skipped,
/// and not waited for. Two claims at once would take disjoint batches, and fail each other to
/// serialize, as the module says, so a worker claims in its turn. Only `addresses`, so a pod of a
/// release that doesn't know a message, as during a rollout, leaves it to one that does.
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
    // By another name, as diesel takes a subquery of the table that it updates for one that reads
    // the outer row.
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

/// `row`, which a claim of `addresses` took under `token`.
fn claimed(row: ClaimedRow, addresses: &[Address], token: Uuidv7) -> Claimed {
    let ClaimedRow { id, address, payload, attempts } = row;
    let Some(address) = addresses.iter().copied().find(|named| named.get() == address.0) else {
        unreachable!("{id:?}: a claim of {addresses:?} took a message to {:?}", address.0);
    };
    // A claim takes only a message with a try left, and counts one.
    let Some(tries) = Try::new(*attempts) else {
        unreachable!("{id:?}: try {}", *attempts);
    };
    Claimed { id, address, payload, hold: Hold { id, token, tries } }
}

/// Leaves dead, at the transaction's time, up to `batch` of the messages to `addresses` whose last
/// try's claim has expired, as a worker that dies, or runs past it, leaves one, and says how many.
/// Their tries are run out, so no claim would take them, and no worker would end them.
///
/// A message that isn't dead, with no try left, is claimed, as `outbox_state` holds, so this names
/// no claim: what it buries is each message past its last try and its time.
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

/// When the first message to `addresses` that isn't dead is due, if there is one: the first of the
/// index `outbox_available`, and not a read of the table.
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

/// Deletes the message that `hold` claimed, if its claim still holds it, and says whether it did:
/// a message whose claim expired, and passed to another worker, isn't this one's to finish, and
/// stays for that one.
pub async fn finish(connection: &mut WriteConnection<'_>, hold: Hold) -> Result<bool, Error> {
    let ours = outbox::table.find(hold.id).filter(outbox::claim.eq(hold.token));
    diesel::delete(ours).execute_at_most_one(connection).await
}

/// What [`fail`] did with a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutBack {
    /// Back, to be claimed again at this time.
    Retry { at: OffsetDateTime },
    /// Dead, as that was its last try.
    Dead,
    /// Nothing: its claim had passed to another worker, or it was gone.
    Lost,
}

/// Puts the message that `hold` claimed back, with `error`, if its claim still holds it: due again
/// its try's [`Try::pause`] after the transaction's time, or dead where this was its last try.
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

/// How many messages there are in each state, for the handlers of a release, as one transaction saw
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Not dead, of an address that a handler takes: due, claimed or put back.
    pub waiting: u64,
    /// Not dead, of an address that no handler takes: a message whose handler was removed, or one
    /// of a release still to come. No worker of this release claims it, so nothing else counts it.
    pub unhandled: u64,
    /// Out of tries, which nothing claims again.
    pub dead: u64,
}

/// How many messages are in each state, of a release whose handlers take `addresses`, which may be
/// none. Three counts in one transaction, which is `SERIALIZABLE`, so all are of one snapshot, and
/// no message is counted twice or missed. Each reads the table whole, as no index is of the address
/// or of the dead.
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
    // `count` is never below zero, and its bigint is an i64.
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

    /// Each pause as a literal, so that the constants are held and not only read: 1s, doubling, and
    /// ten minutes at most, and none after the last of 12.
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

    /// From the first to the last, and none before or past.
    #[test]
    fn a_try_is_one_to_the_last() {
        let tries = [i16::MIN, -1, 0, 1, TRIES_MAX, TRIES_MAX + 1, i16::MAX];
        let made = tries.map(|tries| Try::new(tries).map(Try::get));
        assert_eq!(made, [None, None, None, Some(1), Some(TRIES_MAX), None, None]);
    }

    /// The handler's ten seconds, and a minute.
    #[test]
    fn a_claim_holds_for_seventy_seconds() {
        assert_eq!(CLAIM_FOR, Duration::from_secs(70));
    }

    /// 64 KiB of JSON, as compact as `serde_json` writes it, and not a byte more.
    #[test]
    fn a_payload_is_64_kib_of_json_at_most() {
        assert_eq!(PAYLOAD_SIZE_MAX, 65_536);
        // A string's two quotes count.
        let most = serde_json::Value::String("x".repeat(65_534));
        assert_eq!(Payload::new(most.clone()).unwrap().into_value(), most);
        let past = serde_json::Value::String("x".repeat(65_535));
        let past = Payload::new(past).unwrap_err();
        assert_eq!(past, PayloadTooLarge(65_537));
        assert_eq!(past.to_string(), "a payload of 65537 bytes, past the 65536 at most");
    }

    /// No NUL, cut at a character to the most, and never empty, as a cron's error is.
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
