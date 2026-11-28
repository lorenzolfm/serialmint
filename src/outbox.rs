pub use database::queries::outbox::{Address, Kind, MessageId, Policy, TimeToLive};

use tracing::Instrument as _;

#[derive(Clone)]
pub struct Context {
    pub database: database::Database,
}

pub type Error = Box<dyn std::error::Error + Send + Sync>;

pub trait Message: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static {
    const ADDRESS: database::queries::outbox::Address;

    const KIND: database::queries::outbox::Kind;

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
pub enum Handling {
    InDatabase,
    Outside,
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
    handling: Handling,
    deliver:
        fn(Context, Writes, database::queries::outbox::Claimed, tokio::time::Instant) -> Delivery,
}

impl Handler {
    #[must_use]
    pub const fn in_database<M: InDatabase>() -> Self {
        Self {
            address: M::ADDRESS,
            handling: Handling::InDatabase,
            deliver: deliver_in_database::<M>,
        }
    }

    #[must_use]
    pub const fn outside<M: Outside>() -> Self {
        Self { address: M::ADDRESS, handling: Handling::Outside, deliver: deliver_outside::<M> }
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
        let hold = claimed.hold();
        let finished = writes.write(async move |connection| {
            database::queries::outbox::finish(connection, hold).await
        });
        match finished.await {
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
    kind: database::queries::outbox::Kind,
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
        Ok(Self { address: M::ADDRESS, payload, kind: M::KIND, policy: M::RETRY })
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
        outgoing.kind,
        outgoing.policy,
    )
    .await
}

pub const BATCH: std::num::NonZeroU16 = std::num::NonZeroU16::new(4).unwrap();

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

    fn addresses_of(&self, handling: Handling) -> Vec<database::queries::outbox::Address> {
        assert!(
            self.handlers.len() <= database::queries::outbox::ADDRESSES_MAX,
            "{} handlers",
            self.handlers.len()
        );
        let handled = self.handlers.iter().filter(|handler| handler.handling == handling);
        handled.map(|handler| handler.address).collect()
    }

    fn claiming(&self) -> Option<Claiming> {
        assert!(
            self.handlers.len() <= database::queries::outbox::ADDRESSES_MAX,
            "{} handlers",
            self.handlers.len()
        );
        let outside = self.addresses_of(Handling::Outside);
        let in_database = self.addresses_of(Handling::InDatabase);
        assert_eq!(
            outside.len() + in_database.len(),
            self.handlers.len(),
            "each handler is outside or in-database"
        );
        match (outside.is_empty(), in_database.is_empty()) {
            (true, true) => None,
            (false, true) => Some(Claiming::Outside(outside)),
            (true, false) => Some(Claiming::InDatabase(in_database)),
            (false, false) => Some(Claiming::Both { outside, in_database }),
        }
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

impl Writes {
    async fn write<T, Body>(&self, body: Body) -> Result<T, database::Error>
    where
        Body: AsyncFn(&mut database::WriteConnection<'_>) -> Result<T, database::Error>,
    {
        let turn = self.turn.lock().await;
        let written = self.database.write(body).await;
        drop(turn);
        written
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Claiming {
    Outside(Vec<database::queries::outbox::Address>),
    InDatabase(Vec<database::queries::outbox::Address>),
    Both {
        outside: Vec<database::queries::outbox::Address>,
        in_database: Vec<database::queries::outbox::Address>,
    },
}

#[derive(Debug, PartialEq)]
struct ClaimedPass {
    claim: database::queries::outbox::Claim,
    again: bool,
}

impl ClaimedPass {
    fn one(claim: database::queries::outbox::Claim, batch: std::num::NonZeroU16) -> Self {
        let batch = usize::from(batch.get());
        let expired_max = usize::from(database::queries::outbox::EXPIRED_MAX.get());
        assert!(claim.messages.len() <= batch, "{} messages", claim.messages.len());
        assert!(claim.buried <= batch, "{} buried", claim.buried);
        assert!(claim.expired.len() <= expired_max, "{} expired", claim.expired.len());
        let again = claim.messages.len() == batch || claim.expired.len() == expired_max;
        Self { claim, again }
    }

    fn both(
        outside: database::queries::outbox::Claim,
        in_database: database::queries::outbox::Claim,
    ) -> Self {
        let outside = Self::one(outside, BATCH);
        let in_database = Self::one(in_database, BATCH_IN_DATABASE);
        assert_eq!(outside.claim.now, in_database.claim.now);
        let mut messages = outside.claim.messages;
        messages.extend(in_database.claim.messages);
        let next_due = outside.claim.next_due.into_iter().chain(in_database.claim.next_due).min();
        let buried = outside.claim.buried + in_database.claim.buried;
        let mut expired = outside.claim.expired;
        expired.extend(in_database.claim.expired);
        let claim = database::queries::outbox::Claim {
            now: outside.claim.now,
            messages,
            expired,
            buried,
            next_due,
        };
        Self { claim, again: outside.again || in_database.again }
    }
}

pub async fn run(
    outbox: Outbox,
    context: Context,
    sessions: database::Sessions,
    stop: stop::Stop,
) -> Result<(), stop::Error> {
    let Some(claiming) = outbox.claiming() else {
        stop.closed().await;
        return Ok(());
    };
    let writes = Writes {
        database: context.database.clone(),
        turn: std::sync::Arc::new(tokio::sync::Mutex::new(())),
    };
    let mut session = Session::Paused { until: tokio::time::Instant::now() };
    loop {
        if stop.is_closed() {
            return Ok(());
        }
        if let Session::Paused { until } = session
            && pause_ended(until, tokio::time::Instant::now())
        {
            let made = tokio::select! {
                biased;
                () = stop.closed() => return Ok(()),
                made = tokio::time::timeout(
                    WAIT_MAX,
                    sessions.listen(database::listen::Channel::Outbox),
                ) => made,
            };
            match made {
                Ok(Ok(listener)) => session = Session::Listening(listener),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "the outbox's worker isn't listening, and polls");
                    let until = retry_after(tokio::time::Instant::now());
                    session = Session::Paused { until };
                },
                Err(_elapsed) => {
                    tracing::warn!("the outbox's worker didn't listen in time, and polls");
                    let until = retry_after(tokio::time::Instant::now());
                    session = Session::Paused { until };
                },
            }
        }
        if stop.is_closed() {
            return Ok(());
        }
        let (mut woken, mut ended) = (false, None);
        let passed = {
            let span = tracing::info_span!("outbox pass", outbox.claimed = tracing::field::Empty);
            let pass = async {
                let claiming = claiming.clone();
                let claimed = writes.write(async move |connection| {
                    let began = tokio::time::Instant::now();
                    let pass = match &claiming {
                        Claiming::Outside(addresses) => {
                            let claim =
                                database::queries::outbox::claim(connection, addresses, BATCH)
                                    .await?;
                            ClaimedPass::one(claim, BATCH)
                        },
                        Claiming::InDatabase(addresses) => {
                            let batch = BATCH_IN_DATABASE;
                            let claim =
                                database::queries::outbox::claim(connection, addresses, batch)
                                    .await?;
                            ClaimedPass::one(claim, batch)
                        },
                        Claiming::Both { outside, in_database } => {
                            let outside =
                                database::queries::outbox::claim(connection, outside, BATCH)
                                    .await?;
                            let batch = BATCH_IN_DATABASE;
                            let in_database =
                                database::queries::outbox::claim(connection, in_database, batch)
                                    .await?;
                            ClaimedPass::both(outside, in_database)
                        },
                    };
                    Ok((pass, began))
                });
                let claimed = claimed.await;
                let answered = tokio::time::Instant::now();
                let (ClaimedPass { claim, again }, began) = match claimed {
                    Ok(claimed) => claimed,
                    Err(error) => {
                        tracing::warn!(%error, "the outbox's claim failed");
                        return Passed::Due(Some(retry_after(answered)));
                    },
                };
                let claimed_count = claim.messages.len();
                tracing::Span::current().record("outbox.claimed", claimed_count);
                if claim.buried > 0 {
                    tracing::error!(
                        buried = claim.buried,
                        "outbox messages are dead, their last try lost"
                    );
                }
                for database::queries::outbox::Expired { id, address } in &claim.expired {
                    let (id, address) = (**id, address.get());
                    tracing::warn!(
                        message.id = id,
                        message.address = address,
                        "an outbox message expired"
                    );
                }
                let due = |at: time::OffsetDateTime| at_instant(answered, claim.now, at);
                let mut first_due = claim.next_due.map(due);

                let deadline = began + database::queries::outbox::HANDLING_MAX;
                let mut deliveries = tokio::task::JoinSet::new();
                for message in claim.messages {
                    let handler = outbox.handler(message.address());
                    let handling = match handler.handling {
                        Handling::InDatabase => "in_database",
                        Handling::Outside => "outside",
                    };
                    let span = tracing::info_span!(
                        "outbox message",
                        message.id = %*message.id(),
                        message.address = message.address().get(),
                        message.kind = handling,
                        message.tries = message.tries().get(),
                    );
                    let (context, writes) = (context.clone(), writes.clone());
                    let delivery = async move {
                        let hold = message.hold();
                        let delivery =
                            (handler.deliver)(context, writes.clone(), message, deadline);
                        match Caught(Some(delivery)).await {
                            Delivered::Handled => {
                                tracing::debug!("outbox message handled");
                                None
                            },
                            Delivered::Lost => {
                                tracing::warn!(
                                    "an outbox message's claim had passed to another worker"
                                );
                                None
                            },
                            Delivered::Failed(error) => {
                                put_back(&writes, hold, &error, &error).await
                            },
                            Delivered::Undecoded { type_name, error } => {
                                let (recorded, logged) = undecoded(type_name, &error);
                                put_back(&writes, hold, &recorded, &logged).await
                            },
                        }
                    };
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
                if again { Passed::Again } else { Passed::Due(first_due) }
            };
            let finished_within = async {
                stop.closed().await;
                tokio::time::sleep(FINISHED_WITHIN).await;
            };
            let hearing = async {
                if let Session::Listening(listener) = &mut session {
                    ended = Some(hear(listener, &mut woken).await);
                }
                std::future::pending::<std::convert::Infallible>().await
            };
            tokio::select! {
                passed = pass.instrument(span) => passed,
                () = finished_within => {
                    tracing::warn!("the outbox's worker stopped before its messages ended");
                    Passed::Stopped
                },
                never = hearing => match never {},
            }
        };
        if let Some(ended) = ended {
            listen_again(&mut session, &ended);
        }
        let due = match passed {
            Passed::Stopped => return Ok(()),
            Passed::Again => continue,
            Passed::Due(_) if woken => continue,
            Passed::Due(due) => due,
        };
        if stop.is_closed() {
            return Ok(());
        }
        let poll_at = tokio::time::Instant::now() + outbox.poll_every;
        let mut wake = due.map_or(poll_at, |due| due.min(poll_at));
        if let Session::Paused { until } = session {
            wake = wake.min(until);
        }
        let notified = async {
            match &mut session {
                Session::Listening(listener) => listener.notified().await,
                Session::Paused { .. } => std::future::pending().await,
            }
        };
        let notified = tokio::select! {
            biased;
            () = stop.closed() => return Ok(()),
            notified = notified => notified,
            () = tokio::time::sleep_until(wake) => continue,
        };
        let ended = match notified {
            Ok(()) => match &mut session {
                Session::Listening(listener) => listener.drain().err(),
                Session::Paused { .. } => None,
            },
            Err(ended) => Some(ended),
        };
        if let Some(ended) = ended {
            listen_again(&mut session, &ended);
        }
    }
}

enum Passed {
    Again,
    Due(Option<tokio::time::Instant>),
    Stopped,
}

#[expect(
    clippy::large_enum_variant,
    reason = "one for the process, so what a paused one leaves unused is held once, and not boxed"
)]
enum Session {
    Listening(database::listen::Listener),
    Paused { until: tokio::time::Instant },
}

fn listen_again(session: &mut Session, ended: &database::listen::Ended) {
    *session = Session::Paused { until: tokio::time::Instant::now() };
    tracing::warn!(error = %ended, "the outbox's worker listens again");
}

fn pause_ended(until: tokio::time::Instant, now: tokio::time::Instant) -> bool {
    until <= now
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
    let cut = database::queries::outbox::OutboxError::cut(recorded);
    let put = writes.write(async move |connection| {
        database::queries::outbox::fail(connection, hold, &cut).await
    });
    match put.await {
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
        const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;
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
        const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;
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
        const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;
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
        const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;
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
        const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;
        const RETRY: crate::outbox::Policy = crate::outbox::Policy::new_or_panic(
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
    static BOTH_HANDLINGS: [crate::outbox::Handler; 2] = [
        crate::outbox::Handler::outside::<First>(),
        crate::outbox::Handler::in_database::<Third>(),
    ];
    static IN_DATABASE: [crate::outbox::Handler; 1] =
        [crate::outbox::Handler::in_database::<Third>()];
    static SAME: [crate::outbox::Handler; 3] = [
        crate::outbox::Handler::outside::<First>(),
        crate::outbox::Handler::outside::<Second>(),
        crate::outbox::Handler::outside::<AlsoFirst>(),
    ];

    #[test]
    fn an_outbox_is_of_handlers_each_of_an_address_of_its_own() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        assert_eq!(
            outbox.addresses_of(crate::outbox::Handling::Outside),
            [First::ADDRESS, Second::ADDRESS]
        );
        assert_eq!(outbox.addresses_of(crate::outbox::Handling::InDatabase), []);
        assert_eq!(outbox.handler(Second::ADDRESS).address, Second::ADDRESS);
        let both = crate::outbox::Outbox::new(&BOTH_HANDLINGS).unwrap();
        assert_eq!(both.addresses_of(crate::outbox::Handling::Outside), [First::ADDRESS]);
        assert_eq!(both.addresses_of(crate::outbox::Handling::InDatabase), [Third::ADDRESS]);
        assert_eq!(both.addresses(), [First::ADDRESS, Third::ADDRESS]);

        let outside = crate::outbox::Claiming::Outside(vec![First::ADDRESS, Second::ADDRESS]);
        assert_eq!(outbox.claiming(), Some(outside));
        let in_database = crate::outbox::Outbox::new(&IN_DATABASE).unwrap();
        let alone = crate::outbox::Claiming::InDatabase(vec![Third::ADDRESS]);
        assert_eq!(in_database.claiming(), Some(alone));
        let both_claimed = crate::outbox::Claiming::Both {
            outside: vec![First::ADDRESS],
            in_database: vec![Third::ADDRESS],
        };
        assert_eq!(both.claiming(), Some(both_claimed));
        assert_eq!(crate::outbox::Outbox::new(&[]).unwrap().claiming(), None);

        let same = crate::outbox::Outbox::new(&SAME).err().unwrap();
        assert_eq!(same, crate::outbox::HandlersError::SameAddress(First::ADDRESS));
        assert_eq!(same.to_string(), "two handlers have the address first");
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

    fn expired_of(
        address: crate::outbox::Address,
        count: usize,
    ) -> Vec<database::queries::outbox::Expired> {
        let id = database::queries::outbox::MessageId::parse("1").unwrap();
        vec![database::queries::outbox::Expired { id, address }; count]
    }

    #[test]
    fn a_claim_pass_runs_again_when_either_handling_fills_its_expired_cap() {
        let now = time::OffsetDateTime::UNIX_EPOCH;
        let expired_max = usize::from(database::queries::outbox::EXPIRED_MAX.get());
        let claim = |buried, expired, next_due| database::queries::outbox::Claim {
            now,
            messages: vec![],
            expired,
            buried,
            next_due,
        };
        let (soon, later) = (Some(now + time::Duration::SECOND), Some(now + time::Duration::HOUR));
        let empty =
            crate::outbox::ClaimedPass::both(claim(1, vec![], later), claim(1, vec![], soon));
        assert_eq!(empty.claim, claim(2, vec![], soon));
        assert!(!empty.again);

        let full_outside = crate::outbox::ClaimedPass::both(
            claim(0, expired_of(First::ADDRESS, expired_max), None),
            claim(0, vec![], soon),
        );
        assert!(full_outside.again);
        assert_eq!(full_outside.claim.expired.len(), expired_max);
        assert_eq!(full_outside.claim.next_due, soon);

        let full_in_database = crate::outbox::ClaimedPass::both(
            claim(0, expired_of(First::ADDRESS, expired_max - 1), None),
            claim(0, expired_of(Third::ADDRESS, expired_max), None),
        );
        assert!(full_in_database.again);
        assert_eq!(full_in_database.claim.expired.len(), 2 * expired_max - 1);
        assert_eq!(full_in_database.claim.next_due, None);

        let short = crate::outbox::ClaimedPass::one(
            claim(0, expired_of(First::ADDRESS, expired_max - 1), None),
            crate::outbox::BATCH,
        );
        assert!(!short.again);
        let full = crate::outbox::ClaimedPass::one(
            claim(0, expired_of(First::ADDRESS, expired_max), None),
            crate::outbox::BATCH,
        );
        assert!(full.again);
    }

    #[test]
    #[should_panic = "2 buried"]
    fn a_claim_pass_refuses_buried_past_its_batch() {
        let claim = database::queries::outbox::Claim {
            now: time::OffsetDateTime::UNIX_EPOCH,
            messages: vec![],
            expired: vec![],
            buried: 2,
            next_due: None,
        };
        let _ = crate::outbox::ClaimedPass::one(claim, crate::outbox::BATCH_IN_DATABASE);
    }

    #[test]
    #[should_panic = "65 expired"]
    fn a_claim_pass_refuses_expired_past_the_cap() {
        let expired_max = usize::from(database::queries::outbox::EXPIRED_MAX.get());
        let claim = database::queries::outbox::Claim {
            now: time::OffsetDateTime::UNIX_EPOCH,
            messages: vec![],
            expired: expired_of(First::ADDRESS, expired_max + 1),
            buried: 0,
            next_due: None,
        };
        let _ = crate::outbox::ClaimedPass::one(claim, crate::outbox::BATCH);
    }

    async fn claimed_pair()
    -> (database::queries::outbox::Claimed, database::queries::outbox::Claimed) {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let (database, _close_pool) = database::Database::build(
            test_database.database_url(),
            database::PoolOptions::new("test", std::num::NonZeroU16::MIN, wait),
        );
        let first = crate::outbox::Outgoing::new(&First).unwrap();
        let third = crate::outbox::Outgoing::new(&Third).unwrap();
        let (outside, in_database) = database
            .write(async move |connection| {
                crate::outbox::send(connection, &first).await?;
                crate::outbox::send(connection, &third).await?;
                let outside = database::queries::outbox::claim(
                    connection,
                    &[First::ADDRESS],
                    crate::outbox::BATCH,
                )
                .await?;
                let in_database = database::queries::outbox::claim(
                    connection,
                    &[Third::ADDRESS],
                    crate::outbox::BATCH_IN_DATABASE,
                )
                .await?;
                Ok((outside.messages, in_database.messages))
            })
            .await
            .unwrap();
        let [outside] = <[_; 1]>::try_from(outside).unwrap();
        let [in_database] = <[_; 1]>::try_from(in_database).unwrap();
        (outside, in_database)
    }

    #[tokio::test]
    async fn a_claim_pass_runs_again_when_either_handling_fills_its_message_batch() {
        let (outside, in_database) = claimed_pair().await;
        let now = time::OffsetDateTime::UNIX_EPOCH;
        let claim = |messages| database::queries::outbox::Claim {
            now,
            messages,
            expired: vec![],
            buried: 0,
            next_due: None,
        };
        let batch = usize::from(crate::outbox::BATCH.get());
        let short = crate::outbox::ClaimedPass::one(
            claim(vec![outside.clone(); batch - 1]),
            crate::outbox::BATCH,
        );
        assert!(!short.again);
        let full = crate::outbox::ClaimedPass::one(
            claim(vec![outside.clone(); batch]),
            crate::outbox::BATCH,
        );
        assert!(full.again);

        let neither = crate::outbox::ClaimedPass::both(
            claim(vec![outside.clone(); batch - 1]),
            claim(vec![]),
        );
        assert!(!neither.again);
        assert_eq!(neither.claim.messages.len(), batch - 1);

        let full_outside =
            crate::outbox::ClaimedPass::both(claim(vec![outside.clone(); batch]), claim(vec![]));
        assert!(full_outside.again);
        assert_eq!(full_outside.claim.messages.len(), batch);

        let full_in_database =
            crate::outbox::ClaimedPass::both(claim(vec![outside]), claim(vec![in_database]));
        assert!(full_in_database.again);
        assert_eq!(full_in_database.claim.messages.len(), 2);
    }

    #[tokio::test]
    #[should_panic = "2 messages"]
    async fn a_claim_pass_refuses_messages_past_its_batch() {
        let (_, in_database) = claimed_pair().await;
        let claim = database::queries::outbox::Claim {
            now: time::OffsetDateTime::UNIX_EPOCH,
            messages: vec![in_database.clone(), in_database],
            expired: vec![],
            buried: 0,
            next_due: None,
        };
        let _ = crate::outbox::ClaimedPass::one(claim, crate::outbox::BATCH_IN_DATABASE);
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
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(pending.as_mut().poll(&mut context).is_pending());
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

    #[test]
    fn a_pause_ends_at_its_instant() {
        let now = tokio::time::Instant::now();
        let later = now + std::time::Duration::from_nanos(1);
        assert!(crate::outbox::pause_ended(now, now));
        assert!(crate::outbox::pause_ended(now, later));
        assert!(!crate::outbox::pause_ended(later, now));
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
        let (database, _close_pool) = database::Database::build(
            test_database.database_url(),
            database::PoolOptions::new("test", std::num::NonZeroU16::MIN, wait),
        );
        let (sessions, _close_sessions) = database::Sessions::new(test_database.database_url());
        let mut listener = sessions.listen(database::listen::Channel::Outbox).await.unwrap();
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
