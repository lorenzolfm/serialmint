//! A watch: a client's stream of the latest value of something that it cares about, such as a
//! payment's status, which the server pushes each time it changes, instead of the client polling
//! for it. Postgres carries it, as it carries the outbox: a trigger notifies the channel `watch` as
//! each change of a watched row commits, naming the row, and the row holds what it changed to, as
//! the migration of `watch_notify` says. `LISTEN/NOTIFY` only says that something changed.
//!
//! # A watch, and its value
//!
//! A watch is a type of a feature's own, a [`Watch`]: its [`Topic`], a constant, which the table's
//! trigger names too, the key of a row, as a client names what it watches, the value that a client
//! is sent, and a read of the values of some keys, each with its [`Version`], which grows with each
//! change of the row. A row that changes once can read its version from what it holds, as a
//! sample's does from whether it is archived; one that changes more holds a column of it, which
//! each write of the row grows.
//!
//! A value can be the last of its key, [`Watch::is_last`], as a payment's that has settled: its
//! watch ends once it has been sent.
//!
//! # What a watcher is promised
//!
//! - **The current value as it opens, then the latest after each change.** Two changes close
//!   together may come as one, the second: `NOTIFY` folds the identical notifications of a
//!   transaction into one, and a watcher that reads slowly skips to the newest value instead of
//!   falling behind. Each key's value is held once, in a [`tokio::sync::watch`], whatever the
//!   number of its watchers, and a watcher clones it only as it sends it: so what a watcher holds
//!   is that one value, and what HTTP/2's window holds of what was sent already, which its flow
//!   control bounds.
//! - **Never an older value after a newer one, nor one twice.** A value replaces the one held only
//!   where its version is greater, and a watcher sends one only where its version is greater than
//!   that of the last that it sent. So the read as a watch opens, and a read after a notification
//!   that came meanwhile, can't send one value twice, or an older one after a newer one, whichever
//!   answers first.
//! - **Nothing is lost on a reconnect.** After each `LISTEN`, the listener reads each key that a
//!   watcher of this pod watches again, so a change that committed while it wasn't listening still
//!   reaches its watchers.
//! - **Only committed changes.** The notification belongs to the write's transaction, so one that
//!   rolls back reaches nobody.
//!
//! A row that is deleted ends its watches, as [`End::Gone`], where its table's trigger notifies at
//! the `DELETE` too: the listener's read finds no row of the key. A key is watched only once its
//! row is there, as a watch of a key that no row has is [`Opened::NotFound`], so a read that finds
//! no row of a watched key says that the row went. A `TRUNCATE`, which fires no row's trigger, and
//! a `DELETE` that the trigger doesn't notify, leave the watchers the last value that they had,
//! until the idle limit ends them.
//!
//! # The pod's one listener
//!
//! [`run`], for every watch of the pod, on a session of its own, and not one for each watcher: a
//! notification names its topic and key, and wakes only the watchers of that key, through the
//! [`Hub`] of that topic. The keys that changed are read again in batches of [`READ_KEYS_MAX`] at
//! most, one read for each batch, however many notifications named them, and the notifications
//! that come while a read runs are taken as they come, so that none waits in the session's queue,
//! which has no bound. A key that no watcher of this pod watches is dropped as its notification
//! comes. A read that fails is made again after a pause, and a `LISTEN` that fails too, as the
//! outbox's are.
//!
//! # Bounds
//!
//! - The watches that a pod holds open at once: [`STREAMS_MAX`]. One past it is refused, as
//!   [`Refused::Full`]. How many a client may hold, of a pod's, is #24's, with the other limits of
//!   what a client holds open.
//! - How long a watch may go without a value: [`IDLE_MAX`], after which it ends, as [`End::Idle`],
//!   and the client opens it again, which costs a read, and sends it the current value. So a watch
//!   whose row never changes again, or was deleted, doesn't hold its stream for good.
//! - The stop: each watch ends as it comes, as [`End::Stopped`], before the server waits for what
//!   it has in flight, and a watch that opens after it is refused, as [`Refused::Stopping`]. The
//!   listener ends with it, and its session closes.

use std::{
    collections::{HashMap, VecDeque, hash_map::Entry},
    convert::Infallible,
    fmt,
    hash::Hash,
    num::NonZeroUsize,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use database::{
    Database, ReadConnection,
    listen::{Channel, Ended, Listener},
};
use stop::{Guard, Stop};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::{Instant, sleep_until, timeout},
};

/// What names a watch, in each notification of its rows' changes, and in the trigger that sends
/// them: lowercase words, each of `a` to `z` and `0` to `9`, joined by `-`, of [`TOPIC_SIZE_MAX`]
/// bytes at most, as `watch_notify` holds the trigger's to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Topic(&'static str);

/// The most bytes that a [`Topic`] is, as `watch_notify` holds it.
pub const TOPIC_SIZE_MAX: usize = 64;

impl Topic {
    /// Panics where `topic` breaks the rule, which a `const` makes a build that fails.
    #[must_use]
    pub const fn new(topic: &'static str) -> Self {
        assert!(is_topic(topic), "a watch's topic is lowercase words joined by '-'");
        Self(topic)
    }

    #[must_use]
    pub const fn get(self) -> &'static str {
        self.0
    }
}

/// Whether `text` keeps a [`Topic`]'s rule: one word or more, each of `a` to `z` and `0` to `9`,
/// a `-` between each two, and [`TOPIC_SIZE_MAX`] bytes at most.
const fn is_topic(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > TOPIC_SIZE_MAX {
        return false;
    }
    // Whether the byte before is a `-`, or there is none, so a word starts here.
    let mut word_starts = true;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'a'..=b'z' | b'0'..=b'9' => word_starts = false,
            b'-' if !word_starts => word_starts = true,
            _ => return false,
        }
        index += 1;
    }
    // Not after a `-`, which would end the text with no word.
    !word_starts
}

/// Which change of its row a value is: greater for each later change, so that of two values of
/// one key, the newer is the one of the greater version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u64);

impl Version {
    #[must_use]
    pub const fn new(version: u64) -> Self {
        Self(version)
    }
}

/// A value, and the [`Version`] of its row that it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Versioned<V> {
    pub version: Version,
    pub value: V,
}

/// What a read of a watch's keys gives: each key that has a row, with its value.
pub type Values<W> = Vec<(<W as Watch>::Key, Versioned<<W as Watch>::Value>)>;

/// What a key's channel holds, for its watchers.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Slot<V> {
    /// A watcher subscribed, and no read of the key has answered yet.
    Unread,
    /// The latest value that a read gave.
    Present(Versioned<V>),
    /// A read found no row of the key: the last that a key holds, after every version.
    Gone,
}

/// A watch: a type of a feature's own, of rows that a client watches by their key, whose table's
/// trigger notifies the channel `watch` under [`Watch::TOPIC`] at each change, as the migration of
/// `watch_notify` says.
pub trait Watch: Send + Sync + 'static {
    /// What the trigger of the table names its notifications by.
    const TOPIC: Topic;

    /// What a client names a row by, and what the trigger's notification names it by, as text.
    type Key: Clone + Eq + Hash + fmt::Debug + Send + Sync + 'static;

    /// What a watcher is sent of a row.
    type Value: Clone + Send + Sync + 'static;

    /// The key that `text`, a notification's, names, or `None` where it names none, which is
    /// dropped.
    fn key(text: &str) -> Option<Self::Key>;

    /// The value of each of `keys`, of [`READ_KEYS_MAX`] at most, that has a row, with its version,
    /// in any order: one for each at most, and none for a key that has no row, which ends the
    /// watches of that key, as a key is watched only once its row is there.
    fn read(
        connection: &mut ReadConnection<'_>,
        keys: &[Self::Key],
    ) -> impl Future<Output = Result<Values<Self>, database::Error>> + Send;

    /// Whether `value` is the last that its key will have, after which its watch ends.
    fn is_last(value: &Self::Value) -> bool;
}

/// The most watches that a pod holds open at once, of every topic: each holds a stream of its
/// client's connection, and a permit, and the key's value is held once, however many watch it.
pub const STREAMS_MAX: NonZeroUsize = NonZeroUsize::new(1024).unwrap();

/// How long a watch may go without a value, after which it ends, and the client opens it again.
pub const IDLE_MAX: Duration = Duration::from_mins(10);

/// The most keys that one read of the listener's reads, of one topic, as each is a key of the
/// `WHERE` that it binds.
pub const READ_KEYS_MAX: usize = 100;

/// The pause after a `LISTEN`, or a read, that failed, as one does while the server is down,
/// before the next. From its answer, as the outbox's.
const RETRY_AFTER: Duration = Duration::from_secs(5);

/// The most that a `LISTEN` waits for its session.
const LISTEN_WAIT_MAX: Duration = Duration::from_secs(5);

/// What each watch of a pod is held to: the stop of every one of them, and its bounds.
struct Bounds {
    stop: Stop,
    streams: Arc<Semaphore>,
    /// The permits of `streams`, which no more keys than are held at once, as each has a watcher.
    streams_max: NonZeroUsize,
    idle_max: Duration,
}

/// The watches of a pod: a [`Hub`] for each topic, which the boot makes, and which a request opens
/// a watch through, and the bounds of every one. [`run`] listens for them all, and its end is their
/// stop, as this holds the guard that brings it.
pub struct Watches {
    hubs: Vec<Arc<dyn Fanout>>,
    bounds: Arc<Bounds>,
    /// Its drop, as [`run`] ends, or as a test does, ends every watch.
    _guard: Guard,
}

impl Watches {
    /// None yet, [`STREAMS_MAX`] of them open at once at most, and each for [`IDLE_MAX`] without a
    /// value.
    #[expect(
        clippy::new_without_default,
        reason = "it holds the guard of its watches' stop, and is no value of nothing"
    )]
    #[must_use]
    pub fn new() -> Self {
        Self::bounded(STREAMS_MAX, IDLE_MAX)
    }

    /// None yet, `streams_max` of them open at once at most, each for `idle_max` without a value,
    /// as a test takes it.
    #[must_use]
    pub fn bounded(streams_max: NonZeroUsize, idle_max: Duration) -> Self {
        assert!(!idle_max.is_zero(), "a watch idle for no time would end at once");
        let (stop, guard) = stop::new();
        let streams = Arc::new(Semaphore::new(streams_max.get()));
        let bounds = Arc::new(Bounds { stop, streams, streams_max, idle_max });
        Self { hubs: Vec::new(), bounds, _guard: guard }
    }

    /// The hub of `W`'s topic, which no hub of these has yet: two would each hear its
    /// notifications. Panics on a second, a bug of the boot's.
    pub fn hub<W: Watch>(&mut self) -> Hub<W> {
        let topic = W::TOPIC;
        assert!(self.hubs.iter().all(|hub| hub.topic() != topic), "{topic:?}: a hub already");
        let held = Mutex::new(Held { keys: HashMap::new(), changed: VecDeque::new() });
        let hub = Arc::new(HubState::<W> { held, bounds: Arc::clone(&self.bounds) });
        let fanout: Arc<dyn Fanout> = hub.clone();
        self.hubs.push(fanout);
        Hub(hub)
    }

    /// The hub of `topic`, where there is one.
    fn of(&self, topic: &str) -> Option<&dyn Fanout> {
        self.hubs.iter().find(|hub| hub.topic().get() == topic).map(|hub| &**hub)
    }

    /// Marks the key that `payload`, a notification's, names as changed, where a watcher of this
    /// pod watches it. A payload that names no topic of these, or no key, is dropped: one of a
    /// topic that this release doesn't watch, as a rollout's newer pods send, among them.
    fn heard(&self, payload: &str) {
        let Some((topic, key)) = payload.split_once(' ') else {
            tracing::warn!(payload, "a watch's notification that names no key");
            return;
        };
        if let Some(hub) = self.of(topic) {
            hub.changed(key);
        }
    }
}

/// The watches of one topic, `W`'s, each key's value held once. Cheap to clone, as clones share
/// it. [`Hub::open`] opens a watch of one key.
pub struct Hub<W: Watch>(Arc<HubState<W>>);

impl<W: Watch> Clone for Hub<W> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

/// Why a watch wasn't opened, whatever its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The pod holds as many watches open as it can.
    Full,
    /// The stop has come.
    Stopping,
}

/// What opening a watch came to.
pub enum Opened<W: Watch> {
    /// Open: the key's current value, to send first, and the watch of each value after it.
    Watching {
        first: W::Value,
        watcher: Watcher<W>,
    },
    /// No row has the key.
    NotFound,
    Refused(Refused),
}

impl<W: Watch> Hub<W> {
    /// A watch of `key`, and its first value, the one that a read of it gives now, or a newer one
    /// that a notification brought meanwhile. It watches before it reads, so that a change that
    /// commits between the two reaches it. Where a read of the listener's found the row gone
    /// meanwhile, no row has the key.
    pub async fn open(
        &self,
        database: &Database,
        key: W::Key,
    ) -> Result<Opened<W>, database::Error> {
        let bounds = &self.0.bounds;
        if bounds.stop.is_closed() {
            return Ok(Opened::Refused(Refused::Stopping));
        }
        let Ok(permit) = Arc::clone(&bounds.streams).try_acquire_owned() else {
            return Ok(Opened::Refused(Refused::Full));
        };
        // Dropped where the read fails or finds nothing, which lets the key go where no other
        // watcher watches it.
        let mut subscription = self.subscribe(key.clone(), permit);
        let read_key = key.clone();
        let read = database.read(async move |connection| {
            W::read(connection, std::slice::from_ref(&read_key)).await
        });
        let mut read = read.await?;
        assert!(read.len() <= 1, "{} values of one key", read.len());
        let Some((read_key, versioned)) = read.pop() else {
            return Ok(Opened::NotFound);
        };
        assert_eq!(read_key, key, "a read of one key gave another");
        let held = self.0.lock();
        let Some(state) = held.keys.get(&key) else {
            unreachable!("a key is held while it has a watcher: {key:?}");
        };
        offer(&state.sender, Some(versioned));
        drop(held);
        // What the key holds now: this read's value, a newer one, or that the row went.
        let first = match &*subscription.receiver().borrow_and_update() {
            Slot::Present(first) => first.clone(),
            Slot::Gone => return Ok(Opened::NotFound),
            Slot::Unread => unreachable!("an offer of a value leaves one held"),
        };
        let sent = Sent::of::<W>(&first, self.0.bounds.idle_max);
        Ok(Opened::Watching { first: first.value, watcher: Watcher { subscription, sent } })
    }

    /// A subscription to `key`, under `permit`, of the key's channel, which this makes where no
    /// watcher of this pod has it yet, holding no value until a read gives it one.
    fn subscribe(&self, key: W::Key, permit: OwnedSemaphorePermit) -> Subscription<W> {
        let mut held = self.0.lock();
        let receiver = match held.keys.entry(key.clone()) {
            Entry::Occupied(occupied) => occupied.get().sender.subscribe(),
            Entry::Vacant(vacant) => {
                let (sender, receiver) = watch::channel(Slot::Unread);
                vacant.insert(KeyState { sender, changed: false });
                receiver
            },
        };
        // Each key has a watcher, and each watcher a permit, so the permits bound the keys, and
        // with them each pass of the listener's over them.
        let keys = held.keys.len();
        let streams_max = self.0.bounds.streams_max.get();
        assert!(keys <= streams_max, "{keys} keys, past the {streams_max} watchers that hold them");
        drop(held);
        Subscription { hub: Arc::clone(&self.0), key, receiver: Some(receiver), _permit: permit }
    }
}

/// Holds what a read `found` of `sender`'s key for its watchers, and wakes them, where it is newer
/// than what is held: a value of a greater version than the one held, or of any where none is, and
/// `None`, no row, over any value, as the row is gone. Nothing after that. Only then: so a watcher
/// that wakes always has something newer than the last value that it sent, as [`Watcher::next`]
/// asserts.
fn offer<V>(sender: &watch::Sender<Slot<V>>, found: Option<Versioned<V>>) {
    let version = found.as_ref().map(|found| found.version);
    sender.send_if_modified(|held| {
        let newer = match (&*held, &found) {
            (Slot::Gone, _) => false,
            (Slot::Unread, _) | (Slot::Present(_), None) => true,
            (Slot::Present(held), Some(found)) => found.version > held.version,
        };
        if newer {
            *held = found.map_or(Slot::Gone, Slot::Present);
        }
        newer
    });
    // Whichever was held, what is held now is what was found, or newer: a key never goes back.
    let held = match (&*sender.borrow(), version) {
        (Slot::Gone, _) => true,
        (Slot::Present(held), Some(version)) => held.version >= version,
        (Slot::Present(_), None) | (Slot::Unread, _) => false,
    };
    assert!(held, "an older value held, or none");
}

/// A key that a watcher of this pod watches: its channel, which holds its latest value, and
/// whether a notification has said that it changed since the listener last read it, as it is in
/// [`Held::changed`] then.
struct KeyState<V> {
    sender: watch::Sender<Slot<V>>,
    changed: bool,
}

/// What a [`Hub`] holds: its keys, under one lock, and the bounds of every watch.
struct HubState<W: Watch> {
    held: Mutex<Held<W>>,
    bounds: Arc<Bounds>,
}

/// Each key that a watcher of this pod watches, until the last of them ends, and those of them
/// that a notification has said changed since the listener last read them, the first marked first.
/// A key is in `changed` exactly where its [`KeyState::changed`] is set, and there once: so
/// `changed` is as long as `keys` at most, which [`STREAMS_MAX`] bounds, and the listener finds
/// what to read without a pass over the keys that didn't change.
struct Held<W: Watch> {
    keys: HashMap<W::Key, KeyState<W::Value>>,
    changed: VecDeque<W::Key>,
}

impl<W: Watch> Held<W> {
    /// Marks `key` as changed, where a watcher watches it, and it isn't marked already.
    fn mark(&mut self, key: &W::Key) {
        let Some(state) = self.keys.get_mut(key) else {
            return;
        };
        if state.changed {
            return;
        }
        state.changed = true;
        self.changed.push_back(key.clone());
        assert!(self.changed.len() <= self.keys.len(), "a key marked twice: {key:?}");
    }

    /// Marks every key as changed.
    fn mark_all(&mut self) {
        let Self { keys, changed } = self;
        for (key, state) in keys.iter_mut() {
            if state.changed {
                continue;
            }
            state.changed = true;
            changed.push_back(key.clone());
        }
        assert_eq!(changed.len(), keys.len(), "a key marked twice, or one marked and not held");
    }

    /// Up to [`READ_KEYS_MAX`] of the keys marked, the first marked first, which are then no longer
    /// marked.
    fn take(&mut self) -> Vec<W::Key> {
        let count = self.changed.len().min(READ_KEYS_MAX);
        let taken: Vec<W::Key> = self.changed.drain(..count).collect();
        for key in &taken {
            let Some(state) = self.keys.get_mut(key) else {
                unreachable!("a key that is marked is held: {key:?}");
            };
            assert!(state.changed, "a key in the queue of changes that isn't marked: {key:?}");
            state.changed = false;
        }
        taken
    }

    /// Lets `key` go, as its last watcher ends, and its mark with it, so that nothing reads it.
    fn remove(&mut self, key: &W::Key) {
        let Some(state) = self.keys.remove(key) else {
            unreachable!("a key is held while it has a watcher: {key:?}");
        };
        if state.changed {
            // A pass over the marked keys, [`STREAMS_MAX`] at most, only for a key that goes while
            // it is marked, which a read takes the mark from within a wake-up.
            let marked = self.changed.len();
            self.changed.retain(|changed| changed != key);
            assert_eq!(self.changed.len() + 1, marked, "a marked key is queued once: {key:?}");
        }
        assert!(self.changed.len() <= self.keys.len(), "a key marked and not held");
    }
}

impl<W: Watch> HubState<W> {
    /// The keys, whose lock is held only between awaits, so no panic leaves them half changed: a
    /// poisoned lock is taken as it is.
    fn lock(&self) -> MutexGuard<'_, Held<W>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads up to [`READ_KEYS_MAX`] of the keys that changed, in one read, and offers each its
    /// value.
    async fn read_batch(&self, database: &Database) -> Result<(), database::Error> {
        let changed = self.lock().take();
        if changed.is_empty() {
            return Ok(());
        }
        assert!(changed.len() <= READ_KEYS_MAX, "{} keys", changed.len());
        let keys = changed.clone();
        let read = database.read(async move |connection| W::read(connection, &keys).await).await;
        let values = match read {
            Ok(values) => values,
            Err(error) => {
                // Marked again, of those still watched, but for one that a notification marked
                // while it was read, which is marked already.
                let mut held = self.lock();
                for key in &changed {
                    held.mark(key);
                }
                return Err(error);
            },
        };
        let mut values = values;
        let held = self.lock();
        for key in &changed {
            let found = values.iter().position(|(found, _)| found == key);
            let found = found.map(|index| values.swap_remove(index).1);
            // A key whose last watcher ended while it was read is gone, and its value with it.
            if let Some(state) = held.keys.get(key) {
                offer(&state.sender, found);
            }
        }
        let asked = changed.len();
        assert!(values.is_empty(), "a read of {asked} keys gave one that it wasn't asked for");
        Ok(())
    }
}

/// What [`run`] does with a [`Hub`], of whatever topic.
trait Fanout: Send + Sync {
    fn topic(&self) -> Topic;

    /// Marks the key that `text` names as changed, where a watcher watches it.
    fn changed(&self, text: &str);

    /// Marks every key as changed, as after a `LISTEN`, which heard nothing before it.
    fn all_changed(&self);

    /// Whether a key is marked as changed.
    fn has_changed(&self) -> bool;

    /// Reads up to [`READ_KEYS_MAX`] of the keys that changed, and offers each its value.
    fn read_changed<'hub>(
        &'hub self,
        database: &'hub Database,
    ) -> Pin<Box<dyn Future<Output = Result<(), database::Error>> + Send + 'hub>>;
}

impl<W: Watch> Fanout for HubState<W> {
    fn topic(&self) -> Topic {
        W::TOPIC
    }

    fn changed(&self, text: &str) {
        let Some(key) = W::key(text) else {
            tracing::warn!(
                topic = W::TOPIC.get(),
                "a watch's notification of a key that isn't one"
            );
            return;
        };
        self.lock().mark(&key);
    }

    fn all_changed(&self) {
        self.lock().mark_all();
    }

    fn has_changed(&self) -> bool {
        !self.lock().changed.is_empty()
    }

    fn read_changed<'hub>(
        &'hub self,
        database: &'hub Database,
    ) -> Pin<Box<dyn Future<Output = Result<(), database::Error>> + Send + 'hub>> {
        Box::pin(self.read_batch(database))
    }
}

/// A watch's hold on its key, from before the read that gives its first value. Its drop lets the
/// key go, where it was the key's last, and its permit.
struct Subscription<W: Watch> {
    hub: Arc<HubState<W>>,
    key: W::Key,
    /// Taken by the drop alone, as the key goes only once its last receiver has.
    receiver: Option<watch::Receiver<Slot<W::Value>>>,
    _permit: OwnedSemaphorePermit,
}

impl<W: Watch> Subscription<W> {
    fn receiver(&mut self) -> &mut watch::Receiver<Slot<W::Value>> {
        self.receiver.as_mut().unwrap_or_else(|| unreachable!("held to drop"))
    }
}

impl<W: Watch> Drop for Subscription<W> {
    fn drop(&mut self) {
        let mut held = self.hub.lock();
        // Under the lock, as a subscribe is, so that of two watchers that end at once, on two
        // threads, the second sees the first's receiver gone, and one that subscribes meanwhile
        // keeps the key, as it counts.
        drop(self.receiver.take());
        let Some(state) = held.keys.get(&self.key) else {
            unreachable!("a key is held while it has a watcher: {:?}", self.key);
        };
        if state.sender.receiver_count() == 0 {
            held.remove(&self.key);
        }
    }
}

/// What a watcher sent last.
#[derive(Clone, Copy, Debug)]
enum Sent {
    /// A value of `version`, after which the watch ends at `idle_until`, where no newer one comes
    /// before.
    Upto { version: Version, idle_until: Instant },
    /// The key's last value, after which the watch ends.
    Last,
}

impl Sent {
    /// What a watcher sent once it sends `versioned`, of `W`, which gives it `idle_max` until the
    /// next.
    fn of<W: Watch>(versioned: &Versioned<W::Value>, idle_max: Duration) -> Self {
        if W::is_last(&versioned.value) {
            return Self::Last;
        }
        Self::Upto { version: versioned.version, idle_until: Instant::now() + idle_max }
    }
}

/// A watch of one key, once its first value is given, as [`Opened::Watching`] gives it:
/// [`Watcher::next`] gives each value after it to send, and then how it ended. Its drop lets the
/// key go, where it was the key's last watcher, and its permit.
pub struct Watcher<W: Watch> {
    subscription: Subscription<W>,
    sent: Sent,
}

/// How a watch ended, short of its client's going.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// It sent the key's last value.
    Last,
    /// It went [`IDLE_MAX`] without a value, and the client opens it again.
    Idle,
    /// The stop came, and the client opens it again, on another pod.
    Stopped,
    /// The key's row is gone.
    Gone,
}

impl<W: Watch> Watcher<W> {
    /// The next value to send, newer than the last that was sent, at once where the key holds one,
    /// or how the watch ended: the stop first, at once, even where a value waits.
    pub async fn next(&mut self) -> Result<W::Value, End> {
        let Sent::Upto { version: sent, idle_until } = self.sent else {
            return Err(End::Last);
        };
        let bounds = &self.subscription.hub.bounds;
        let (stop, idle_max) = (bounds.stop.clone(), bounds.idle_max);
        // Whether the receiver woke, after which something newer is held: so the loop makes two
        // passes at most, one that waits and one that sends.
        let mut woken = false;
        loop {
            if stop.is_closed() {
                return Err(End::Stopped);
            }
            let receiver = self.subscription.receiver();
            // Cloned only where it is to be sent, so that a wake-up of a value sent already holds
            // no second copy of it.
            let newer = match &*receiver.borrow_and_update() {
                Slot::Present(held) if held.version > sent => Some(held.clone()),
                Slot::Present(_) => None,
                Slot::Gone => return Err(End::Gone),
                Slot::Unread => unreachable!("a watcher is given once its key holds a value"),
            };
            if let Some(newer) = newer {
                self.sent = Sent::of::<W>(&newer, idle_max);
                return Ok(newer.value);
            }
            // `offer` wakes the watchers only with something newer than what is held, which is the
            // last value sent.
            assert!(!woken, "a watcher woke with no newer value");
            tokio::select! {
                biased;
                () = stop.closed() => return Err(End::Stopped),
                () = sleep_until(idle_until) => return Err(End::Idle),
                changed = receiver.changed() => {
                    // The key's sender is held while any receiver of it is, this one among them.
                    changed.unwrap_or_else(|_| unreachable!("a sender outlives its watchers"));
                    woken = true;
                },
            }
        }
    }
}

/// From the ready phase to the stop, as a task of the process's: the pod's one listener, for each
/// hub of `watches`, which reads on `database`, as the module says. Its end, at the stop, ends
/// every watch, as it drops their guard, and closes its session.
pub async fn run(watches: Watches, database: Database, stop: Stop) -> Result<(), stop::Error> {
    let session = Session::Paused { until: Instant::now() };
    let mut listening = Listening { watches, database, session };
    listening.keep(&stop).await;
    Ok(())
}

/// The listener's state between its reads.
struct Listening {
    watches: Watches,
    database: Database,
    session: Session,
}

/// Whether the listener listens.
#[expect(
    clippy::large_enum_variant,
    reason = "one for the process, so what a paused one leaves unused is held once, and not boxed"
)]
enum Session {
    Listening(Listener),
    /// It doesn't, and listens again once `until` has come: at once after a session that ended,
    /// and after [`RETRY_AFTER`] after a `LISTEN` that failed.
    Paused {
        until: Instant,
    },
}

/// What a batch of reads, one for each hub, came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    /// Each read succeeded.
    Succeeded,
    /// A read failed, and its keys are marked again.
    Failed,
    /// The stop came first.
    Stopped,
}

impl Listening {
    /// Listens, reads what changed, and waits for the next change, until the stop.
    async fn keep(&mut self, stop: &Stop) {
        let mut read_at = Instant::now();
        loop {
            if stop.is_closed() {
                return;
            }
            self.listen(stop).await;
            if stop.is_closed() {
                return;
            }
            let mut wake = None;
            if self.watches.hubs.iter().any(|hub| hub.has_changed()) {
                if read_at <= Instant::now() {
                    match self.read(stop).await {
                        Read::Succeeded => {},
                        Read::Failed => read_at = Instant::now() + RETRY_AFTER,
                        Read::Stopped => return,
                    }
                    continue;
                }
                wake = Some(read_at);
            }
            if let Session::Paused { until } = self.session {
                wake = Some(wake.map_or(until, |wake: Instant| wake.min(until)));
            }
            self.wait(stop, wake).await;
        }
    }

    /// Listens, where it doesn't and its pause is past, within [`LISTEN_WAIT_MAX`], and marks
    /// every key as changed, so that the read that follows finds what changed while it didn't.
    async fn listen(&mut self, stop: &Stop) {
        let Session::Paused { until } = self.session else {
            return;
        };
        if !pause_ended(until, Instant::now()) {
            return;
        }
        let made = tokio::select! {
            biased;
            () = stop.closed() => return,
            made = timeout(LISTEN_WAIT_MAX, self.database.listen(Channel::Watch)) => made,
        };
        let error = match made {
            Ok(Ok(listener)) => {
                self.session = Session::Listening(listener);
                for hub in &self.watches.hubs {
                    hub.all_changed();
                }
                return;
            },
            Ok(Err(error)) => error.to_string(),
            Err(_elapsed) => format!("no session within {LISTEN_WAIT_MAX:?}"),
        };
        tracing::warn!(error, "the watches' listener isn't listening, and tries again");
        self.session = Session::Paused { until: Instant::now() + RETRY_AFTER };
    }

    /// A batch of the keys that changed, of each hub, each in a read of its own, while the
    /// listener takes each notification as it comes, as [`hear`] says. A read that failed has its
    /// keys marked again.
    async fn read(&mut self, stop: &Stop) -> Read {
        let mut ended = None;
        let Self { watches, database, session } = self;
        let read = {
            let read = async {
                let mut read = Read::Succeeded;
                for hub in &watches.hubs {
                    if let Err(error) = hub.read_changed(database).await {
                        tracing::warn!(%error, topic = hub.topic().get(), "a watch's read failed");
                        read = Read::Failed;
                    }
                }
                read
            };
            let hearing = async {
                if let Session::Listening(listener) = session {
                    ended = Some(hear(listener, watches).await);
                }
                std::future::pending::<Infallible>().await
            };
            tokio::select! {
                biased;
                () = stop.closed() => Read::Stopped,
                read = read => read,
                never = hearing => match never {},
            }
        };
        if let Some(ended) = ended {
            self.listen_again(&ended);
        }
        read
    }

    /// Until a notification, which marks its key, or the session's end, which has it listen
    /// again, `wake`, or the stop.
    async fn wait(&mut self, stop: &Stop, wake: Option<Instant>) {
        let next = async {
            match &mut self.session {
                Session::Listening(listener) => listener.next().await,
                Session::Paused { .. } => std::future::pending().await,
            }
        };
        let woken = async {
            match wake {
                Some(wake) => sleep_until(wake).await,
                None => std::future::pending().await,
            }
        };
        let next = tokio::select! {
            biased;
            () = stop.closed() => return,
            next = next => next,
            () = woken => return,
        };
        let ended = match next {
            Ok(payload) => {
                self.watches.heard(&payload);
                match &mut self.session {
                    Session::Listening(listener) => drain(listener, &self.watches).err(),
                    Session::Paused { .. } => None,
                }
            },
            Err(ended) => Some(ended),
        };
        if let Some(ended) = ended {
            self.listen_again(&ended);
        }
    }

    /// Drops the session that listened, which ended as `ended` says, so that it listens again at
    /// once.
    fn listen_again(&mut self, ended: &Ended) {
        self.session = Session::Paused { until: Instant::now() };
        tracing::warn!(error = %ended, "the watches' listener listens again");
    }
}

/// Whether a pause that ends at `until` has ended at `now`: from that instant.
fn pause_ended(until: Instant, now: Instant) -> bool {
    until <= now
}

/// Takes the notifications that came already, without waiting, `database::listen::DRAIN_MAX` at
/// most, and marks the key of each: the same wake-up as the one that came first. The session's end,
/// if it came among them.
fn drain(listener: &mut Listener, watches: &Watches) -> Result<(), Ended> {
    for _ in 0..database::listen::DRAIN_MAX {
        let Some(next) = listener.try_next() else {
            return Ok(());
        };
        watches.heard(&next?);
    }
    Ok(())
}

/// Takes each notification on `listener` as it comes, and marks its key, while a read runs: so
/// that none waits in the session's queue, which has no bound. Until the session ends, which it
/// gives back, or its future is dropped, as the read's end drops it.
async fn hear(listener: &mut Listener, watches: &Watches) -> Ended {
    loop {
        match listener.next().await {
            Ok(payload) => watches.heard(&payload),
            Err(ended) => return ended,
        }
    }
}

#[cfg(test)]
mod tests;
