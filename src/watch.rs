#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Topic(&'static str);

pub const TOPIC_SIZE_MAX: usize = 64;

impl Topic {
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

const fn is_topic(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > TOPIC_SIZE_MAX {
        return false;
    }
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
    !word_starts
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u64);

impl Version {
    #[must_use]
    pub const fn new(version: u64) -> Self {
        Self(version)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Versioned<V> {
    pub version: Version,
    pub value: V,
}

pub type Values<W> = Vec<(<W as Watch>::Key, Versioned<<W as Watch>::Value>)>;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Slot<V> {
    Unread,
    Present(Versioned<V>),
    Gone,
}

pub trait Watch: Send + Sync + 'static {
    const TOPIC: Topic;

    type Key: Clone + Eq + std::hash::Hash + std::fmt::Debug + Send + Sync + 'static;

    type Value: Clone + Send + Sync + 'static;

    fn key(text: &str) -> Option<Self::Key>;

    fn read(
        connection: &mut database::ReadConnection<'_>,
        keys: &[Self::Key],
    ) -> impl Future<Output = Result<Values<Self>, database::Error>> + Send;

    fn is_last(value: &Self::Value) -> bool;
}

pub const STREAMS_MAX: std::num::NonZeroUsize = std::num::NonZeroUsize::new(1024).unwrap();

pub const IDLE_MAX: std::time::Duration = std::time::Duration::from_mins(10);

pub const READ_KEYS_MAX: usize = 100;

const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

const LISTEN_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(5);

struct Bounds {
    stop: stop::Stop,
    streams: std::sync::Arc<tokio::sync::Semaphore>,
    streams_max: std::num::NonZeroUsize,
    idle_max: std::time::Duration,
}

pub struct Watches {
    hubs: Vec<std::sync::Arc<dyn Fanout>>,
    bounds: std::sync::Arc<Bounds>,
    _guard: stop::Guard,
}

impl Watches {
    #[expect(
        clippy::new_without_default,
        reason = "it holds the guard of its watches' stop, and is no value of nothing"
    )]
    #[must_use]
    pub fn new() -> Self {
        Self::bounded(STREAMS_MAX, IDLE_MAX)
    }

    #[must_use]
    pub fn bounded(streams_max: std::num::NonZeroUsize, idle_max: std::time::Duration) -> Self {
        assert!(!idle_max.is_zero(), "a watch idle for no time would end at once");
        let (stop, guard) = stop::new();
        let streams = std::sync::Arc::new(tokio::sync::Semaphore::new(streams_max.get()));
        let bounds = std::sync::Arc::new(Bounds { stop, streams, streams_max, idle_max });
        Self { hubs: Vec::new(), bounds, _guard: guard }
    }

    pub fn hub<W: Watch>(&mut self) -> Hub<W> {
        let topic = W::TOPIC;
        assert!(self.hubs.iter().all(|hub| hub.topic() != topic), "{topic:?}: a hub already");
        let held = std::sync::Mutex::new(Held {
            keys: std::collections::HashMap::new(),
            changed: std::collections::VecDeque::new(),
        });
        let hub = std::sync::Arc::new(HubState::<W> {
            held,
            bounds: std::sync::Arc::clone(&self.bounds),
        });
        let fanout: std::sync::Arc<dyn Fanout> = hub.clone();
        self.hubs.push(fanout);
        Hub(hub)
    }

    fn find(&self, topic: &str) -> Option<&dyn Fanout> {
        self.hubs.iter().find(|hub| hub.topic().get() == topic).map(|hub| &**hub)
    }

    fn heard(&self, payload: &str) {
        let Some((topic, key)) = payload.split_once(' ') else {
            tracing::warn!(payload, "a watch's notification that names no key");
            return;
        };
        if let Some(hub) = self.find(topic) {
            hub.changed(key);
        }
    }
}

pub struct Hub<W: Watch>(std::sync::Arc<HubState<W>>);

impl<W: Watch> Clone for Hub<W> {
    fn clone(&self) -> Self {
        Self(std::sync::Arc::clone(&self.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Full,
    Stopping,
}

pub enum Opened<W: Watch> {
    Watching { first: W::Value, watcher: Watcher<W> },
    NotFound,
    Refused(Refused),
}

impl<W: Watch> Hub<W> {
    pub async fn open(
        &self,
        database: &database::Database,
        key: W::Key,
    ) -> Result<Opened<W>, database::Error> {
        let bounds = &self.0.bounds;
        if bounds.stop.is_closed() {
            return Ok(Opened::Refused(Refused::Stopping));
        }
        let Ok(permit) = std::sync::Arc::clone(&bounds.streams).try_acquire_owned() else {
            return Ok(Opened::Refused(Refused::Full));
        };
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
        let first = match &*subscription.receiver().borrow_and_update() {
            Slot::Present(first) => first.clone(),
            Slot::Gone => return Ok(Opened::NotFound),
            Slot::Unread => unreachable!("an offer of a value leaves one held"),
        };
        let sent = Sent::after_sending::<W>(&first, self.0.bounds.idle_max);
        Ok(Opened::Watching { first: first.value, watcher: Watcher { subscription, sent } })
    }

    fn subscribe(&self, key: W::Key, permit: tokio::sync::OwnedSemaphorePermit) -> Subscription<W> {
        let mut held = self.0.lock();
        let receiver = match held.keys.entry(key.clone()) {
            std::collections::hash_map::Entry::Occupied(occupied) => {
                occupied.get().sender.subscribe()
            },
            std::collections::hash_map::Entry::Vacant(vacant) => {
                let (sender, receiver) = tokio::sync::watch::channel(Slot::Unread);
                vacant.insert(KeyState { sender, changed: false });
                receiver
            },
        };
        let keys = held.keys.len();
        let streams_max = self.0.bounds.streams_max.get();
        assert!(keys <= streams_max, "{keys} keys, past the {streams_max} watchers that hold them");
        drop(held);
        Subscription {
            hub: std::sync::Arc::clone(&self.0),
            key,
            receiver: Some(receiver),
            _permit: permit,
        }
    }
}

fn offer<V>(sender: &tokio::sync::watch::Sender<Slot<V>>, found: Option<Versioned<V>>) {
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
    let held = match (&*sender.borrow(), version) {
        (Slot::Gone, _) => true,
        (Slot::Present(held), Some(version)) => held.version >= version,
        (Slot::Present(_), None) | (Slot::Unread, _) => false,
    };
    assert!(held, "an older value held, or none");
}

struct KeyState<V> {
    sender: tokio::sync::watch::Sender<Slot<V>>,
    changed: bool,
}

struct HubState<W: Watch> {
    held: std::sync::Mutex<Held<W>>,
    bounds: std::sync::Arc<Bounds>,
}

struct Held<W: Watch> {
    keys: std::collections::HashMap<W::Key, KeyState<W::Value>>,
    changed: std::collections::VecDeque<W::Key>,
}

impl<W: Watch> Held<W> {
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

    fn remove(&mut self, key: &W::Key) {
        let Some(state) = self.keys.remove(key) else {
            unreachable!("a key is held while it has a watcher: {key:?}");
        };
        if state.changed {
            let marked = self.changed.len();
            self.changed.retain(|changed| changed != key);
            assert_eq!(self.changed.len() + 1, marked, "a marked key is queued once: {key:?}");
        }
        assert!(self.changed.len() <= self.keys.len(), "a key marked and not held");
    }
}

impl<W: Watch> HubState<W> {
    fn lock(&self) -> std::sync::MutexGuard<'_, Held<W>> {
        self.held.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn read_batch(&self, database: &database::Database) -> Result<(), database::Error> {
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
            if let Some(state) = held.keys.get(key) {
                offer(&state.sender, found);
            }
        }
        let asked = changed.len();
        assert!(values.is_empty(), "a read of {asked} keys gave one that it wasn't asked for");
        Ok(())
    }
}

trait Fanout: Send + Sync {
    fn topic(&self) -> Topic;

    fn changed(&self, text: &str);

    fn all_changed(&self);

    fn has_changed(&self) -> bool;

    fn read_changed<'hub>(
        &'hub self,
        database: &'hub database::Database,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), database::Error>> + Send + 'hub>>;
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
        database: &'hub database::Database,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), database::Error>> + Send + 'hub>> {
        Box::pin(self.read_batch(database))
    }
}

struct Subscription<W: Watch> {
    hub: std::sync::Arc<HubState<W>>,
    key: W::Key,
    receiver: Option<tokio::sync::watch::Receiver<Slot<W::Value>>>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl<W: Watch> Subscription<W> {
    fn receiver(&mut self) -> &mut tokio::sync::watch::Receiver<Slot<W::Value>> {
        self.receiver.as_mut().unwrap_or_else(|| unreachable!("held to drop"))
    }
}

impl<W: Watch> Drop for Subscription<W> {
    fn drop(&mut self) {
        let mut held = self.hub.lock();
        drop(self.receiver.take());
        let Some(state) = held.keys.get(&self.key) else {
            unreachable!("a key is held while it has a watcher: {:?}", self.key);
        };
        if state.sender.receiver_count() == 0 {
            held.remove(&self.key);
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Sent {
    Upto { version: Version, idle_until: tokio::time::Instant },
    Last,
}

impl Sent {
    fn after_sending<W: Watch>(
        versioned: &Versioned<W::Value>,
        idle_max: std::time::Duration,
    ) -> Self {
        if W::is_last(&versioned.value) {
            return Self::Last;
        }
        Self::Upto {
            version: versioned.version,
            idle_until: tokio::time::Instant::now() + idle_max,
        }
    }
}

pub struct Watcher<W: Watch> {
    subscription: Subscription<W>,
    sent: Sent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Last,
    Idle,
    Stopped,
    Gone,
}

impl<W: Watch> Watcher<W> {
    pub async fn next(&mut self) -> Result<W::Value, End> {
        let Sent::Upto { version: sent, idle_until } = self.sent else {
            return Err(End::Last);
        };
        let bounds = &self.subscription.hub.bounds;
        let (stop, idle_max) = (bounds.stop.clone(), bounds.idle_max);
        let mut woken = false;
        loop {
            if stop.is_closed() {
                return Err(End::Stopped);
            }
            let receiver = self.subscription.receiver();
            let newer = match &*receiver.borrow_and_update() {
                Slot::Present(held) if held.version > sent => Some(held.clone()),
                Slot::Present(_) => None,
                Slot::Gone => return Err(End::Gone),
                Slot::Unread => unreachable!("a watcher is given once its key holds a value"),
            };
            if let Some(newer) = newer {
                self.sent = Sent::after_sending::<W>(&newer, idle_max);
                return Ok(newer.value);
            }
            assert!(!woken, "a watcher woke with no newer value");
            tokio::select! {
                biased;
                () = stop.closed() => return Err(End::Stopped),
                () = tokio::time::sleep_until(idle_until) => return Err(End::Idle),
                changed = receiver.changed() => {
                    changed.unwrap_or_else(|_| unreachable!("a sender outlives its watchers"));
                    woken = true;
                },
            }
        }
    }
}

pub async fn run(
    watches: Watches,
    database: database::Database,
    stop: stop::Stop,
) -> Result<(), stop::Error> {
    let session = Session::Paused { until: tokio::time::Instant::now() };
    let mut listening = Listening { watches, database, session };
    listening.keep(&stop).await;
    Ok(())
}

struct Listening {
    watches: Watches,
    database: database::Database,
    session: Session,
}

#[expect(
    clippy::large_enum_variant,
    reason = "one for the process, so what a paused one leaves unused is held once, and not boxed"
)]
enum Session {
    Listening(database::listen::Listener),
    Paused { until: tokio::time::Instant },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read {
    Succeeded,
    Failed,
    Stopped,
}

impl Listening {
    async fn keep(&mut self, stop: &stop::Stop) {
        let mut read_at = tokio::time::Instant::now();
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
                if read_at <= tokio::time::Instant::now() {
                    match self.read(stop).await {
                        Read::Succeeded => {},
                        Read::Failed => read_at = tokio::time::Instant::now() + RETRY_AFTER,
                        Read::Stopped => return,
                    }
                    continue;
                }
                wake = Some(read_at);
            }
            if let Session::Paused { until } = self.session {
                wake = Some(wake.map_or(until, |wake: tokio::time::Instant| wake.min(until)));
            }
            self.wait(stop, wake).await;
        }
    }

    async fn listen(&mut self, stop: &stop::Stop) {
        let Session::Paused { until } = self.session else {
            return;
        };
        if !pause_ended(until, tokio::time::Instant::now()) {
            return;
        }
        let made = tokio::select! {
            biased;
            () = stop.closed() => return,
            made = tokio::time::timeout(
                LISTEN_WAIT_MAX,
                self.database.listen(database::listen::Channel::Watch),
            ) => made,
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
        self.session = Session::Paused { until: tokio::time::Instant::now() + RETRY_AFTER };
    }

    async fn read(&mut self, stop: &stop::Stop) -> Read {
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
                std::future::pending::<std::convert::Infallible>().await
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

    async fn wait(&mut self, stop: &stop::Stop, wake: Option<tokio::time::Instant>) {
        let next = async {
            match &mut self.session {
                Session::Listening(listener) => listener.next().await,
                Session::Paused { .. } => std::future::pending().await,
            }
        };
        let woken = async {
            match wake {
                Some(wake) => tokio::time::sleep_until(wake).await,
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

    fn listen_again(&mut self, ended: &database::listen::Ended) {
        self.session = Session::Paused { until: tokio::time::Instant::now() };
        tracing::warn!(error = %ended, "the watches' listener listens again");
    }
}

fn pause_ended(until: tokio::time::Instant, now: tokio::time::Instant) -> bool {
    until <= now
}

fn drain(
    listener: &mut database::listen::Listener,
    watches: &Watches,
) -> Result<(), database::listen::Ended> {
    for _ in 0..database::listen::DRAIN_MAX {
        let Some(next) = listener.try_next() else {
            return Ok(());
        };
        watches.heard(&next?);
    }
    Ok(())
}

async fn hear(
    listener: &mut database::listen::Listener,
    watches: &Watches,
) -> database::listen::Ended {
    loop {
        match listener.next().await {
            Ok(payload) => watches.heard(&payload),
            Err(ended) => return ended,
        }
    }
}

#[cfg(test)]
mod tests;
