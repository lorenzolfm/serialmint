pub use features::outbox::{
    Address, Concurrency, Kind, Message, MessageId, Outgoing, OutgoingError, Policy, SLOTS_MAX,
    Slots, SlotsError, TimeToLive, send,
};

use tracing::Instrument as _;

#[derive(Clone)]
pub struct Context {
    pub database: database_runtime::Database,
    pub lightning: std::sync::Arc<dyn crate::lightning::Lightning>,
    pub mint_keys: std::sync::Arc<features::keysets::MintKeys>,
}

pub type Error = Box<dyn std::error::Error + Send + Sync>;

pub trait InDatabase: features::outbox::Message {
    fn handle(
        connection: &mut database::WriteConnection<'_>,
        id: database::queries::outbox::MessageId,
        message: &Self,
    ) -> impl Future<Output = Result<(), database::Error>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delivery {
    pub id: database::queries::outbox::MessageId,
    pub tries: database::queries::outbox::Try,
    pub revivals: u32,
}

impl Delivery {
    #[must_use]
    pub const fn is_first_delivery(self) -> bool {
        self.tries.get() == 1 && self.revivals == 0
    }
}

pub trait Outside: features::outbox::Message {
    const TRANSACTIONS: database::Budget;

    fn handle(
        context: Context,
        delivery: Delivery,
        message: Self,
    ) -> impl Future<Output = Result<(), Error>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InDatabaseMode {
    PerPod,
    Serial,
}

impl InDatabaseMode {
    const fn stored(self) -> database::queries::outbox::Concurrency {
        match self {
            Self::PerPod => database::queries::outbox::Concurrency::Concurrent,
            Self::Serial => database::queries::outbox::Concurrency::Serial,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    InDatabase(InDatabaseMode),
    Outside(features::outbox::Concurrency),
}

impl Mode {
    const fn handling(self) -> &'static str {
        match self {
            Self::InDatabase(_) => "in_database",
            Self::Outside(_) => "outside",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Delivered {
    Handled,
    Undeleted,
    Lost,
    Failed(String),
    Undecoded { type_name: &'static str, error: String },
}

fn undecoded(type_name: &str, error: &str) -> (String, String) {
    let logged = format!("the payload isn't a {type_name}");
    (format!("{logged}: {error}"), logged)
}

type DeliveryFuture = std::pin::Pin<Box<dyn Future<Output = Delivered> + Send>>;

fn timed_out() -> Delivered {
    Delivered::Failed(format!("timed out after {:?}", database::queries::outbox::HANDLING_MAX))
}

pub struct Handler {
    address: database::queries::outbox::Address,
    mode: Mode,
    deliver: fn(
        Context,
        Writes,
        database::queries::outbox::Claimed,
        tokio::time::Instant,
    ) -> DeliveryFuture,
}

impl Handler {
    #[must_use]
    pub const fn in_database<M: InDatabase>() -> Self {
        let mode = match M::CONCURRENCY {
            features::outbox::Concurrency::Serial => InDatabaseMode::Serial,
            features::outbox::Concurrency::Concurrent(slots) => {
                assert!(
                    slots.get().get() == 1,
                    "an in-database handler runs at most one message at once"
                );
                InDatabaseMode::PerPod
            },
        };
        Self {
            address: M::ADDRESS,
            mode: Mode::InDatabase(mode),
            deliver: deliver_in_database::<M>,
        }
    }

    #[must_use]
    pub const fn outside<M: Outside>() -> Self {
        Self {
            address: M::ADDRESS,
            mode: Mode::Outside(M::CONCURRENCY),
            deliver: deliver_outside::<M>,
        }
    }
}

fn decoded<M: features::outbox::Message>(
    claimed: &database::queries::outbox::Claimed,
) -> Result<M, Delivered> {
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
) -> DeliveryFuture {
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
) -> DeliveryFuture {
    Box::pin(async move {
        let message = match decoded::<M>(&claimed) {
            Ok(message) => message,
            Err(failed) => return failed,
        };
        let delivery =
            Delivery { id: claimed.id(), tries: claimed.tries(), revivals: claimed.revivals() };
        let handled = database::within(M::TRANSACTIONS, M::handle(context, delivery, message));
        match tokio::time::timeout_at(deadline, handled).await {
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
                Delivered::Undeleted
            },
        }
    })
}

pub const CLAIMS_APART_MIN: std::time::Duration = std::time::Duration::from_millis(20);

pub const POLL_EVERY: std::time::Duration = std::time::Duration::from_mins(1);

pub const MAINTAIN_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(feature = "testing")]
pub const POLL_EVERY_MIN: std::time::Duration = std::time::Duration::from_millis(1);
#[cfg(feature = "testing")]
pub const POLL_EVERY_MAX: std::time::Duration = std::time::Duration::from_hours(24);

pub const FINISHED_WITHIN: std::time::Duration =
    std::time::Duration::from_secs(database::queries::outbox::HANDLING_MAX.as_secs() + 5);

const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

const _: () = assert!(!CLAIMS_APART_MIN.is_zero());
const _: () = assert!(CLAIMS_APART_MIN.as_nanos() < RETRY_AFTER.as_nanos());
const _: () = assert!(CLAIMS_APART_MIN.as_nanos() < POLL_EVERY.as_nanos());
const _: () = assert!(CLAIMS_APART_MIN.as_nanos() < MAINTAIN_EVERY.as_nanos());
const _: () = assert!(MAINTAIN_EVERY.as_nanos() <= POLL_EVERY.as_nanos());
#[cfg(feature = "testing")]
const _: () = assert!(POLL_EVERY_MIN.as_nanos() <= POLL_EVERY.as_nanos());
#[cfg(feature = "testing")]
const _: () = assert!(POLL_EVERY.as_nanos() <= POLL_EVERY_MAX.as_nanos());

pub struct Outbox {
    handlers: Vec<&'static Handler>,
    #[cfg(feature = "testing")]
    poll_every: std::time::Duration,
    maintain_every: std::time::Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HandlersError {
    SameAddress(database::queries::outbox::Address),
    TooMany(usize),
    Slots(u16),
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
            Self::Slots(slots) => {
                write!(
                    formatter,
                    "the handlers run {slots} at once, where a pod runs {} at most",
                    features::outbox::SLOTS_MAX,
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
        let mut slots_total: u16 = 0;
        let mut has_in_database = false;
        for (index, handler) in handlers.iter().enumerate() {
            if handlers[..index].iter().any(|before| before.address == handler.address) {
                return Err(HandlersError::SameAddress(handler.address));
            }
            match handler.mode {
                Mode::InDatabase(_) => has_in_database = true,
                Mode::Outside(concurrency) => slots_total += concurrency.slots().get(),
            }
        }
        if has_in_database {
            slots_total += 1;
        }
        if slots_total > features::outbox::SLOTS_MAX {
            return Err(HandlersError::Slots(slots_total));
        }
        assert!(slots_total <= features::outbox::SLOTS_MAX);
        assert!(handlers.len() <= database::queries::outbox::ADDRESSES_MAX);
        Ok(Self {
            handlers: handlers.iter().collect(),
            #[cfg(feature = "testing")]
            poll_every: POLL_EVERY,
            maintain_every: MAINTAIN_EVERY,
        })
    }

    #[cfg(feature = "testing")]
    #[must_use]
    pub fn polling_every(self, every: std::time::Duration) -> Self {
        assert!(every >= POLL_EVERY_MIN, "a poll of 1ms at least: {every:?}");
        assert!(every <= POLL_EVERY_MAX, "a poll of a day at most: {every:?}");
        Self { poll_every: every, ..self }
    }

    #[cfg(feature = "testing")]
    const fn poll_every(&self) -> std::time::Duration {
        self.poll_every
    }

    #[cfg(not(feature = "testing"))]
    #[expect(clippy::unused_self, reason = "reads self.poll_every under the testing feature")]
    const fn poll_every(&self) -> std::time::Duration {
        POLL_EVERY
    }

    #[cfg(feature = "testing")]
    #[must_use]
    pub fn maintaining_every(self, every: std::time::Duration) -> Self {
        assert!(every >= POLL_EVERY_MIN, "maintenance of 1ms apart at least: {every:?}");
        assert!(every <= POLL_EVERY_MAX, "maintenance of a day apart at most: {every:?}");
        Self { maintain_every: every, ..self }
    }

    #[must_use]
    pub fn addresses(&self) -> Vec<database::queries::outbox::Address> {
        self.handlers.iter().map(|handler| handler.address).collect()
    }

    fn loads(&self) -> Loads {
        Loads::new(&self.handlers)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConcurrentLoad {
    Open { in_flight: u16, capacity: features::outbox::Slots, backlogged: bool },
    Full { capacity: features::outbox::Slots },
}

impl ConcurrentLoad {
    const fn empty(capacity: features::outbox::Slots) -> Self {
        Self::Open { in_flight: 0, capacity, backlogged: false }
    }

    const fn in_flight(self) -> u16 {
        match self {
            Self::Open { in_flight, .. } => in_flight,
            Self::Full { capacity } => capacity.get().get(),
        }
    }

    const fn room(self) -> database::queries::outbox::Room {
        match self {
            Self::Open { in_flight, capacity, .. } => {
                let free = capacity.get().get() - in_flight;
                match std::num::NonZeroU16::new(free) {
                    Some(free) => database::queries::outbox::Room::Open(
                        database::queries::outbox::OpenRoom::Concurrent(free),
                    ),
                    None => unreachable!(),
                }
            },
            Self::Full { .. } => database::queries::outbox::Room::Full,
        }
    }

    const fn wants_claim(self, wanted: bool) -> bool {
        match self {
            Self::Open { backlogged, .. } => wanted || backlogged,
            Self::Full { .. } => false,
        }
    }

    fn record_claim(&mut self, took: u16) {
        match self {
            Self::Open { in_flight, capacity, backlogged } => {
                let max = capacity.get().get();
                let asked = max - *in_flight;
                assert!(took <= asked, "{took} of {asked}");
                let next = *in_flight + took;
                if next == max {
                    *self = Self::Full { capacity: *capacity };
                } else {
                    *in_flight = next;
                    *backlogged = false;
                }
            },
            Self::Full { .. } => assert_eq!(took, 0, "{took} of 0"),
        }
    }

    fn finish_one(&mut self) {
        match *self {
            Self::Full { capacity } => {
                *self =
                    Self::Open { in_flight: capacity.get().get() - 1, capacity, backlogged: true };
            },
            Self::Open { in_flight, capacity, backlogged } => {
                assert!(in_flight > 0, "a delivery ended that wasn't in flight");
                *self = Self::Open { in_flight: in_flight - 1, capacity, backlogged };
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SerialLoad {
    Idle { backlogged: bool },
    Running,
}

impl SerialLoad {
    const fn in_flight(self) -> u16 {
        match self {
            Self::Idle { .. } => 0,
            Self::Running => 1,
        }
    }

    const fn room(self) -> database::queries::outbox::Room {
        match self {
            Self::Idle { .. } => {
                database::queries::outbox::Room::Open(database::queries::outbox::OpenRoom::Serial)
            },
            Self::Running => database::queries::outbox::Room::Full,
        }
    }

    const fn wants_claim(self, wanted: bool) -> bool {
        match self {
            Self::Idle { backlogged } => wanted || backlogged,
            Self::Running => false,
        }
    }

    fn record_claim(&mut self, took: u16) {
        match self {
            Self::Idle { backlogged } => {
                assert!(took <= 1, "{took} of 1");
                if took == 1 {
                    *self = Self::Running;
                } else {
                    *backlogged = false;
                }
            },
            Self::Running => assert_eq!(took, 0, "{took} of 0"),
        }
    }

    fn finish_one(&mut self) {
        match *self {
            Self::Running => *self = Self::Idle { backlogged: true },
            Self::Idle { .. } => unreachable!("a delivery ended that wasn't in flight"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Load {
    Concurrent(ConcurrentLoad),
    Serial(SerialLoad),
}

impl Load {
    const fn in_flight(self) -> u16 {
        match self {
            Self::Concurrent(load) => load.in_flight(),
            Self::Serial(load) => load.in_flight(),
        }
    }

    const fn room(self) -> database::queries::outbox::Room {
        match self {
            Self::Concurrent(load) => load.room(),
            Self::Serial(load) => load.room(),
        }
    }

    const fn wants_claim(self, wanted: bool) -> bool {
        match self {
            Self::Concurrent(load) => load.wants_claim(wanted),
            Self::Serial(load) => load.wants_claim(wanted),
        }
    }

    fn record_claim(&mut self, took: u16) {
        match self {
            Self::Concurrent(load) => load.record_claim(took),
            Self::Serial(load) => load.record_claim(took),
        }
    }

    fn finish_one(&mut self) {
        match self {
            Self::Concurrent(load) => load.finish_one(),
            Self::Serial(load) => load.finish_one(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InDatabaseLoad {
    Idle { backlogged: bool },
    Running { index: usize },
}

impl InDatabaseLoad {
    const fn in_flight(self) -> u16 {
        match self {
            Self::Idle { .. } => 0,
            Self::Running { .. } => 1,
        }
    }

    const fn room(self, mode: InDatabaseMode) -> database::queries::outbox::Room {
        match self {
            Self::Idle { .. } => database::queries::outbox::Room::Shared(mode.stored()),
            Self::Running { .. } => database::queries::outbox::Room::Full,
        }
    }

    const fn wants_claim(self, wanted: bool) -> bool {
        match self {
            Self::Idle { backlogged } => wanted || backlogged,
            Self::Running { .. } => false,
        }
    }

    fn record_claim(&mut self, claimed: Option<usize>) {
        match self {
            Self::Idle { backlogged } => {
                if let Some(index) = claimed {
                    *self = Self::Running { index };
                } else {
                    *backlogged = false;
                }
            },
            Self::Running { .. } => {
                assert!(claimed.is_none(), "claimed an in-database message while one ran");
            },
        }
    }

    fn finish_one(&mut self, finished: usize) {
        match *self {
            Self::Running { index } => {
                assert_eq!(index, finished, "in-database slot {finished} ended while {index} ran");
                *self = Self::Idle { backlogged: true };
            },
            Self::Idle { .. } => unreachable!("a delivery ended that wasn't in flight"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotId {
    Outside(usize),
    InDatabase(usize),
}

struct OutsideSlot {
    handler: &'static Handler,
    load: Load,
}

struct InDatabaseSlots {
    handlers: Vec<(&'static Handler, InDatabaseMode)>,
    load: InDatabaseLoad,
}

struct Loads {
    outside: Vec<OutsideSlot>,
    in_database: Option<InDatabaseSlots>,
}

impl Loads {
    fn new(handlers: &[&'static Handler]) -> Self {
        let mut outside = Vec::new();
        let mut in_database = Vec::new();
        for &handler in handlers {
            match handler.mode {
                Mode::InDatabase(mode) => in_database.push((handler, mode)),
                Mode::Outside(features::outbox::Concurrency::Concurrent(slots)) => {
                    outside.push(OutsideSlot {
                        handler,
                        load: Load::Concurrent(ConcurrentLoad::empty(slots)),
                    });
                },
                Mode::Outside(features::outbox::Concurrency::Serial) => outside.push(OutsideSlot {
                    handler,
                    load: Load::Serial(SerialLoad::Idle { backlogged: false }),
                }),
            }
        }
        let in_database = (!in_database.is_empty()).then_some(InDatabaseSlots {
            handlers: in_database,
            load: InDatabaseLoad::Idle { backlogged: false },
        });
        Self { outside, in_database }
    }

    fn in_flight(&self) -> usize {
        let outside: usize =
            self.outside.iter().map(|slot| usize::from(slot.load.in_flight())).sum();
        let in_database =
            self.in_database.as_ref().map_or(0, |slots| usize::from(slots.load.in_flight()));
        outside + in_database
    }

    fn wants_claim(&self, wanted: bool) -> bool {
        self.outside.iter().any(|slot| slot.load.wants_claim(wanted))
            || self.in_database.as_ref().is_some_and(|slots| slots.load.wants_claim(wanted))
    }

    fn rooms(&self) -> database::queries::outbox::Rooms {
        let count =
            self.outside.len() + self.in_database.as_ref().map_or(0, |db| db.handlers.len());
        assert!(count > 0, "a claim of no address claims nothing");
        assert!(count <= database::queries::outbox::ADDRESSES_MAX);
        let mut entries = Vec::with_capacity(count);
        for slot in &self.outside {
            entries.push(database::queries::outbox::AddressRoom {
                address: slot.handler.address,
                room: slot.load.room(),
            });
        }
        if let Some(in_database) = &self.in_database {
            for &(handler, mode) in &in_database.handlers {
                entries.push(database::queries::outbox::AddressRoom {
                    address: handler.address,
                    room: in_database.load.room(mode),
                });
            }
        }
        database::queries::outbox::Rooms::new(entries)
            .unwrap_or_else(|error: database::queries::outbox::RoomsError| unreachable!("{error}"))
    }

    fn slot_of(&self, address: database::queries::outbox::Address) -> (SlotId, &'static Handler) {
        if let Some((index, slot)) =
            self.outside.iter().enumerate().find(|(_, slot)| slot.handler.address == address)
        {
            assert_eq!(slot.handler.address, address);
            return (SlotId::Outside(index), slot.handler);
        }
        if let Some(in_database) = &self.in_database
            && let Some((index, &(handler, _))) = in_database
                .handlers
                .iter()
                .enumerate()
                .find(|(_, (handler, _))| handler.address == address)
        {
            assert_eq!(handler.address, address);
            return (SlotId::InDatabase(index), handler);
        }
        unreachable!("{address:?}: a claim of the handlers' addresses gave another");
    }

    fn record_claim(&mut self, taken: &[database::queries::outbox::Address]) {
        assert!(taken.len() <= usize::from(features::outbox::SLOTS_MAX));
        let mut accounted = 0_usize;
        for slot in &mut self.outside {
            let took = taken.iter().filter(|address| **address == slot.handler.address).count();
            accounted += took;
            let took = u16::try_from(took).unwrap_or_else(|_| unreachable!("{took}"));
            slot.load.record_claim(took);
        }
        if let Some(in_database) = &mut self.in_database {
            let mut claimed = None;
            for (index, &(handler, _)) in in_database.handlers.iter().enumerate() {
                let took = taken.iter().filter(|address| **address == handler.address).count();
                accounted += took;
                if took > 0 {
                    assert_eq!(took, 1, "{took} of 1");
                    assert!(claimed.is_none(), "two in-database messages claimed at once");
                    claimed = Some(index);
                }
            }
            in_database.load.record_claim(claimed);
        }
        assert_eq!(accounted, taken.len(), "{accounted} of {} taken", taken.len());
    }

    fn finish_one(&mut self, slot: SlotId) {
        match slot {
            SlotId::Outside(index) => {
                assert!(index < self.outside.len(), "slot index {index} of {}", self.outside.len());
                self.outside[index].load.finish_one();
            },
            SlotId::InDatabase(index) => {
                let Some(in_database) = &mut self.in_database else {
                    unreachable!("an in-database delivery ended with no in-database handler");
                };
                assert!(
                    index < in_database.handlers.len(),
                    "in-database slot index {index} of {}",
                    in_database.handlers.len()
                );
                in_database.load.finish_one(index);
            },
        }
    }
}

fn next_claim_at(
    after: Option<tokio::time::Instant>,
    now: tokio::time::Instant,
) -> tokio::time::Instant {
    let at = after.map_or(now, |after| now.max(after));
    assert!(at >= now, "next claim {at:?} before {now:?}");
    if let Some(after) = after {
        assert!(at >= after, "next claim {at:?} before {after:?}");
    }
    at
}

#[derive(Clone)]
struct Writes {
    database: database_runtime::Database,
    turn: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl Writes {
    async fn turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.turn.lock().await
    }

    async fn write_with_turn<T, Body>(
        &self,
        turn: tokio::sync::MutexGuard<'_, ()>,
        body: Body,
    ) -> Result<T, database::Error>
    where
        Body: AsyncFn(&mut database::WriteConnection<'_>) -> Result<T, database::Error>,
    {
        let written = database::within(database::Budget::of(1), self.database.write(body)).await;
        drop(turn);
        written
    }

    async fn write<T, Body>(&self, body: Body) -> Result<T, database::Error>
    where
        Body: AsyncFn(&mut database::WriteConnection<'_>) -> Result<T, database::Error>,
    {
        let turn = self.turn().await;
        self.write_with_turn(turn, body).await
    }
}

type Joined = Result<(SlotId, Option<tokio::time::Instant>), tokio::task::JoinError>;

fn finish_delivery(loads: &mut Loads, joined: Joined) -> Option<tokio::time::Instant> {
    let (slot, due_again) = match joined.map_err(tokio::task::JoinError::try_into_panic) {
        Ok(ended) => ended,
        Err(Ok(panicked)) => std::panic::resume_unwind(panicked),
        Err(Err(cancelled)) => unreachable!("a delivery cancelled: {cancelled}"),
    };
    loads.finish_one(slot);
    due_again
}

fn next_maintain_at(
    answered: tokio::time::Instant,
    maintenance: &database::queries::outbox::Maintenance,
    maintain_every: std::time::Duration,
) -> tokio::time::Instant {
    let apart = if maintenance.reached_a_cap() { CLAIMS_APART_MIN } else { maintain_every };
    let at = answered + apart;
    assert!(at > answered, "next maintenance {at:?} is not after {answered:?}");
    at
}

fn report_maintenance(maintenance: &database::queries::outbox::Maintenance) {
    let database::queries::outbox::Maintenance { expired, buried, released } = maintenance;
    let released = *released;
    for address in buried {
        features::outbox::count_processed(*address, features::outbox::Outcome::Dead);
    }
    if !buried.is_empty() {
        let buried = buried.len();
        tracing::error!(buried, "outbox messages are dead, their last try lost");
    }
    if released > 0 {
        tracing::warn!(released, "outbox messages had lapsed claims released");
    }
    for database::queries::outbox::Expired { id, address } in expired {
        features::outbox::count_processed(*address, features::outbox::Outcome::Expired);
        let (id, address) = (**id, address.get());
        tracing::warn!(message.id = id, message.address = address, "an outbox message expired");
    }
}

pub async fn run(
    outbox: Outbox,
    context: Context,
    sessions: database_runtime::Sessions,
    stop: stop::Stop,
) -> Result<(), stop::Error> {
    if outbox.handlers.is_empty() {
        stop.closed().await;
        return Ok(());
    }
    for address in outbox.addresses() {
        features::outbox::count_from_zero(address);
    }
    let writes = Writes {
        database: context.database.clone(),
        turn: std::sync::Arc::new(tokio::sync::Mutex::new(())),
    };
    let addresses: std::sync::Arc<[_]> = outbox.addresses().into();
    let mut loads = outbox.loads();
    let mut deliveries = tokio::task::JoinSet::new();
    let mut session = crate::listen::ListenSession::new(database::listen::Channel::Outbox);
    let mut wanted = true;
    let mut due: Option<tokio::time::Instant> = None;
    let mut claim_after: Option<tokio::time::Instant> = None;
    let mut poll_at = tokio::time::Instant::now();
    let mut maintain_at = poll_at;
    let finished_within = async {
        stop.closed().await;
        tokio::time::sleep(FINISHED_WITHIN).await;
    };
    let mut finished_within = std::pin::pin!(finished_within);
    'running: loop {
        let in_flight = loads.in_flight();
        assert_eq!(deliveries.len(), in_flight);
        assert!(in_flight <= usize::from(features::outbox::SLOTS_MAX));
        if stop.is_closed() {
            break 'running;
        }
        if session.ensure_listening(&sessions, &stop).await {
            wanted = true;
        }
        if stop.is_closed() {
            break 'running;
        }
        if maintain_at <= tokio::time::Instant::now() {
            let turn = tokio::select! {
                biased;
                () = stop.closed() => break 'running,
                Some(joined) = deliveries.join_next() => {
                    if let Some(at) = finish_delivery(&mut loads, joined) {
                        due = Some(due.map_or(at, |due| due.min(at)));
                    }
                    continue 'running;
                },
                turn = writes.turn() => turn,
            };
            if stop.is_closed() {
                drop(turn);
                break 'running;
            }
            let span = tracing::info_span!("outbox maintenance");
            let swept = std::sync::Arc::clone(&addresses);
            let maintained = writes.write_with_turn(turn, async move |connection| {
                database::queries::outbox::maintain(connection, &swept).await
            });
            let maintained = tokio::select! {
                biased;
                () = &mut finished_within => {
                    tracing::warn!("the outbox's worker stopped before its maintenance ended");
                    return Ok(());
                },
                maintained = maintained.instrument(span) => maintained,
            };
            let answered = tokio::time::Instant::now();
            maintain_at = match maintained {
                Ok(maintenance) => {
                    report_maintenance(&maintenance);
                    wanted |= maintenance.swept_any();
                    next_maintain_at(answered, &maintenance, outbox.maintain_every)
                },
                Err(error) => {
                    tracing::warn!(%error, "the outbox's maintenance failed");
                    retry_after(answered)
                },
            };
            continue 'running;
        }
        let claim_wait = if loads.wants_claim(wanted) {
            let now = tokio::time::Instant::now();
            let next_claim = next_claim_at(claim_after, now);
            if next_claim <= now {
                let turn = tokio::select! {
                    biased;
                    () = stop.closed() => break 'running,
                    Some(joined) = deliveries.join_next() => {
                        if let Some(at) = finish_delivery(&mut loads, joined) {
                            due = Some(due.map_or(at, |due| due.min(at)));
                        }
                        continue 'running;
                    },
                    turn = writes.turn() => turn,
                };
                if stop.is_closed() {
                    drop(turn);
                    break 'running;
                }
                claim_after = Some(tokio::time::Instant::now() + CLAIMS_APART_MIN);
                let span =
                    tracing::info_span!("outbox claim", outbox.claimed = tracing::field::Empty);
                let asked = loads.rooms();
                let claimed = writes.write_with_turn(turn, async move |connection| {
                    let began = tokio::time::Instant::now();
                    let claim = database::queries::outbox::claim(connection, &asked).await?;
                    Ok((claim, began))
                });
                let claimed = tokio::select! {
                    biased;
                    () = &mut finished_within => {
                        tracing::warn!("the outbox's worker stopped before its claim ended");
                        return Ok(());
                    },
                    claimed = claimed.instrument(span.clone()) => claimed,
                };
                let answered = tokio::time::Instant::now();
                poll_at = answered + outbox.poll_every();
                let (claim, began) = match claimed {
                    Ok(claimed) => claimed,
                    Err(error) => {
                        tracing::warn!(%error, "the outbox's claim failed");
                        claim_after = Some(retry_after(answered));
                        continue 'running;
                    },
                };
                span.record("outbox.claimed", claim.messages.len());
                wanted = false;
                let claim_now = claim.now;
                due = claim.next_due.map(|at| {
                    assert!(at > claim_now, "next_due {at} is not after {claim_now}");
                    at_instant(answered, claim_now, at)
                });
                assert!(
                    claim.messages.len() <= usize::from(features::outbox::SLOTS_MAX),
                    "{} messages claimed",
                    claim.messages.len()
                );
                let taken: Vec<_> = claim
                    .messages
                    .iter()
                    .map(database::queries::outbox::Claimed::address)
                    .collect();
                loads.record_claim(&taken);

                let deadline = began + database::queries::outbox::HANDLING_MAX;
                for message in claim.messages {
                    let (slot, handler) = loads.slot_of(message.address());
                    let handling = handler.mode.handling();
                    let span = tracing::info_span!(
                        parent: &span,
                        "outbox message",
                        message.id = %*message.id(),
                        message.address = message.address().get(),
                        message.kind = handling,
                        message.tries = message.tries().get(),
                    );
                    let (context, writes) = (context.clone(), writes.clone());
                    let delivery = async move {
                        let (hold, address) = (message.hold(), message.address());
                        let delivery =
                            (handler.deliver)(context, writes.clone(), message, deadline);
                        let due_again = match Caught(Some(delivery)).await {
                            Delivered::Handled => {
                                features::outbox::count_processed(
                                    address,
                                    features::outbox::Outcome::Handled,
                                );
                                tracing::debug!("outbox message handled");
                                None
                            },
                            Delivered::Undeleted => None,
                            Delivered::Lost => {
                                tracing::warn!(
                                    "an outbox message's claim had passed to another worker"
                                );
                                None
                            },
                            Delivered::Failed(error) => {
                                put_back(&writes, address, hold, &error, &error).await
                            },
                            Delivered::Undecoded { type_name, error } => {
                                let (recorded, logged) = undecoded(type_name, &error);
                                put_back(&writes, address, hold, &recorded, &logged).await
                            },
                        };
                        (slot, due_again.map(|at| at_instant(answered, claim_now, at)))
                    };
                    deliveries.spawn(delivery.instrument(span));
                }
                continue 'running;
            }
            Some(next_claim)
        } else {
            None
        };

        let mut wake = due.map_or(poll_at, |due| due.min(poll_at)).min(maintain_at);
        if let Some(until) = session.paused_until() {
            wake = wake.min(until);
        }
        if let Some(next_claim) = claim_wait {
            wake = wake.min(next_claim);
        }
        let notified = async {
            match session.listener_mut() {
                Some(listener) => listener.notified().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            () = stop.closed() => break 'running,
            Some(joined) = deliveries.join_next() => {
                if let Some(at) = finish_delivery(&mut loads, joined) {
                    due = Some(due.map_or(at, |due| due.min(at)));
                }
            },
            notified = notified => {
                wanted = true;
                let ended = match notified {
                    Ok(()) => session.listener_mut().and_then(|listener| listener.drain().err()),
                    Err(ended) => Some(ended),
                };
                if let Some(ended) = ended {
                    session.listen_again(&ended);
                }
            },
            () = tokio::time::sleep_until(wake) => {
                let now = tokio::time::Instant::now();
                if poll_at <= now {
                    wanted = true;
                    poll_at = now + outbox.poll_every();
                }
                if due.is_some_and(|due| due <= now) {
                    wanted = true;
                    due = None;
                }
            },
        }
    }
    let remaining = deliveries.len();
    assert!(
        remaining <= usize::from(features::outbox::SLOTS_MAX),
        "{remaining} deliveries in flight"
    );
    for _ in 0..remaining {
        tokio::select! {
            biased;
            () = &mut finished_within => {
                tracing::warn!("the outbox's worker stopped before its messages ended");
                return Ok(());
            },
            joined = deliveries.join_next() => {
                let Some(joined) = joined else {
                    unreachable!("a delivery for each in-flight message");
                };
                finish_delivery(&mut loads, joined);
            },
        }
    }
    assert!(deliveries.is_empty());
    assert_eq!(loads.in_flight(), 0);
    Ok(())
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

struct Caught(Option<DeliveryFuture>);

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
    database: database_runtime::Database,
    addresses: Vec<database::queries::outbox::Address>,
    draining: stop::Draining,
    stop: stop::Stop,
) {
    let gauge = opentelemetry::global::meter(env!("CARGO_PKG_NAME"))
        .u64_gauge("serialmint.outbox")
        .with_unit("{message}")
        .with_description(
            "The messages that the outbox holds, by state and address, from the leader alone",
        )
        .build();
    let mut shown = std::collections::BTreeSet::new();
    loop {
        let named = addresses.clone();
        let count = database::within(
            database::Budget::of(1),
            database.read(async move |connection| {
                database::queries::outbox::count_by_state(connection, &named).await
            }),
        );
        let counted = tokio::select! {
            () = stop.closed() => break,
            counted = count => counted,
        };
        match counted {
            Ok(counts) => {
                if counts.more {
                    tracing::warn!("the outbox holds messages of more addresses than it counts");
                }
                let points = points(&addresses, counts, &shown);
                for (point, count) in &points {
                    record(&gauge, point, *count);
                }
                shown = held(points, &shown);
            },
            Err(error) => tracing::warn!(%error, "the outbox's messages weren't counted"),
        }
        tokio::select! {
            () = stop.closed() => break,
            () = tokio::time::sleep(telemetry::METRICS_INTERVAL) => {},
        }
    }
    if !draining.has_begun() {
        for point in &shown {
            record(&gauge, point, 0);
        }
    }
}

fn record(gauge: &opentelemetry::metrics::Gauge<u64>, (state, address): &Point, count: u64) {
    let attributes = [
        opentelemetry::KeyValue::new("message.state", *state),
        opentelemetry::KeyValue::new("message.address", address.clone()),
    ];
    gauge.record(count, &attributes);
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
    address: database::queries::outbox::Address,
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
            features::outbox::count_processed(address, features::outbox::Outcome::Dead);
            tracing::error!(error, "an outbox message failed its last try, and is dead");
            None
        },
        Ok(database::queries::outbox::PutBack::Expired) => {
            features::outbox::count_processed(address, features::outbox::Outcome::Expired);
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
        const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::concurrent(3);
    }

    impl crate::outbox::Outside for First {
        const TRANSACTIONS: database::Budget = database::Budget::of(0);

        fn handle(
            _: crate::outbox::Context,
            _: crate::outbox::Delivery,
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
        const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::Serial;
    }

    impl crate::outbox::Outside for Second {
        const TRANSACTIONS: database::Budget = database::Budget::of(0);

        fn handle(
            _: crate::outbox::Context,
            _: crate::outbox::Delivery,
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
        const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::concurrent(3);
    }

    impl crate::outbox::Outside for AlsoFirst {
        const TRANSACTIONS: database::Budget = database::Budget::of(0);

        fn handle(
            _: crate::outbox::Context,
            _: crate::outbox::Delivery,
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
        const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::concurrent(1);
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
    struct Wide<const SLOTS: u16>;

    impl<const SLOTS: u16> crate::outbox::Message for Wide<SLOTS> {
        const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("wide");
        const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;
        const CONCURRENCY: crate::outbox::Concurrency =
            crate::outbox::Concurrency::concurrent(SLOTS);
    }

    impl<const SLOTS: u16> crate::outbox::Outside for Wide<SLOTS> {
        const TRANSACTIONS: database::Budget = database::Budget::of(0);

        fn handle(
            _: crate::outbox::Context,
            _: crate::outbox::Delivery,
            _: Self,
        ) -> impl Future<Output = Result<(), crate::outbox::Error>> {
            std::future::ready(Ok(()))
        }
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Alone;

    impl crate::outbox::Message for Alone {
        const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("alone");
        const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;
        const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::Serial;
    }

    impl crate::outbox::InDatabase for Alone {
        fn handle(
            _: &mut database::WriteConnection<'_>,
            _: crate::outbox::MessageId,
            _: &Self,
        ) -> impl Future<Output = Result<(), database::Error>> {
            std::future::ready(Ok(()))
        }
    }
    static UNIQUE: [crate::outbox::Handler; 2] =
        [crate::outbox::Handler::outside::<First>(), crate::outbox::Handler::outside::<Second>()];
    static SAME: [crate::outbox::Handler; 3] = [
        crate::outbox::Handler::outside::<First>(),
        crate::outbox::Handler::outside::<Second>(),
        crate::outbox::Handler::outside::<AlsoFirst>(),
    ];

    #[test]
    fn an_outbox_is_of_handlers_each_of_an_address_of_its_own() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        assert_eq!(outbox.addresses(), [First::ADDRESS, Second::ADDRESS]);
        let loads = outbox.loads();
        assert_eq!(loads.slot_of(First::ADDRESS).0, crate::outbox::SlotId::Outside(0));
        assert_eq!(loads.slot_of(Second::ADDRESS).0, crate::outbox::SlotId::Outside(1));
        let none: [crate::outbox::Address; 0] = [];
        assert_eq!(crate::outbox::Outbox::new(&[]).unwrap().addresses(), none);

        let same = crate::outbox::Outbox::new(&SAME).err().unwrap();
        assert_eq!(same, crate::outbox::HandlersError::SameAddress(First::ADDRESS));
        assert_eq!(same.to_string(), "two handlers have the address first");
    }

    static TWELVE_AT_ONCE: [crate::outbox::Handler; 1] =
        [crate::outbox::Handler::outside::<Wide<12>>()];
    static ONE_IN_DATABASE: [crate::outbox::Handler; 1] =
        [crate::outbox::Handler::in_database::<Third>()];
    static SERIAL_IN_DATABASE: [crate::outbox::Handler; 1] =
        [crate::outbox::Handler::in_database::<Alone>()];

    #[test]
    fn slots_are_one_to_twelve_and_in_database_runs_one_at_most() {
        for count in [1, 2, 12] {
            assert_eq!(crate::outbox::Slots::new(count).map(|s| s.get().get()), Ok(count));
        }
        for count in [0, 13, u16::MAX] {
            let error = crate::outbox::Slots::new(count).unwrap_err();
            assert_eq!(error, crate::outbox::SlotsError(count));
            assert_eq!(error.to_string(), format!("{count} slots, where a handler runs 1 to 12"));
        }
        for handlers in [&TWELVE_AT_ONCE, &ONE_IN_DATABASE, &SERIAL_IN_DATABASE] {
            assert!(crate::outbox::Outbox::new(handlers).is_ok());
        }
    }

    static FIVE_IN_ALL: [crate::outbox::Handler; 4] = [
        crate::outbox::Handler::outside::<First>(),
        crate::outbox::Handler::outside::<Second>(),
        crate::outbox::Handler::in_database::<Third>(),
        crate::outbox::Handler::in_database::<Alone>(),
    ];
    static THIRTEEN_IN_ALL: [crate::outbox::Handler; 2] = [
        crate::outbox::Handler::outside::<Wide<12>>(),
        crate::outbox::Handler::in_database::<Alone>(),
    ];

    #[test]
    fn a_pod_runs_twelve_at_once_at_most_of_all_its_addresses() {
        assert!(crate::outbox::Outbox::new(&FIVE_IN_ALL).is_ok());
        let error = crate::outbox::Outbox::new(&THIRTEEN_IN_ALL).err().unwrap();
        assert_eq!(error, crate::outbox::HandlersError::Slots(13));
        assert_eq!(error.to_string(), "the handlers run 13 at once, where a pod runs 12 at most");
    }

    fn room(
        address: crate::outbox::Address,
        room: database::queries::outbox::Room,
    ) -> database::queries::outbox::AddressRoom {
        database::queries::outbox::AddressRoom { address, room }
    }

    fn concurrent(rows: u16) -> database::queries::outbox::Room {
        database::queries::outbox::Room::Open(database::queries::outbox::OpenRoom::Concurrent(
            std::num::NonZeroU16::new(rows).unwrap(),
        ))
    }

    const FULL: database::queries::outbox::Room = database::queries::outbox::Room::Full;
    const SERIAL: database::queries::outbox::Room =
        database::queries::outbox::Room::Open(database::queries::outbox::OpenRoom::Serial);
    const SHARED_CONCURRENT: database::queries::outbox::Room =
        database::queries::outbox::Room::Shared(database::queries::outbox::Concurrency::Concurrent);
    const SHARED_SERIAL: database::queries::outbox::Room =
        database::queries::outbox::Room::Shared(database::queries::outbox::Concurrency::Serial);

    #[test]
    fn an_address_tracks_its_room_and_backlog_across_claims_and_finished_deliveries() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        let mut loads = outbox.loads();
        let expected = |first, second| {
            database::queries::outbox::Rooms::new(vec![
                room(First::ADDRESS, first),
                room(Second::ADDRESS, second),
            ])
            .unwrap()
        };

        assert_eq!(loads.rooms(), expected(concurrent(3), SERIAL));
        assert!(!loads.wants_claim(false));
        assert!(loads.wants_claim(true));

        loads.record_claim(&[First::ADDRESS, First::ADDRESS, Second::ADDRESS]);
        assert_eq!(loads.rooms(), expected(concurrent(1), FULL));
        assert!(!loads.wants_claim(false));
        assert!(loads.wants_claim(true));

        loads.record_claim(&[First::ADDRESS]);
        assert!(!loads.wants_claim(true));

        let now = tokio::time::Instant::now();
        let soon = now + std::time::Duration::from_secs(1);
        assert_eq!(
            crate::outbox::finish_delivery(
                &mut loads,
                Ok((crate::outbox::SlotId::Outside(1), None))
            ),
            None
        );
        assert_eq!(loads.rooms(), expected(FULL, SERIAL));
        assert!(loads.wants_claim(false));

        assert_eq!(
            crate::outbox::finish_delivery(
                &mut loads,
                Ok((crate::outbox::SlotId::Outside(0), Some(soon))),
            ),
            Some(soon)
        );
        assert_eq!(loads.rooms(), expected(concurrent(1), SERIAL));
        assert!(loads.wants_claim(false));

        loads.record_claim(&[]);
        assert!(!loads.wants_claim(false));
        assert_eq!(
            crate::outbox::finish_delivery(
                &mut loads,
                Ok((crate::outbox::SlotId::Outside(0), None))
            ),
            None
        );
        assert_eq!(
            crate::outbox::finish_delivery(
                &mut loads,
                Ok((crate::outbox::SlotId::Outside(0), None))
            ),
            None
        );
        assert_eq!(loads.rooms(), expected(concurrent(3), SERIAL));
    }

    #[test]
    fn in_database_handlers_share_one_slot_across_all_of_their_addresses() {
        let outbox = crate::outbox::Outbox::new(&FIVE_IN_ALL).unwrap();
        let mut loads = outbox.loads();
        let expected = |first, second, third, alone| {
            database::queries::outbox::Rooms::new(vec![
                room(First::ADDRESS, first),
                room(Second::ADDRESS, second),
                room(Third::ADDRESS, third),
                room(Alone::ADDRESS, alone),
            ])
            .unwrap()
        };

        assert_eq!(loads.slot_of(Third::ADDRESS).0, crate::outbox::SlotId::InDatabase(0));
        assert_eq!(loads.slot_of(Alone::ADDRESS).0, crate::outbox::SlotId::InDatabase(1));
        assert_eq!(
            loads.rooms(),
            expected(concurrent(3), SERIAL, SHARED_CONCURRENT, SHARED_SERIAL)
        );

        loads.record_claim(&[Third::ADDRESS]);
        assert_eq!(loads.in_flight(), 1);
        assert_eq!(loads.rooms(), expected(concurrent(3), SERIAL, FULL, FULL));
        assert!(!loads.wants_claim(false));

        assert_eq!(
            crate::outbox::finish_delivery(
                &mut loads,
                Ok((crate::outbox::SlotId::InDatabase(0), None)),
            ),
            None
        );
        assert_eq!(loads.in_flight(), 0);
        assert!(loads.wants_claim(false));
        assert_eq!(
            loads.rooms(),
            expected(concurrent(3), SERIAL, SHARED_CONCURRENT, SHARED_SERIAL)
        );

        loads.record_claim(&[]);
        assert!(!loads.wants_claim(false));
    }

    #[test]
    #[should_panic = "two in-database messages claimed at once"]
    fn a_claim_that_took_two_in_database_addresses_is_a_bug() {
        let outbox = crate::outbox::Outbox::new(&FIVE_IN_ALL).unwrap();
        let mut loads = outbox.loads();
        loads.record_claim(&[Third::ADDRESS, Alone::ADDRESS]);
    }

    #[test]
    #[should_panic = "claimed an in-database message while one ran"]
    fn a_claim_that_took_an_in_database_message_while_one_ran_is_a_bug() {
        let outbox = crate::outbox::Outbox::new(&FIVE_IN_ALL).unwrap();
        let mut loads = outbox.loads();
        loads.record_claim(&[Third::ADDRESS]);
        loads.record_claim(&[Alone::ADDRESS]);
    }

    #[test]
    #[should_panic = "2 of 1"]
    fn a_claim_that_took_more_than_an_address_asked_for_is_a_bug() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        let mut loads = outbox.loads();
        loads.record_claim(&[Second::ADDRESS; 2]);
    }

    #[test]
    #[should_panic = "2 of 1"]
    fn a_claim_that_took_past_a_concurrent_address_s_free_slots_is_a_bug() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        let mut loads = outbox.loads();
        loads.record_claim(&[First::ADDRESS; 2]);
        loads.record_claim(&[First::ADDRESS; 2]);
    }

    #[test]
    #[should_panic = "1 of 0"]
    fn a_claim_that_took_for_a_full_address_is_a_bug() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        let mut loads = outbox.loads();
        loads.record_claim(&[Second::ADDRESS]);
        loads.record_claim(&[Second::ADDRESS]);
    }

    #[test]
    #[should_panic = "0 of 1 taken"]
    fn a_claim_that_took_an_unlisted_address_is_a_bug() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        let mut loads = outbox.loads();
        loads.record_claim(&[Third::ADDRESS]);
    }

    #[test]
    fn a_claim_comes_twenty_milliseconds_after_the_last_at_the_soonest() {
        let now = tokio::time::Instant::now();
        let apart = std::time::Duration::from_millis(20);
        assert_eq!(crate::outbox::CLAIMS_APART_MIN, apart);
        assert_eq!(crate::outbox::next_claim_at(None, now), now);
        assert_eq!(crate::outbox::next_claim_at(Some(now + apart), now), now + apart);
        let soon = now + std::time::Duration::from_millis(15);
        assert_eq!(crate::outbox::next_claim_at(Some(soon), now), soon);
        let past = now.checked_sub(std::time::Duration::from_secs(1)).unwrap();
        assert_eq!(crate::outbox::next_claim_at(Some(past), now), now);
    }

    #[test]
    #[should_panic = "a delivery ended that wasn't in flight"]
    fn a_delivery_that_ends_with_none_in_flight_is_a_bug() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        let mut loads = outbox.loads();
        let _ = crate::outbox::finish_delivery(
            &mut loads,
            Ok((crate::outbox::SlotId::Outside(0), None)),
        );
    }

    #[test]
    #[should_panic = "slot index 2 of 2"]
    fn a_delivery_with_an_out_of_bounds_index_is_a_bug() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        let mut loads = outbox.loads();
        let _ = crate::outbox::finish_delivery(
            &mut loads,
            Ok((crate::outbox::SlotId::Outside(2), None)),
        );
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
    fn a_poll_is_of_a_millisecond_to_a_day() {
        let outbox = crate::outbox::Outbox::new(&UNIQUE).unwrap();
        assert_eq!(outbox.poll_every(), std::time::Duration::from_mins(1));
        let least = crate::outbox::Outbox::new(&UNIQUE)
            .unwrap()
            .polling_every(std::time::Duration::from_millis(1));
        assert_eq!(least.poll_every(), std::time::Duration::from_millis(1));
        let most = crate::outbox::Outbox::new(&UNIQUE)
            .unwrap()
            .polling_every(std::time::Duration::from_hours(24));
        assert_eq!(most.poll_every(), std::time::Duration::from_hours(24));
    }

    #[test]
    fn maintenance_is_of_a_millisecond_to_a_day_and_ten_seconds_apart_unless_said() {
        let outbox = || crate::outbox::Outbox::new(&UNIQUE).unwrap();
        assert_eq!(outbox().maintain_every, std::time::Duration::from_secs(10));
        for every in [std::time::Duration::from_millis(1), std::time::Duration::from_hours(24)] {
            assert_eq!(outbox().maintaining_every(every).maintain_every, every);
        }
    }

    #[test]
    fn maintenance_comes_at_its_interval_and_twenty_milliseconds_after_a_sweep_at_its_cap() {
        let answered = tokio::time::Instant::now();
        let every = std::time::Duration::from_secs(10);
        let released_max = usize::from(database::queries::outbox::RELEASED_MAX.get());
        let soon = std::time::Duration::from_millis(20);
        for (released, apart) in [(0, every), (released_max - 1, every), (released_max, soon)] {
            let maintenance = database::queries::outbox::Maintenance {
                expired: vec![],
                buried: vec![],
                released,
            };
            let at = crate::outbox::next_maintain_at(answered, &maintenance, every);
            assert_eq!(at, answered + apart, "{released} released");
        }
    }

    #[test]
    #[should_panic = "maintenance of a day apart at most"]
    fn maintenance_past_a_day_apart_is_refused() {
        let past = std::time::Duration::from_hours(24) + std::time::Duration::from_millis(1);
        let _ = crate::outbox::Outbox::new(&UNIQUE).unwrap().maintaining_every(past);
    }

    #[test]
    #[should_panic = "maintenance of 1ms apart at least"]
    fn maintenance_without_a_gap_is_refused() {
        let none = std::time::Duration::ZERO;
        let _ = crate::outbox::Outbox::new(&UNIQUE).unwrap().maintaining_every(none);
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
        let panics: crate::outbox::DeliveryFuture = Box::pin(async { panic!("refused") });
        assert_eq!(
            crate::outbox::Caught(Some(panics)).await,
            crate::outbox::Delivered::Failed("panicked: refused".to_owned())
        );
        let handled: crate::outbox::DeliveryFuture =
            Box::pin(async { crate::outbox::Delivered::Handled });
        assert_eq!(crate::outbox::Caught(Some(handled)).await, crate::outbox::Delivered::Handled);

        let unpolled: crate::outbox::DeliveryFuture = Box::pin({
            let guard = PanicsOnDrop;
            async move {
                let _guard = guard;
                crate::outbox::Delivered::Handled
            }
        });
        drop(crate::outbox::Caught(Some(unpolled)));
        let mut pending: crate::outbox::DeliveryFuture = Box::pin({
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

    #[test]
    fn delivery_is_first_delivery_only_on_first_try_without_revivals() {
        let id =
            crate::outbox::MessageId::new(database::types::PositiveBigint::try_from(1).unwrap());
        let policy = database::queries::outbox::Policy::new_or_panic(
            2,
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(2),
        );
        let first_try = database::queries::outbox::Try::new(1, policy).unwrap();
        let retry = database::queries::outbox::Try::new(2, policy).unwrap();

        assert!(crate::outbox::Delivery { id, tries: first_try, revivals: 0 }.is_first_delivery());
        assert!(!crate::outbox::Delivery { id, tries: retry, revivals: 0 }.is_first_delivery());
        assert!(!crate::outbox::Delivery { id, tries: first_try, revivals: 1 }.is_first_delivery());
        assert!(!crate::outbox::Delivery { id, tries: retry, revivals: 1 }.is_first_delivery());
    }
}
