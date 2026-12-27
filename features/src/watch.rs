#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Topic(&'static str);

const TOPIC_SIZE_MAX: usize = 64;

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

    fn format_key(key: &Self::Key) -> String;

    fn read(
        connection: &mut database::ReadConnection<'_>,
        keys: &[Self::Key],
    ) -> impl Future<Output = Result<Values<Self>, database::Error>> + Send;

    fn is_last(value: &Self::Value) -> bool;
}

pub async fn changed<W: Watch>(
    connection: &mut database::WriteConnection<'_>,
    key: &W::Key,
) -> Result<(), database::Error> {
    let payload = changed_payload::<W>(key);
    database::listen::notify(connection, database::listen::Channel::Watch, &payload).await
}

pub async fn changed_many<W: Watch>(
    connection: &mut database::WriteConnection<'_>,
    keys: &[W::Key],
) -> Result<(), database::Error> {
    PreparedChanges::new::<W>(keys).notify(connection).await
}

pub(crate) struct PreparedChanges<Keys> {
    keys: Keys,
    payloads: Vec<String>,
}

impl<Keys> PreparedChanges<Keys> {
    pub(crate) fn new<W: Watch>(keys: Keys) -> Self
    where
        Keys: std::ops::Deref<Target = [W::Key]>,
    {
        assert!(keys.len() <= database::listen::NOTIFY_BATCH_MAX, "{} keys", keys.len());
        let payloads: Vec<String> = keys.iter().map(changed_payload::<W>).collect();
        assert_eq!(payloads.len(), keys.len());
        Self { keys, payloads }
    }

    pub(crate) fn keys(&self) -> &Keys {
        &self.keys
    }

    pub(crate) async fn notify(
        &self,
        connection: &mut database::WriteConnection<'_>,
    ) -> Result<(), database::Error> {
        let refs: Vec<&str> = self.payloads.iter().map(String::as_str).collect();
        database::listen::notify_many(connection, database::listen::Channel::Watch, &refs).await
    }
}

fn changed_payload<W: Watch>(key: &W::Key) -> String {
    let text = W::format_key(key);
    assert!(!text.is_empty(), "an empty formatted key of {:?}", W::TOPIC);
    assert!(
        !text.bytes().any(|byte| byte.is_ascii_whitespace() || byte == b'\0'),
        "{text:?}: a formatted key of {:?} has whitespace or NUL",
        W::TOPIC
    );
    let payload = format!("{} {text}", W::TOPIC.get());
    assert!(
        payload.len() <= database::listen::PAYLOAD_SIZE_MAX,
        "a payload of {} bytes for {:?}",
        payload.len(),
        W::TOPIC
    );
    payload
}

const STREAMS_PER_HUB_MAX_DEFAULT: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(1024).unwrap();
#[cfg(any(test, feature = "testing"))]
pub const STREAMS_PER_HUB_MAX: std::num::NonZeroUsize = STREAMS_PER_HUB_MAX_DEFAULT;

const SUBSCRIBER_STREAMS_PER_HUB_MAX_DEFAULT: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(512).unwrap();
#[cfg(any(test, feature = "testing"))]
pub const SUBSCRIBER_STREAMS_PER_HUB_MAX: std::num::NonZeroUsize =
    SUBSCRIBER_STREAMS_PER_HUB_MAX_DEFAULT;

const _: () =
    assert!(SUBSCRIBER_STREAMS_PER_HUB_MAX_DEFAULT.get() < STREAMS_PER_HUB_MAX_DEFAULT.get());
const _: () = assert!(STREAMS_PER_HUB_MAX_DEFAULT.get() <= tokio::sync::Semaphore::MAX_PERMITS);

pub const IDLE_MAX: std::time::Duration = std::time::Duration::from_mins(10);

const _: () = assert!(!IDLE_MAX.is_zero());

pub const READ_KEYS_MAX: usize = 100;

const _: () = assert!(READ_KEYS_MAX > 0);
const _: () = assert!(READ_KEYS_MAX <= 0xFFFF_FFFF);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyBatchError {
    Empty,
    TooMany { count: usize, max: usize },
    Duplicate,
}

impl std::fmt::Display for KeyBatchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => formatter.write_str("watch key batch must not be empty"),
            Self::TooMany { count, max } => {
                write!(formatter, "watch key batch length {count} exceeds maximum {max}")
            },
            Self::Duplicate => formatter.write_str("watch key batch must contain unique keys"),
        }
    }
}

impl std::error::Error for KeyBatchError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBatch<K>(Vec<K>);

impl<K> KeyBatch<K> {
    pub fn try_from_vec(keys: Vec<K>) -> Result<Self, KeyBatchError>
    where
        K: Eq + std::hash::Hash,
    {
        if keys.is_empty() {
            return Err(KeyBatchError::Empty);
        }
        if keys.len() > READ_KEYS_MAX {
            return Err(KeyBatchError::TooMany { count: keys.len(), max: READ_KEYS_MAX });
        }
        let mut seen = std::collections::HashSet::with_capacity(keys.len());
        if !keys.iter().all(|key| seen.insert(key)) {
            return Err(KeyBatchError::Duplicate);
        }
        Ok(Self(keys))
    }

    #[must_use]
    pub fn len(&self) -> std::num::NonZeroUsize {
        assert!(self.0.len() <= READ_KEYS_MAX);
        std::num::NonZeroUsize::new(self.0.len())
            .unwrap_or_else(|| unreachable!("KeyBatch is never empty"))
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<K> {
        assert!(!self.0.is_empty());
        assert!(self.0.len() <= READ_KEYS_MAX);
        self.0
    }
}

struct Bounds {
    stop: stop::Stop,
    streams: std::sync::Arc<tokio::sync::Semaphore>,
    subscriber_streams: std::sync::Arc<tokio::sync::Semaphore>,
    #[cfg(any(test, feature = "testing"))]
    streams_max: std::num::NonZeroUsize,
    #[cfg(any(test, feature = "testing"))]
    idle_max: std::time::Duration,
}

impl Bounds {
    #[cfg(any(test, feature = "testing"))]
    const fn streams_max(&self) -> std::num::NonZeroUsize {
        self.streams_max
    }

    #[cfg(not(any(test, feature = "testing")))]
    #[expect(
        clippy::unused_self,
        reason = "reads self.streams_max under test or the testing feature"
    )]
    const fn streams_max(&self) -> std::num::NonZeroUsize {
        STREAMS_PER_HUB_MAX_DEFAULT
    }
}

#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    Succeeded,
    Failed,
}

pub struct Builder {
    hubs: Vec<std::sync::Arc<dyn Fanout>>,
    stop: stop::Stop,
    #[cfg(any(test, feature = "testing"))]
    streams_per_hub_max: std::num::NonZeroUsize,
    #[cfg(any(test, feature = "testing"))]
    subscriber_streams_per_hub_max: std::num::NonZeroUsize,
    #[cfg(any(test, feature = "testing"))]
    idle_max: std::time::Duration,
    guard: stop::Guard,
}

impl Builder {
    #[expect(
        clippy::new_without_default,
        reason = "it holds the guard of its watches' stop, and is no value of nothing"
    )]
    #[must_use]
    pub fn new() -> Self {
        let (stop, guard) = stop::new();
        Self {
            hubs: Vec::new(),
            stop,
            #[cfg(any(test, feature = "testing"))]
            streams_per_hub_max: STREAMS_PER_HUB_MAX_DEFAULT,
            #[cfg(any(test, feature = "testing"))]
            subscriber_streams_per_hub_max: SUBSCRIBER_STREAMS_PER_HUB_MAX_DEFAULT,
            #[cfg(any(test, feature = "testing"))]
            idle_max: IDLE_MAX,
            guard,
        }
    }

    #[cfg(any(test, feature = "testing"))]
    const fn streams_per_hub_max(&self) -> std::num::NonZeroUsize {
        self.streams_per_hub_max
    }

    #[cfg(not(any(test, feature = "testing")))]
    #[expect(
        clippy::unused_self,
        reason = "reads self.streams_per_hub_max under test or the testing feature"
    )]
    const fn streams_per_hub_max(&self) -> std::num::NonZeroUsize {
        STREAMS_PER_HUB_MAX_DEFAULT
    }

    #[cfg(any(test, feature = "testing"))]
    const fn subscriber_streams_per_hub_max(&self) -> std::num::NonZeroUsize {
        self.subscriber_streams_per_hub_max
    }

    #[cfg(not(any(test, feature = "testing")))]
    #[expect(
        clippy::unused_self,
        reason = "reads self.subscriber_streams_per_hub_max under test or the testing feature"
    )]
    const fn subscriber_streams_per_hub_max(&self) -> std::num::NonZeroUsize {
        SUBSCRIBER_STREAMS_PER_HUB_MAX_DEFAULT
    }

    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn bounded(
        streams_per_hub_max: std::num::NonZeroUsize,
        idle_max: std::time::Duration,
    ) -> Self {
        Self::partitioned(streams_per_hub_max, streams_per_hub_max, idle_max)
    }

    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn partitioned(
        streams_per_hub_max: std::num::NonZeroUsize,
        subscriber_streams_per_hub_max: std::num::NonZeroUsize,
        idle_max: std::time::Duration,
    ) -> Self {
        assert!(!idle_max.is_zero(), "a watch idle for no time would end at once");
        assert!(
            streams_per_hub_max.get() <= tokio::sync::Semaphore::MAX_PERMITS,
            "hub stream cap exceeds semaphore permit limit"
        );
        assert!(
            subscriber_streams_per_hub_max.get() <= streams_per_hub_max.get(),
            "subscriber stream cap must not exceed hub stream cap"
        );
        let (stop, guard) = stop::new();
        Self {
            hubs: Vec::new(),
            stop,
            streams_per_hub_max,
            subscriber_streams_per_hub_max,
            idle_max,
            guard,
        }
    }

    pub fn hub<W: Watch>(&mut self) -> Hub<W> {
        let topic = W::TOPIC;
        assert!(self.hubs.iter().all(|hub| hub.topic() != topic), "{topic:?}: a hub already");
        let held = std::sync::Mutex::new(crate::watch::held::Held::new());
        let streams =
            std::sync::Arc::new(tokio::sync::Semaphore::new(self.streams_per_hub_max().get()));
        let subscriber_streams = std::sync::Arc::new(tokio::sync::Semaphore::new(
            self.subscriber_streams_per_hub_max().get(),
        ));
        let stop = self.stop.clone();
        let bounds = Bounds {
            stop,
            streams,
            subscriber_streams,
            #[cfg(any(test, feature = "testing"))]
            streams_max: self.streams_per_hub_max,
            #[cfg(any(test, feature = "testing"))]
            idle_max: self.idle_max,
        };
        let hub = std::sync::Arc::new(HubState::<W> { held, bounds });
        let fanout: std::sync::Arc<dyn Fanout> = hub.clone();
        self.hubs.push(fanout);
        Hub(hub)
    }

    pub fn build(self) -> Watches {
        Watches { hubs: self.hubs, _guard: self.guard }
    }
}

#[must_use = "drive Watches with serialmint::watch::run so its hubs receive changes"]
pub struct Watches {
    hubs: Vec<std::sync::Arc<dyn Fanout>>,
    _guard: stop::Guard,
}

impl Watches {
    pub fn heard(&self, payload: &str) {
        let Some((topic, key)) = payload.split_once(' ') else {
            tracing::warn!(payload, "a watch's notification that names no key");
            return;
        };
        let Some(hub) = self.hubs.iter().find(|hub| hub.topic().get() == topic) else {
            tracing::warn!(topic, "a watch's notification of a topic that has no hub");
            return;
        };
        hub.changed(key);
    }

    pub fn mark_all(&self) {
        for hub in &self.hubs {
            hub.all_changed();
        }
    }

    #[must_use]
    pub fn has_changed(&self) -> bool {
        self.hubs.iter().any(|hub| hub.has_changed())
    }

    pub async fn read_changed(&self, database: &database::Pool) -> ReadOutcome {
        let mut read = ReadOutcome::Succeeded;
        for hub in &self.hubs {
            if let Err(error) = hub.read_changed(database).await {
                let topic = hub.topic().get();
                tracing::warn!(%error, topic, "a watch's read failed");
                read = ReadOutcome::Failed;
            }
        }
        read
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

#[must_use]
pub enum Opened<W: Watch> {
    Watching { first: W::Value, watcher: Watcher<W> },
    NotFound,
    Refused(Refused),
}

#[must_use]
pub enum OpenedMany<W: Watch> {
    Watching(Vec<(W::Value, Watcher<W>)>),
    NotFound,
    Refused(Refused),
}

#[must_use]
pub struct Permit<W: Watch> {
    hub: Hub<W>,
    stream: tokio::sync::OwnedSemaphorePermit,
}

#[must_use]
struct SubscriberPermits<W: Watch> {
    hub: Hub<W>,
    streams: tokio::sync::OwnedSemaphorePermit,
    subscribers: tokio::sync::OwnedSemaphorePermit,
}

#[cfg(any(test, feature = "testing"))]
#[must_use]
pub struct Permits<W: Watch> {
    _permits: SubscriberPermits<W>,
}

impl<W: Watch> Permit<W> {
    pub async fn open(
        self,
        database: &database::Pool,
        key: W::Key,
    ) -> Result<Opened<W>, database::Error> {
        let Self { hub, stream } = self;
        if hub.0.bounds.stop.is_closed() {
            return Ok(Opened::Refused(Refused::Stopping));
        }
        let mut subscription = hub.subscribe(key.clone(), stream);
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
        let held = hub.0.lock();
        let Some(sender) = held.sender(&key) else {
            unreachable!("a key is held while it has a watcher: {key:?}");
        };
        offer(sender, Some(versioned));
        drop(held);
        let first = match &*subscription.receiver().borrow_and_update() {
            Slot::Present(first) => first.clone(),
            Slot::Gone => return Ok(Opened::NotFound),
            Slot::Unread => unreachable!("an offer of a value leaves one held"),
        };
        let sent = Sent::after_sending::<W>(
            &first,
            #[cfg(any(test, feature = "testing"))]
            hub.0.bounds.idle_max,
        );
        Ok(Opened::Watching { first: first.value, watcher: Watcher { subscription, sent } })
    }
}

impl<W: Watch> SubscriberPermits<W> {
    async fn open_many(
        self,
        database: &database::Pool,
        keys: KeyBatch<W::Key>,
    ) -> Result<OpenedMany<W>, database::Error> {
        let Self { hub, streams: mut permits, subscribers: mut subscriber_permits } = self;
        let asked = keys.len().get();
        let keys = keys.into_vec();
        assert_eq!(asked, keys.len());
        assert_eq!(
            asked,
            permits.num_permits(),
            "{asked} keys for {} permits",
            permits.num_permits()
        );
        assert_eq!(
            asked,
            subscriber_permits.num_permits(),
            "{asked} keys for {} subscriber permits",
            subscriber_permits.num_permits()
        );
        if hub.0.bounds.stop.is_closed() {
            return Ok(OpenedMany::Refused(Refused::Stopping));
        }
        let mut subscriptions = Vec::with_capacity(asked);
        {
            let mut held = hub.0.lock();
            for key in &keys {
                let permit = permits
                    .split(1)
                    .unwrap_or_else(|| unreachable!("acquired asked permits from semaphore"));
                let subscriber_permit = subscriber_permits.split(1).unwrap_or_else(|| {
                    unreachable!("acquired asked subscriber permits from semaphore")
                });
                let receiver = held.subscribe(key.clone(), hub.0.bounds.streams_max());
                subscriptions.push(Subscription {
                    hub: std::sync::Arc::clone(&hub.0),
                    key: key.clone(),
                    receiver: Some(receiver),
                    _permit: permit,
                    _subscriber_permit: Some(subscriber_permit),
                });
            }
        }
        assert_eq!(permits.num_permits(), 0);
        drop(permits);
        assert_eq!(subscriber_permits.num_permits(), 0);
        drop(subscriber_permits);
        let read_keys = keys.clone();
        let mut values =
            database.read(async move |connection| W::read(connection, &read_keys).await).await?;
        assert!(values.len() <= asked, "{} values of {asked} keys", values.len());
        let mut missing = false;
        let mut matched = Vec::with_capacity(asked);
        for key in &keys {
            let found = values.iter().position(|(found, _)| found == key);
            match found.map(|index| values.swap_remove(index).1) {
                Some(versioned) => matched.push(versioned),
                None => missing = true,
            }
        }
        assert!(values.is_empty(), "a read of {asked} keys gave one that it wasn't asked for");
        if missing {
            return Ok(OpenedMany::NotFound);
        }
        assert_eq!(matched.len(), asked);
        let held = hub.0.lock();
        for (key, versioned) in keys.iter().zip(matched) {
            let Some(sender) = held.sender(key) else {
                unreachable!("a key is held while it has a watcher: {key:?}");
            };
            offer(sender, Some(versioned));
        }
        drop(held);
        let mut opened = Vec::with_capacity(subscriptions.len());
        for mut subscription in subscriptions {
            let first = match &*subscription.receiver().borrow_and_update() {
                Slot::Present(first) => first.clone(),
                Slot::Gone => return Ok(OpenedMany::NotFound),
                Slot::Unread => unreachable!("an offer of a value leaves one held"),
            };
            let sent = Sent::after_sending::<W>(
                &first,
                #[cfg(any(test, feature = "testing"))]
                hub.0.bounds.idle_max,
            );
            opened.push((first.value, Watcher { subscription, sent }));
        }
        assert_eq!(opened.len(), asked);
        Ok(OpenedMany::Watching(opened))
    }
}

impl<W: Watch> Hub<W> {
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn stopped() -> Self {
        let mut builder = Builder::new();
        builder.hub()
    }

    pub fn reserve(&self) -> Result<Permit<W>, Refused> {
        let bounds = &self.0.bounds;
        if bounds.stop.is_closed() {
            return Err(Refused::Stopping);
        }
        let Ok(stream) = std::sync::Arc::clone(&bounds.streams).try_acquire_owned() else {
            return Err(Refused::Full);
        };
        Ok(Permit { hub: self.clone(), stream })
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn reserve_many_subscriber(
        &self,
        count: std::num::NonZeroUsize,
    ) -> Result<Permits<W>, Refused> {
        self.reserve_many_subscriber_inner(count).map(|permits| Permits { _permits: permits })
    }

    fn reserve_many_subscriber_inner(
        &self,
        count: std::num::NonZeroUsize,
    ) -> Result<SubscriberPermits<W>, Refused> {
        let count_usize = count.get();
        assert!(count_usize <= READ_KEYS_MAX, "{count_usize} keys");
        let bounds = &self.0.bounds;
        if bounds.stop.is_closed() {
            return Err(Refused::Stopping);
        }
        let count_u32 = u32::try_from(count_usize)
            .unwrap_or_else(|_| unreachable!("READ_KEYS_MAX fits in u32"));
        let Ok(subscribers) =
            std::sync::Arc::clone(&bounds.subscriber_streams).try_acquire_many_owned(count_u32)
        else {
            return Err(Refused::Full);
        };
        let Ok(streams) = std::sync::Arc::clone(&bounds.streams).try_acquire_many_owned(count_u32)
        else {
            drop(subscribers);
            return Err(Refused::Full);
        };
        assert_eq!(streams.num_permits(), count_usize);
        assert_eq!(subscribers.num_permits(), count_usize);
        Ok(SubscriberPermits { hub: self.clone(), streams, subscribers })
    }

    pub async fn open(
        &self,
        database: &database::Pool,
        key: W::Key,
    ) -> Result<Opened<W>, database::Error> {
        match self.reserve() {
            Ok(permit) => permit.open(database, key).await,
            Err(refused) => Ok(Opened::Refused(refused)),
        }
    }

    pub async fn open_many_subscriber(
        &self,
        database: &database::Pool,
        keys: KeyBatch<W::Key>,
    ) -> Result<OpenedMany<W>, database::Error> {
        match self.reserve_many_subscriber_inner(keys.len()) {
            Ok(permits) => permits.open_many(database, keys).await,
            Err(refused) => Ok(OpenedMany::Refused(refused)),
        }
    }

    fn subscribe(&self, key: W::Key, permit: tokio::sync::OwnedSemaphorePermit) -> Subscription<W> {
        let receiver = self.0.lock().subscribe(key.clone(), self.0.bounds.streams_max());
        Subscription {
            hub: std::sync::Arc::clone(&self.0),
            key,
            receiver: Some(receiver),
            _permit: permit,
            _subscriber_permit: None,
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

struct HubState<W: Watch> {
    held: std::sync::Mutex<crate::watch::held::Held<W>>,
    bounds: Bounds,
}

impl<W: Watch> HubState<W> {
    fn lock(&self) -> std::sync::MutexGuard<'_, crate::watch::held::Held<W>> {
        self.held.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

trait Fanout: Send + Sync {
    fn topic(&self) -> Topic;

    fn changed(&self, text: &str);

    fn all_changed(&self);

    fn has_changed(&self) -> bool;

    fn read_changed<'hub>(
        &'hub self,
        database: &'hub database::Pool,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), database::Error>> + Send + 'hub>>;
}

impl<W: Watch> Fanout for HubState<W> {
    fn topic(&self) -> Topic {
        W::TOPIC
    }

    fn changed(&self, text: &str) {
        self.lock().mark_text(text);
    }

    fn all_changed(&self) {
        self.lock().mark_all();
    }

    fn has_changed(&self) -> bool {
        self.lock().has_changed()
    }

    fn read_changed<'hub>(
        &'hub self,
        database: &'hub database::Pool,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), database::Error>> + Send + 'hub>> {
        Box::pin(async move {
            let changed = self.lock().take();
            if changed.is_empty() {
                return Ok(());
            }
            assert!(changed.len() <= READ_KEYS_MAX, "{} keys", changed.len());
            let keys = changed.clone();
            let read = database::within(
                database::Budget::of(1),
                database.read(async move |connection| W::read(connection, &keys).await),
            )
            .await;
            let mut values = match read {
                Ok(values) => values,
                Err(error) => {
                    let mut held = self.lock();
                    for key in &changed {
                        held.mark(key);
                    }
                    return Err(error);
                },
            };
            let held = self.lock();
            for key in &changed {
                let found = values.iter().position(|(found, _)| found == key);
                let found = found.map(|index| values.swap_remove(index).1);
                if let Some(sender) = held.sender(key) {
                    offer(sender, found);
                }
            }
            let asked = changed.len();
            assert!(values.is_empty(), "a read of {asked} keys gave one that it wasn't asked for");
            Ok(())
        })
    }
}

struct Subscription<W: Watch> {
    hub: std::sync::Arc<HubState<W>>,
    key: W::Key,
    receiver: Option<tokio::sync::watch::Receiver<Slot<W::Value>>>,
    _permit: tokio::sync::OwnedSemaphorePermit,
    _subscriber_permit: Option<tokio::sync::OwnedSemaphorePermit>,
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
        held.release(&self.key);
    }
}

#[derive(Clone, Copy, Debug)]
enum Sent {
    Upto {
        version: Version,
        #[cfg(any(test, feature = "testing"))]
        idle_until: tokio::time::Instant,
    },
    Last,
}

impl Sent {
    fn after_sending<W: Watch>(
        versioned: &Versioned<W::Value>,
        #[cfg(any(test, feature = "testing"))] idle_max: std::time::Duration,
    ) -> Self {
        if W::is_last(&versioned.value) {
            return Self::Last;
        }
        Self::Upto {
            version: versioned.version,
            #[cfg(any(test, feature = "testing"))]
            idle_until: tokio::time::Instant::now() + idle_max,
        }
    }
}

#[cfg(not(any(test, feature = "testing")))]
const _: () = assert!(std::mem::size_of::<Sent>() == std::mem::size_of::<Option<Version>>());

pub struct Watcher<W: Watch> {
    subscription: Subscription<W>,
    sent: Sent,
}

#[cfg(any(test, feature = "testing"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Last,
    Idle,
    Stopped,
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndWithoutIdle {
    Last,
    Stopped,
    Gone,
}

enum PollStep<V> {
    Newer(Versioned<V>),
    Waiting,
    Stopped,
    Gone,
}

impl<W: Watch> Watcher<W> {
    #[must_use]
    pub fn is_last(&self) -> bool {
        matches!(self.sent, Sent::Last)
    }

    #[cfg(any(test, feature = "testing"))]
    pub async fn next(&mut self) -> Result<W::Value, End> {
        let Sent::Upto { version: sent, idle_until } = self.sent else {
            return Err(End::Last);
        };
        let bounds = &self.subscription.hub.bounds;
        let (stop, idle_max) = (bounds.stop.clone(), bounds.idle_max);
        let mut woken = false;
        loop {
            match self.poll_step(sent, &stop) {
                PollStep::Newer(newer) => {
                    self.sent = Sent::after_sending::<W>(&newer, idle_max);
                    return Ok(newer.value);
                },
                PollStep::Stopped => return Err(End::Stopped),
                PollStep::Gone => return Err(End::Gone),
                PollStep::Waiting => {},
            }
            assert!(!woken, "a watcher woke with no newer value");
            let receiver = self.subscription.receiver();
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

    pub async fn next_without_idle(&mut self) -> Result<W::Value, EndWithoutIdle> {
        let Sent::Upto {
            version: sent,
            #[cfg(any(test, feature = "testing"))]
                idle_until: _,
        } = self.sent
        else {
            return Err(EndWithoutIdle::Last);
        };
        let stop = self.subscription.hub.bounds.stop.clone();
        let mut woken = false;
        loop {
            match self.poll_step(sent, &stop) {
                PollStep::Newer(newer) => {
                    self.sent = Sent::after_sending::<W>(
                        &newer,
                        #[cfg(any(test, feature = "testing"))]
                        self.subscription.hub.bounds.idle_max,
                    );
                    return Ok(newer.value);
                },
                PollStep::Stopped => return Err(EndWithoutIdle::Stopped),
                PollStep::Gone => return Err(EndWithoutIdle::Gone),
                PollStep::Waiting => {},
            }
            assert!(!woken, "a watcher woke with no newer value");
            let receiver = self.subscription.receiver();
            tokio::select! {
                biased;
                () = stop.closed() => return Err(EndWithoutIdle::Stopped),
                changed = receiver.changed() => {
                    changed.unwrap_or_else(|_| unreachable!("a sender outlives its watchers"));
                    woken = true;
                },
            }
        }
    }

    fn poll_step(&mut self, sent: Version, stop: &stop::Stop) -> PollStep<W::Value> {
        if stop.is_closed() {
            return PollStep::Stopped;
        }
        match &*self.subscription.receiver().borrow_and_update() {
            Slot::Present(held) if held.version > sent => PollStep::Newer(held.clone()),
            Slot::Present(_) => PollStep::Waiting,
            Slot::Gone => PollStep::Gone,
            Slot::Unread => unreachable!("a watcher is given once its key holds a value"),
        }
    }
}

mod held;

#[cfg(test)]
mod tests {
    use database::Run as _;
    use diesel::expression::SelectableHelper as _;
    use diesel::expression_methods::ExpressionMethods as _;
    use diesel::query_dsl::QueryDsl as _;

    const CONNECTION_WAIT_MAX: database::WaitTimeout =
        database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

    const STREAMS: std::num::NonZeroUsize = std::num::NonZeroUsize::new(64).unwrap();

    diesel::table! {
        counters (id) {
            id -> Int4,
            value -> Int4,
            version -> Int8,
        }
    }

    #[derive(diesel::deserialize::Queryable, diesel::expression::Selectable)]
    #[diesel(table_name = counters, check_for_backend(diesel::pg::Pg))]
    struct Counter {
        id: i32,
        value: i32,
        version: i64,
    }

    struct Counted;

    impl crate::watch::Watch for Counted {
        const TOPIC: crate::watch::Topic = crate::watch::Topic::new("counter");

        type Key = i32;

        type Value = i32;

        fn format_key(key: &i32) -> String {
            key.to_string()
        }

        async fn read(
            connection: &mut database::ReadConnection<'_>,
            ids: &[i32],
        ) -> Result<crate::watch::Values<Self>, database::Error> {
            let count = u16::try_from(ids.len()).unwrap();
            let find =
                counters::table.filter(counters::id.eq_any(ids)).select(Counter::as_select());
            let found: Vec<Counter> = find.load_at_most(connection, count).await?;
            let versioned = |Counter { id, value, version }| {
                let version = crate::watch::Version::new(u64::try_from(version).unwrap());
                (id, crate::watch::Versioned { version, value })
            };
            Ok(found.into_iter().map(versioned).collect())
        }

        fn is_last(value: &i32) -> bool {
            *value < 0
        }
    }

    struct AlsoCounted;

    impl crate::watch::Watch for AlsoCounted {
        const TOPIC: crate::watch::Topic = crate::watch::Topic::new("counter");

        type Key = i32;

        type Value = i32;

        fn format_key(key: &i32) -> String {
            key.to_string()
        }

        fn read(
            _: &mut database::ReadConnection<'_>,
            _: &[i32],
        ) -> impl Future<Output = Result<crate::watch::Values<Self>, database::Error>> + Send
        {
            std::future::ready(Ok(Vec::new()))
        }

        fn is_last(_: &i32) -> bool {
            false
        }
    }

    struct OtherCounted;

    impl crate::watch::Watch for OtherCounted {
        const TOPIC: crate::watch::Topic = crate::watch::Topic::new("other-counter");

        type Key = i32;

        type Value = i32;

        fn format_key(key: &i32) -> String {
            key.to_string()
        }

        fn read(
            _: &mut database::ReadConnection<'_>,
            _: &[i32],
        ) -> impl Future<Output = Result<crate::watch::Values<Self>, database::Error>> + Send
        {
            std::future::ready(Ok(Vec::new()))
        }

        fn is_last(_: &i32) -> bool {
            false
        }
    }

    async fn setup(count: i32) -> (database::testing::TestDatabase, database::Pool) {
        let test_database = database::testing::test_database().await;
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client
            .batch_execute(
                "SET default_transaction_isolation = 'read committed';
                 CREATE TABLE counters (
                   id INT PRIMARY KEY, value INT NOT NULL, version BIGINT NOT NULL
                 );",
            )
            .await
            .unwrap();
        let insert = "INSERT INTO counters SELECT id, 0, 1 FROM generate_series(1, $1) AS id";
        client.execute(insert, &[&count]).await.unwrap();
        let database = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(4).unwrap(),
            CONNECTION_WAIT_MAX,
        )
        .unwrap();
        (test_database, database)
    }

    async fn open(
        hub: &crate::watch::Hub<Counted>,
        database: &database::Pool,
        id: i32,
    ) -> (i32, crate::watch::Watcher<Counted>) {
        match hub.open(database, id).await.unwrap() {
            crate::watch::Opened::Watching { first, watcher } => (first, watcher),
            crate::watch::Opened::NotFound => panic!("{id}: not found"),
            crate::watch::Opened::Refused(refused) => panic!("{id}: {refused:?}"),
        }
    }

    fn keys(hub: &crate::watch::Hub<Counted>) -> usize {
        let mut held = hub.0.lock();
        held.mark_all();
        held.take().len()
    }

    #[test]
    fn a_value_replaces_the_one_held_only_where_it_is_newer_and_nothing_once_the_row_is_gone() {
        let versioned = |version, value| crate::watch::Versioned {
            version: crate::watch::Version::new(version),
            value,
        };
        let present = |version, value| crate::watch::Slot::Present(versioned(version, value));
        let (sender, mut receiver) = tokio::sync::watch::channel(crate::watch::Slot::Unread);
        let mut offered = |found, woken: bool, held| {
            crate::watch::offer(&sender, found);
            assert_eq!(receiver.has_changed().unwrap(), woken);
            assert_eq!(*receiver.borrow_and_update(), held);
        };
        offered(Some(versioned(2, "second")), true, present(2, "second"));
        offered(Some(versioned(1, "first")), false, present(2, "second"));
        offered(Some(versioned(2, "second again")), false, present(2, "second"));
        offered(Some(versioned(3, "third")), true, present(3, "third"));
        offered(None, true, crate::watch::Slot::Gone);
        offered(Some(versioned(4, "fourth")), false, crate::watch::Slot::Gone);
        offered(None, false, crate::watch::Slot::Gone);

        let (sender, mut receiver) =
            tokio::sync::watch::channel(crate::watch::Slot::<&str>::Unread);
        crate::watch::offer(&sender, None);
        assert!(receiver.has_changed().unwrap());
        assert_eq!(*receiver.borrow_and_update(), crate::watch::Slot::Gone);
    }

    #[tokio::test]
    async fn a_key_is_marked_once_in_order_and_its_mark_goes_with_it() {
        let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Counted>();
        let watches = builder.build();
        let permit = || std::sync::Arc::clone(&hub.0.bounds.streams).try_acquire_owned().unwrap();
        let (one, two) = (hub.subscribe(1, permit()), hub.subscribe(2, permit()));
        for payload in ["counter 2", "counter 1", "counter 2"] {
            watches.heard(payload);
        }
        assert_eq!(hub.0.lock().take(), [2, 1]);

        for payload in ["counter 2", "counter 1"] {
            watches.heard(payload);
        }
        drop(two);
        assert_eq!(hub.0.lock().take(), [1]);
        assert!(!watches.has_changed());
        watches.mark_all();
        assert_eq!(hub.0.lock().take(), [1]);
        drop(one);
        assert_eq!(keys(&hub), 0);
    }

    #[tokio::test]
    async fn a_key_is_held_until_its_last_watcher_ends() {
        let (_test_database, database) = setup(2).await;
        let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Counted>();
        let watches = builder.build();
        assert!(matches!(hub.open(&database, 3).await, Ok(crate::watch::Opened::NotFound)));
        assert_eq!(keys(&hub), 0);

        let (_, first) = open(&hub, &database, 1).await;
        let (_, second) = open(&hub, &database, 1).await;
        let (_, other) = open(&hub, &database, 2).await;
        assert_eq!(keys(&hub), 2);
        drop(first);
        assert_eq!(keys(&hub), 2);
        drop(second);
        assert_eq!(keys(&hub), 1);
        drop(other);
        assert_eq!(keys(&hub), 0);
        drop(watches);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn watchers_of_a_key_that_end_at_once_let_it_go_once() {
        let (_test_database, database) = setup(1).await;
        let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Counted>();
        let watches = builder.build();
        let (tasks, rounds) = (8, 50);
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(tasks));
        let mut ending = tokio::task::JoinSet::new();
        for _ in 0..tasks {
            let (hub, database, barrier) = (hub.clone(), database.clone(), barrier.clone());
            ending.spawn(async move {
                for _ in 0..rounds {
                    let (_, opened) = open(&hub, &database, 1).await;
                    barrier.wait().await;
                    drop(opened);
                    barrier.wait().await;
                }
            });
        }
        while let Some(ended) = ending.join_next().await {
            ended.unwrap();
        }
        assert_eq!(keys(&hub), 0);
        drop(watches);
    }

    #[tokio::test]
    async fn a_notification_marks_only_a_key_that_a_watcher_watches() {
        let (_test_database, database) = setup(2).await;
        let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Counted>();
        let watches = builder.build();
        let (_, open_one) = open(&hub, &database, 1).await;
        for payload in ["counter 2", "counter", "counter one", "other 1", "counter1", ""] {
            watches.heard(payload);
            assert!(!watches.has_changed(), "{payload:?}");
        }
        watches.heard("counter 1");
        assert!(watches.has_changed());
        drop(open_one);
    }

    #[test]
    #[should_panic = "a hub already"]
    fn a_second_hub_of_a_topic_is_a_bug() {
        let mut watches = crate::watch::Builder::new();
        drop(watches.hub::<Counted>());
        drop(watches.hub::<AlsoCounted>());
    }

    #[test]
    fn a_topic_is_lowercase_words_joined_by_a_dash() {
        for topic in ["quote", "a", "quote-2", "a-b-c", &"a".repeat(64)] {
            assert!(crate::watch::is_topic(topic), "{topic:?}");
        }
        for topic in ["", "Quote", "-a", "a-", "a--b", "a b", "a_b", &"a".repeat(65)] {
            assert!(!crate::watch::is_topic(topic), "{topic:?}");
        }
        assert_eq!(crate::watch::TOPIC_SIZE_MAX, 64);
        assert_eq!(crate::watch::Topic::new("quote").get(), "quote");
    }

    #[test]
    #[should_panic = "a watch's topic is lowercase words joined by '-'"]
    fn a_topic_that_breaks_the_rule_is_refused() {
        let topic = crate::watch::Topic::new("Quotes");
        unreachable!("{topic:?} was taken");
    }

    #[test]
    fn the_bounds_are_a_thousand_and_twenty_four_watches_a_hub_ten_minutes_and_a_hundred_keys() {
        assert_eq!(crate::watch::STREAMS_PER_HUB_MAX.get(), 1024);
        assert_eq!(crate::watch::SUBSCRIBER_STREAMS_PER_HUB_MAX.get(), 512);
        assert_eq!(crate::watch::IDLE_MAX, std::time::Duration::from_mins(10));
        assert_eq!(crate::watch::READ_KEYS_MAX, 100);
    }

    #[test]
    fn subscriber_permits_cannot_exhaust_reserved_rest_headroom() {
        let four = std::num::NonZeroUsize::new(4).unwrap();
        let two = std::num::NonZeroUsize::new(2).unwrap();
        let one = std::num::NonZeroUsize::new(1).unwrap();
        let mut builder = crate::watch::Builder::partitioned(four, two, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Counted>();
        let watches = builder.build();

        let sub_a = hub.reserve_many_subscriber(one).unwrap();
        let sub_b = hub.reserve_many_subscriber(one).unwrap();
        assert!(matches!(hub.reserve_many_subscriber(one), Err(crate::watch::Refused::Full)));

        let rest_a = hub.reserve().unwrap();
        let rest_b = hub.reserve().unwrap();
        assert!(matches!(hub.reserve(), Err(crate::watch::Refused::Full)));

        drop(sub_a);
        let rest_fill = hub.reserve().unwrap();
        assert!(matches!(hub.reserve_many_subscriber(one), Err(crate::watch::Refused::Full)));
        drop(rest_fill);
        let sub_c = hub.reserve_many_subscriber(one).unwrap();
        assert!(matches!(hub.reserve_many_subscriber(one), Err(crate::watch::Refused::Full)));

        drop(sub_b);
        drop(sub_c);
        drop(rest_a);
        drop(rest_b);

        let batch = hub.reserve_many_subscriber(two).unwrap();
        assert!(matches!(hub.reserve_many_subscriber(one), Err(crate::watch::Refused::Full)));
        let rest_c = hub.reserve().unwrap();
        let rest_d = hub.reserve().unwrap();
        assert!(matches!(hub.reserve(), Err(crate::watch::Refused::Full)));
        drop(batch);
        drop(rest_c);
        drop(rest_d);
        drop(watches);
    }

    #[test]
    fn a_full_hub_leaves_the_others_their_streams_and_all_stop_together() {
        let one = std::num::NonZeroUsize::new(1).unwrap();
        let mut builder = crate::watch::Builder::bounded(one, crate::watch::IDLE_MAX);
        let full = builder.hub::<Counted>();
        let other = builder.hub::<OtherCounted>();
        let watches = builder.build();

        let held = full.reserve().unwrap();
        assert!(matches!(full.reserve(), Err(crate::watch::Refused::Full)));
        let other_held = other.reserve().unwrap();
        assert!(matches!(other.reserve(), Err(crate::watch::Refused::Full)));

        drop(held);
        drop(full.reserve().unwrap());
        drop(watches);
        assert!(matches!(full.reserve(), Err(crate::watch::Refused::Stopping)));
        assert!(matches!(other.reserve(), Err(crate::watch::Refused::Stopping)));
        drop(other_held);
    }

    #[test]
    fn key_batch_rejects_empty_oversized_and_duplicate_keys() {
        let empty = crate::watch::KeyBatch::<i32>::try_from_vec(Vec::new()).unwrap_err();
        assert_eq!(empty, crate::watch::KeyBatchError::Empty);
        assert_eq!(empty.to_string(), "watch key batch must not be empty");

        let oversized_count = crate::watch::READ_KEYS_MAX + 1;
        let oversized_keys: Vec<i32> = (0..i32::try_from(oversized_count).unwrap()).collect();
        let too_many = crate::watch::KeyBatch::try_from_vec(oversized_keys).unwrap_err();
        assert_eq!(
            too_many,
            crate::watch::KeyBatchError::TooMany {
                count: oversized_count,
                max: crate::watch::READ_KEYS_MAX,
            }
        );
        assert!(too_many.to_string().contains(&oversized_count.to_string()));

        let duplicate = crate::watch::KeyBatch::try_from_vec(vec![1, 2, 1]).unwrap_err();
        assert_eq!(duplicate, crate::watch::KeyBatchError::Duplicate);
        assert_eq!(duplicate.to_string(), "watch key batch must contain unique keys");

        let exact_max: Vec<i32> =
            (0..i32::try_from(crate::watch::READ_KEYS_MAX).unwrap()).collect();
        let batch = crate::watch::KeyBatch::try_from_vec(exact_max.clone()).unwrap();
        assert_eq!(batch.len().get(), crate::watch::READ_KEYS_MAX);
        assert_eq!(batch.into_vec(), exact_max);
    }

    #[tokio::test]
    async fn open_many_opens_up_to_read_keys_max_in_one_transaction() {
        let count = i32::try_from(crate::watch::READ_KEYS_MAX).unwrap();
        let (test_database, database) = setup(count).await;
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        client.execute("UPDATE counters SET value = id", &[]).await.unwrap();
        let capacity = std::num::NonZeroUsize::new(crate::watch::READ_KEYS_MAX).unwrap();
        let mut builder = crate::watch::Builder::bounded(capacity, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Counted>();
        let watches = builder.build();

        let requested: Vec<i32> = (1..=count).rev().collect();
        let batch = crate::watch::KeyBatch::try_from_vec(requested.clone()).unwrap();
        let opened =
            database::within(database::Budget::of(1), hub.open_many_subscriber(&database, batch))
                .await
                .unwrap();
        let crate::watch::OpenedMany::Watching(mut streams) = opened else {
            panic!("expected OpenedMany::Watching");
        };
        assert_eq!(streams.len(), crate::watch::READ_KEYS_MAX);
        let returned: Vec<i32> = streams.iter().map(|(value, _)| *value).collect();
        assert_eq!(returned, requested);
        assert_eq!(keys(&hub), crate::watch::READ_KEYS_MAX);
        let one = std::num::NonZeroUsize::new(1).unwrap();
        assert!(matches!(hub.reserve_many_subscriber(one), Err(crate::watch::Refused::Full)));

        client
            .execute("UPDATE counters SET value = 7777, version = 2 WHERE id = 42", &[])
            .await
            .unwrap();
        watches.heard("counter 42");
        assert_eq!(watches.read_changed(&database).await, crate::watch::ReadOutcome::Succeeded);
        let index_42 = requested.iter().position(|&id| id == 42).unwrap();
        assert_eq!(streams[index_42].1.next().await, Ok(7777));

        drop(streams.pop());
        assert_eq!(keys(&hub), crate::watch::READ_KEYS_MAX - 1);
        drop(hub.reserve_many_subscriber(one).unwrap());

        drop(streams);
        assert_eq!(keys(&hub), 0);
        drop(hub.reserve_many_subscriber(capacity).unwrap());
        drop(watches);
    }

    #[tokio::test]
    async fn open_many_handles_concurrent_offer_updates_and_gone_slot() {
        let (_test_database, database) = setup(3).await;
        let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Counted>();
        let watches = builder.build();

        let (_, existing_one) = open(&hub, &database, 1).await;
        {
            let held = hub.0.lock();
            let sender = held.sender(&1).unwrap();
            crate::watch::offer(
                sender,
                Some(crate::watch::Versioned {
                    version: crate::watch::Version::new(10),
                    value: 999,
                }),
            );
        }

        let batch = crate::watch::KeyBatch::try_from_vec(vec![2, 1, 3]).unwrap();
        let opened = hub.open_many_subscriber(&database, batch.clone()).await.unwrap();
        let crate::watch::OpenedMany::Watching(streams) = opened else {
            panic!("expected OpenedMany::Watching");
        };
        let first_values: Vec<i32> = streams.iter().map(|(first, _)| *first).collect();
        assert_eq!(first_values, vec![0, 999, 0]);
        drop(streams);
        assert_eq!(hub.0.bounds.streams.available_permits(), STREAMS.get() - 1);
        assert_eq!(keys(&hub), 1);

        {
            let held = hub.0.lock();
            let sender = held.sender(&1).unwrap();
            crate::watch::offer(sender, None);
        }
        let gone = hub.open_many_subscriber(&database, batch).await.unwrap();
        assert!(matches!(gone, crate::watch::OpenedMany::NotFound));
        assert_eq!(hub.0.bounds.streams.available_permits(), STREAMS.get() - 1);
        assert_eq!(keys(&hub), 1);

        drop(existing_one);
        assert_eq!(hub.0.bounds.streams.available_permits(), STREAMS.get());
        assert_eq!(keys(&hub), 0);
        drop(watches);
    }

    #[tokio::test]
    async fn open_many_drops_all_permits_and_keys_when_any_key_is_missing() {
        let (_test_database, database) = setup(2).await;
        let capacity = std::num::NonZeroUsize::new(3).unwrap();
        let mut builder = crate::watch::Builder::bounded(capacity, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Counted>();
        let watches = builder.build();

        let batch = crate::watch::KeyBatch::try_from_vec(vec![1, 999, 2]).unwrap();
        let opened =
            database::within(database::Budget::of(1), hub.open_many_subscriber(&database, batch))
                .await
                .unwrap();
        assert!(matches!(opened, crate::watch::OpenedMany::NotFound));
        assert_eq!(keys(&hub), 0);
        drop(hub.reserve_many_subscriber(capacity).unwrap());
        drop(watches);
    }

    #[tokio::test]
    async fn reserve_many_refuses_full_and_stopping_without_touching_database() {
        let one = std::num::NonZeroUsize::new(1).unwrap();
        let two = std::num::NonZeroUsize::new(2).unwrap();
        let mut builder = crate::watch::Builder::bounded(two, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Counted>();
        let watches = builder.build();
        let unreachable_database = database::testing::pool(
            "postgres://serialmint@127.0.0.1:1/serialmint",
            std::num::NonZeroU16::MIN,
            CONNECTION_WAIT_MAX,
        )
        .unwrap();

        let held = hub.reserve().unwrap();
        assert!(matches!(hub.reserve_many_subscriber(two), Err(crate::watch::Refused::Full)));
        let two_keys = crate::watch::KeyBatch::try_from_vec(vec![1, 2]).unwrap();
        let refused = hub.open_many_subscriber(&unreachable_database, two_keys).await.unwrap();
        assert!(matches!(refused, crate::watch::OpenedMany::Refused(crate::watch::Refused::Full)));

        drop(held);
        let permits = hub.reserve_many_subscriber(two).unwrap();
        assert!(matches!(hub.reserve_many_subscriber(one), Err(crate::watch::Refused::Full)));
        drop(permits);

        let reserved_before_stop = hub.reserve_many_subscriber_inner(one).unwrap();
        drop(watches);
        let one_key = crate::watch::KeyBatch::try_from_vec(vec![1]).unwrap();
        let stopping_after_reserve =
            reserved_before_stop.open_many(&unreachable_database, one_key.clone()).await.unwrap();
        assert!(matches!(
            stopping_after_reserve,
            crate::watch::OpenedMany::Refused(crate::watch::Refused::Stopping)
        ));
        assert!(matches!(hub.reserve_many_subscriber(one), Err(crate::watch::Refused::Stopping)));
        let stopping = hub.open_many_subscriber(&unreachable_database, one_key).await.unwrap();
        assert!(matches!(
            stopping,
            crate::watch::OpenedMany::Refused(crate::watch::Refused::Stopping)
        ));
    }

    struct Colliding;

    impl crate::watch::Watch for Colliding {
        const TOPIC: crate::watch::Topic = crate::watch::Topic::new("colliding");

        type Key = i32;

        type Value = i32;

        fn format_key(_: &i32) -> String {
            String::from("same")
        }

        fn read(
            _: &mut database::ReadConnection<'_>,
            _: &[i32],
        ) -> impl Future<Output = Result<crate::watch::Values<Self>, database::Error>> + Send
        {
            std::future::ready(Ok(Vec::new()))
        }

        fn is_last(_: &i32) -> bool {
            false
        }
    }

    struct TextKey;

    impl crate::watch::Watch for TextKey {
        const TOPIC: crate::watch::Topic = crate::watch::Topic::new("text-key");

        type Key = String;

        type Value = i32;

        fn format_key(key: &String) -> String {
            key.clone()
        }

        fn read(
            _: &mut database::ReadConnection<'_>,
            _: &[String],
        ) -> impl Future<Output = Result<crate::watch::Values<Self>, database::Error>> + Send
        {
            std::future::ready(Ok(Vec::new()))
        }

        fn is_last(_: &i32) -> bool {
            false
        }
    }

    static FORMAT_KEY_CALLS: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    struct CountingKey;

    impl crate::watch::Watch for CountingKey {
        const TOPIC: crate::watch::Topic = crate::watch::Topic::new("counting");

        type Key = i32;

        type Value = i32;

        fn format_key(key: &i32) -> String {
            FORMAT_KEY_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            key.to_string()
        }

        fn read(
            _: &mut database::ReadConnection<'_>,
            _: &[i32],
        ) -> impl Future<Output = Result<crate::watch::Values<Self>, database::Error>> + Send
        {
            std::future::ready(Ok(Vec::new()))
        }

        fn is_last(_: &i32) -> bool {
            false
        }
    }

    #[test]
    fn held_text_index_tracks_subscriptions_preserves_order_and_ignores_unknown_payloads() {
        let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Counted>();
        let watches = builder.build();
        let permit = || std::sync::Arc::clone(&hub.0.bounds.streams).try_acquire_owned().unwrap();

        let first_one = hub.subscribe(1, permit());
        let second_one = hub.subscribe(1, permit());
        let two = hub.subscribe(2, permit());

        for payload in [
            "counter 3",
            "counter not-a-number",
            "counter ",
            "counter 1 2",
            "counter 1\0",
            "other 1",
            "counter",
            "",
        ] {
            watches.heard(payload);
            assert!(!watches.has_changed(), "{payload:?}");
        }

        for payload in ["counter 2", "counter 1", "counter 2"] {
            watches.heard(payload);
        }
        assert_eq!(hub.0.lock().take(), [2, 1]);

        drop(first_one);
        watches.heard("counter 1");
        assert_eq!(hub.0.lock().take(), [1]);

        drop(second_one);
        watches.heard("counter 1");
        assert!(!watches.has_changed());

        let resubscribed_one = hub.subscribe(1, permit());
        watches.heard("counter 1");
        assert_eq!(hub.0.lock().take(), [1]);

        drop(resubscribed_one);
        drop(two);
        assert_eq!(keys(&hub), 0);
    }

    #[test]
    #[should_panic = "formatted key collides"]
    fn held_subscribe_rejects_colliding_formatted_keys() {
        let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
        let hub = builder.hub::<Colliding>();
        let _watches = builder.build();
        let permit = || std::sync::Arc::clone(&hub.0.bounds.streams).try_acquire_owned().unwrap();
        let _first = hub.subscribe(1, permit());
        let _second = hub.subscribe(2, permit());
    }

    #[test]
    fn changed_payload_accepts_valid_and_max_length_keys() {
        assert_eq!(
            crate::watch::changed_payload::<TextKey>(&String::from("abc-123")),
            "text-key abc-123"
        );
        let topic_len = <TextKey as crate::watch::Watch>::TOPIC.get().len();
        let max_key_len = database::listen::PAYLOAD_SIZE_MAX - topic_len - 1;
        let payload = crate::watch::changed_payload::<TextKey>(&"a".repeat(max_key_len));
        assert_eq!(payload.len(), database::listen::PAYLOAD_SIZE_MAX);
    }

    #[test]
    #[should_panic = "an empty formatted key"]
    fn changed_payload_rejects_empty_key() {
        let _ = crate::watch::changed_payload::<TextKey>(&String::new());
    }

    #[test]
    #[should_panic = "has whitespace or NUL"]
    fn changed_payload_rejects_ascii_whitespace_in_key() {
        let _ = crate::watch::changed_payload::<TextKey>(&String::from("a b"));
    }

    #[test]
    #[should_panic = "has whitespace or NUL"]
    fn changed_payload_rejects_nul_byte_in_key() {
        let _ = crate::watch::changed_payload::<TextKey>(&String::from("a\0b"));
    }

    #[test]
    #[should_panic = "a payload of"]
    fn changed_payload_rejects_oversized_payload() {
        let topic_len = <TextKey as crate::watch::Watch>::TOPIC.get().len();
        let over_key_len = database::listen::PAYLOAD_SIZE_MAX - topic_len;
        let _ = crate::watch::changed_payload::<TextKey>(&"a".repeat(over_key_len));
    }

    #[test]
    fn proof_state_watch_payloads_and_heard_perform_zero_point_decompressions() {
        let points: Vec<cashu::Point> =
            (0_u32..3).map(|i| cashu::hash_to_curve(&i.to_le_bytes()).unwrap()).collect();

        let before = cashu::testing::point_calls_on_current_thread();

        let prepared =
            crate::watch::PreparedChanges::new::<crate::swap::ProofStateWatch>(&points[..]);
        let payloads: Vec<String> = points
            .iter()
            .map(crate::watch::changed_payload::<crate::swap::ProofStateWatch>)
            .collect();
        assert_eq!(prepared.keys().len(), points.len());

        let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
        let hub = builder.hub::<crate::swap::ProofStateWatch>();
        let watches = builder.build();
        let permit = || std::sync::Arc::clone(&hub.0.bounds.streams).try_acquire_owned().unwrap();

        for payload in &payloads {
            watches.heard(payload);
        }
        assert!(!watches.has_changed());

        let first = hub.subscribe(points[0], permit());
        let first_dup = hub.subscribe(points[0], permit());
        let second = hub.subscribe(points[1], permit());

        watches.heard("proof-state not-a-valid-point");
        for payload in &payloads {
            watches.heard(payload);
        }
        assert_eq!(hub.0.lock().take(), [points[0], points[1]]);

        drop(first);
        watches.heard(&payloads[0]);
        assert_eq!(hub.0.lock().take(), [points[0]]);

        drop(first_dup);
        drop(second);
        watches.heard(&payloads[0]);
        assert!(!watches.has_changed());

        assert_eq!(cashu::testing::point_calls_on_current_thread(), before);
    }

    #[test]
    fn heard_and_duplicate_subscribes_do_not_reformat_keys() {
        let calls = || FORMAT_KEY_CALLS.load(std::sync::atomic::Ordering::SeqCst);
        let mut builder = crate::watch::Builder::bounded(STREAMS, crate::watch::IDLE_MAX);
        let hub = builder.hub::<CountingKey>();
        let watches = builder.build();
        let permit = || std::sync::Arc::clone(&hub.0.bounds.streams).try_acquire_owned().unwrap();

        let start = calls();
        let payload = crate::watch::changed_payload::<CountingKey>(&7);
        assert_eq!(payload, "counting 7");
        assert_eq!(calls(), start + 1);

        let first = hub.subscribe(7, permit());
        assert_eq!(calls(), start + 2);

        let second = hub.subscribe(7, permit());
        assert_eq!(calls(), start + 2);

        watches.heard(&payload);
        watches.heard("counting 999");
        watches.heard("counting malformed");
        assert_eq!(calls(), start + 2);
        assert_eq!(hub.0.lock().take(), [7]);

        drop(first);
        assert_eq!(calls(), start + 2);

        drop(second);
        assert_eq!(calls(), start + 3);
    }
}
