pub use database::queries::outbox::{Address, MessageId, Policy, TimeToLive};

use tracing::Instrument as _;

#[derive(Clone)]
pub struct Context {
    pub database: database::Database,
}

pub type Error = Box<dyn std::error::Error + Send + Sync>;

type ClaimError = Box<dyn std::error::Error + Send + Sync>;

pub trait Message: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static {
    const ADDRESS: database::queries::outbox::Address;

    const TIME_TO_LIVE: Option<database::queries::outbox::TimeToLive>;

    const RETRY: database::queries::outbox::Policy = database::queries::outbox::Policy::DEFAULT;
}

pub trait InDatabase: Message {
    fn handle(
        connection: &mut database::WriteConnection<'_>,
        id: database::queries::outbox::MessageId,
        message: &Self,
    ) -> impl Future<Output = Result<(), database::Error>> + Send;
}

pub trait Outside: Message {
    fn handle(
        context: Context,
        id: database::queries::outbox::MessageId,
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

type Delivery = std::pin::Pin<Box<dyn Future<Output = Delivered> + Send>>;

fn timed_out() -> Delivered {
    Delivered::Failed(format!("timed out after {:?}", database::queries::outbox::HANDLING_MAX))
}

pub struct Handler {
    address: database::queries::outbox::Address,
    kind: Kind,
    deliver:
        fn(Context, Writes, database::queries::outbox::Claimed, tokio::time::Instant) -> Delivery,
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
    pub const fn address(&self) -> database::queries::outbox::Address {
        self.address
    }

    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.kind
    }
}

fn decoded<M: Message>(claimed: &database::queries::outbox::Claimed) -> Result<M, Delivered> {
    let value = (**claimed.payload()).clone();
    serde_json::from_value(value).map_err(|error| Delivered::Undecoded {
        type_name: std::any::type_name::<M>(),
        error: error.to_string(),
    })
}

fn deliver_in_database<M: InDatabase>(
    _context: Context,
    writes: Writes,
    claimed: database::queries::outbox::Claimed,
    deadline: tokio::time::Instant,
) -> Delivery {
    Box::pin(async move {
        let message = match decoded::<M>(&claimed) {
            Ok(message) => message,
            Err(failed) => return failed,
        };
        let (id, hold, message) = (claimed.id(), claimed.hold(), std::sync::Arc::new(message));
        let handled = writes.write(async move |connection| {
            if !database::queries::outbox::finish(connection, hold).await? {
                return Ok(false);
            }
            M::handle(connection, id, &message).await?;
            Ok(true)
        });
        match tokio::time::timeout_at(deadline, handled).await {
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
    claimed: database::queries::outbox::Claimed,
    deadline: tokio::time::Instant,
) -> Delivery {
    Box::pin(async move {
        let message = match decoded::<M>(&claimed) {
            Ok(message) => message,
            Err(failed) => return failed,
        };
        match tokio::time::timeout_at(deadline, M::handle(context, claimed.id(), message)).await {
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
    address: database::queries::outbox::Address,
    payload: database::queries::outbox::Payload,
    time_to_live: Option<database::queries::outbox::TimeToLive>,
    policy: database::queries::outbox::Policy,
}

#[derive(Debug)]
pub enum OutgoingError {
    Json(serde_json::Error),
    TooLarge(database::queries::outbox::PayloadTooLarge),
}

impl std::fmt::Display for OutgoingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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
        let payload =
            database::queries::outbox::Payload::new(value).map_err(OutgoingError::TooLarge)?;
        Ok(Self { address: M::ADDRESS, payload, time_to_live: M::TIME_TO_LIVE, policy: M::RETRY })
    }
}

pub async fn send(
    connection: &mut database::WriteConnection<'_>,
    outgoing: &Outgoing,
) -> Result<database::queries::outbox::MessageId, database::Error> {
    database::queries::outbox::send(
        connection,
        outgoing.address,
        &outgoing.payload,
        outgoing.time_to_live,
        outgoing.policy,
    )
    .await
}

pub const BATCH: std::num::NonZeroU16 = std::num::NonZeroU16::new(4).unwrap();

#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const BURIED_MAX: usize = BATCH.get() as usize + BATCH_IN_DATABASE.get() as usize;

#[expect(clippy::as_conversions, reason = "a u16 to a usize, which widens, as `From` isn't const")]
const CLAIM_EXPIRED_MAX: usize = 2 * database::queries::outbox::EXPIRED_MAX.get() as usize;

pub const BATCH_IN_DATABASE: std::num::NonZeroU16 = std::num::NonZeroU16::MIN;

pub const POLL_EVERY: std::time::Duration = std::time::Duration::from_mins(1);

pub const POLL_EVERY_MIN: std::time::Duration = std::time::Duration::from_millis(1);
pub const POLL_EVERY_MAX: std::time::Duration = std::time::Duration::from_hours(24);

pub const FINISHED_WITHIN: std::time::Duration =
    std::time::Duration::from_secs(database::queries::outbox::HANDLING_MAX.as_secs() + 5);

const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(5);

pub struct Outbox {
    handlers: Vec<&'static Handler>,
    poll_every: std::time::Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HandlersError {
    SameAddress(database::queries::outbox::Address),
    TooMany(usize),
}

impl std::fmt::Display for HandlersError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SameAddress(address) => {
                write!(formatter, "two handlers have the address {}", address.get())
            },
            Self::TooMany(count) => {
                write!(
                    formatter,
                    "{count} handlers, where {} at most can run",
                    database::queries::outbox::ADDRESSES_MAX
                )
            },
        }
    }
}

impl std::error::Error for HandlersError {}

impl Outbox {
    pub fn new(handlers: &'static [Handler]) -> Result<Self, HandlersError> {
        if handlers.len() > database::queries::outbox::ADDRESSES_MAX {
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
    pub fn polling_every(self, every: std::time::Duration) -> Self {
        assert!(every >= POLL_EVERY_MIN, "a poll of 1ms at least: {every:?}");
        assert!(every <= POLL_EVERY_MAX, "a poll of a day at most: {every:?}");
        Self { poll_every: every, ..self }
    }

    #[must_use]
    pub fn addresses(&self) -> Vec<database::queries::outbox::Address> {
        self.handlers.iter().map(|handler| handler.address).collect()
    }

    fn addresses_of(&self, kind: Kind) -> Vec<database::queries::outbox::Address> {
        let of_kind = self.handlers.iter().filter(|handler| handler.kind == kind);
        of_kind.map(|handler| handler.address).collect()
    }

    fn came_full(
        &self,
        addresses: impl IntoIterator<Item = database::queries::outbox::Address>,
    ) -> bool {
        let (outside, in_database) = self.by_kind(addresses);
        assert!(outside <= usize::from(BATCH.get()), "{outside} outside messages");
        assert!(
            in_database <= usize::from(BATCH_IN_DATABASE.get()),
            "{in_database} in-database messages"
        );
        outside == usize::from(BATCH.get()) || in_database == usize::from(BATCH_IN_DATABASE.get())
    }

    fn expired_full(&self, expired: &[database::queries::outbox::Expired]) -> bool {
        let (outside, in_database) = self.by_kind(expired.iter().map(|expired| expired.address));
        let most = usize::from(database::queries::outbox::EXPIRED_MAX.get());
        assert!(outside <= most, "{outside} outside messages expired");
        assert!(in_database <= most, "{in_database} in-database messages expired");
        outside == most || in_database == most
    }

    fn by_kind(
        &self,
        addresses: impl IntoIterator<Item = database::queries::outbox::Address>,
    ) -> (usize, usize) {
        let (mut outside, mut in_database) = (0_usize, 0_usize);
        for address in addresses {
            match self.handler(address).kind {
                Kind::Outside => outside += 1,
                Kind::InDatabase => in_database += 1,
            }
        }
        (outside, in_database)
    }

    fn handler(&self, address: database::queries::outbox::Address) -> &'static Handler {
        let found = self.handlers.iter().find(|handler| handler.address == address);
        let Some(handler) = found else {
            unreachable!("{address:?}: a claim of the handlers' addresses gave another");
        };
        handler
    }
}

#[derive(Clone)]
struct Writes {
    database: database::Database,
    turn: std::sync::Arc<tokio::sync::Mutex<()>>,
}

const WRITE_ROUNDS: u32 = 3;

fn pause_after(round: u32) -> std::time::Duration {
    assert!((1..WRITE_ROUNDS).contains(&round), "{round}");
    let random = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), round);
    let jitter = std::time::Duration::from_micros(random % 10_000);
    let pause = std::time::Duration::from_millis(10) * round + jitter;
    assert!(pause >= std::time::Duration::from_millis(10) * round, "{pause:?}");
    assert!(pause < std::time::Duration::from_millis(10) * (round + 1), "{pause:?}");
    pause
}

impl Writes {
    async fn write<T, Body>(&self, body: Body) -> Result<T, database::Error>
    where
        Body: AsyncFn(&mut database::WriteConnection<'_>) -> Result<T, database::Error> + Clone,
    {
        let turn = self.turn.lock().await;
        let mut round = 1;
        let written = loop {
            assert!((1..=WRITE_ROUNDS).contains(&round), "{round}");
            match self.database.write(body.clone()).await {
                Err(error) if error.is_serialization_failure() && round < WRITE_ROUNDS => {
                    tokio::time::sleep(pause_after(round)).await;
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
        outside: Vec<database::queries::outbox::Address>,
        in_database: Vec<database::queries::outbox::Address>,
    ) -> Result<(database::queries::outbox::Claim, tokio::time::Instant), database::Error> {
        self.write(async move |connection| {
            let began = tokio::time::Instant::now();
            let outside = claim_of(connection, &outside, BATCH).await?;
            let in_database = claim_of(connection, &in_database, BATCH_IN_DATABASE).await?;
            Ok((merged(outside, in_database), began))
        })
        .await
    }

    async fn finish(&self, hold: database::queries::outbox::Hold) -> Result<bool, database::Error> {
        self.write(async move |connection| {
            database::queries::outbox::finish(connection, hold).await
        })
        .await
    }

    async fn fail(
        &self,
        hold: database::queries::outbox::Hold,
        error: database::queries::outbox::OutboxError,
    ) -> Result<database::queries::outbox::PutBack, database::Error> {
        self.write(async move |connection| {
            database::queries::outbox::fail(connection, hold, &error).await
        })
        .await
    }
}

async fn claim_of(
    connection: &mut database::WriteConnection<'_>,
    addresses: &[database::queries::outbox::Address],
    batch: std::num::NonZeroU16,
) -> Result<Option<database::queries::outbox::Claim>, database::Error> {
    if addresses.is_empty() {
        return Ok(None);
    }
    database::queries::outbox::claim(connection, addresses, batch).await.map(Some)
}

fn merged(
    outside: Option<database::queries::outbox::Claim>,
    in_database: Option<database::queries::outbox::Claim>,
) -> database::queries::outbox::Claim {
    match (outside, in_database) {
        (Some(claim), None) | (None, Some(claim)) => claim,
        (Some(outside), Some(in_database)) => {
            assert_eq!(outside.now, in_database.now);
            let mut messages = outside.messages;
            messages.extend(in_database.messages);
            let next_due = outside.next_due.into_iter().chain(in_database.next_due).min();
            let buried = outside.buried + in_database.buried;
            let mut expired = outside.expired;
            expired.extend(in_database.expired);
            database::queries::outbox::Claim {
                now: outside.now,
                messages,
                expired,
                buried,
                next_due,
            }
        },
        (None, None) => unreachable!("a worker with no handler claims nothing"),
    }
}

pub async fn run(outbox: Outbox, context: Context, stop: stop::Stop) -> Result<(), stop::Error> {
    if outbox.handlers.is_empty() {
        stop.closed().await;
        return Ok(());
    }
    let writes = Writes {
        database: context.database.clone(),
        turn: std::sync::Arc::new(tokio::sync::Mutex::new(())),
    };
    let mut worker = Worker {
        turns: context.database.turns(database::lock::Lock::OutboxClaim),
        outside_addresses: outbox.addresses_of(Kind::Outside),
        in_database_addresses: outbox.addresses_of(Kind::InDatabase),
        outbox,
        context,
        writes,
        listener: None,
        listen_at: tokio::time::Instant::now(),
    };
    worker.keep(&stop).await;
    Ok(())
}

struct Worker {
    outbox: Outbox,
    outside_addresses: Vec<database::queries::outbox::Address>,
    in_database_addresses: Vec<database::queries::outbox::Address>,
    context: Context,
    writes: Writes,
    turns: database::lock::Turns,
    listener: Option<database::listen::Listener>,
    listen_at: tokio::time::Instant,
}

struct Passed {
    again: bool,
    due: Option<tokio::time::Instant>,
}

impl Worker {
    async fn keep(&mut self, stop: &stop::Stop) {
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
            let poll_at = tokio::time::Instant::now() + self.outbox.poll_every;
            let mut wake = passed.due.map_or(poll_at, |due| due.min(poll_at));
            if self.listener.is_none() {
                wake = wake.min(self.listen_at);
            }
            self.wait(stop, wake).await;
        }
    }

    async fn listen(&mut self, stop: &stop::Stop) {
        if !listens_now(self.listener.is_some(), tokio::time::Instant::now(), self.listen_at) {
            return;
        }
        let made = tokio::select! {
            biased;
            () = stop.closed() => return,
            made = tokio::time::timeout(
                WAIT_MAX,
                self.context.database.listen(database::listen::Channel::Outbox),
            ) => made,
        };
        match made {
            Ok(Ok(listener)) => self.listener = Some(listener),
            Ok(Err(error)) => {
                tracing::warn!(%error, "the outbox's worker isn't listening, and polls");
                self.listen_at = retry_after(tokio::time::Instant::now());
            },
            Err(_elapsed) => {
                tracing::warn!("the outbox's worker didn't listen in time, and polls");
                self.listen_at = retry_after(tokio::time::Instant::now());
            },
        }
    }

    async fn wait(&mut self, stop: &stop::Stop, wake: tokio::time::Instant) {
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
            () = tokio::time::sleep_until(wake) => return,
        };
        let ended = match notified {
            Ok(()) => {
                self.listener.as_mut().map(database::listen::Listener::drain).and_then(Result::err)
            },
            Err(ended) => Some(ended),
        };
        if let Some(ended) = ended {
            self.listen_again(&ended);
        }
    }

    fn listen_again(&mut self, ended: &database::listen::Ended) {
        self.listener = None;
        assert!(
            self.listen_at <= tokio::time::Instant::now(),
            "a listener whose pause hadn't ended"
        );
        tracing::warn!(error = %ended, "the outbox's worker listens again");
    }

    async fn pass(&mut self, stop: &stop::Stop) -> Passed {
        let mut listener = self.listener.take();
        let (mut woken, mut ended) = (false, None);
        let passed = {
            let span = tracing::info_span!("outbox pass", outbox.claimed = tracing::field::Empty);
            let pass = self.claim_and_deliver(stop).instrument(span);
            let finished_within = async {
                stop.closed().await;
                tokio::time::sleep(FINISHED_WITHIN).await;
            };
            let hearing = async {
                if let Some(listener) = listener.as_mut() {
                    ended = Some(hear(listener, &mut woken).await);
                }
                std::future::pending::<std::convert::Infallible>().await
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

    async fn claim_and_deliver(&mut self, stop: &stop::Stop) -> Passed {
        let claimed = self.claim(stop).await;
        let answered = tokio::time::Instant::now();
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
        log_expired(&claim.expired);
        let again = self
            .outbox
            .came_full(claim.messages.iter().map(database::queries::outbox::Claimed::address))
            || self.outbox.expired_full(&claim.expired);
        let due = |at: time::OffsetDateTime| at_instant(answered, claim.now, at);
        let mut first_due = claim.next_due.map(due);

        let deadline = began + database::queries::outbox::HANDLING_MAX;
        let mut deliveries = tokio::task::JoinSet::new();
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

    async fn claim(
        &mut self,
        stop: &stop::Stop,
    ) -> Result<Option<(database::queries::outbox::Claim, tokio::time::Instant)>, ClaimError> {
        let turn = tokio::select! {
            biased;
            () = stop.closed() => return Ok(None),
            turn = tokio::time::timeout(WAIT_MAX, self.turns.take()) => turn,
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

fn log_expired(expired: &[database::queries::outbox::Expired]) {
    assert!(expired.len() <= CLAIM_EXPIRED_MAX, "{} expired", expired.len());
    for database::queries::outbox::Expired { id, address } in expired {
        let (id, address) = (**id, address.get());
        tracing::warn!(message.id = id, message.address = address, "an outbox message expired");
    }
}

fn listens_now(
    listening: bool,
    now: tokio::time::Instant,
    listen_at: tokio::time::Instant,
) -> bool {
    !listening && now >= listen_at
}

async fn hear(
    listener: &mut database::listen::Listener,
    woken: &mut bool,
) -> database::listen::Ended {
    loop {
        if let Err(ended) = listener.notified().await {
            return ended;
        }
        *woken = true;
    }
}

fn retry_after(answered: tokio::time::Instant) -> tokio::time::Instant {
    answered + RETRY_AFTER
}

fn at_instant(
    answered: tokio::time::Instant,
    now: time::OffsetDateTime,
    at: time::OffsetDateTime,
) -> tokio::time::Instant {
    let until = at - now;
    if !until.is_positive() {
        return answered;
    }
    let until = std::time::Duration::try_from(until).unwrap_or_else(|_| unreachable!("{until}"));
    answered + until
}

async fn deliver(
    handler: &'static Handler,
    context: Context,
    writes: Writes,
    message: database::queries::outbox::Claimed,
    deadline: tokio::time::Instant,
) -> Option<time::OffsetDateTime> {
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

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Delivered> {
        let Some(delivery) = self.0.as_mut() else {
            unreachable!("a delivery is held until it is dropped");
        };
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            delivery.as_mut().poll(context)
        }));
        polled.unwrap_or_else(|payload| {
            std::task::Poll::Ready(Delivered::Failed(format!(
                "panicked: {}",
                crate::panics::panic_text(&*payload)
            )))
        })
    }
}

impl Drop for Caught {
    fn drop(&mut self) {
        let delivery = self.0.take();
        if let Err(payload) =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(delivery)))
        {
            let panic = crate::panics::panic_text(&*payload);
            tracing::warn!(panic, "an outbox message's handler panicked as it was dropped");
        }
    }
}

pub async fn gauge(
    database: database::Database,
    addresses: Vec<database::queries::outbox::Address>,
    stop: stop::Stop,
) {
    let gauge = opentelemetry::global::meter(env!("CARGO_PKG_NAME"))
        .u64_gauge("scaffold.outbox")
        .with_unit("{message}")
        .with_description(
            "The messages that the outbox holds, by state and address, from the leader alone",
        )
        .build();
    let mut shown = std::collections::BTreeSet::new();
    loop {
        let named = addresses.clone();
        let count = database.read(async move |connection| {
            database::queries::outbox::count_by_state(connection, &named).await
        });
        let counted = tokio::select! {
            () = stop.closed() => return,
            counted = count => counted,
        };
        match counted {
            Ok(counts) => {
                if counts.more {
                    tracing::warn!("the outbox holds messages of more addresses than it counts");
                }
                let points = points(&addresses, counts, &shown);
                for ((state, address), count) in &points {
                    let attributes = [
                        opentelemetry::KeyValue::new("message.state", *state),
                        opentelemetry::KeyValue::new("message.address", address.clone()),
                    ];
                    gauge.record(*count, &attributes);
                }
                shown = held(points, &shown);
            },
            Err(error) => tracing::warn!(%error, "the outbox's messages weren't counted"),
        }
        tokio::select! {
            () = stop.closed() => return,
            () = tokio::time::sleep(telemetry::METRICS_INTERVAL) => {},
        }
    }
}

type Point = (&'static str, String);

fn points(
    handled: &[database::queries::outbox::Address],
    counts: database::queries::outbox::Counts,
    shown: &std::collections::BTreeSet<Point>,
) -> std::collections::BTreeMap<Point, u64> {
    let database::queries::outbox::Counts { waiting, unhandled, dead, expired, more } = counts;
    let mut points: std::collections::BTreeMap<Point, u64> = if more {
        std::collections::BTreeMap::new()
    } else {
        shown.iter().map(|point| (point.clone(), 0)).collect()
    };
    points.extend(handled.iter().map(|address| (("waiting", address.get().to_owned()), 0)));
    let states = [("waiting", waiting), ("unhandled", unhandled), ("dead", dead)];
    for (state, counted) in states.into_iter().chain([("expired", expired)]) {
        for database::queries::outbox::AddressCount { address, messages } in counted {
            points.insert((state, address), messages);
        }
    }
    points
}

fn held(
    points: std::collections::BTreeMap<Point, u64>,
    shown: &std::collections::BTreeSet<Point>,
) -> std::collections::BTreeSet<Point> {
    let unrecorded: Vec<Point> =
        shown.iter().filter(|point| !points.contains_key(*point)).cloned().collect();
    let recorded = points.into_iter().filter(|(_, count)| *count > 0).map(|(point, _)| point);
    recorded.chain(unrecorded).collect()
}

async fn put_back(
    writes: &Writes,
    hold: database::queries::outbox::Hold,
    recorded: &str,
    error: &str,
) -> Option<time::OffsetDateTime> {
    let put = writes.fail(hold, database::queries::outbox::OutboxError::cut(recorded)).await;
    match put {
        Ok(database::queries::outbox::PutBack::Retry { at }) => {
            tracing::warn!(error, "an outbox message failed, and goes back");
            Some(at)
        },
        Ok(database::queries::outbox::PutBack::Dead) => {
            tracing::error!(error, "an outbox message failed its last try, and is dead");
            None
        },
        Ok(database::queries::outbox::PutBack::Expired) => {
            tracing::warn!(error, "an outbox message failed, and expired");
            None
        },
        Ok(database::queries::outbox::PutBack::Lost) => {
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
    use crate::outbox::Message as _;
    #[derive(serde::Serialize, serde::Deserialize)]
    struct First;

    impl crate::outbox::Message for First {
        const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("first");
        const TIME_TO_LIVE: Option<crate::outbox::TimeToLive> = None;
    }

    impl crate::outbox::Outside for First {
        fn handle(
            _: crate::outbox::Context,
            _: crate::outbox::MessageId,
            _: Self,
        ) -> impl Future<Output = Result<(), crate::outbox::Error>> {
            std::future::ready(Ok(()))
        }
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Second;

    impl crate::outbox::Message for Second {
        const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("second");
        const TIME_TO_LIVE: Option<crate::outbox::TimeToLive> = None;
    }

    impl crate::outbox::Outside for Second {
        fn handle(
            _: crate::outbox::Context,
            _: crate::outbox::MessageId,
            _: Self,
        ) -> impl Future<Output = Result<(), crate::outbox::Error>> {
            std::future::ready(Ok(()))
        }
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct AlsoFirst;

    impl crate::outbox::Message for AlsoFirst {
        const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("first");
        const TIME_TO_LIVE: Option<crate::outbox::TimeToLive> = None;
    }

    impl crate::outbox::Outside for AlsoFirst {
        fn handle(
            _: crate::outbox::Context,
            _: crate::outbox::MessageId,
            _: Self,
        ) -> impl Future<Output = Result<(), crate::outbox::Error>> {
            std::future::ready(Ok(()))
        }
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Third;

    impl crate::outbox::Message for Third {
        const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("third");
        const TIME_TO_LIVE: Option<crate::outbox::TimeToLive> = None;
    }

    impl crate::outbox::InDatabase for Third {
        fn handle(
            _: &mut database::WriteConnection<'_>,
            _: crate::outbox::MessageId,
            _: &Self,
        ) -> impl Future<Output = Result<(), database::Error>> {
            std::future::ready(Ok(()))
        }
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Once;

    impl crate::outbox::Message for Once {
        const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("once");
        const TIME_TO_LIVE: Option<crate::outbox::TimeToLive> = None;
        const RETRY: crate::outbox::Policy = crate::outbox::Policy::of(
            1,
            std::time::Duration::from_millis(1),
            std::time::Duration::from_millis(1),
        );
    }

    #[test]
    fn a_message_retries_as_the_outbox_did_unless_it_says_otherwise() {
        let outgoing = crate::outbox::Outgoing::new(&First).unwrap();
        assert_eq!(outgoing.policy, crate::outbox::Policy::DEFAULT);
        let outgoing = crate::outbox::Outgoing::new(&Once).unwrap();
        assert_eq!(outgoing.policy, Once::RETRY);
        assert_ne!(Once::RETRY, crate::outbox::Policy::DEFAULT);
    }

    static UNIQUE: [crate::outbox::Handler; 2] =
        [crate::outbox::Handler::outside::<First>(), crate::outbox::Handler::outside::<Second>()];
    static BOTH_KINDS: [crate::outbox::Handler; 2] = [
        crate::outbox::Handler::outside::<First>(),
        crate::outbox::Handler::in_database::<Third>(),
    ];
    static SAME: [crate::outbox::Handler; 3] = [
        crate::outbox::Handler::outside::<First>(),
        crate::outbox::Handler::outside::<Second>(),
        crate::outbox::Handler::outside::<AlsoFirst>(),
    ];

    #[test]
    fn an_outbox_is_of_handlers_each_of_an_address_of_its_own() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        assert_eq!(
            outbox.addresses_of(crate::outbox::Kind::Outside),
            [First::ADDRESS, Second::ADDRESS]
        );
        assert_eq!(outbox.addresses_of(crate::outbox::Kind::InDatabase), []);
        assert_eq!(outbox.handler(Second::ADDRESS).address(), Second::ADDRESS);
        let both = crate::outbox::Outbox::new(&BOTH_KINDS).unwrap();
        assert_eq!(both.addresses_of(crate::outbox::Kind::Outside), [First::ADDRESS]);
        assert_eq!(both.addresses_of(crate::outbox::Kind::InDatabase), [Third::ADDRESS]);
        assert_eq!(both.addresses(), [First::ADDRESS, Third::ADDRESS]);

        let same = crate::outbox::Outbox::new(&SAME).err().unwrap();
        assert_eq!(same, crate::outbox::HandlersError::SameAddress(First::ADDRESS));
        assert_eq!(same.to_string(), "two handlers have the address first");
    }

    #[test]
    fn a_claim_came_full_where_either_kind_filled_its_batch() {
        let outbox = crate::outbox::Outbox::new(&BOTH_KINDS).unwrap();
        let (outside, in_database) = (First::ADDRESS, Third::ADDRESS);
        assert!(!outbox.came_full([]));
        assert!(!outbox.came_full([outside; 3]));
        assert!(outbox.came_full([outside; 4]));
        assert!(outbox.came_full([in_database]));
        assert!(outbox.came_full([outside, in_database]));
    }

    #[test]
    fn the_gauge_has_each_address_in_each_state_and_a_point_that_ended_at_zero() {
        let count = |address: &str, messages| database::queries::outbox::AddressCount {
            address: address.to_owned(),
            messages,
        };
        let counts = database::queries::outbox::Counts {
            waiting: vec![count("first", 2)],
            unhandled: vec![count("removed", 1)],
            dead: vec![count("first", 3)],
            expired: vec![count("second", 4)],
            more: false,
        };
        let before = std::collections::BTreeSet::from([
            ("dead", "first".to_owned()),
            ("dead", "second".to_owned()),
        ]);

        let recorded = crate::outbox::points(&[First::ADDRESS, Second::ADDRESS], counts, &before);
        let expected = [
            ("dead", "first", 3),
            ("dead", "second", 0),
            ("expired", "second", 4),
            ("unhandled", "removed", 1),
            ("waiting", "first", 2),
            ("waiting", "second", 0),
        ];
        let expected = expected.map(|(state, address, count)| ((state, address.to_owned()), count));
        assert_eq!(recorded, std::collections::BTreeMap::from(expected));
        let shown = [
            ("dead", "first"),
            ("expired", "second"),
            ("unhandled", "removed"),
            ("waiting", "first"),
        ];
        let shown = shown.map(|(state, address)| (state, address.to_owned()));
        assert_eq!(crate::outbox::held(recorded, &before), std::collections::BTreeSet::from(shown));
    }

    #[test]
    fn a_point_that_a_count_of_more_addresses_left_out_keeps_its_last_count() {
        let count = |address: &str, messages| database::queries::outbox::AddressCount {
            address: address.to_owned(),
            messages,
        };
        let counts = database::queries::outbox::Counts {
            waiting: vec![],
            unhandled: vec![],
            dead: vec![count("first", 3)],
            expired: vec![],
            more: true,
        };
        let before = std::collections::BTreeSet::from([
            ("dead", "first".to_owned()),
            ("dead", "second".to_owned()),
        ]);

        let recorded = crate::outbox::points(&[First::ADDRESS], counts, &before);
        let expected = [("dead", "first", 3), ("waiting", "first", 0)];
        let expected = expected.map(|(state, address, count)| ((state, address.to_owned()), count));
        assert_eq!(recorded, std::collections::BTreeMap::from(expected));
        assert_eq!(crate::outbox::held(recorded, &before), before);
    }

    #[test]
    fn a_claim_buries_five_at_most() {
        assert_eq!(crate::outbox::BURIED_MAX, 5);
    }

    #[test]
    fn a_claim_of_both_kinds_expires_a_hundred_and_twenty_eight_at_most() {
        assert_eq!(crate::outbox::CLAIM_EXPIRED_MAX, 128);
    }

    #[test]
    #[should_panic = "2 in-database messages"]
    fn a_claim_of_two_in_database_messages_is_a_bug() {
        let _ = crate::outbox::Outbox::new(&BOTH_KINDS).unwrap().came_full([Third::ADDRESS; 2]);
    }

    #[test]
    fn the_claims_of_a_write_are_one_claim() {
        let now = time::OffsetDateTime::UNIX_EPOCH;
        let claim = |buried, next_due| database::queries::outbox::Claim {
            now,
            messages: vec![],
            expired: vec![],
            buried,
            next_due,
        };
        let (soon, later) = (Some(now + time::Duration::SECOND), Some(now + time::Duration::HOUR));
        assert_eq!(crate::outbox::merged(Some(claim(1, soon)), None), claim(1, soon));
        assert_eq!(crate::outbox::merged(None, Some(claim(1, later))), claim(1, later));
        assert_eq!(
            crate::outbox::merged(Some(claim(1, later)), Some(claim(2, soon))),
            claim(3, soon)
        );
        assert_eq!(
            crate::outbox::merged(Some(claim(0, soon)), Some(claim(0, None))),
            claim(0, soon)
        );
        assert_eq!(
            crate::outbox::merged(Some(claim(0, None)), Some(claim(0, None))),
            claim(0, None)
        );
    }

    #[test]
    fn a_poll_is_of_a_millisecond_to_a_day() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        assert_eq!(outbox.poll_every, std::time::Duration::from_mins(1));
        let least = crate::outbox::Outbox::new(&UNIQUE)
            .unwrap()
            .polling_every(std::time::Duration::from_millis(1));
        assert_eq!(least.poll_every, std::time::Duration::from_millis(1));
        let most = crate::outbox::Outbox::new(&UNIQUE)
            .unwrap()
            .polling_every(std::time::Duration::from_hours(24));
        assert_eq!(most.poll_every, std::time::Duration::from_hours(24));
    }

    #[test]
    #[should_panic = "a poll of a day at most"]
    fn a_poll_past_a_day_is_refused() {
        let past = std::time::Duration::from_hours(24) + std::time::Duration::from_millis(1);
        let _ = crate::outbox::Outbox::new(&UNIQUE).unwrap().polling_every(past);
    }

    #[test]
    #[should_panic = "a poll of 1ms at least"]
    fn no_poll_is_refused() {
        let _ =
            crate::outbox::Outbox::new(&UNIQUE).unwrap().polling_every(std::time::Duration::ZERO);
    }

    struct PanicsOnDrop;

    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("dropped");
        }
    }

    #[tokio::test]
    async fn a_delivery_s_panic_is_its_failure_and_one_as_it_is_dropped_is_caught() {
        let panics: crate::outbox::Delivery = Box::pin(async { panic!("refused") });
        assert_eq!(
            crate::outbox::Caught(Some(panics)).await,
            crate::outbox::Delivered::Failed("panicked: refused".to_owned())
        );
        let handled: crate::outbox::Delivery =
            Box::pin(async { crate::outbox::Delivered::Handled });
        assert_eq!(crate::outbox::Caught(Some(handled)).await, crate::outbox::Delivered::Handled);

        let unpolled: crate::outbox::Delivery = Box::pin({
            let guard = PanicsOnDrop;
            async move {
                let _guard = guard;
                crate::outbox::Delivered::Handled
            }
        });
        drop(crate::outbox::Caught(Some(unpolled)));
        let mut pending: crate::outbox::Delivery = Box::pin({
            let guard = PanicsOnDrop;
            async move {
                let _guard = guard;
                std::future::pending::<()>().await;
                crate::outbox::Delivered::Handled
            }
        });
        let polled = futures_poll_once(&mut pending);
        assert!(polled.is_pending());
        drop(crate::outbox::Caught(Some(pending)));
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

        let (recorded, logged) = crate::outbox::undecoded("Count", &error);
        assert_eq!(recorded, format!("the payload isn't a Count: {error}"));
        assert_eq!(logged, "the payload isn't a Count");
    }

    fn futures_poll_once(
        delivery: &mut crate::outbox::Delivery,
    ) -> std::task::Poll<crate::outbox::Delivered> {
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        delivery.as_mut().poll(&mut context)
    }

    #[test]
    fn a_pause_is_ten_milliseconds_a_round_and_less_than_ten_more() {
        for _ in 0..100 {
            let first = crate::outbox::pause_after(1);
            assert!(
                first >= std::time::Duration::from_millis(10)
                    && first < std::time::Duration::from_millis(20)
            );
            let second = crate::outbox::pause_after(2);
            assert!(
                second >= std::time::Duration::from_millis(20)
                    && second < std::time::Duration::from_millis(30)
            );
        }
        assert_eq!(crate::outbox::WRITE_ROUNDS, 3);
    }

    #[test]
    #[should_panic = "3"]
    fn there_is_no_pause_after_the_last_round() {
        let _ = crate::outbox::pause_after(3);
    }

    #[test]
    fn the_worker_listens_again_where_it_does_not_once_its_pause_has_ended() {
        let now = tokio::time::Instant::now();
        let later = now + std::time::Duration::from_nanos(1);
        assert!(crate::outbox::listens_now(false, now, now));
        assert!(crate::outbox::listens_now(false, later, now));
        assert!(!crate::outbox::listens_now(false, now, later));
        assert!(!crate::outbox::listens_now(true, now, now));
        assert!(!crate::outbox::listens_now(true, later, now));
    }

    #[test]
    fn a_retry_is_five_seconds_on_and_the_stop_waits_fifteen() {
        let answered = tokio::time::Instant::now();
        assert_eq!(
            crate::outbox::retry_after(answered),
            answered + std::time::Duration::from_secs(5)
        );
        assert_eq!(crate::outbox::FINISHED_WITHIN, std::time::Duration::from_secs(15));
    }

    #[tokio::test]
    async fn a_write_that_fails_to_serialize_is_made_again_for_its_rounds() {
        let test_database = database::testing::test_database().await;
        let connections = std::num::NonZeroUsize::MIN;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::Database::build(test_database.url(), connections, wait).unwrap();
        let writes = crate::outbox::Writes { database, turn: std::sync::Arc::default() };
        let failing = |fails: usize, error: fn() -> database::Error| {
            let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let counted = std::sync::Arc::clone(&attempts);
            let body = async move |_: &mut database::WriteConnection<'_>| {
                if counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < fails {
                    return Err(error());
                }
                Ok(())
            };
            (body, attempts)
        };
        let unserialized =
            || database::Error::Aborted(diesel::result::DatabaseErrorKind::SerializationFailure);
        let refused =
            || database::Error::Aborted(diesel::result::DatabaseErrorKind::UniqueViolation);
        let rounds = usize::try_from(crate::outbox::WRITE_ROUNDS).unwrap()
            * usize::from(database::ATTEMPTS_MAX);

        let (body, attempts) = failing(3, unserialized);
        assert!(writes.write(body).await.is_ok());
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 4);
        let (body, attempts) = failing(rounds - 1, unserialized);
        assert!(writes.write(body).await.is_ok());
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), rounds);
        let (body, attempts) = failing(usize::MAX, unserialized);
        let failed = writes.write(body).await;
        assert!(failed.is_err_and(|error| error.is_serialization_failure()));
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 9);
        let (body, attempts) = failing(usize::MAX, refused);
        assert!(writes.write(body).await.is_err());
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn a_time_of_the_database_s_is_an_instant_after_the_claim_s_answer() {
        let answered = tokio::time::Instant::now();
        let now = time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(100);
        let later = now + time::Duration::milliseconds(1_500);
        assert_eq!(
            crate::outbox::at_instant(answered, now, later),
            answered + std::time::Duration::from_millis(1_500)
        );
        assert_eq!(crate::outbox::at_instant(answered, now, now), answered);
        assert_eq!(
            crate::outbox::at_instant(answered, now, now - time::Duration::seconds(1)),
            answered
        );
    }

    #[tokio::test]
    async fn hearing_takes_each_notification_as_it_comes() {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database =
            database::Database::build(test_database.url(), std::num::NonZeroUsize::MIN, wait)
                .unwrap();
        let mut listener = database.listen(database::listen::Channel::Outbox).await.unwrap();
        let outgoing = crate::outbox::Outgoing::new(&First).unwrap();
        for _ in 0..3 {
            database
                .write(async |connection| crate::outbox::send(connection, &outgoing).await)
                .await
                .unwrap();
        }

        let mut woken = false;
        let hearing = crate::outbox::hear(&mut listener, &mut woken);
        let heard = tokio::time::timeout(std::time::Duration::from_millis(500), hearing).await;
        assert!(heard.is_err(), "the session ended: {heard:?}");
        assert!(woken);
        assert_eq!(listener.drain().unwrap(), 0);
    }
}
