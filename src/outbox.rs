//! The outbox: what a feature does after its write commits, such as an email or a partner's call,
//! sent as a message in that write's own transaction, and handed to the message's handler by a
//! worker in the same process once it has committed. Postgres is the only moving part: the table
//! holds the truth, as `database::queries::outbox` says, and `LISTEN/NOTIFY` only wakes the worker.
//!
//! # A message, and its handler
//!
//! A message is a type of the feature's own, a [`Message`]: its [`Address`], a constant, and a
//! payload that `serde` turns into JSON and back. [`Outgoing::new`] makes its payload, before the
//! transaction where it can, and [`send`] writes it, which takes a [`WriteConnection`], so a
//! message is only ever sent inside a `database.write`, and goes with it: a write that rolls back,
//! or an attempt that a retry replaces, sends nothing, and wakes nobody.
//!
//! Each address has one handler, a [`Handler`] in the one `static` list
//! `crate::messages::HANDLERS`, which [`Outbox::new`] holds to an address each, as the boot does. A
//! handler is one of two kinds:
//!
//! - [`InDatabase`], whose effect is only rows in this database. It runs inside the
//!   `database.write` that also deletes the message, so its effect and the delete commit together,
//!   exactly once, and a retry runs both again.
//! - [`Outside`], which reaches outside, such as HTTP or email. It runs outside any transaction,
//!   and a `database.write` then deletes the message. That is at least once: a pod that dies
//!   between the call and the delete leaves the message to be claimed and run again. What repairs
//!   that window is the feature's own row, which the message names: the handler reads it first, and
//!   returns `Ok` where it says that the call was made already, as [`Outside`] says.
//!
//! Each handler gets the message's [`MessageId`], the same each time. [`send`] gives it back, and
//! each is greater than that of every message sent before it, with gaps where a send rolled back.
//! No order of handling is promised, between messages or within an address.
//!
//! # The worker
//!
//! One for each process, [`run`], which `LISTEN`s on a session of its own, and right after each
//! `LISTEN` claims what is there already, so a message that committed while it was away doesn't
//! wait for the poll. Then it claims again at each notification, at each [`Outbox::polling_every`],
//! and when the first message that isn't due yet is due, such as one that a failure put back. The
//! notification only saves the wait: one that a listener misses, as it reconnects, the poll makes
//! up for.
//!
//! A claim takes up to [`BATCH`] messages that are due of [`Outside`] handlers, and
//! [`BATCH_IN_DATABASE`] of [`InDatabase`] ones, in a transaction that commits before any handler
//! runs, under a token of its own, until `CLAIM_FOR` on. Two pods share the table: each claim takes
//! a turn first, `Lock::OutboxClaim`, so that no two claims of any pods overlap, as two that do
//! fail each other to serialize on so small a table, `SKIP LOCKED` or not. A pod makes its claims,
//! its finishes and its put backs one at a time too, for the same reason, and one that a write of
//! another pod's still fails is made again, after a short pause.
//!
//! The handlers of a batch run at once, each until `HANDLING_MAX` after the claim's transaction
//! began, after which its future is dropped and the message is put back. So the wait for the turn,
//! for a connection, or for a retry of the claim takes nothing from a handler, and only the claim's
//! own statements do. An in-database handler runs in the write that deletes its message, so in this
//! pod's turn, and its deadline covers that write: so a claim takes one, as a second would wait for
//! the first, and run out the deadline that the two share. An outside handler's delete comes after
//! it, past its deadline, as the handler is done by then, and a delete that waited for the turn
//! would otherwise put back as failed a message that was handled.
//! A batch that came full, of either kind, or a notification that came while it ran, is followed by
//! another claim at once. The notifications that come while a batch runs are taken as they come, so
//! that none waits in the session's queue, which has no bound.
//!
//! A handler that fails, panics or runs past its time puts the message back, with its error, due
//! again after a pause that doubles, up to `BACKOFF_MAX`, and after `TRIES_MAX` tries the message
//! is dead, and nothing runs it again. A way to retry a dead message is for later. A pod that dies
//! mid-handler loses its claim at the expiry, and another pod takes the message. A finish or a put
//! back names the claim's token, so one whose claim expired and passed to another worker changes
//! nothing.
//!
//! # The stop
//!
//! At the stop the worker claims nothing more, and gives up a wait for its turn, finishes what it
//! holds, within [`FINISHED_WITHIN`], and closes its sessions. A message that it didn't finish goes
//! back as its claim expires. A claim whose turn came before the stop is made all the same.
//!
//! # Its telemetry
//!
//! Each claim is a trace of its own, an `outbox pass` span with how many it claimed, which holds
//! the claim's transaction and each message's `outbox message` span, with its id, address and try,
//! under which are its handler's transactions and its end.

use std::{
    convert::Infallible,
    fmt,
    num::NonZeroU16,
    panic::{self, AssertUnwindSafe},
    pin::Pin,
    sync::Arc,
    task::{self, Poll},
    time::Duration,
};

pub use database::queries::outbox::{Address, MessageId};
use database::{
    Database, WriteConnection,
    listen::{Channel, Ended, Listener},
    lock::{Lock, Turns},
    queries::outbox::{
        self as queries, ADDRESSES_MAX, Claim, Claimed, Counts, HANDLING_MAX, Hold, OutboxError,
        Payload, PayloadTooLarge, PutBack,
    },
};
use opentelemetry::{KeyValue, global};
use serde::{Serialize, de::DeserializeOwned};
use stop::Stop;
use telemetry::METRICS_INTERVAL;
use time::OffsetDateTime;
use tokio::{
    sync::Mutex,
    task::JoinSet,
    time::{Instant, sleep, sleep_until, timeout, timeout_at},
};
use tracing::{Instrument as _, field::Empty};

use crate::panics::panic_text;

/// What an [`Outside`] handler gets: what the process holds that a handler may need. Cheap to
/// clone, as each message gets one.
#[derive(Clone)]
pub struct Context {
    pub database: Database,
}

/// What an [`Outside`] handler fails with, as its message's `last_error`.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// What the worker's claim fails with: its turn, which didn't come or failed, or its write.
type ClaimError = Box<dyn std::error::Error + Send + Sync>;

/// A message: a type of a feature's own, sent to its [`Message::ADDRESS`], whose value travels as
/// JSON in the row.
///
/// Its JSON is its address's for good. The messages of an earlier release wait in the table, put
/// back or not yet claimed, and the pods of a rollout claim each other's, so a payload that this
/// release doesn't decode fails each try, and ends dead. So a change that a payload already sent
/// wouldn't decode under, such as a field without `#[serde(default)]`, or one renamed or retyped,
/// is a new address, as `sample-created-2`, whose handler runs beside the old one's until the table
/// holds none of the old, as the gauge `scaffold.outbox` shows. Fields that a type doesn't know are
/// ignored, so that an old pod decodes a new optional field, and no message denies them. A test of
/// each message decodes each payload that a release sent, as `samples::Created`'s does.
pub trait Message: Serialize + DeserializeOwned + Send + Sync + 'static {
    /// Where it is sent, which names its one handler.
    const ADDRESS: Address;
}

/// A handler whose effect is only rows in this database: it runs inside the write that deletes its
/// message, so the two commit together, once. It runs again with each attempt of that write, so it
/// holds no other side effect, as any `database.write` holds none.
pub trait InDatabase: Message {
    fn handle(
        connection: &mut WriteConnection<'_>,
        id: MessageId,
        message: &Self,
    ) -> impl Future<Output = Result<(), database::Error>> + Send;
}

/// A handler that reaches outside: it runs outside any transaction, and its message is deleted
/// after. A pod that dies between the two leaves the message to run again, so it is handled at
/// least once. So the feature's row that the message names says whether the call was made, which
/// the handler reads before it, and returns `Ok` where it was: `id` is the same each time, and
/// says which message it is, not whether its call was made.
pub trait Outside: Message {
    fn handle(
        context: Context,
        id: MessageId,
        message: Self,
    ) -> impl Future<Output = Result<(), Error>> + Send;
}

/// Which of the two a handler is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    InDatabase,
    Outside,
}

impl Kind {
    const fn name(self) -> &'static str {
        match self {
            Self::InDatabase => "in_database",
            Self::Outside => "outside",
        }
    }
}

/// How a message's delivery went.
#[derive(Debug, PartialEq, Eq)]
enum Delivered {
    /// Handled, and deleted.
    Handled,
    /// Its claim had passed to another worker, which has it now.
    Lost,
    /// Its handler failed, with this, and it goes back.
    Failed(String),
    /// Its payload isn't the type `type_name`, as `serde` said with `error`, and it goes back.
    Undecoded { type_name: &'static str, error: String },
}

/// What a payload that isn't the type `type_name` fails with, as `serde` said with `error`: what
/// its message's `last_error` records, and what the log says. The row has all of it, as it holds
/// the payload that the error quotes already. The log has the type alone, as `serde` quotes the
/// value that it refused, such as a string, and a payload may hold what no log is to.
fn undecoded(type_name: &str, error: &str) -> (String, String) {
    let logged = format!("the payload isn't a {type_name}");
    (format!("{logged}: {error}"), logged)
}

type Delivery = Pin<Box<dyn Future<Output = Delivered> + Send>>;

/// What a handler that ran out its deadline fails with.
fn timed_out() -> Delivered {
    Delivered::Failed(format!("timed out after {HANDLING_MAX:?}"))
}

/// The handler of a message's address: one of a [`Message`] type's, made by
/// [`Handler::in_database`] or [`Handler::outside`], which are `const`, so the list of them is a
/// `static`.
pub struct Handler {
    address: Address,
    kind: Kind,
    /// The message, to the handler, which is dropped at the deadline, and then its end.
    deliver: fn(Context, Writes, Claimed, Instant) -> Delivery,
}

impl Handler {
    /// The handler of `M`, whose effect is only rows in this database.
    #[must_use]
    pub const fn in_database<M: InDatabase>() -> Self {
        Self { address: M::ADDRESS, kind: Kind::InDatabase, deliver: deliver_in_database::<M> }
    }

    /// The handler of `M`, which reaches outside.
    #[must_use]
    pub const fn outside<M: Outside>() -> Self {
        Self { address: M::ADDRESS, kind: Kind::Outside, deliver: deliver_outside::<M> }
    }

    #[must_use]
    pub const fn address(&self) -> Address {
        self.address
    }

    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.kind
    }
}

/// `claimed`'s payload as an `M`, or what it failed with.
fn decoded<M: Message>(claimed: &Claimed) -> Result<M, Delivered> {
    let value = (**claimed.payload()).clone();
    serde_json::from_value(value).map_err(|error| Delivered::Undecoded {
        type_name: std::any::type_name::<M>(),
        error: error.to_string(),
    })
}

/// `claimed`, to `M`'s handler, in the write that deletes it, in this pod's turn, until `deadline`,
/// which covers the write, its wait for the turn too, as the delete commits with what the handler
/// did.
fn deliver_in_database<M: InDatabase>(
    _context: Context,
    writes: Writes,
    claimed: Claimed,
    deadline: Instant,
) -> Delivery {
    Box::pin(async move {
        let message = match decoded::<M>(&claimed) {
            Ok(message) => message,
            Err(failed) => return failed,
        };
        let (id, hold, message) = (claimed.id(), claimed.hold(), Arc::new(message));
        let handled = writes.write(async move |connection| {
            if !queries::finish(connection, hold).await? {
                return Ok(false);
            }
            M::handle(connection, id, &message).await?;
            Ok(true)
        });
        match timeout_at(deadline, handled).await {
            Err(_elapsed) => timed_out(),
            Ok(Ok(true)) => Delivered::Handled,
            Ok(Ok(false)) => Delivered::Lost,
            Ok(Err(error)) => Delivered::Failed(error.to_string()),
        }
    })
}

/// `claimed`, to `M`'s handler, outside any transaction, until `deadline`, then deleted, in this
/// pod's turn, and past the deadline, as the handler is done.
fn deliver_outside<M: Outside>(
    context: Context,
    writes: Writes,
    claimed: Claimed,
    deadline: Instant,
) -> Delivery {
    Box::pin(async move {
        let message = match decoded::<M>(&claimed) {
            Ok(message) => message,
            Err(failed) => return failed,
        };
        match timeout_at(deadline, M::handle(context, claimed.id(), message)).await {
            Err(_elapsed) => return timed_out(),
            Ok(Err(error)) => return Delivered::Failed(error.to_string()),
            Ok(Ok(())) => {},
        }
        match writes.finish(claimed.hold()).await {
            Ok(true) => Delivered::Handled,
            Ok(false) => Delivered::Lost,
            // Handled, and not deleted: it runs again once its claim expires, as after a pod that
            // died here. Not put back, as it isn't its handler that failed.
            Err(error) => {
                tracing::warn!(%error, "an outbox message was handled, and not deleted");
                Delivered::Handled
            },
        }
    })
}

/// A message to send, as [`send`] takes it: its address, and its payload, which is JSON of
/// `PAYLOAD_SIZE_MAX` bytes at most. Made before the transaction where it can be, as
/// [`Outgoing::new`] can fail, and a write's closure fails with its database's errors alone.
#[derive(Debug, Clone, PartialEq)]
pub struct Outgoing {
    address: Address,
    payload: Payload,
}

/// Why a message is no [`Outgoing`]: `serde` didn't make JSON of it, as a map whose keys aren't
/// text, or its JSON is past the most.
#[derive(Debug)]
pub enum OutgoingError {
    Json(serde_json::Error),
    TooLarge(PayloadTooLarge),
}

impl fmt::Display for OutgoingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(formatter, "a message that isn't JSON: {error}"),
            Self::TooLarge(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for OutgoingError {}

impl Outgoing {
    /// `message`, to its address.
    pub fn new<M: Message>(message: &M) -> Result<Self, OutgoingError> {
        let value = serde_json::to_value(message).map_err(OutgoingError::Json)?;
        let payload = Payload::new(value).map_err(OutgoingError::TooLarge)?;
        Ok(Self { address: M::ADDRESS, payload })
    }
}

/// Sends `outgoing` as part of the transaction that `connection` is in, and gives back its id,
/// greater than that of every message sent before it. It is due as the transaction commits, which
/// wakes the workers, and gone if it rolls back. A write's, as a read has nothing to commit it
/// with:
///
/// ```compile_fail,E0308
/// use scaffold::outbox::{self, Outgoing};
///
/// async fn send(
///     connection: &mut database::ReadConnection<'_>,
///     outgoing: &Outgoing,
/// ) -> Result<(), database::Error> {
///     outbox::send(connection, outgoing).await.map(drop)
/// }
/// ```
///
/// where a [`WriteConnection`] compiles, so the error above is about the connection:
///
/// ```
/// use scaffold::outbox::{self, Outgoing};
///
/// async fn send(
///     connection: &mut database::WriteConnection<'_>,
///     outgoing: &Outgoing,
/// ) -> Result<(), database::Error> {
///     outbox::send(connection, outgoing).await.map(drop)
/// }
/// ```
pub async fn send(
    connection: &mut WriteConnection<'_>,
    outgoing: &Outgoing,
) -> Result<MessageId, database::Error> {
    queries::send(connection, outgoing.address, &outgoing.payload).await
}

/// The most messages of [`Outside`] handlers that one claim takes, whose handlers then run at once:
/// few, as each may take connections of the pool's, as does each end, and the pool serves requests
/// too.
pub const BATCH: NonZeroU16 = NonZeroU16::new(4).unwrap();

/// The most messages that one claim buries, as each of its two statements buries a batch of its
/// kind at most.
#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const BURIED_MAX: usize = BATCH.get() as usize + BATCH_IN_DATABASE.get() as usize;

/// The most messages of [`InDatabase`] handlers that one claim takes, beside [`BATCH`]: one, as
/// each runs in the write that deletes it, in this pod's turn, so a second would wait for the
/// first, and run out the deadline that the two share.
pub const BATCH_IN_DATABASE: NonZeroU16 = NonZeroU16::MIN;

/// How often the worker claims when nothing wakes it: the poll, which makes up for a notification
/// that a listener missed, and nothing else needs. Each claim reads when the next is due.
pub const POLL_EVERY: Duration = Duration::from_mins(1);

/// The least and the most that [`Outbox::polling_every`] takes.
pub const POLL_EVERY_MIN: Duration = Duration::from_millis(1);
pub const POLL_EVERY_MAX: Duration = Duration::from_hours(24);

/// What the worker has after the stop to finish what it holds: [`HANDLING_MAX`], by which each
/// handler has ended, as its deadline counts from its claim's transaction, which begins as its turn
/// comes, and no turn is waited for past the stop, and five seconds for the ends of the batch,
/// which are made one at a time, in this pod's turn. A transaction that a wait for a connection or
/// a retry carries past the stop leaves those ends less.
///
/// Five is what those ends take on a server that answers, and not the most that they can take:
/// each is a write of `WRITE_ROUNDS` rounds of `database::ATTEMPTS_MAX` attempts, which would be
/// minutes at worst, longer than the process's wait after the signal. What the worker still holds
/// then is dropped, and goes back as its claim expires, as after a pod that died: an [`Outside`]
/// message that was handled, and not deleted, runs again.
pub const FINISHED_WITHIN: Duration = Duration::from_secs(HANDLING_MAX.as_secs() + 5);

/// The pause after a claim, or a `LISTEN`, that failed, as one does while the server is down,
/// before the next. From its answer, and not from its start, as one that fails slowly would then
/// try again at once.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// The most that a claim waits for its turn, which another pod holds for the length of a claim, and
/// that a `LISTEN` waits for its session.
const WAIT_MAX: Duration = Duration::from_secs(5);

/// The handlers that [`run`] hands messages to, each of an address of its own, and
/// [`ADDRESSES_MAX`] at most, and how often it polls.
pub struct Outbox {
    handlers: Vec<&'static Handler>,
    poll_every: Duration,
}

/// Why a list of handlers is no [`Outbox`].
#[derive(Debug, PartialEq, Eq)]
pub enum HandlersError {
    /// Two handlers have this address.
    SameAddress(Address),
    /// More handlers than [`ADDRESSES_MAX`].
    TooMany(usize),
}

impl fmt::Display for HandlersError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SameAddress(address) => {
                write!(formatter, "two handlers have the address {}", address.get())
            },
            Self::TooMany(count) => {
                write!(formatter, "{count} handlers, where {ADDRESSES_MAX} at most can run")
            },
        }
    }
}

impl std::error::Error for HandlersError {}

impl Outbox {
    /// `handlers`, each of an address of its own, polling every [`POLL_EVERY`].
    pub fn new(handlers: &'static [Handler]) -> Result<Self, HandlersError> {
        if handlers.len() > ADDRESSES_MAX {
            return Err(HandlersError::TooMany(handlers.len()));
        }
        for (index, handler) in handlers.iter().enumerate() {
            if handlers[..index].iter().any(|before| before.address == handler.address) {
                return Err(HandlersError::SameAddress(handler.address));
            }
        }
        Ok(Self { handlers: handlers.iter().collect(), poll_every: POLL_EVERY })
    }

    /// The same, polling every `every`, from [`POLL_EVERY_MIN`] to [`POLL_EVERY_MAX`].
    #[must_use]
    pub fn polling_every(self, every: Duration) -> Self {
        assert!(every >= POLL_EVERY_MIN, "a poll of 1ms at least: {every:?}");
        assert!(every <= POLL_EVERY_MAX, "a poll of a day at most: {every:?}");
        Self { poll_every: every, ..self }
    }

    /// The addresses of its handlers, of both kinds, which [`gauge`] takes.
    #[must_use]
    pub fn addresses(&self) -> Vec<Address> {
        self.handlers.iter().map(|handler| handler.address).collect()
    }

    /// The addresses of the handlers of `kind`.
    fn addresses_of(&self, kind: Kind) -> Vec<Address> {
        let of_kind = self.handlers.iter().filter(|handler| handler.kind == kind);
        of_kind.map(|handler| handler.address).collect()
    }

    /// Whether the messages to `addresses`, which a claim took, came as a full batch of either
    /// kind, so that another claim follows at once.
    fn came_full(&self, addresses: impl IntoIterator<Item = Address>) -> bool {
        let (mut outside, mut in_database) = (0_usize, 0_usize);
        for address in addresses {
            match self.handler(address).kind {
                Kind::Outside => outside += 1,
                Kind::InDatabase => in_database += 1,
            }
        }
        // As the claim's statements took them: a batch of each kind at most.
        assert!(outside <= usize::from(BATCH.get()), "{outside} outside messages");
        assert!(
            in_database <= usize::from(BATCH_IN_DATABASE.get()),
            "{in_database} in-database messages"
        );
        outside == usize::from(BATCH.get()) || in_database == usize::from(BATCH_IN_DATABASE.get())
    }

    /// The handler of `address`, which a claim of these addresses gave.
    fn handler(&self, address: Address) -> &'static Handler {
        let found = self.handlers.iter().find(|handler| handler.address == address);
        let Some(handler) = found else {
            unreachable!("{address:?}: a claim of the handlers' addresses gave another");
        };
        handler
    }
}

/// This pod's writes to the outbox, which it makes one at a time, as two at once fail each other to
/// serialize on so small a table. Cheap to clone, as clones share the turn.
#[derive(Clone)]
struct Writes {
    database: Database,
    turn: Arc<Mutex<()>>,
}

/// The `database.write`s that a write of the outbox's makes at most, each of
/// `database::ATTEMPTS_MAX` attempts, while each fails to serialize. Another pod's writes still
/// fail this one's, as each pod's are one at a time, and not one at a time across pods, and a busy
/// server makes each slower, so more of them meet. Where an outside handler's delete runs out, its
/// message runs again once its claim expires, so a few more, after a pause of their own, keep that
/// rare.
const WRITE_ROUNDS: u32 = 3;

/// The pause after round `round` of a write failed to serialize, before the next: 10ms for each
/// round so far, and up to 10ms more at random, so that the pods whose writes failed each other
/// don't meet again at once.
fn pause_after(round: u32) -> Duration {
    assert!((1..WRITE_ROUNDS).contains(&round), "{round}");
    let random = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), round);
    let jitter = Duration::from_micros(random % 10_000);
    let pause = Duration::from_millis(10) * round + jitter;
    assert!(pause >= Duration::from_millis(10) * round, "{pause:?}");
    assert!(pause < Duration::from_millis(10) * (round + 1), "{pause:?}");
    pause
}

impl Writes {
    /// `body`, as a `database.write`, in this pod's turn, again after a pause where it fails to
    /// serialize, [`WRITE_ROUNDS`] in all. A clone of it each time, as a closure that
    /// `database.write` takes holds no borrow, as its doc says.
    async fn write<T>(
        &self,
        body: impl AsyncFn(&mut WriteConnection<'_>) -> Result<T, database::Error> + Clone,
    ) -> Result<T, database::Error> {
        // The turn, held until the last round returns.
        // ast-grep-ignore: no-discarded-results
        let _turn = self.turn.lock().await;
        let mut round = 1;
        loop {
            assert!((1..=WRITE_ROUNDS).contains(&round), "{round}");
            match self.database.write(body.clone()).await {
                Err(error) if error.is_serialization_failure() && round < WRITE_ROUNDS => {
                    sleep(pause_after(round)).await;
                },
                written => return written,
            }
            round += 1;
        }
    }

    /// Up to [`BATCH`] messages to `outside`, and [`BATCH_IN_DATABASE`] to `in_database`, in one
    /// write, as a claim of each, of the two that have an address, and when the attempt that made
    /// it began, which its handlers' deadline counts from.
    ///
    /// Read as the closure starts, after the attempt's `BEGIN`, which reads the transaction's time
    /// just before: so later than the claim's time by that round trip, which `CLAIM_FOR` has room
    /// for. Not before the write, as its wait for this pod's turn, for a connection, and its
    /// retries would then count against the handlers.
    async fn claim(
        &self,
        outside: Vec<Address>,
        in_database: Vec<Address>,
    ) -> Result<(Claim, Instant), database::Error> {
        self.write(async move |connection| {
            let began = Instant::now();
            let outside = claim_of(connection, &outside, BATCH).await?;
            let in_database = claim_of(connection, &in_database, BATCH_IN_DATABASE).await?;
            Ok((merged(outside, in_database), began))
        })
        .await
    }

    async fn finish(&self, hold: Hold) -> Result<bool, database::Error> {
        self.write(async move |connection| queries::finish(connection, hold).await).await
    }

    async fn fail(&self, hold: Hold, error: OutboxError) -> Result<PutBack, database::Error> {
        self.write(async move |connection| queries::fail(connection, hold, &error).await).await
    }
}

/// Up to `batch` of the messages to `addresses`, where there is one.
async fn claim_of(
    connection: &mut WriteConnection<'_>,
    addresses: &[Address],
    batch: NonZeroU16,
) -> Result<Option<Claim>, database::Error> {
    if addresses.is_empty() {
        return Ok(None);
    }
    queries::claim(connection, addresses, batch).await.map(Some)
}

/// The two claims of one write as one: what each took, and the first that is due of either.
fn merged(outside: Option<Claim>, in_database: Option<Claim>) -> Claim {
    match (outside, in_database) {
        (Some(claim), None) | (None, Some(claim)) => claim,
        (Some(outside), Some(in_database)) => {
            // Of one transaction, so of its one time.
            assert_eq!(outside.now, in_database.now);
            let mut messages = outside.messages;
            messages.extend(in_database.messages);
            let next_due = outside.next_due.into_iter().chain(in_database.next_due).min();
            let buried = outside.buried + in_database.buried;
            Claim { now: outside.now, messages, buried, next_due }
        },
        (None, None) => unreachable!("a worker with no handler claims nothing"),
    }
}

/// From the ready phase to the stop, as a task of the process's: `outbox`'s worker, over `context`,
/// as the module says. At the stop it claims no more, and finishes what it holds within
/// [`FINISHED_WITHIN`]. A process with no handler has nothing to claim, and waits for the stop.
pub async fn run(outbox: Outbox, context: Context, stop: Stop) -> Result<(), stop::Error> {
    if outbox.handlers.is_empty() {
        stop.closed().await;
        return Ok(());
    }
    let writes = Writes { database: context.database.clone(), turn: Arc::new(Mutex::new(())) };
    let mut worker = Worker {
        turns: context.database.turns(Lock::OutboxClaim),
        outside_addresses: outbox.addresses_of(Kind::Outside),
        in_database_addresses: outbox.addresses_of(Kind::InDatabase),
        outbox,
        context,
        writes,
        listener: None,
        listen_at: Instant::now(),
    };
    worker.keep(&stop).await;
    Ok(())
}

/// The worker's state between its claims.
struct Worker {
    outbox: Outbox,
    outside_addresses: Vec<Address>,
    in_database_addresses: Vec<Address>,
    context: Context,
    writes: Writes,
    turns: Turns,
    /// The session that listens, while it does.
    listener: Option<Listener>,
    /// When to listen again, where it doesn't.
    listen_at: Instant,
}

/// What a claim and its deliveries came to: whether another claim follows at once, as one does
/// after a batch that came full or a notification that came while it ran, and when the first
/// message that isn't due yet is due, by this clock.
struct Passed {
    again: bool,
    due: Option<Instant>,
}

impl Worker {
    /// Claims, and waits for the next to claim, until the stop.
    async fn keep(&mut self, stop: &Stop) {
        loop {
            if stop.is_closed() {
                return;
            }
            self.listen(stop).await;
            if stop.is_closed() {
                return;
            }
            let passed = self.pass(stop).await;
            if stop.is_closed() {
                return;
            }
            if passed.again {
                continue;
            }
            let poll_at = Instant::now() + self.outbox.poll_every;
            let mut wake = passed.due.map_or(poll_at, |due| due.min(poll_at));
            if self.listener.is_none() {
                wake = wake.min(self.listen_at);
            }
            self.wait(stop, wake).await;
        }
    }

    /// Listens, where it doesn't and its pause is past, within [`WAIT_MAX`]. A claim follows,
    /// which reads what came while it didn't.
    async fn listen(&mut self, stop: &Stop) {
        if !listens_now(self.listener.is_some(), Instant::now(), self.listen_at) {
            return;
        }
        let made = tokio::select! {
            biased;
            () = stop.closed() => return,
            made = timeout(WAIT_MAX, self.context.database.listen(Channel::Outbox)) => made,
        };
        match made {
            Ok(Ok(listener)) => self.listener = Some(listener),
            Ok(Err(error)) => {
                tracing::warn!(%error, "the outbox's worker isn't listening, and polls");
                self.listen_at = retry_after(Instant::now());
            },
            Err(_elapsed) => {
                tracing::warn!("the outbox's worker didn't listen in time, and polls");
                self.listen_at = retry_after(Instant::now());
            },
        }
    }

    /// Until `wake`, a notification, or the session that listens ending, which has it listen again
    /// at once, or the stop.
    async fn wait(&mut self, stop: &Stop, wake: Instant) {
        let notified = async {
            match &mut self.listener {
                Some(listener) => listener.notified().await,
                None => std::future::pending().await,
            }
        };
        let notified = tokio::select! {
            biased;
            () = stop.closed() => return,
            notified = notified => notified,
            () = sleep_until(wake) => return,
        };
        // The notifications that came with it are the same wake-up.
        let ended = match notified {
            Ok(()) => self.listener.as_mut().map(Listener::drain).and_then(Result::err),
            Err(ended) => Some(ended),
        };
        if let Some(ended) = ended {
            self.listen_again(&ended);
        }
    }

    /// Drops the session that listened, which ended as `ended` says, so that the worker listens
    /// again at once, as its pause ended before it listened, which only a past `listen_at` lets it.
    /// Kept, the session would hear nothing more, and the worker would wait on the poll for good.
    fn listen_again(&mut self, ended: &Ended) {
        self.listener = None;
        assert!(self.listen_at <= Instant::now(), "a listener whose pause hadn't ended");
        tracing::warn!(error = %ended, "the outbox's worker listens again");
    }

    /// A claim, in a trace of its own, and each message that it took, to its handler, or, once the
    /// stop has come, for [`FINISHED_WITHIN`] at most, and no claim where the stop came before its
    /// turn. The listener, out of `self` for the pass, takes each notification as it comes, as
    /// [`hear`] says.
    async fn pass(&mut self, stop: &Stop) -> Passed {
        let mut listener = self.listener.take();
        let (mut woken, mut ended) = (false, None);
        let passed = {
            let span = tracing::info_span!("outbox pass", outbox.claimed = Empty);
            let pass = self.claim_and_deliver(stop).instrument(span);
            let finished_within = async {
                stop.closed().await;
                sleep(FINISHED_WITHIN).await;
            };
            let hearing = async {
                if let Some(listener) = listener.as_mut() {
                    ended = Some(hear(listener, &mut woken).await);
                }
                std::future::pending::<Infallible>().await
            };
            tokio::select! {
                passed = pass => passed,
                () = finished_within => {
                    tracing::warn!("the outbox's worker stopped before its messages ended");
                    Passed { again: false, due: None }
                },
                never = hearing => match never {},
            }
        };
        self.listener = listener;
        if let Some(ended) = ended {
            self.listen_again(&ended);
        }
        Passed { again: passed.again || woken, due: passed.due }
    }

    async fn claim_and_deliver(&mut self, stop: &Stop) -> Passed {
        let claimed = self.claim(stop).await;
        let answered = Instant::now();
        let (claim, began) = match claimed {
            Ok(Some(claimed)) => claimed,
            // Nothing claimed, and nothing to wait for, as the worker ends.
            Ok(None) => return Passed { again: false, due: None },
            Err(error) => {
                tracing::warn!(%error, "the outbox's claim failed");
                return Passed { again: false, due: Some(retry_after(answered)) };
            },
        };
        let claimed_count = claim.messages.len();
        tracing::Span::current().record("outbox.claimed", claimed_count);
        assert!(claim.buried <= BURIED_MAX, "{} buried", claim.buried);
        if claim.buried > 0 {
            tracing::error!(buried = claim.buried, "outbox messages are dead, their last try lost");
        }
        let again = self.outbox.came_full(claim.messages.iter().map(Claimed::address));
        let due = |at: OffsetDateTime| at_instant(answered, claim.now, at);
        let mut first_due = claim.next_due.map(due);

        // Each handler's future is dropped at its deadline, by which its claim still holds, as
        // `CLAIM_FOR` has room for how much later than the claim's time `began` was read.
        let deadline = began + HANDLING_MAX;
        let mut deliveries = JoinSet::new();
        for message in claim.messages {
            let handler = self.outbox.handler(message.address());
            let span = tracing::info_span!(
                "outbox message",
                message.id = %*message.id(),
                message.address = message.address().get(),
                message.kind = handler.kind.name(),
                message.tries = message.tries().get(),
            );
            let (context, writes) = (self.context.clone(), self.writes.clone());
            let delivery = deliver(handler, context, writes, message, deadline);
            deliveries.spawn(delivery.instrument(span));
        }
        for _ in 0..claimed_count {
            let Some(joined) = deliveries.join_next().await else {
                unreachable!("a delivery for each message claimed");
            };
            // Each delivery catches its handler's panic, so one here is a bug of the worker's, and
            // goes on as the panic that it was. Nothing aborts a delivery but the set's drop.
            let due_again = match joined.map_err(tokio::task::JoinError::try_into_panic) {
                Ok(due_again) => due_again,
                Err(Ok(panicked)) => std::panic::resume_unwind(panicked),
                Err(Err(cancelled)) => unreachable!("a delivery cancelled: {cancelled}"),
            };
            if let Some(at) = due_again {
                let at = due(at);
                first_due = Some(first_due.map_or(at, |first| first.min(at)));
            }
        }
        assert!(deliveries.is_empty());
        Passed { again, due: first_due }
    }

    /// A claim of what is due, in the turn of every pod's, within [`WAIT_MAX`] of waiting for it,
    /// and in this pod's, and when its transaction began. `None` where the stop came first, which
    /// drops the wait for the turn, and its session with it, so that nothing is claimed that the
    /// stop would leave its handlers no time for.
    async fn claim(&mut self, stop: &Stop) -> Result<Option<(Claim, Instant)>, ClaimError> {
        let turn = tokio::select! {
            biased;
            () = stop.closed() => return Ok(None),
            turn = timeout(WAIT_MAX, self.turns.take()) => turn,
        };
        let turn = turn.map_err(|_| "no turn to claim came in time")??;
        let (outside, in_database) =
            (self.outside_addresses.clone(), self.in_database_addresses.clone());
        let claim = self.writes.claim(outside, in_database).await;
        // A release that fails has closed its session, which lets the lock go as well. What the
        // claim took is claimed all the same, each message a try, so it is delivered, and not left
        // to its claim's expiry, which on a last try would leave it dead and never handled.
        if let Err(error) = turn.release().await {
            tracing::warn!(%error, "the outbox's turn to claim ended with its session");
        }
        Ok(Some(claim?))
    }
}

/// Whether the worker listens again at `now`: where it doesn't listen, and the pause after its
/// last try, which ends at `listen_at`, has.
fn listens_now(listening: bool, now: Instant, listen_at: Instant) -> bool {
    !listening && now >= listen_at
}

/// Takes each notification on `listener` as it comes, while a pass runs, and sets `woken` once one
/// has: so that none waits in the session's queue, which has no bound, for the pass to end, as a
/// pass can take [`HANDLING_MAX`] and more, and a write of the requests' sends one as it commits.
/// The claim that follows the pass reads what they were about. Until the session ends, which it
/// gives back, or its future is dropped, as the pass's end drops it: its loop has no bound but
/// those, and each turn of it takes one notification.
async fn hear(listener: &mut Listener, woken: &mut bool) -> Ended {
    loop {
        if let Err(ended) = listener.notified().await {
            return ended;
        }
        *woken = true;
    }
}

/// When to try again what failed, as a claim or a `LISTEN` does, whose answer came at `answered`.
fn retry_after(answered: Instant) -> Instant {
    answered + RETRY_AFTER
}

/// `at`, a time of the database's clock, as an instant of this one, from a claim that was answered
/// at `answered`, at `now` by the database's: so a little late, never early. At once where `at` is
/// past.
fn at_instant(answered: Instant, now: OffsetDateTime, at: OffsetDateTime) -> Instant {
    let until = at - now;
    if !until.is_positive() {
        return answered;
    }
    let until = Duration::try_from(until).unwrap_or_else(|_| unreachable!("{until}"));
    answered + until
}

/// `message`, to `handler`, until `deadline`, and then its end: deleted, as the handler did, or
/// put back, as its failure, its panic or its deadline does, and when it is due again, where it
/// went back to be tried again.
async fn deliver(
    handler: &'static Handler,
    context: Context,
    writes: Writes,
    message: Claimed,
    deadline: Instant,
) -> Option<OffsetDateTime> {
    let hold = message.hold();
    let delivered =
        Caught(Some((handler.deliver)(context, writes.clone(), message, deadline))).await;
    match delivered {
        Delivered::Handled => {
            tracing::debug!("outbox message handled");
            None
        },
        Delivered::Lost => {
            tracing::warn!("an outbox message's claim had passed to another worker");
            None
        },
        Delivered::Failed(error) => put_back(&writes, hold, &error, &error).await,
        Delivered::Undecoded { type_name, error } => {
            let (recorded, logged) = undecoded(type_name, &error);
            put_back(&writes, hold, &recorded, &logged).await
        },
    }
}

/// A delivery whose panics are caught: as it is polled, which ends it as a failure with what it
/// panicked with, a handler's that panics as it is dropped at its deadline among them, and as it is
/// dropped, as at the stop, which is logged. So no handler takes the worker down, unless what it
/// panics with panics again as it is dropped, past every catch: a payload is dropped only once its
/// panic is caught. Never polled after a panic, as what polls it ends at its first answer. Guarded
/// from the call, and not from a first poll, so that a drop at any point after it is made is
/// caught.
struct Caught(Option<Delivery>);

impl Future for Caught {
    type Output = Delivered;

    fn poll(mut self: Pin<&mut Self>, context: &mut task::Context<'_>) -> Poll<Delivered> {
        let Some(delivery) = self.0.as_mut() else {
            unreachable!("a delivery is held until it is dropped");
        };
        let polled = panic::catch_unwind(AssertUnwindSafe(|| delivery.as_mut().poll(context)));
        polled.unwrap_or_else(|payload| {
            Poll::Ready(Delivered::Failed(format!("panicked: {}", panic_text(&*payload))))
        })
    }
}

impl Drop for Caught {
    fn drop(&mut self) {
        let delivery = self.0.take();
        if let Err(payload) = panic::catch_unwind(AssertUnwindSafe(move || drop(delivery))) {
            let panic = panic_text(&*payload);
            tracing::warn!(panic, "an outbox message's handler panicked as it was dropped");
        }
    }
}

/// Records how many messages the outbox holds in each state, for a release whose handlers take
/// `addresses`, as the gauge `scaffold.outbox` by `message.state`, at once and then every
/// [`METRICS_INTERVAL`], until `stop`. For the leader alone, as `samples::gauge` is, and for the
/// same reason.
///
/// A dead message, and one that no handler of this release takes, no worker claims, and nothing
/// else counts: so a message whose handler was removed is seen, and so is the end of an address
/// whose payload changed, after which its old handler can go, as `Message` says. A count that fails
/// is logged, and the gauge keeps the last one until the next, and one in flight at the stop is
/// dropped, as it only reads.
pub async fn gauge(database: Database, addresses: Vec<Address>, stop: Stop) {
    let gauge = global::meter(env!("CARGO_PKG_NAME"))
        .u64_gauge("scaffold.outbox")
        .with_unit("{message}")
        .with_description("The messages that the outbox holds, by state, from the leader alone")
        .build();
    loop {
        let addresses = addresses.clone();
        let count = database
            .read(async move |connection| queries::count_by_state(connection, &addresses).await);
        let counted = tokio::select! {
            () = stop.closed() => return,
            counted = count => counted,
        };
        match counted {
            Ok(Counts { waiting, unhandled, dead }) => {
                gauge.record(waiting, &[KeyValue::new("message.state", "waiting")]);
                gauge.record(unhandled, &[KeyValue::new("message.state", "unhandled")]);
                gauge.record(dead, &[KeyValue::new("message.state", "dead")]);
            },
            Err(error) => tracing::warn!(%error, "the outbox's messages weren't counted"),
        }
        tokio::select! {
            () = stop.closed() => return,
            () = sleep(METRICS_INTERVAL) => {},
        }
    }
}

/// Puts the message that `hold` claimed back, with `recorded` as its error, which the log says as
/// `error`, and says when it is due again, where it went back to be tried again: not where it is
/// dead, its claim had passed on, or the write failed, as then its claim expires, and another try
/// takes it.
async fn put_back(
    writes: &Writes,
    hold: Hold,
    recorded: &str,
    error: &str,
) -> Option<OffsetDateTime> {
    let put = writes.fail(hold, OutboxError::cut(recorded)).await;
    match put {
        Ok(PutBack::Retry { at }) => {
            tracing::warn!(error, "an outbox message failed, and goes back");
            Some(at)
        },
        Ok(PutBack::Dead) => {
            tracing::error!(error, "an outbox message failed its last try, and is dead");
            None
        },
        Ok(PutBack::Lost) => {
            tracing::warn!(error, "an outbox message failed, and its claim had passed on");
            None
        },
        Err(put_error) => {
            tracing::warn!(error, %put_error, "an outbox message failed, and wasn't put back");
            None
        },
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use time::OffsetDateTime;
    use tokio::time::Instant;

    use database::queries::outbox::Claim;

    use super::{
        Address, Caught, Context, Delivered, Delivery, Error, Handler, HandlersError, InDatabase,
        Kind, Message, MessageId, Outbox, Outside, WRITE_ROUNDS, at_instant, listens_now, merged,
        pause_after, retry_after, undecoded,
    };

    #[derive(serde::Serialize, serde::Deserialize)]
    struct First;

    impl Message for First {
        const ADDRESS: Address = Address::new("first");
    }

    impl Outside for First {
        fn handle(_: Context, _: MessageId, _: Self) -> impl Future<Output = Result<(), Error>> {
            std::future::ready(Ok(()))
        }
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Second;

    impl Message for Second {
        const ADDRESS: Address = Address::new("second");
    }

    impl Outside for Second {
        fn handle(_: Context, _: MessageId, _: Self) -> impl Future<Output = Result<(), Error>> {
            std::future::ready(Ok(()))
        }
    }

    /// Another type, sent to the first's address.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct AlsoFirst;

    impl Message for AlsoFirst {
        const ADDRESS: Address = Address::new("first");
    }

    impl Outside for AlsoFirst {
        fn handle(_: Context, _: MessageId, _: Self) -> impl Future<Output = Result<(), Error>> {
            std::future::ready(Ok(()))
        }
    }

    /// A message whose handler's effect is in this database.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Third;

    impl Message for Third {
        const ADDRESS: Address = Address::new("third");
    }

    impl InDatabase for Third {
        fn handle(
            _: &mut database::WriteConnection<'_>,
            _: MessageId,
            _: &Self,
        ) -> impl Future<Output = Result<(), database::Error>> {
            std::future::ready(Ok(()))
        }
    }

    static UNIQUE: [Handler; 2] = [Handler::outside::<First>(), Handler::outside::<Second>()];
    static BOTH_KINDS: [Handler; 2] =
        [Handler::outside::<First>(), Handler::in_database::<Third>()];
    static SAME: [Handler; 3] = [
        Handler::outside::<First>(),
        Handler::outside::<Second>(),
        Handler::outside::<AlsoFirst>(),
    ];

    /// An address each, of either kind or both, and the boot's error names the one that two share.
    #[test]
    fn an_outbox_is_of_handlers_each_of_an_address_of_its_own() {
        let outbox = Outbox::new(&UNIQUE).unwrap();
        assert_eq!(outbox.addresses_of(Kind::Outside), [First::ADDRESS, Second::ADDRESS]);
        assert_eq!(outbox.addresses_of(Kind::InDatabase), []);
        assert_eq!(outbox.handler(Second::ADDRESS).address(), Second::ADDRESS);
        let both = Outbox::new(&BOTH_KINDS).unwrap();
        assert_eq!(both.addresses_of(Kind::Outside), [First::ADDRESS]);
        assert_eq!(both.addresses_of(Kind::InDatabase), [Third::ADDRESS]);
        assert_eq!(both.addresses(), [First::ADDRESS, Third::ADDRESS]);

        let same = Outbox::new(&SAME).err().unwrap();
        assert_eq!(same, HandlersError::SameAddress(First::ADDRESS));
        assert_eq!(same.to_string(), "two handlers have the address first");
    }

    /// Full where either kind came as a whole batch, four outside or one in-database, as literals,
    /// so that the constants are held.
    #[test]
    fn a_claim_came_full_where_either_kind_filled_its_batch() {
        let outbox = Outbox::new(&BOTH_KINDS).unwrap();
        let (outside, in_database) = (First::ADDRESS, Third::ADDRESS);
        assert!(!outbox.came_full([]));
        assert!(!outbox.came_full([outside; 3]));
        assert!(outbox.came_full([outside; 4]));
        assert!(outbox.came_full([in_database]));
        assert!(outbox.came_full([outside, in_database]));
    }

    /// A batch of each kind, as a literal, so that the sum is held.
    #[test]
    fn a_claim_buries_five_at_most() {
        assert_eq!(super::BURIED_MAX, 5);
    }

    #[test]
    #[should_panic = "2 in-database messages"]
    fn a_claim_of_two_in_database_messages_is_a_bug() {
        let _ = Outbox::new(&BOTH_KINDS).unwrap().came_full([Third::ADDRESS; 2]);
    }

    /// The two claims of one write: either alone as it is, and both as one, with what each buried
    /// and the first that is due of either.
    #[test]
    fn the_claims_of_a_write_are_one_claim() {
        let now = OffsetDateTime::UNIX_EPOCH;
        let claim = |buried, next_due| Claim { now, messages: vec![], buried, next_due };
        let (soon, later) = (Some(now + time::Duration::SECOND), Some(now + time::Duration::HOUR));
        assert_eq!(merged(Some(claim(1, soon)), None), claim(1, soon));
        assert_eq!(merged(None, Some(claim(1, later))), claim(1, later));
        assert_eq!(merged(Some(claim(1, later)), Some(claim(2, soon))), claim(3, soon));
        assert_eq!(merged(Some(claim(0, soon)), Some(claim(0, None))), claim(0, soon));
        assert_eq!(merged(Some(claim(0, None)), Some(claim(0, None))), claim(0, None));
    }

    /// A poll of a millisecond to a day, as literals, so that the constants are held.
    #[test]
    fn a_poll_is_of_a_millisecond_to_a_day() {
        let outbox = Outbox::new(&UNIQUE).unwrap();
        assert_eq!(outbox.poll_every, Duration::from_mins(1));
        let least = Outbox::new(&UNIQUE).unwrap().polling_every(Duration::from_millis(1));
        assert_eq!(least.poll_every, Duration::from_millis(1));
        let most = Outbox::new(&UNIQUE).unwrap().polling_every(Duration::from_hours(24));
        assert_eq!(most.poll_every, Duration::from_hours(24));
    }

    #[test]
    #[should_panic = "a poll of a day at most"]
    fn a_poll_past_a_day_is_refused() {
        let past = Duration::from_hours(24) + Duration::from_millis(1);
        let _ = Outbox::new(&UNIQUE).unwrap().polling_every(past);
    }

    #[test]
    #[should_panic = "a poll of 1ms at least"]
    fn no_poll_is_refused() {
        let _ = Outbox::new(&UNIQUE).unwrap().polling_every(Duration::ZERO);
    }

    /// Panics as it is dropped, as a bug in a handler's `Drop` would.
    struct PanicsOnDrop;

    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("dropped");
        }
    }

    /// A handler's panic is its message's failure, with what it said, and a panic as its future is
    /// dropped, polled or not, as at its deadline, is caught, so neither reaches the worker.
    #[tokio::test]
    async fn a_delivery_s_panic_is_its_failure_and_one_as_it_is_dropped_is_caught() {
        let panics: Delivery = Box::pin(async { panic!("refused") });
        assert_eq!(Caught(Some(panics)).await, Delivered::Failed("panicked: refused".to_owned()));
        let handled: Delivery = Box::pin(async { Delivered::Handled });
        assert_eq!(Caught(Some(handled)).await, Delivered::Handled);

        let unpolled: Delivery = Box::pin({
            let guard = PanicsOnDrop;
            async move {
                let _guard = guard;
                Delivered::Handled
            }
        });
        drop(Caught(Some(unpolled)));
        let mut pending: Delivery = Box::pin({
            let guard = PanicsOnDrop;
            async move {
                let _guard = guard;
                std::future::pending::<()>().await;
                Delivered::Handled
            }
        });
        let polled = futures_poll_once(&mut pending);
        assert!(polled.is_pending());
        drop(Caught(Some(pending)));
    }

    /// A payload that isn't its type records what `serde` said, which quotes the value that it
    /// refused, and logs the type alone, so that what a payload holds stays out of the log.
    #[test]
    fn an_undecoded_payload_records_what_serde_said_and_logs_the_type_alone() {
        #[derive(Debug, serde::Deserialize)]
        #[expect(dead_code, reason = "a type that the payload isn't, whose field isn't read")]
        struct Count {
            count: u32,
        }
        let payload = serde_json::json!({ "count": "123.456.789-09" });
        let error = serde_json::from_value::<Count>(payload).unwrap_err().to_string();
        assert!(error.contains("123.456.789-09"), "{error}");

        let (recorded, logged) = undecoded("Count", &error);
        assert_eq!(recorded, format!("the payload isn't a Count: {error}"));
        assert_eq!(logged, "the payload isn't a Count");
    }

    /// `delivery` polled once, with a waker that does nothing.
    fn futures_poll_once(delivery: &mut Delivery) -> std::task::Poll<Delivered> {
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        delivery.as_mut().poll(&mut context)
    }

    /// 10ms for each round so far, and less than 10ms more, as literals, so that they are held.
    #[test]
    fn a_pause_is_ten_milliseconds_a_round_and_less_than_ten_more() {
        for _ in 0..100 {
            let first = pause_after(1);
            assert!(first >= Duration::from_millis(10) && first < Duration::from_millis(20));
            let second = pause_after(2);
            assert!(second >= Duration::from_millis(20) && second < Duration::from_millis(30));
        }
        assert_eq!(WRITE_ROUNDS, 3);
    }

    #[test]
    #[should_panic = "3"]
    fn there_is_no_pause_after_the_last_round() {
        let _ = pause_after(3);
    }

    /// Not while it listens, nor before its pause ends, and from the instant that it does.
    #[test]
    fn the_worker_listens_again_where_it_does_not_once_its_pause_has_ended() {
        let now = Instant::now();
        let later = now + Duration::from_nanos(1);
        assert!(listens_now(false, now, now));
        assert!(listens_now(false, later, now));
        assert!(!listens_now(false, now, later));
        assert!(!listens_now(true, now, now));
        assert!(!listens_now(true, later, now));
    }

    /// Five seconds after the answer of what failed, and fifteen for what the worker holds at the
    /// stop, as literals, so that the constants are held.
    #[test]
    fn a_retry_is_five_seconds_on_and_the_stop_waits_fifteen() {
        let answered = Instant::now();
        assert_eq!(retry_after(answered), answered + Duration::from_secs(5));
        assert_eq!(super::FINISHED_WITHIN, Duration::from_secs(15));
    }

    /// A write that fails to serialize through each attempt of a round is made again, in a round
    /// of its own, until one commits, or [`WRITE_ROUNDS`] have run, and it fails as the last did.
    /// A write that fails for another reason is made once.
    #[tokio::test]
    async fn a_write_that_fails_to_serialize_is_made_again_for_its_rounds() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        use diesel::result::DatabaseErrorKind;

        let test_database = database::testing::test_database().await;
        let connections = std::num::NonZeroUsize::MIN;
        let wait = database::WaitTimeout::new(Duration::from_secs(10)).unwrap();
        let database = database::Database::build(test_database.url(), connections, wait).unwrap();
        let writes = super::Writes { database, turn: std::sync::Arc::default() };
        let failing = |fails: usize, error: fn() -> database::Error| {
            let attempts = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&attempts);
            let body = async move |_: &mut database::WriteConnection<'_>| {
                if counted.fetch_add(1, Ordering::SeqCst) < fails {
                    return Err(error());
                }
                Ok(())
            };
            (body, attempts)
        };
        let unserialized = || database::Error::Aborted(DatabaseErrorKind::SerializationFailure);
        let refused = || database::Error::Aborted(DatabaseErrorKind::UniqueViolation);
        let rounds = usize::try_from(WRITE_ROUNDS).unwrap() * usize::from(database::ATTEMPTS_MAX);

        let (body, attempts) = failing(3, unserialized);
        assert!(writes.write(body).await.is_ok());
        assert_eq!(attempts.load(Ordering::SeqCst), 4);
        let (body, attempts) = failing(rounds - 1, unserialized);
        assert!(writes.write(body).await.is_ok());
        assert_eq!(attempts.load(Ordering::SeqCst), rounds);
        let (body, attempts) = failing(usize::MAX, unserialized);
        let failed = writes.write(body).await;
        assert!(failed.is_err_and(|error| error.is_serialization_failure()));
        assert_eq!(attempts.load(Ordering::SeqCst), 9);
        let (body, attempts) = failing(usize::MAX, refused);
        assert!(writes.write(body).await.is_err());
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    /// The time left from the claim's, after its answer, and at once where it is past.
    #[test]
    fn a_time_of_the_database_s_is_an_instant_after_the_claim_s_answer() {
        let answered = Instant::now();
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(100);
        let later = now + time::Duration::milliseconds(1_500);
        assert_eq!(at_instant(answered, now, later), answered + Duration::from_millis(1_500));
        assert_eq!(at_instant(answered, now, now), answered);
        assert_eq!(at_instant(answered, now, now - time::Duration::seconds(1)), answered);
    }

    /// Each notification as it comes, so that the session's queue holds none after: three writes
    /// that send are three notifications, and a drain finds none of them left.
    #[tokio::test]
    async fn hearing_takes_each_notification_as_it_comes() {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(Duration::from_secs(10)).unwrap();
        let database =
            database::Database::build(test_database.url(), std::num::NonZeroUsize::MIN, wait)
                .unwrap();
        let mut listener = database.listen(database::listen::Channel::Outbox).await.unwrap();
        let outgoing = super::Outgoing::new(&First).unwrap();
        for _ in 0..3 {
            database
                .write(async |connection| super::send(connection, &outgoing).await)
                .await
                .unwrap();
        }

        let mut woken = false;
        let hearing = super::hear(&mut listener, &mut woken);
        let heard = tokio::time::timeout(Duration::from_millis(500), hearing).await;
        assert!(heard.is_err(), "the session ended: {heard:?}");
        assert!(woken);
        assert_eq!(listener.drain().unwrap(), 0);
    }
}
