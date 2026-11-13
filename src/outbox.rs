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

#[derive(Clone)]
pub struct Context {
    pub database: Database,
}

pub type Error = Box<dyn std::error::Error + Send + Sync>;

type ClaimError = Box<dyn std::error::Error + Send + Sync>;

pub trait Message: Serialize + DeserializeOwned + Send + Sync + 'static {
    const ADDRESS: Address;
}

pub trait InDatabase: Message {
    fn handle(
        connection: &mut WriteConnection<'_>,
        id: MessageId,
        message: &Self,
    ) -> impl Future<Output = Result<(), database::Error>> + Send;
}

pub trait Outside: Message {
    fn handle(
        context: Context,
        id: MessageId,
        message: Self,
    ) -> impl Future<Output = Result<(), Error>> + Send;
}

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

#[derive(Debug, PartialEq, Eq)]
enum Delivered {
    Handled,
    Lost,
    Failed(String),
    Undecoded { type_name: &'static str, error: String },
}

fn undecoded(type_name: &str, error: &str) -> (String, String) {
    let logged = format!("the payload isn't a {type_name}");
    (format!("{logged}: {error}"), logged)
}

type Delivery = Pin<Box<dyn Future<Output = Delivered> + Send>>;

fn timed_out() -> Delivered {
    Delivered::Failed(format!("timed out after {HANDLING_MAX:?}"))
}

pub struct Handler {
    address: Address,
    kind: Kind,
    deliver: fn(Context, Writes, Claimed, Instant) -> Delivery,
}

impl Handler {
    #[must_use]
    pub const fn in_database<M: InDatabase>() -> Self {
        Self { address: M::ADDRESS, kind: Kind::InDatabase, deliver: deliver_in_database::<M> }
    }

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

fn decoded<M: Message>(claimed: &Claimed) -> Result<M, Delivered> {
    let value = (**claimed.payload()).clone();
    serde_json::from_value(value).map_err(|error| Delivered::Undecoded {
        type_name: std::any::type_name::<M>(),
        error: error.to_string(),
    })
}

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
            Err(error) => {
                tracing::warn!(%error, "an outbox message was handled, and not deleted");
                Delivered::Handled
            },
        }
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outgoing {
    address: Address,
    payload: Payload,
}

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
    pub fn new<M: Message>(message: &M) -> Result<Self, OutgoingError> {
        let value = serde_json::to_value(message).map_err(OutgoingError::Json)?;
        let payload = Payload::new(value).map_err(OutgoingError::TooLarge)?;
        Ok(Self { address: M::ADDRESS, payload })
    }
}

pub async fn send(
    connection: &mut WriteConnection<'_>,
    outgoing: &Outgoing,
) -> Result<MessageId, database::Error> {
    queries::send(connection, outgoing.address, &outgoing.payload).await
}

pub const BATCH: NonZeroU16 = NonZeroU16::new(4).unwrap();

#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const BURIED_MAX: usize = BATCH.get() as usize + BATCH_IN_DATABASE.get() as usize;

pub const BATCH_IN_DATABASE: NonZeroU16 = NonZeroU16::MIN;

pub const POLL_EVERY: Duration = Duration::from_mins(1);

pub const POLL_EVERY_MIN: Duration = Duration::from_millis(1);
pub const POLL_EVERY_MAX: Duration = Duration::from_hours(24);

pub const FINISHED_WITHIN: Duration = Duration::from_secs(HANDLING_MAX.as_secs() + 5);

const RETRY_AFTER: Duration = Duration::from_secs(5);

const WAIT_MAX: Duration = Duration::from_secs(5);

pub struct Outbox {
    handlers: Vec<&'static Handler>,
    poll_every: Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HandlersError {
    SameAddress(Address),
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

    #[must_use]
    pub fn polling_every(self, every: Duration) -> Self {
        assert!(every >= POLL_EVERY_MIN, "a poll of 1ms at least: {every:?}");
        assert!(every <= POLL_EVERY_MAX, "a poll of a day at most: {every:?}");
        Self { poll_every: every, ..self }
    }

    #[must_use]
    pub fn addresses(&self) -> Vec<Address> {
        self.handlers.iter().map(|handler| handler.address).collect()
    }

    fn addresses_of(&self, kind: Kind) -> Vec<Address> {
        let of_kind = self.handlers.iter().filter(|handler| handler.kind == kind);
        of_kind.map(|handler| handler.address).collect()
    }

    fn came_full(&self, addresses: impl IntoIterator<Item = Address>) -> bool {
        let (mut outside, mut in_database) = (0_usize, 0_usize);
        for address in addresses {
            match self.handler(address).kind {
                Kind::Outside => outside += 1,
                Kind::InDatabase => in_database += 1,
            }
        }
        assert!(outside <= usize::from(BATCH.get()), "{outside} outside messages");
        assert!(
            in_database <= usize::from(BATCH_IN_DATABASE.get()),
            "{in_database} in-database messages"
        );
        outside == usize::from(BATCH.get()) || in_database == usize::from(BATCH_IN_DATABASE.get())
    }

    fn handler(&self, address: Address) -> &'static Handler {
        let found = self.handlers.iter().find(|handler| handler.address == address);
        let Some(handler) = found else {
            unreachable!("{address:?}: a claim of the handlers' addresses gave another");
        };
        handler
    }
}

#[derive(Clone)]
struct Writes {
    database: Database,
    turn: Arc<Mutex<()>>,
}

const WRITE_ROUNDS: u32 = 3;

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
    async fn write<T>(
        &self,
        body: impl AsyncFn(&mut WriteConnection<'_>) -> Result<T, database::Error> + Clone,
    ) -> Result<T, database::Error> {
        let turn = self.turn.lock().await;
        let mut round = 1;
        let written = loop {
            assert!((1..=WRITE_ROUNDS).contains(&round), "{round}");
            match self.database.write(body.clone()).await {
                Err(error) if error.is_serialization_failure() && round < WRITE_ROUNDS => {
                    sleep(pause_after(round)).await;
                },
                written => break written,
            }
            round += 1;
        };
        drop(turn);
        written
    }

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

fn merged(outside: Option<Claim>, in_database: Option<Claim>) -> Claim {
    match (outside, in_database) {
        (Some(claim), None) | (None, Some(claim)) => claim,
        (Some(outside), Some(in_database)) => {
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

struct Worker {
    outbox: Outbox,
    outside_addresses: Vec<Address>,
    in_database_addresses: Vec<Address>,
    context: Context,
    writes: Writes,
    turns: Turns,
    listener: Option<Listener>,
    listen_at: Instant,
}

struct Passed {
    again: bool,
    due: Option<Instant>,
}

impl Worker {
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
        let ended = match notified {
            Ok(()) => self.listener.as_mut().map(Listener::drain).and_then(Result::err),
            Err(ended) => Some(ended),
        };
        if let Some(ended) = ended {
            self.listen_again(&ended);
        }
    }

    fn listen_again(&mut self, ended: &Ended) {
        self.listener = None;
        assert!(self.listen_at <= Instant::now(), "a listener whose pause hadn't ended");
        tracing::warn!(error = %ended, "the outbox's worker listens again");
    }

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
        if let Err(error) = turn.release().await {
            tracing::warn!(%error, "the outbox's turn to claim ended with its session");
        }
        Ok(Some(claim?))
    }
}

fn listens_now(listening: bool, now: Instant, listen_at: Instant) -> bool {
    !listening && now >= listen_at
}

async fn hear(listener: &mut Listener, woken: &mut bool) -> Ended {
    loop {
        if let Err(ended) = listener.notified().await {
            return ended;
        }
        *woken = true;
    }
}

fn retry_after(answered: Instant) -> Instant {
    answered + RETRY_AFTER
}

fn at_instant(answered: Instant, now: OffsetDateTime, at: OffsetDateTime) -> Instant {
    let until = at - now;
    if !until.is_positive() {
        return answered;
    }
    let until = Duration::try_from(until).unwrap_or_else(|_| unreachable!("{until}"));
    answered + until
}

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

    #[test]
    fn a_claim_buries_five_at_most() {
        assert_eq!(super::BURIED_MAX, 5);
    }

    #[test]
    #[should_panic = "2 in-database messages"]
    fn a_claim_of_two_in_database_messages_is_a_bug() {
        let _ = Outbox::new(&BOTH_KINDS).unwrap().came_full([Third::ADDRESS; 2]);
    }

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

    struct PanicsOnDrop;

    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("dropped");
        }
    }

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

    fn futures_poll_once(delivery: &mut Delivery) -> std::task::Poll<Delivered> {
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        delivery.as_mut().poll(&mut context)
    }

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

    #[test]
    fn a_retry_is_five_seconds_on_and_the_stop_waits_fifteen() {
        let answered = Instant::now();
        assert_eq!(retry_after(answered), answered + Duration::from_secs(5));
        assert_eq!(super::FINISHED_WITHIN, Duration::from_secs(15));
    }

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

    #[test]
    fn a_time_of_the_database_s_is_an_instant_after_the_claim_s_answer() {
        let answered = Instant::now();
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(100);
        let later = now + time::Duration::milliseconds(1_500);
        assert_eq!(at_instant(answered, now, later), answered + Duration::from_millis(1_500));
        assert_eq!(at_instant(answered, now, now), answered);
        assert_eq!(at_instant(answered, now, now - time::Duration::seconds(1)), answered);
    }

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
