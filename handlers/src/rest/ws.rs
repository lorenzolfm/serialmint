pub(crate) const CONNECTIONS_MAX: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(128).unwrap();

const CONNECTIONS_PER_IP_MAX: std::num::NonZeroUsize = std::num::NonZeroUsize::new(8).unwrap();

const SUBSCRIPTIONS_PER_CONNECTION_MAX: usize = 32;

const WATCHERS_PER_CONNECTION_MAX: usize = 100;

const SUBSCRIPTION_ID_BYTES_MAX: usize = 128;

const REQUEST_ID_BYTES_MAX: usize = 128;

const CLOSE_REASON_BYTES_MAX: usize = 123;

const NOTIFICATION_QUEUE_CAPACITY: usize = 256;

const MESSAGE_BYTES_MAX: usize = 64 * 1024;

const PING_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

const UNSUBSCRIBED_IDLE_MAX: std::time::Duration = std::time::Duration::from_secs(45);

const MISSED_PONGS_MAX: u8 = 3;

const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

const CLOSE_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

const SUBSCRIPTION_CHURN_BURST_MAX: u32 = 64;

const SUBSCRIPTION_CHURN_REFILL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

const _: () = assert!(SUBSCRIPTIONS_PER_CONNECTION_MAX > 0);
const _: () = assert!(WATCHERS_PER_CONNECTION_MAX > 0);
const _: () = assert!(!PING_INTERVAL.is_zero());
const _: () = assert!(UNSUBSCRIBED_IDLE_MAX.as_secs() >= 30);
const _: () = assert!(UNSUBSCRIBED_IDLE_MAX.as_secs() <= 60);
const _: () = assert!(UNSUBSCRIBED_IDLE_MAX.as_nanos() < features::watch::IDLE_MAX.as_nanos());
const _: () = assert!(MISSED_PONGS_MAX > 0);
const _: () = assert!(!WRITE_TIMEOUT.is_zero());
const _: () = assert!(!CLOSE_WRITE_TIMEOUT.is_zero());
const _: () = assert!(CLOSE_WRITE_TIMEOUT.as_millis() <= WRITE_TIMEOUT.as_millis());
const _: () = assert!(features::keysets::ARRAY_LENGTH_MAX_USIZE <= features::watch::READ_KEYS_MAX);
const _: () = assert!(SUBSCRIPTION_CHURN_BURST_MAX > 0);
const _: () = assert!(SUBSCRIPTION_CHURN_REFILL_INTERVAL.as_millis() > 0);

const JSONRPC_PARSE_ERROR: i32 = -32700;
const JSONRPC_INVALID_REQUEST: i32 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i32 = -32601;
const JSONRPC_INVALID_PARAMS: i32 = -32602;
const JSONRPC_INTERNAL_ERROR: i32 = -32603;
const JSONRPC_RATE_LIMIT_EXCEEDED: i32 = -32001;
const JSONRPC_SUBSCRIPTION_LIMIT_EXCEEDED: i32 = -32002;
const JSONRPC_WATCHER_LIMIT_EXCEEDED: i32 = -32003;
const JSONRPC_WATCH_CAPACITY_UNAVAILABLE: i32 = -32004;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WsLimits {
    connections_max: std::num::NonZeroUsize,
    connections_per_ip_max: std::num::NonZeroUsize,
}

impl WsLimits {
    #[must_use]
    pub const fn new(
        connections_max: std::num::NonZeroUsize,
        connections_per_ip_max: std::num::NonZeroUsize,
    ) -> Self {
        assert!(connections_max.get() <= tokio::sync::Semaphore::MAX_PERMITS);
        assert!(connections_per_ip_max.get() <= connections_max.get());
        Self { connections_max, connections_per_ip_max }
    }

    pub const DEFAULT: Self = Self::new(CONNECTIONS_MAX, CONNECTIONS_PER_IP_MAX);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WsLimitRefusal {
    GlobalFull,
    PerIpFull,
}

#[derive(Clone)]
struct WsLimiter {
    global: std::sync::Arc<tokio::sync::Semaphore>,
    per_ip: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, usize>>>,
    per_ip_max: std::num::NonZeroUsize,
}

impl WsLimiter {
    fn new(limits: WsLimits) -> Self {
        Self {
            global: std::sync::Arc::new(tokio::sync::Semaphore::new(limits.connections_max.get())),
            per_ip: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            per_ip_max: limits.connections_per_ip_max,
        }
    }

    fn try_acquire(&self, client: std::net::IpAddr) -> Result<WsPermit, WsLimitRefusal> {
        let client = features::forwarded::limit_key(client);
        let mut counts = self.per_ip.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = counts.get(&client).copied().unwrap_or(0);
        assert!(count <= self.per_ip_max.get());
        if count == self.per_ip_max.get() {
            return Err(WsLimitRefusal::PerIpFull);
        }
        let Ok(global_permit) = std::sync::Arc::clone(&self.global).try_acquire_owned() else {
            return Err(WsLimitRefusal::GlobalFull);
        };
        counts.insert(client, count + 1);
        drop(counts);
        Ok(WsPermit {
            per_ip: std::sync::Arc::clone(&self.per_ip),
            client,
            _global_permit: global_permit,
        })
    }
}

struct WsPermit {
    per_ip: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, usize>>>,
    client: std::net::IpAddr,
    _global_permit: tokio::sync::OwnedSemaphorePermit,
}

impl Drop for WsPermit {
    fn drop(&mut self) {
        let mut counts = self.per_ip.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(count) = counts.get_mut(&self.client) else {
            unreachable!("active websocket client entry must exist on permit drop");
        };
        assert!(*count > 0);
        *count -= 1;
        if *count == 0 {
            let removed = counts.remove(&self.client);
            assert_eq!(removed, Some(0));
        }
    }
}

fn acquire_ws_permit(
    limiter: &WsLimiter,
    headers: &axum::http::HeaderMap,
    peer: Option<axum::extract::Extension<crate::rest::PeerAddress>>,
    trusted_proxies: &features::forwarded::TrustedProxies,
) -> Result<WsPermit, crate::rest::cashu::CashuRefusal> {
    let Some(axum::extract::Extension(crate::rest::PeerAddress(peer))) = peer else {
        tracing::error!("a websocket request arrived with no peer address");
        return Err(crate::rest::cashu::CashuRefusal::internal());
    };
    let lines =
        headers.get_all(features::forwarded::HEADER).iter().map(axum::http::HeaderValue::as_bytes);
    let client = features::forwarded::client_address(peer, lines, trusted_proxies);
    limiter.try_acquire(client).map_err(|refusal| match refusal {
        WsLimitRefusal::GlobalFull => crate::rest::cashu::CashuRefusal::service_unavailable(
            "too many websocket connections, try again",
        ),
        WsLimitRefusal::PerIpFull => crate::rest::cashu::CashuRefusal::too_many_requests(
            "too many websocket connections from this address",
        ),
    })
}

pub(crate) fn routes(
    draining: stop::Draining,
    limits: WsLimits,
) -> crate::rest::budgeted::BudgetedRouter<crate::state::AppState> {
    let limiter = WsLimiter::new(limits);
    crate::rest::budgeted::BudgetedRouter::new(
        database::Budget::of(0),
        axum::Router::new().route(
            "/v1/ws",
            axum::routing::get(
                move |upgrade: Result<
                    axum::extract::ws::WebSocketUpgrade,
                    axum::extract::ws::rejection::WebSocketUpgradeRejection,
                >,
                      headers: axum::http::HeaderMap,
                      axum::extract::State(state): axum::extract::State<crate::state::AppState>,
                      upgrade_hold: Option<axum::extract::Extension<crate::rest::UpgradeHold>>,
                      peer: Option<axum::extract::Extension<crate::rest::PeerAddress>>| {
                    let draining = draining.clone();
                    let limiter = limiter.clone();
                    async move {
                        let upgrade = upgrade.map_err(crate::rest::cashu::CashuRefusal::from)?;
                        let ws_permit =
                            acquire_ws_permit(&limiter, &headers, peer, &state.trusted_proxies)?;
                        let upgrade_hold =
                            upgrade_hold.map(|axum::extract::Extension(hold)| hold);
                        Ok::<_, crate::rest::cashu::CashuRefusal>(get_ws(
                            upgrade,
                            state,
                            draining,
                            upgrade_hold,
                            ws_permit,
                        ))
                    }
                },
            ),
        ),
    )
}

fn get_ws(
    upgrade: axum::extract::ws::WebSocketUpgrade,
    state: crate::state::AppState,
    draining: stop::Draining,
    upgrade_hold: Option<crate::rest::UpgradeHold>,
    ws_permit: WsPermit,
) -> axum::response::Response {
    upgrade.max_message_size(MESSAGE_BYTES_MAX).max_frame_size(MESSAGE_BYTES_MAX).on_upgrade(
        move |socket| async move {
            let guard = upgrade_hold.map(|hold| hold.enter());
            serve_socket(socket, state, draining).await;
            drop(guard);
            drop(ws_permit);
        },
    )
}

#[derive(serde::Deserialize)]
struct SubscribeParams {
    kind: String,
    #[serde(rename = "subId")]
    subscription_id: String,
    filters: Vec<String>,
}

#[derive(serde::Deserialize)]
struct UnsubscribeParams {
    #[serde(rename = "subId")]
    subscription_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(untagged)]
enum RequestId {
    Integer(i64),
    String(String),
}

impl RequestId {
    fn parse(value: Option<serde_json::Value>) -> Option<Self> {
        match value? {
            serde_json::Value::Number(number) => number.as_i64().map(Self::Integer),
            serde_json::Value::String(text)
                if !text.is_empty() && text.len() <= REQUEST_ID_BYTES_MAX =>
            {
                Some(Self::String(text))
            },
            _ => None,
        }
    }
}

#[derive(serde::Serialize)]
struct WsOkResponse {
    jsonrpc: &'static str,
    result: WsOkResult,
    id: RequestId,
}

#[derive(serde::Serialize)]
struct WsOkResult {
    status: &'static str,
    #[serde(rename = "subId")]
    subscription_id: String,
}

#[derive(serde::Serialize)]
struct WsErrorResponse {
    jsonrpc: &'static str,
    error: WsErrorDetail,
    id: Option<RequestId>,
}

#[derive(serde::Serialize)]
struct WsErrorDetail {
    code: i32,
    message: &'static str,
}

#[derive(serde::Serialize)]
struct WsNotification {
    jsonrpc: &'static str,
    method: &'static str,
    params: WsNotificationParams,
}

#[derive(serde::Serialize)]
struct WsNotificationParams {
    #[serde(rename = "subId")]
    subscription_id: String,
    payload: serde_json::Value,
}

#[derive(serde::Serialize)]
struct ProofStatePayload {
    #[serde(rename = "Y")]
    hashed_secret: String,
    state: &'static str,
    witness: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestMethod {
    Subscribe,
    Unsubscribe,
}

impl RequestMethod {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "subscribe" => Some(Self::Subscribe),
            "unsubscribe" => Some(Self::Unsubscribe),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubscriptionKind {
    Bolt11MintQuote,
    Bolt11MeltQuote,
    ProofState,
}

impl SubscriptionKind {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "bolt11_mint_quote" => Some(Self::Bolt11MintQuote),
            "bolt11_melt_quote" => Some(Self::Bolt11MeltQuote),
            "proof_state" => Some(Self::ProofState),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseReason {
    ServerDraining,
    WatchStopped,
    HeartbeatTimeout,
    IdleTimeout,
}

impl CloseReason {
    fn into_frame(self) -> axum::extract::ws::CloseFrame {
        let (code, reason) = match self {
            Self::ServerDraining => (axum::extract::ws::close_code::AWAY, "server shutting down"),
            Self::WatchStopped => (axum::extract::ws::close_code::AWAY, "watch stream stopped"),
            Self::HeartbeatTimeout => (axum::extract::ws::close_code::AWAY, "heartbeat timeout"),
            Self::IdleTimeout => (axum::extract::ws::close_code::NORMAL, "connection idle timeout"),
        };
        assert!(!reason.is_empty(), "close frame reason must not be empty");
        assert!(reason.len() <= CLOSE_REASON_BYTES_MAX, "close frame reason exceeds RFC 6455 max");
        axum::extract::ws::CloseFrame {
            code,
            reason: axum::extract::ws::Utf8Bytes::from_static(reason),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum WatchKey {
    MintQuote(database::queries::mint_quotes::QuoteDigest),
    MeltQuote(database::queries::mint_quotes::QuoteDigest),
    ProofState(cashu::Point),
}

enum WatcherEvent {
    Updated { key: WatchKey, generation: u64, payload: serde_json::Value, is_last: bool },
    Finished { key: WatchKey, generation: u64 },
    CloseSocket(CloseReason),
}

struct SharedWatcher {
    generation: u64,
    handle: tokio::task::AbortHandle,
    subscribers: Vec<String>,
    latest_payload: Option<serde_json::Value>,
}

impl Drop for SharedWatcher {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

struct SubscriptionEntry {
    keys: Vec<WatchKey>,
}

struct ActiveSubscriptions {
    entries: std::collections::HashMap<String, SubscriptionEntry>,
    watchers: std::collections::HashMap<WatchKey, SharedWatcher>,
    completed: std::collections::VecDeque<String>,
    next_generation: u64,
}

impl ActiveSubscriptions {
    fn new() -> Self {
        Self {
            entries: std::collections::HashMap::new(),
            watchers: std::collections::HashMap::new(),
            completed: std::collections::VecDeque::new(),
            next_generation: 1,
        }
    }

    #[cfg(test)]
    fn active_watcher_count(&self) -> usize {
        self.watchers.len()
    }

    fn allocate_generation(&mut self) -> u64 {
        let generation = self.next_generation;
        self.next_generation = self
            .next_generation
            .checked_add(1)
            .unwrap_or_else(|| unreachable!("u64 watcher generation cannot wrap"));
        generation
    }

    fn record_completed(&mut self, subscription_id: String) {
        assert_ne!(subscription_id, "");
        assert!(subscription_id.len() <= SUBSCRIPTION_ID_BYTES_MAX);
        assert!(
            !self.entries.contains_key(&subscription_id),
            "active subscription cannot also be completed"
        );
        self.remove_completed(&subscription_id);
        if self.completed.len() == SUBSCRIPTIONS_PER_CONNECTION_MAX {
            drop(self.completed.pop_front());
        }
        self.completed.push_back(subscription_id);
        assert!(self.completed.len() <= SUBSCRIPTIONS_PER_CONNECTION_MAX);
    }

    fn remove_completed(&mut self, subscription_id: &str) -> bool {
        assert!(self.completed.len() <= SUBSCRIPTIONS_PER_CONNECTION_MAX);
        let Some(position) = self.completed.iter().position(|id| id == subscription_id) else {
            return false;
        };
        let removed = self.completed.remove(position);
        assert!(removed.is_some(), "completed position verified present must be removed");
        assert!(
            !self.completed.iter().any(|id| id == subscription_id),
            "completed queue must not contain duplicate subscription ids"
        );
        true
    }

    fn contains_watcher(&self, key: WatchKey) -> bool {
        self.watchers.contains_key(&key)
    }

    fn latest_payload(&self, key: WatchKey) -> Option<serde_json::Value> {
        self.watchers.get(&key).and_then(|watcher| watcher.latest_payload.clone())
    }

    fn attach_existing(&mut self, key: WatchKey, subscription_id: &str) {
        let Some(watcher) = self.watchers.get_mut(&key) else {
            unreachable!("attach_existing requires an active shared watcher");
        };
        assert!(
            !watcher.subscribers.iter().any(|id| id == subscription_id),
            "duplicate subscriber attached to shared watcher"
        );
        watcher.subscribers.push(subscription_id.to_owned());
    }

    fn insert_watcher(
        &mut self,
        key: WatchKey,
        generation: u64,
        handle: tokio::task::AbortHandle,
        subscription_id: String,
        latest_payload: Option<serde_json::Value>,
    ) {
        assert!(
            self.watchers
                .insert(
                    key,
                    SharedWatcher {
                        generation,
                        handle,
                        subscribers: vec![subscription_id],
                        latest_payload,
                    },
                )
                .is_none(),
            "duplicate shared watcher inserted for key"
        );
        assert!(self.watchers.len() <= WATCHERS_PER_CONNECTION_MAX);
    }

    fn insert_subscription(&mut self, subscription_id: String, keys: Vec<WatchKey>) {
        assert!(!keys.is_empty(), "subscription entry must have at least one key");
        self.remove_completed(&subscription_id);
        assert!(
            !self.completed.iter().any(|id| id == &subscription_id),
            "inserted subscription id must not remain in completed"
        );
        assert!(
            self.entries.insert(subscription_id, SubscriptionEntry { keys }).is_none(),
            "duplicate subscription id passed to insert"
        );
        assert!(self.entries.len() <= SUBSCRIPTIONS_PER_CONNECTION_MAX);
    }

    fn remove(&mut self, subscription_id: &str) -> bool {
        let Some(entry) = self.entries.remove(subscription_id) else {
            return self.remove_completed(subscription_id);
        };
        assert!(
            !self.completed.iter().any(|id| id == subscription_id),
            "active subscription must not also be in completed"
        );
        for key in entry.keys {
            let remove_watcher = match self.watchers.get_mut(&key) {
                Some(watcher) => {
                    let before = watcher.subscribers.len();
                    watcher.subscribers.retain(|id| id != subscription_id);
                    assert_eq!(
                        watcher.subscribers.len() + 1,
                        before,
                        "subscription id must be registered on its shared watcher"
                    );
                    watcher.subscribers.is_empty()
                },
                None => unreachable!("subscription key must have an active shared watcher"),
            };
            if remove_watcher {
                let removed = self.watchers.remove(&key);
                assert!(removed.is_some(), "shared watcher verified present must be removed");
            }
        }
        true
    }

    fn handle_watcher_update(
        &mut self,
        key: WatchKey,
        generation: u64,
        payload: &serde_json::Value,
        is_last: bool,
    ) -> Option<Vec<String>> {
        let watcher = self.watchers.get_mut(&key)?;
        if watcher.generation != generation {
            return None;
        }
        watcher.latest_payload = Some(payload.clone());
        let subscribers = watcher.subscribers.clone();
        if is_last {
            self.finish_watcher(key, generation);
        }
        Some(subscribers)
    }

    fn finish_watcher(&mut self, key: WatchKey, generation: u64) {
        let matches =
            self.watchers.get(&key).is_some_and(|watcher| watcher.generation == generation);
        if !matches {
            return;
        }
        let Some(mut watcher) = self.watchers.remove(&key) else {
            unreachable!("watcher verified present must be removed");
        };
        let subscribers = std::mem::take(&mut watcher.subscribers);
        drop(watcher);
        for subscription_id in subscribers {
            let Some(entry) = self.entries.get_mut(&subscription_id) else {
                unreachable!("shared watcher subscriber must be an active subscription");
            };
            let before = entry.keys.len();
            entry.keys.retain(|held_key| *held_key != key);
            assert_eq!(
                entry.keys.len() + 1,
                before,
                "watcher key must be registered on its subscription"
            );
            if entry.keys.is_empty() {
                let removed = self.entries.remove(&subscription_id);
                assert!(removed.is_some(), "entry verified present must be removed");
                self.record_completed(subscription_id);
            }
        }
    }

    fn has_active(&self) -> bool {
        !self.entries.is_empty()
    }

    fn exceeds_watcher_limit(&self, additional_unique: usize) -> bool {
        self.watchers.len() + additional_unique > WATCHERS_PER_CONNECTION_MAX
    }
}

enum SubscriptionThrottle {
    Full,
    Draining { tokens: u32, last_refill: tokio::time::Instant },
}

impl SubscriptionThrottle {
    const fn new() -> Self {
        Self::Full
    }

    fn try_take(&mut self, now: tokio::time::Instant) -> bool {
        match *self {
            Self::Full => {
                *self =
                    Self::Draining { tokens: SUBSCRIPTION_CHURN_BURST_MAX - 1, last_refill: now };
                true
            },
            Self::Draining { mut tokens, mut last_refill } => {
                assert!(tokens < SUBSCRIPTION_CHURN_BURST_MAX);
                let elapsed = now.saturating_duration_since(last_refill);
                let refill_millis = SUBSCRIPTION_CHURN_REFILL_INTERVAL.as_millis();
                let gained = elapsed.as_millis() / refill_millis;
                let missing = u128::from(SUBSCRIPTION_CHURN_BURST_MAX - tokens);
                if gained >= missing {
                    *self = Self::Draining {
                        tokens: SUBSCRIPTION_CHURN_BURST_MAX - 1,
                        last_refill: now,
                    };
                    return true;
                }
                let gained_u32 = u32::try_from(gained)
                    .unwrap_or_else(|_| unreachable!("gained < BURST_MAX fits in u32"));
                let consumed = SUBSCRIPTION_CHURN_REFILL_INTERVAL
                    .checked_mul(gained_u32)
                    .unwrap_or_else(|| unreachable!("gained < BURST_MAX fits in Duration"));
                assert!(consumed <= elapsed);
                tokens += gained_u32;
                last_refill += consumed;
                assert!(tokens < SUBSCRIPTION_CHURN_BURST_MAX);
                if tokens == 0 {
                    return false;
                }
                *self = Self::Draining { tokens: tokens - 1, last_refill };
                true
            },
        }
    }
}

fn serialize_ok(id: RequestId, subscription_id: String) -> String {
    serde_json::to_string(&WsOkResponse {
        jsonrpc: "2.0",
        result: WsOkResult { status: "OK", subscription_id },
        id,
    })
    .unwrap_or_else(|error| unreachable!("WsOkResponse serialization cannot fail: {error}"))
}

fn serialize_error(id: Option<RequestId>, code: i32, message: &'static str) -> String {
    serde_json::to_string(&WsErrorResponse {
        jsonrpc: "2.0",
        error: WsErrorDetail { code, message },
        id,
    })
    .unwrap_or_else(|error| unreachable!("WsErrorResponse serialization cannot fail: {error}"))
}

fn serialize_notification(subscription_id: &str, payload: serde_json::Value) -> String {
    serde_json::to_string(&WsNotification {
        jsonrpc: "2.0",
        method: "subscribe",
        params: WsNotificationParams { subscription_id: subscription_id.to_owned(), payload },
    })
    .unwrap_or_else(|error| unreachable!("WsNotification serialization cannot fail: {error}"))
}

fn proof_state_json(state: &features::swap::CheckedProofState) -> serde_json::Value {
    let (state_label, witness) = match &state.state {
        features::swap::TokenState::Unspent => ("UNSPENT", None),
        features::swap::TokenState::Pending => ("PENDING", None),
        features::swap::TokenState::Spent { witness } => {
            ("SPENT", witness.as_ref().map(|value| value.as_str().to_owned()))
        },
    };
    serde_json::to_value(ProofStatePayload {
        hashed_secret: state.hashed_secret.to_hex(),
        state: state_label,
        witness,
    })
    .unwrap_or_else(|error| unreachable!("ProofStatePayload serialization cannot fail: {error}"))
}

trait WsSocket: Send {
    fn recv(
        &mut self,
    ) -> impl Future<Output = Option<Result<axum::extract::ws::Message, axum::Error>>> + Send;

    fn send(
        &mut self,
        message: axum::extract::ws::Message,
    ) -> impl Future<Output = Result<(), axum::Error>> + Send;
}

impl WsSocket for axum::extract::ws::WebSocket {
    fn recv(
        &mut self,
    ) -> impl Future<Output = Option<Result<axum::extract::ws::Message, axum::Error>>> + Send {
        Self::recv(self)
    }

    fn send(
        &mut self,
        message: axum::extract::ws::Message,
    ) -> impl Future<Output = Result<(), axum::Error>> + Send {
        Self::send(self, message)
    }
}

#[derive(Clone, Copy)]
struct SocketTimeouts {
    write: std::time::Duration,
    close: std::time::Duration,
    ping_interval: std::time::Duration,
    idle_max: std::time::Duration,
    unsubscribed_idle_max: std::time::Duration,
}

impl SocketTimeouts {
    const fn new(
        write: std::time::Duration,
        close: std::time::Duration,
        ping_interval: std::time::Duration,
        idle_max: std::time::Duration,
        unsubscribed_idle_max: std::time::Duration,
    ) -> Self {
        assert!(!write.is_zero());
        assert!(!close.is_zero());
        assert!(!ping_interval.is_zero());
        assert!(!idle_max.is_zero());
        assert!(!unsubscribed_idle_max.is_zero());
        assert!(unsubscribed_idle_max.as_nanos() <= idle_max.as_nanos());
        Self { write, close, ping_interval, idle_max, unsubscribed_idle_max }
    }

    const DEFAULT: Self = Self::new(
        WRITE_TIMEOUT,
        CLOSE_WRITE_TIMEOUT,
        PING_INTERVAL,
        features::watch::IDLE_MAX,
        UNSUBSCRIBED_IDLE_MAX,
    );

    fn idle_for(self, has_active_subscriptions: bool) -> std::time::Duration {
        if has_active_subscriptions { self.idle_max } else { self.unsubscribed_idle_max }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdleRefresh {
    Refresh,
    Keep,
}

struct TextMessageOutcome {
    replies: Vec<String>,
    idle_refresh: IdleRefresh,
}

impl TextMessageOutcome {
    fn keep(reply: String) -> Self {
        Self { replies: vec![reply], idle_refresh: IdleRefresh::Keep }
    }

    fn refresh(replies: Vec<String>) -> Self {
        Self { replies, idle_refresh: IdleRefresh::Refresh }
    }
}

enum WriteDrain<'a> {
    Cancel(&'a stop::Draining),
    Continue,
}

#[must_use]
enum SendOutcome {
    Sent,
    Failed,
}

async fn send_frame<S: WsSocket>(
    socket: &mut S,
    message: axum::extract::ws::Message,
    timeout: std::time::Duration,
    drain: WriteDrain<'_>,
) -> SendOutcome {
    assert!(!timeout.is_zero());
    let send = tokio::time::timeout(timeout, socket.send(message));
    let result = match drain {
        WriteDrain::Cancel(draining) => tokio::select! {
            biased;
            () = draining.begun() => return SendOutcome::Failed,
            result = send => result,
        },
        WriteDrain::Continue => send.await,
    };
    match result {
        Ok(Ok(())) => SendOutcome::Sent,
        Ok(Err(_)) | Err(_) => SendOutcome::Failed,
    }
}

async fn send_text<S: WsSocket>(
    socket: &mut S,
    text: String,
    timeout: std::time::Duration,
    draining: &stop::Draining,
) -> SendOutcome {
    send_frame(
        socket,
        axum::extract::ws::Message::Text(text.into()),
        timeout,
        WriteDrain::Cancel(draining),
    )
    .await
}

async fn send_close<S: WsSocket>(
    socket: &mut S,
    reason: CloseReason,
    timeout: std::time::Duration,
    draining: &stop::Draining,
) {
    let drain = match reason {
        CloseReason::ServerDraining => {
            assert!(draining.has_begun());
            WriteDrain::Continue
        },
        CloseReason::WatchStopped | CloseReason::HeartbeatTimeout | CloseReason::IdleTimeout => {
            WriteDrain::Cancel(draining)
        },
    };
    match send_frame(
        socket,
        axum::extract::ws::Message::Close(Some(reason.into_frame())),
        timeout,
        drain,
    )
    .await
    {
        SendOutcome::Sent | SendOutcome::Failed => {},
    }
}

async fn send_watcher_end(
    sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
    key: WatchKey,
    generation: u64,
    end: features::watch::EndWithoutIdle,
) {
    let event = match end {
        features::watch::EndWithoutIdle::Last | features::watch::EndWithoutIdle::Gone => {
            WatcherEvent::Finished { key, generation }
        },
        features::watch::EndWithoutIdle::Stopped => {
            WatcherEvent::CloseSocket(CloseReason::WatchStopped)
        },
    };
    drop(sender.send(event).await);
}

async fn serve_socket<S: WsSocket>(
    socket: S,
    state: crate::state::AppState,
    draining: stop::Draining,
) {
    serve_socket_with_timeouts(socket, state, draining, SocketTimeouts::DEFAULT).await;
}

async fn serve_socket_with_timeouts<S: WsSocket>(
    mut socket: S,
    state: crate::state::AppState,
    draining: stop::Draining,
    timeouts: SocketTimeouts,
) {
    assert!(!timeouts.write.is_zero());
    assert!(!timeouts.close.is_zero());
    assert!(!timeouts.ping_interval.is_zero());
    assert!(!timeouts.idle_max.is_zero());
    assert!(!timeouts.unsubscribed_idle_max.is_zero());
    assert!(timeouts.unsubscribed_idle_max <= timeouts.idle_max);
    let (notify_sender, mut notify_receiver) =
        tokio::sync::mpsc::channel::<WatcherEvent>(NOTIFICATION_QUEUE_CAPACITY);
    let mut subscriptions = ActiveSubscriptions::new();
    let mut ping_interval = tokio::time::interval(timeouts.ping_interval);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let first_tick = ping_interval.tick().await;
    let mut idle_deadline = first_tick + timeouts.unsubscribed_idle_max;
    let mut throttle = SubscriptionThrottle::new();
    let mut missed_pongs: u8 = 0;

    loop {
        let idle_sleep = tokio::time::sleep_until(idle_deadline);
        tokio::select! {
            biased;
            () = draining.begun() => {
                send_close(&mut socket, CloseReason::ServerDraining, timeouts.close, &draining)
                    .await;
                return;
            },
            () = idle_sleep => {
                send_close(&mut socket, CloseReason::IdleTimeout, timeouts.close, &draining).await;
                return;
            },
            event = notify_receiver.recv() => {
                let Some(event) = event else {
                    return;
                };
                match event {
                    WatcherEvent::Updated { key, generation, payload, is_last } => {
                        let Some(subscribers) = subscriptions
                            .handle_watcher_update(key, generation, &payload, is_last)
                        else {
                            continue;
                        };
                        idle_deadline = tokio::time::Instant::now()
                            + timeouts.idle_for(subscriptions.has_active());
                        for subscription_id in subscribers {
                            let text = serialize_notification(&subscription_id, payload.clone());
                            if matches!(
                                send_text(&mut socket, text, timeouts.write, &draining).await,
                                SendOutcome::Failed,
                            ) {
                                return;
                            }
                        }
                    },
                    WatcherEvent::Finished { key, generation } => {
                        subscriptions.finish_watcher(key, generation);
                        if !subscriptions.has_active() {
                            idle_deadline = idle_deadline.min(
                                tokio::time::Instant::now() + timeouts.unsubscribed_idle_max,
                            );
                        }
                    },
                    WatcherEvent::CloseSocket(reason) => {
                        send_close(&mut socket, reason, timeouts.close, &draining).await;
                        return;
                    },
                }
            },
            _ = ping_interval.tick() => {
                assert!(missed_pongs <= MISSED_PONGS_MAX);
                if missed_pongs < MISSED_PONGS_MAX {
                    missed_pongs += 1;
                    let ping = axum::extract::ws::Message::Ping(axum::body::Bytes::new());
                    if matches!(
                        send_frame(
                            &mut socket,
                            ping,
                            timeouts.write,
                            WriteDrain::Cancel(&draining),
                        )
                        .await,
                        SendOutcome::Failed,
                    ) {
                        return;
                    }
                } else {
                    send_close(
                        &mut socket,
                        CloseReason::HeartbeatTimeout,
                        timeouts.close,
                        &draining,
                    )
                    .await;
                    return;
                }
            },
            incoming = socket.recv() => {
                let Some(Ok(message)) = incoming else {
                    return;
                };
                match message {
                    axum::extract::ws::Message::Text(text) => {
                        missed_pongs = 0;
                        let now = tokio::time::Instant::now();
                        let outcome = process_text_message(
                            text.as_str(),
                            now,
                            &state,
                            &mut subscriptions,
                            &mut throttle,
                            &notify_sender,
                        )
                        .await;
                        if outcome.idle_refresh == IdleRefresh::Refresh {
                            idle_deadline = now + timeouts.idle_for(subscriptions.has_active());
                        }
                        assert_ne!(outcome.replies.len(), 0);
                        assert!(
                            outcome.replies.len() <= 1 + features::keysets::ARRAY_LENGTH_MAX_USIZE
                        );
                        for reply in outcome.replies {
                            if matches!(
                                send_text(&mut socket, reply, timeouts.write, &draining).await,
                                SendOutcome::Failed,
                            ) {
                                return;
                            }
                        }
                    },
                    axum::extract::ws::Message::Ping(payload) => {
                        missed_pongs = 0;
                        let pong = axum::extract::ws::Message::Pong(payload);
                        if matches!(
                            send_frame(
                                &mut socket,
                                pong,
                                timeouts.write,
                                WriteDrain::Cancel(&draining),
                            )
                            .await,
                            SendOutcome::Failed,
                        ) {
                            return;
                        }
                    },
                    axum::extract::ws::Message::Pong(_) => {
                        missed_pongs = 0;
                    },
                    axum::extract::ws::Message::Close(_) => return,
                    axum::extract::ws::Message::Binary(_) => {
                        let reply = serialize_error(
                            None,
                            JSONRPC_INVALID_REQUEST,
                            "binary frames are not supported",
                        );
                        if matches!(
                            send_text(&mut socket, reply, timeouts.write, &draining).await,
                            SendOutcome::Failed,
                        ) {
                            return;
                        }
                    },
                }
            },
        }
    }
}

async fn process_text_message(
    raw: &str,
    now: tokio::time::Instant,
    state: &crate::state::AppState,
    subscriptions: &mut ActiveSubscriptions,
    throttle: &mut SubscriptionThrottle,
    notify_sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
) -> TextMessageOutcome {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return TextMessageOutcome::keep(serialize_error(
            None,
            JSONRPC_PARSE_ERROR,
            "invalid JSON",
        ));
    };
    let serde_json::Value::Object(mut object) = value else {
        return TextMessageOutcome::keep(serialize_error(
            None,
            JSONRPC_INVALID_REQUEST,
            "request must be an object",
        ));
    };
    let Some(request_id) = RequestId::parse(object.remove("id")) else {
        return TextMessageOutcome::keep(serialize_error(
            None,
            JSONRPC_INVALID_REQUEST,
            "id must be an integer or non-empty string",
        ));
    };
    let jsonrpc = object.get("jsonrpc").and_then(serde_json::Value::as_str);
    if jsonrpc != Some("2.0") {
        return TextMessageOutcome::keep(serialize_error(
            Some(request_id),
            JSONRPC_INVALID_REQUEST,
            "jsonrpc must be 2.0",
        ));
    }
    let Some(raw_method) = object.get("method").and_then(serde_json::Value::as_str) else {
        return TextMessageOutcome::keep(serialize_error(
            Some(request_id),
            JSONRPC_INVALID_REQUEST,
            "method must be a string",
        ));
    };
    let Some(method) = RequestMethod::parse(raw_method) else {
        return TextMessageOutcome::keep(serialize_error(
            Some(request_id),
            JSONRPC_METHOD_NOT_FOUND,
            "method not found",
        ));
    };
    let params = object.remove("params").unwrap_or(serde_json::Value::Null);
    match method {
        RequestMethod::Subscribe => {
            if !throttle.try_take(now) {
                return TextMessageOutcome::keep(serialize_error(
                    Some(request_id),
                    JSONRPC_RATE_LIMIT_EXCEEDED,
                    "rate limit exceeded",
                ));
            }
            handle_subscribe(request_id, params, state, subscriptions, notify_sender).await
        },
        RequestMethod::Unsubscribe => handle_unsubscribe(request_id, params, subscriptions),
    }
}

fn handle_unsubscribe(
    id: RequestId,
    params: serde_json::Value,
    subscriptions: &mut ActiveSubscriptions,
) -> TextMessageOutcome {
    let Ok(UnsubscribeParams { subscription_id }) = serde_json::from_value(params) else {
        return TextMessageOutcome::keep(serialize_error(
            Some(id),
            JSONRPC_INVALID_PARAMS,
            "invalid unsubscribe params",
        ));
    };
    if !subscriptions.remove(&subscription_id) {
        return TextMessageOutcome::keep(serialize_error(
            Some(id),
            JSONRPC_INVALID_PARAMS,
            "unknown subId",
        ));
    }
    TextMessageOutcome::refresh(vec![serialize_ok(id, subscription_id)])
}

async fn handle_subscribe(
    id: RequestId,
    params: serde_json::Value,
    state: &crate::state::AppState,
    subscriptions: &mut ActiveSubscriptions,
    notify_sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
) -> TextMessageOutcome {
    let Ok(SubscribeParams { kind, subscription_id, filters }) = serde_json::from_value(params)
    else {
        return TextMessageOutcome::keep(serialize_error(
            Some(id),
            JSONRPC_INVALID_PARAMS,
            "invalid subscribe params",
        ));
    };
    if subscription_id.is_empty()
        || subscription_id.len() > SUBSCRIPTION_ID_BYTES_MAX
        || subscriptions.entries.contains_key(&subscription_id)
    {
        return TextMessageOutcome::keep(serialize_error(
            Some(id),
            JSONRPC_INVALID_PARAMS,
            "invalid or duplicate subId",
        ));
    }
    let Ok(filters) = SubscribeFilters::try_from_vec(filters) else {
        return TextMessageOutcome::keep(serialize_error(
            Some(id),
            JSONRPC_INVALID_PARAMS,
            "filters must contain 1 to 100 entries",
        ));
    };
    if subscriptions.entries.len() >= SUBSCRIPTIONS_PER_CONNECTION_MAX {
        return TextMessageOutcome::keep(serialize_error(
            Some(id),
            JSONRPC_SUBSCRIPTION_LIMIT_EXCEEDED,
            "active subscription limit exceeded",
        ));
    }

    let Some(kind) = SubscriptionKind::parse(&kind) else {
        return TextMessageOutcome::keep(serialize_error(
            Some(id),
            JSONRPC_INVALID_PARAMS,
            "unsupported subscription kind",
        ));
    };

    match kind {
        SubscriptionKind::Bolt11MintQuote => {
            subscribe::<MintQuoteSubscription>(
                id,
                subscription_id,
                filters,
                state,
                subscriptions,
                notify_sender,
            )
            .await
        },
        SubscriptionKind::Bolt11MeltQuote => {
            subscribe::<MeltQuoteSubscription>(
                id,
                subscription_id,
                filters,
                state,
                subscriptions,
                notify_sender,
            )
            .await
        },
        SubscriptionKind::ProofState => {
            subscribe::<ProofStateSubscription>(
                id,
                subscription_id,
                filters,
                state,
                subscriptions,
                notify_sender,
            )
            .await
        },
    }
}

type SubscribeFilters<T = String> =
    database::queries::NonEmptyBatch<T, { features::keysets::ARRAY_LENGTH_MAX_USIZE }>;

enum NotFoundPolicy {
    InvalidParams(&'static str),
    Impossible,
}

type OpenedManyResult<W> = Result<features::watch::OpenedMany<W>, database::Error>;

trait Subscription {
    type Watch: features::watch::Watch;
    type Filter: Copy + Send + 'static;

    const OFFLOAD_FILTER_PARSING: bool = false;
    const INVALID_FILTER_MESSAGE: &'static str;
    const NOT_FOUND: NotFoundPolicy;
    const SUBSCRIBE_FAILED_LOG: &'static str;

    fn parse_filter(raw: &str) -> Option<Self::Filter>;

    fn watch_key(filter: Self::Filter) -> <Self::Watch as features::watch::Watch>::Key;

    fn shared_key(key: &<Self::Watch as features::watch::Watch>::Key) -> WatchKey;

    fn open_many(
        state: &crate::state::AppState,
        keys: features::watch::KeyBatch<<Self::Watch as features::watch::Watch>::Key>,
    ) -> impl Future<Output = OpenedManyResult<Self::Watch>> + Send;

    fn format_payload(
        filter: Self::Filter,
        value: <Self::Watch as features::watch::Watch>::Value,
    ) -> Option<serde_json::Value>;
}

struct MintQuoteSubscription;

impl Subscription for MintQuoteSubscription {
    type Watch = features::mint::MintQuoteWatch;
    type Filter = features::mint::QuoteId;

    const INVALID_FILTER_MESSAGE: &'static str = "invalid mint quote id";
    const NOT_FOUND: NotFoundPolicy = NotFoundPolicy::InvalidParams("mint quote not found");
    const SUBSCRIBE_FAILED_LOG: &'static str = "websocket mint quote subscribe failed";

    fn parse_filter(raw: &str) -> Option<Self::Filter> {
        features::mint::QuoteId::parse(raw).ok()
    }

    fn watch_key(filter: Self::Filter) -> <Self::Watch as features::watch::Watch>::Key {
        filter.digest()
    }

    fn shared_key(key: &<Self::Watch as features::watch::Watch>::Key) -> WatchKey {
        WatchKey::MintQuote(*key)
    }

    async fn open_many(
        state: &crate::state::AppState,
        keys: features::watch::KeyBatch<<Self::Watch as features::watch::Watch>::Key>,
    ) -> Result<features::watch::OpenedMany<Self::Watch>, database::Error> {
        features::mint::watch_many(&state.database, &state.mint_quote_watch, keys).await
    }

    fn format_payload(
        filter: Self::Filter,
        value: <Self::Watch as features::watch::Watch>::Value,
    ) -> Option<serde_json::Value> {
        crate::rest::mint::format_quote_response(filter, &value).map(|response| {
            serde_json::to_value(response)
                .unwrap_or_else(|error| unreachable!("mint quote response serializes: {error}"))
        })
    }
}

struct MeltQuoteSubscription;

impl Subscription for MeltQuoteSubscription {
    type Watch = features::melt::MeltQuoteWatch;
    type Filter = features::melt::MeltQuoteId;

    const INVALID_FILTER_MESSAGE: &'static str = "invalid melt quote id";
    const NOT_FOUND: NotFoundPolicy = NotFoundPolicy::InvalidParams("melt quote not found");
    const SUBSCRIBE_FAILED_LOG: &'static str = "websocket melt quote subscribe failed";

    fn parse_filter(raw: &str) -> Option<Self::Filter> {
        raw.parse::<features::melt::MeltQuoteId>().ok()
    }

    fn watch_key(filter: Self::Filter) -> <Self::Watch as features::watch::Watch>::Key {
        filter.digest()
    }

    fn shared_key(key: &<Self::Watch as features::watch::Watch>::Key) -> WatchKey {
        WatchKey::MeltQuote(*key)
    }

    async fn open_many(
        state: &crate::state::AppState,
        keys: features::watch::KeyBatch<<Self::Watch as features::watch::Watch>::Key>,
    ) -> Result<features::watch::OpenedMany<Self::Watch>, database::Error> {
        features::melt::watch_many(&state.database, &state.melt_quote_watch, keys).await
    }

    fn format_payload(
        filter: Self::Filter,
        value: <Self::Watch as features::watch::Watch>::Value,
    ) -> Option<serde_json::Value> {
        assert_eq!(value.quote.quote_digest(), filter.digest());
        let response = crate::rest::melt::format_quote_response(filter, &value.quote, value.change);
        Some(
            serde_json::to_value(response)
                .unwrap_or_else(|error| unreachable!("melt quote response serializes: {error}")),
        )
    }
}

struct ProofStateSubscription;

impl Subscription for ProofStateSubscription {
    type Watch = features::swap::ProofStateWatch;
    type Filter = cashu::Point;

    const OFFLOAD_FILTER_PARSING: bool = true;
    const INVALID_FILTER_MESSAGE: &'static str = "invalid proof Y point";
    const NOT_FOUND: NotFoundPolicy = NotFoundPolicy::Impossible;
    const SUBSCRIBE_FAILED_LOG: &'static str = "websocket proof state subscribe failed";

    fn parse_filter(raw: &str) -> Option<Self::Filter> {
        cashu::Point::from_hex(raw).ok()
    }

    fn watch_key(filter: Self::Filter) -> <Self::Watch as features::watch::Watch>::Key {
        filter
    }

    fn shared_key(key: &<Self::Watch as features::watch::Watch>::Key) -> WatchKey {
        WatchKey::ProofState(*key)
    }

    async fn open_many(
        state: &crate::state::AppState,
        keys: features::watch::KeyBatch<<Self::Watch as features::watch::Watch>::Key>,
    ) -> Result<features::watch::OpenedMany<Self::Watch>, database::Error> {
        features::swap::watch_proof_states(&state.database, &state.proof_state_watch, keys).await
    }

    fn format_payload(
        filter: Self::Filter,
        value: <Self::Watch as features::watch::Watch>::Value,
    ) -> Option<serde_json::Value> {
        assert_eq!(value.hashed_secret, filter);
        Some(proof_state_json(&value))
    }
}

type ParsedFilters<S> = SubscribeFilters<(
    <S as Subscription>::Filter,
    <<S as Subscription>::Watch as features::watch::Watch>::Key,
    WatchKey,
)>;

fn parse_and_dedup_filters<S: Subscription>(filters: SubscribeFilters) -> Option<ParsedFilters<S>> {
    let filter_count = filters.len();
    let parsed_filters = if S::OFFLOAD_FILTER_PARSING {
        features::swap::try_map_batch(filters.into_vec(), |raw| S::parse_filter(&raw).ok_or(()))
            .ok()?
    } else {
        filters
            .into_vec()
            .into_iter()
            .map(|raw| S::parse_filter(&raw).ok_or(()))
            .collect::<Result<Vec<_>, ()>>()
            .ok()?
    };
    let mut parsed = Vec::with_capacity(filter_count);
    let mut seen = std::collections::HashSet::with_capacity(filter_count);
    for filter in parsed_filters {
        let key = S::watch_key(filter);
        let shared = S::shared_key(&key);
        if seen.insert(shared) {
            parsed.push((filter, key, shared));
        }
    }
    assert_eq!(parsed.len(), seen.len());
    assert!(parsed.len() <= filter_count);
    Some(ParsedFilters::<S>::try_from_vec(parsed).unwrap_or_else(|_| {
        unreachable!("deduplication preserves a non-empty subset of the input filters")
    }))
}

async fn subscribe<S: Subscription + 'static>(
    id: RequestId,
    subscription_id: String,
    filters: SubscribeFilters,
    state: &crate::state::AppState,
    subscriptions: &mut ActiveSubscriptions,
    notify_sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
) -> TextMessageOutcome {
    assert_ne!(subscription_id, "");
    assert!(subscription_id.len() <= SUBSCRIPTION_ID_BYTES_MAX);
    assert!(!subscriptions.entries.contains_key(&subscription_id));
    assert!(subscriptions.entries.len() < SUBSCRIPTIONS_PER_CONNECTION_MAX);

    let parsed = if S::OFFLOAD_FILTER_PARSING {
        let Ok(parsed) =
            crate::rest::cashu::off_the_workers(move || parse_and_dedup_filters::<S>(filters))
                .await
        else {
            return TextMessageOutcome::keep(serialize_error(
                Some(id),
                JSONRPC_INTERNAL_ERROR,
                "internal error",
            ));
        };
        parsed
    } else {
        parse_and_dedup_filters::<S>(filters)
    };
    let Some(parsed) = parsed else {
        return TextMessageOutcome::keep(serialize_error(
            Some(id),
            JSONRPC_INVALID_PARAMS,
            S::INVALID_FILTER_MESSAGE,
        ));
    };
    let parsed = parsed.into_vec();

    let mut to_open_filters = Vec::new();
    let mut to_open_keys = Vec::new();
    for (filter, key, shared) in &parsed {
        if !subscriptions.contains_watcher(*shared) {
            to_open_filters.push((*filter, *shared));
            to_open_keys.push(key.clone());
        }
    }
    if subscriptions.exceeds_watcher_limit(to_open_keys.len()) {
        return TextMessageOutcome::keep(serialize_error(
            Some(id),
            JSONRPC_WATCHER_LIMIT_EXCEEDED,
            "active watcher limit exceeded",
        ));
    }

    let mut newly_opened = std::collections::HashMap::with_capacity(to_open_keys.len());
    if !to_open_keys.is_empty() {
        let open_count = to_open_keys.len();
        let keys = features::watch::KeyBatch::try_from_vec(to_open_keys).unwrap_or_else(|_| {
            unreachable!("new keys are non-empty, unique, and within READ_KEYS_MAX")
        });
        let opened = database::within(database::Budget::of(1), S::open_many(state, keys)).await;
        let watchers = match opened {
            Ok(features::watch::OpenedMany::Watching(watchers)) => {
                assert_eq!(watchers.len(), open_count);
                watchers
            },
            Ok(features::watch::OpenedMany::NotFound) => match S::NOT_FOUND {
                NotFoundPolicy::InvalidParams(message) => {
                    return TextMessageOutcome::keep(serialize_error(
                        Some(id),
                        JSONRPC_INVALID_PARAMS,
                        message,
                    ));
                },
                NotFoundPolicy::Impossible => {
                    unreachable!(
                        "subscription watch without NotFound returned OpenedMany::NotFound"
                    )
                },
            },
            Ok(features::watch::OpenedMany::Refused(_)) => {
                return TextMessageOutcome::keep(serialize_error(
                    Some(id),
                    JSONRPC_WATCH_CAPACITY_UNAVAILABLE,
                    "watch capacity unavailable",
                ));
            },
            Err(error) => {
                tracing::warn!(%error, "{}", S::SUBSCRIBE_FAILED_LOG);
                return TextMessageOutcome::keep(serialize_error(
                    Some(id),
                    JSONRPC_INTERNAL_ERROR,
                    "internal error",
                ));
            },
        };
        for ((filter, shared), (first, watcher)) in to_open_filters.into_iter().zip(watchers) {
            assert!(
                newly_opened.insert(shared, (filter, first, watcher)).is_none(),
                "new keys are unique"
            );
        }
    }

    let parsed_count = parsed.len();
    let mut replies = Vec::with_capacity(1 + parsed_count);
    replies.push(serialize_ok(id, subscription_id.clone()));
    let mut active_keys = Vec::with_capacity(parsed_count);
    for (_, _, shared) in parsed {
        if let Some((filter, first, mut watcher)) = newly_opened.remove(&shared) {
            let is_terminal = watcher.is_last();
            let payload = S::format_payload(filter, first);
            assert!(!is_terminal || payload.is_some());
            if let Some(payload) = &payload {
                replies.push(serialize_notification(&subscription_id, payload.clone()));
            }
            if is_terminal {
                continue;
            }
            let generation = subscriptions.allocate_generation();
            let sender = notify_sender.clone();
            let handle = tokio::spawn(async move {
                loop {
                    match watcher.next_without_idle().await {
                        Ok(updated) => {
                            let is_last = watcher.is_last();
                            let payload = S::format_payload(filter, updated);
                            assert!(!is_last || payload.is_some());
                            if let Some(payload) = payload {
                                let event = WatcherEvent::Updated {
                                    key: shared,
                                    generation,
                                    payload,
                                    is_last,
                                };
                                if sender.send(event).await.is_err() || is_last {
                                    break;
                                }
                            }
                        },
                        Err(end) => {
                            send_watcher_end(&sender, shared, generation, end).await;
                            break;
                        },
                    }
                }
            });
            subscriptions.insert_watcher(
                shared,
                generation,
                handle.abort_handle(),
                subscription_id.clone(),
                payload,
            );
            active_keys.push(shared);
        } else {
            if let Some(payload) = subscriptions.latest_payload(shared) {
                replies.push(serialize_notification(&subscription_id, payload));
            }
            subscriptions.attach_existing(shared, &subscription_id);
            active_keys.push(shared);
        }
    }
    assert!(newly_opened.is_empty());
    assert!(active_keys.len() <= parsed_count);
    assert_ne!(replies.len(), 0);
    assert!(replies.len() <= 1 + parsed_count);
    if active_keys.is_empty() {
        subscriptions.record_completed(subscription_id);
    } else {
        subscriptions.insert_subscription(subscription_id, active_keys);
    }
    TextMessageOutcome::refresh(replies)
}

#[cfg(test)]
async fn handle_text_message(
    raw: &str,
    now: tokio::time::Instant,
    state: &crate::state::AppState,
    subscriptions: &mut ActiveSubscriptions,
    throttle: &mut SubscriptionThrottle,
    notify_sender: &tokio::sync::mpsc::Sender<WatcherEvent>,
) -> Vec<String> {
    process_text_message(raw, now, state, subscriptions, throttle, notify_sender).await.replies
}

#[cfg(test)]
mod tests {
    fn test_watch_key(seed: u8) -> super::WatchKey {
        let hex = format!("{seed:02x}").repeat(32);
        super::WatchKey::MintQuote(
            database::queries::mint_quotes::QuoteDigest::from_hex(&hex).unwrap(),
        )
    }

    fn insert_dummy_watchers(
        subscriptions: &mut super::ActiveSubscriptions,
        subscription_id: &str,
        seeds: &[u8],
    ) -> Vec<(super::WatchKey, u64, tokio::task::JoinHandle<()>)> {
        let mut out = Vec::with_capacity(seeds.len());
        let mut keys = Vec::with_capacity(seeds.len());
        for &seed in seeds {
            let key = test_watch_key(seed);
            let task = tokio::spawn(std::future::pending::<()>());
            let generation = subscriptions.allocate_generation();
            subscriptions.insert_watcher(
                key,
                generation,
                task.abort_handle(),
                subscription_id.to_owned(),
                None,
            );
            keys.push(key);
            out.push((key, generation, task));
        }
        subscriptions.insert_subscription(subscription_id.to_owned(), keys);
        out
    }

    fn test_app_state() -> crate::state::AppState {
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::testing::pool(
            "postgres://serialmint@127.0.0.1:1/serialmint",
            std::num::NonZeroU16::MIN,
            wait,
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(features::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        crate::state::AppState {
            database,
            mint_keys,
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info: std::sync::Arc::default(),
            operational_controls: features::operational_controls::ControlsCache::default(),
            mint_limits: features::mint::MintLimits::default(),
            melt_limits: features::melt::MeltLimits::default(),
            unix_seconds_now: || 0,
            mint_quote_watch: features::watch::Hub::stopped(),
            melt_quote_watch: features::watch::Hub::stopped(),
            proof_state_watch: features::watch::Hub::stopped(),
            lightning_node_info: crate::state::test_node_info(),
            trusted_proxies: std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        }
    }

    fn parse_reply(reply: &str) -> serde_json::Value {
        serde_json::from_str(reply).unwrap()
    }

    #[test]
    fn ws_constants_serializers_and_proof_state_formatting() {
        assert_eq!(super::MESSAGE_BYTES_MAX, 65_536);
        assert_eq!(super::PING_INTERVAL, std::time::Duration::from_secs(30));
        assert_eq!(super::MISSED_PONGS_MAX, 3);
        assert_eq!(super::WRITE_TIMEOUT, std::time::Duration::from_secs(10));
        assert_eq!(super::CLOSE_WRITE_TIMEOUT, std::time::Duration::from_secs(2));
        assert_eq!(super::SocketTimeouts::DEFAULT.write, super::WRITE_TIMEOUT);
        assert_eq!(super::SocketTimeouts::DEFAULT.close, super::CLOSE_WRITE_TIMEOUT);
        assert_eq!(super::SocketTimeouts::DEFAULT.ping_interval, super::PING_INTERVAL);
        assert_eq!(super::SocketTimeouts::DEFAULT.idle_max, features::watch::IDLE_MAX);
        assert_eq!(
            super::SocketTimeouts::DEFAULT.unsubscribed_idle_max,
            super::UNSUBSCRIBED_IDLE_MAX
        );
        assert_eq!(super::CONNECTIONS_MAX.get(), 128);
        assert_eq!(super::JSONRPC_PARSE_ERROR, -32700);
        assert_eq!(super::JSONRPC_INVALID_REQUEST, -32600);
        assert_eq!(super::JSONRPC_METHOD_NOT_FOUND, -32601);
        assert_eq!(super::JSONRPC_INVALID_PARAMS, -32602);
        assert_eq!(super::JSONRPC_INTERNAL_ERROR, -32603);
        assert_eq!(super::JSONRPC_RATE_LIMIT_EXCEEDED, -32001);
        assert_eq!(super::JSONRPC_SUBSCRIPTION_LIMIT_EXCEEDED, -32002);
        assert_eq!(super::JSONRPC_WATCHER_LIMIT_EXCEEDED, -32003);
        assert_eq!(super::JSONRPC_WATCH_CAPACITY_UNAVAILABLE, -32004);

        assert_eq!(
            parse_reply(&super::serialize_ok(super::RequestId::Integer(7), "sub-1".to_owned())),
            serde_json::json!({
                "jsonrpc": "2.0",
                "result": { "status": "OK", "subId": "sub-1" },
                "id": 7
            })
        );
        assert_eq!(
            parse_reply(&super::serialize_ok(
                super::RequestId::String("req-uuid-1".to_owned()),
                "sub-1".to_owned(),
            )),
            serde_json::json!({
                "jsonrpc": "2.0",
                "result": { "status": "OK", "subId": "sub-1" },
                "id": "req-uuid-1"
            })
        );
        assert_eq!(
            parse_reply(&super::serialize_error(
                Some(super::RequestId::Integer(9)),
                -32602,
                "bad params",
            )),
            serde_json::json!({
                "jsonrpc": "2.0",
                "error": { "code": -32602, "message": "bad params" },
                "id": 9
            })
        );
        assert_eq!(
            parse_reply(&super::serialize_error(
                Some(super::RequestId::String("req-err".to_owned())),
                -32602,
                "bad params",
            )),
            serde_json::json!({
                "jsonrpc": "2.0",
                "error": { "code": -32602, "message": "bad params" },
                "id": "req-err"
            })
        );
        assert_eq!(
            parse_reply(&super::serialize_error(None, -32600, "bad id")),
            serde_json::json!({
                "jsonrpc": "2.0",
                "error": { "code": -32600, "message": "bad id" },
                "id": null
            })
        );
        let draining_frame = super::CloseReason::ServerDraining.into_frame();
        assert_eq!(draining_frame.code, 1001);
        assert!(!draining_frame.reason.is_empty());
        let stopped_frame = super::CloseReason::WatchStopped.into_frame();
        assert_eq!(stopped_frame.code, 1001);
        assert!(!stopped_frame.reason.is_empty());
        let heartbeat_frame = super::CloseReason::HeartbeatTimeout.into_frame();
        assert_eq!(heartbeat_frame.code, 1001);
        assert!(!heartbeat_frame.reason.is_empty());
        let idle_frame = super::CloseReason::IdleTimeout.into_frame();
        assert_eq!(idle_frame.code, 1000);
        assert!(!idle_frame.reason.is_empty());
        assert_eq!(super::SocketTimeouts::DEFAULT.idle_for(true), features::watch::IDLE_MAX);
        assert_eq!(super::SocketTimeouts::DEFAULT.idle_for(false), super::UNSUBSCRIBED_IDLE_MAX);
        assert_eq!(
            parse_reply(&super::serialize_notification("sub-1", serde_json::json!({"k": 1}))),
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "subId": "sub-1", "payload": { "k": 1 } }
            })
        );

        let point = cashu::hash_to_curve(b"ws-proof-state-point").unwrap();
        let witness = database::queries::proofs::ProofWitness::try_from(
            "{\"signatures\":[\"aa\"]}".to_owned(),
        )
        .unwrap();
        assert_eq!(
            super::proof_state_json(&features::swap::CheckedProofState {
                hashed_secret: point,
                state: features::swap::TokenState::Unspent,
            }),
            serde_json::json!({ "Y": point.to_hex(), "state": "UNSPENT", "witness": null })
        );
        assert_eq!(
            super::proof_state_json(&features::swap::CheckedProofState {
                hashed_secret: point,
                state: features::swap::TokenState::Pending,
            }),
            serde_json::json!({ "Y": point.to_hex(), "state": "PENDING", "witness": null })
        );
        assert_eq!(
            super::proof_state_json(&features::swap::CheckedProofState {
                hashed_secret: point,
                state: features::swap::TokenState::Spent { witness: Some(witness) },
            }),
            serde_json::json!({
                "Y": point.to_hex(),
                "state": "SPENT",
                "witness": "{\"signatures\":[\"aa\"]}",
            })
        );
    }

    #[tokio::test]
    async fn active_subscriptions_track_counts_abort_on_remove_and_drop_and_bound_watchers() {
        let mut subscriptions = super::ActiveSubscriptions::new();
        assert!(!subscriptions.has_active());
        assert!(!subscriptions.remove("missing"));

        let mut alpha_watchers = insert_dummy_watchers(&mut subscriptions, "sub-a", &[1, 2]);
        let (second_key, second_gen, second_handle) = alpha_watchers.pop().unwrap();
        let (first_key, first_gen, first_handle) = alpha_watchers.pop().unwrap();
        assert!(subscriptions.has_active());
        assert_eq!(subscriptions.active_watcher_count(), 2);

        let beta_watchers = insert_dummy_watchers(&mut subscriptions, "sub-b", &[3, 4, 5]);
        assert_eq!(subscriptions.active_watcher_count(), 5);

        subscriptions.finish_watcher(first_key, first_gen + 99);
        assert_eq!(subscriptions.active_watcher_count(), 5);
        assert_eq!(subscriptions.entries["sub-a"].keys.len(), 2);

        subscriptions.finish_watcher(first_key, first_gen);
        assert_eq!(subscriptions.active_watcher_count(), 4);
        assert_eq!(subscriptions.entries["sub-a"].keys.len(), 1);
        assert!(first_handle.await.unwrap_err().is_cancelled());

        subscriptions.finish_watcher(second_key, second_gen);
        assert_eq!(subscriptions.active_watcher_count(), 3);
        assert!(!subscriptions.entries.contains_key("sub-a"));
        assert!(second_handle.await.unwrap_err().is_cancelled());

        subscriptions.finish_watcher(first_key, first_gen);
        assert_eq!(subscriptions.active_watcher_count(), 3);
        assert!(subscriptions.remove("sub-a"));
        assert!(!subscriptions.remove("sub-a"));

        subscriptions.record_completed("sub-a".to_owned());
        let mut reused = insert_dummy_watchers(&mut subscriptions, "sub-a", &[1]);
        let (reused_key, _reused_gen, task_reused) = reused.pop().unwrap();
        assert_eq!(subscriptions.active_watcher_count(), 4);
        assert!(!subscriptions.completed.iter().any(|id| id == "sub-a"));
        subscriptions.finish_watcher(reused_key, first_gen);
        assert_eq!(subscriptions.active_watcher_count(), 4);
        assert_eq!(subscriptions.entries["sub-a"].keys.len(), 1);
        assert!(subscriptions.remove("sub-a"));
        assert!(!subscriptions.remove("sub-a"));
        assert!(task_reused.await.unwrap_err().is_cancelled());
        assert_eq!(subscriptions.active_watcher_count(), 3);

        for index in 0..=super::SUBSCRIPTIONS_PER_CONNECTION_MAX {
            let seed = u8::try_from(10 + index).unwrap();
            let sub_id = format!("seq-{index}");
            let mut seq = insert_dummy_watchers(&mut subscriptions, &sub_id, &[seed]);
            let (key, generation, task) = seq.pop().unwrap();
            subscriptions.finish_watcher(key, generation);
            assert!(!subscriptions.entries.contains_key(&sub_id));
            assert!(task.await.unwrap_err().is_cancelled());
        }
        assert_eq!(subscriptions.active_watcher_count(), 3);
        assert_eq!(subscriptions.completed.len(), super::SUBSCRIPTIONS_PER_CONNECTION_MAX);
        assert!(!subscriptions.remove("seq-0"));
        assert!(subscriptions.remove("seq-1"));
        assert!(!subscriptions.remove("seq-1"));
        assert!(subscriptions.remove(&format!("seq-{}", super::SUBSCRIPTIONS_PER_CONNECTION_MAX)));

        assert!(!subscriptions.exceeds_watcher_limit(super::WATCHERS_PER_CONNECTION_MAX - 3));
        assert!(subscriptions.exceeds_watcher_limit(super::WATCHERS_PER_CONNECTION_MAX - 2));

        drop(subscriptions);
        for (_, _, task) in beta_watchers {
            assert!(task.await.unwrap_err().is_cancelled());
        }
    }

    #[tokio::test]
    async fn send_watcher_end_maps_terminal_and_shutdown_reasons() {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(4);
        let key_1 = test_watch_key(1);
        let key_2 = test_watch_key(2);
        let key_3 = test_watch_key(3);
        super::send_watcher_end(&sender, key_1, 1, features::watch::EndWithoutIdle::Last).await;
        super::send_watcher_end(&sender, key_2, 2, features::watch::EndWithoutIdle::Gone).await;
        super::send_watcher_end(&sender, key_3, 3, features::watch::EndWithoutIdle::Stopped).await;

        assert!(matches!(
            receiver.recv().await,
            Some(super::WatcherEvent::Finished { key, generation })
                if key == key_1 && generation == 1
        ));
        assert!(matches!(
            receiver.recv().await,
            Some(super::WatcherEvent::Finished { key, generation })
                if key == key_2 && generation == 2
        ));
        assert!(matches!(
            receiver.recv().await,
            Some(super::WatcherEvent::CloseSocket(super::CloseReason::WatchStopped))
        ));
    }

    #[tokio::test]
    async fn handle_text_message_validates_jsonrpc_subscribe_and_unsubscribe() {
        let state = test_app_state();
        let mut subscriptions = super::ActiveSubscriptions::new();
        let mut throttle = super::SubscriptionThrottle::new();
        let now = tokio::time::Instant::now();
        let (sender, _receiver) = tokio::sync::mpsc::channel(8);

        let reply = super::handle_text_message(
            "{not-json",
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&reply[0])["error"]["code"], super::JSONRPC_PARSE_ERROR);

        let reply = super::handle_text_message(
            "[]",
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&reply[0])["error"]["code"], super::JSONRPC_INVALID_REQUEST);

        let reply = super::handle_text_message(
            "{}",
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&reply[0])["error"]["code"], super::JSONRPC_INVALID_REQUEST);
        assert!(parse_reply(&reply[0])["id"].is_null());

        for bad_id in [
            serde_json::json!(""),
            serde_json::json!("x".repeat(super::REQUEST_ID_BYTES_MAX + 1)),
            serde_json::json!(null),
            serde_json::json!(true),
            serde_json::json!(1.5),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            let reply = super::handle_text_message(
                &serde_json::json!({ "jsonrpc": "2.0", "method": "ping", "id": bad_id })
                    .to_string(),
                now,
                &state,
                &mut subscriptions,
                &mut throttle,
                &sender,
            )
            .await;
            let parsed = parse_reply(&reply[0]);
            assert_eq!(parsed["error"]["code"], super::JSONRPC_INVALID_REQUEST);
            assert!(parsed["id"].is_null());
        }

        let max_len_id = "r".repeat(super::REQUEST_ID_BYTES_MAX);
        let reply = super::handle_text_message(
            &serde_json::json!({ "jsonrpc": "2.0", "method": "ping", "id": max_len_id })
                .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        let parsed = parse_reply(&reply[0]);
        assert_eq!(parsed["error"]["code"], super::JSONRPC_METHOD_NOT_FOUND);
        assert_eq!(parsed["id"], max_len_id);

        let reply = super::handle_text_message(
            &serde_json::json!({ "jsonrpc": "1.0", "method": "subscribe", "id": 1 }).to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&reply[0])["error"]["code"], super::JSONRPC_INVALID_REQUEST);
        assert_eq!(parse_reply(&reply[0])["error"]["message"], "jsonrpc must be 2.0");

        let reply = super::handle_text_message(
            &serde_json::json!({ "jsonrpc": "2.0", "method": "ping", "id": 2 }).to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&reply[0])["error"]["code"], super::JSONRPC_METHOD_NOT_FOUND);

        let reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": {},
                "id": 3,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&reply[0])["error"]["code"], super::JSONRPC_INVALID_PARAMS);

        let reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "unknown" },
                "id": 4,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&reply[0])["error"]["message"], "unknown subId");

        drop(insert_dummy_watchers(&mut subscriptions, "active-sub", &[1]));
        let reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "active-sub" },
                "id": 5,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&reply[0])["result"]["status"], "OK");
        assert_eq!(parse_reply(&reply[0])["result"]["subId"], "active-sub");

        let reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {},
                "id": 6,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&reply[0])["error"]["message"], "invalid subscribe params");

        let empty_sub = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "unknown", "subId": "", "filters": ["x"] },
                "id": 7,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&empty_sub[0])["error"]["message"], "invalid or duplicate subId");

        let max_len_sub = "a".repeat(super::SUBSCRIPTION_ID_BYTES_MAX);
        let at_max_sub = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "unknown", "subId": max_len_sub, "filters": ["x"] },
                "id": 8,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&at_max_sub[0])["error"]["message"],
            "unsupported subscription kind"
        );

        let over_max_sub = "a".repeat(super::SUBSCRIPTION_ID_BYTES_MAX + 1);
        let too_long_sub = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "unknown", "subId": over_max_sub, "filters": ["x"] },
                "id": 9,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&too_long_sub[0])["error"]["message"], "invalid or duplicate subId");

        drop(insert_dummy_watchers(&mut subscriptions, "dup-sub", &[2]));
        let duplicate_sub = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "unknown", "subId": "dup-sub", "filters": ["x"] },
                "id": 10,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&duplicate_sub[0])["error"]["message"],
            "invalid or duplicate subId"
        );
        assert!(subscriptions.remove("dup-sub"));

        let empty_filters = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "unknown", "subId": "f0", "filters": [] },
                "id": 11,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&empty_filters[0])["error"]["message"],
            "filters must contain 1 to 100 entries"
        );

        let hundred_filters: Vec<&str> = (0..100).map(|_| "x").collect();
        let at_max_filters = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "unknown", "subId": "f100", "filters": hundred_filters },
                "id": 12,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&at_max_filters[0])["error"]["message"],
            "unsupported subscription kind"
        );

        let over_max_filters: Vec<&str> = (0..101).map(|_| "x").collect();
        let too_many_filters = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "unknown", "subId": "f101", "filters": over_max_filters },
                "id": 13,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&too_many_filters[0])["error"]["message"],
            "filters must contain 1 to 100 entries"
        );

        for (kind, expected_message) in [
            ("bolt11_mint_quote", "invalid mint quote id"),
            ("bolt11_melt_quote", "invalid melt quote id"),
            ("proof_state", "invalid proof Y point"),
        ] {
            let reply = super::handle_text_message(
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": { "kind": kind, "subId": format!("bad-{kind}"), "filters": ["bad"] },
                    "id": 14,
                })
                .to_string(),
                now,
                &state,
                &mut subscriptions,
                &mut throttle,
                &sender,
            )
            .await;
            assert_eq!(parse_reply(&reply[0])["error"]["code"], super::JSONRPC_INVALID_PARAMS);
            assert_eq!(parse_reply(&reply[0])["error"]["message"], expected_message);
        }

        let valid_uuid = "019e6d5a-2347-7000-8afa-051ae571f334";
        let valid_point = cashu::hash_to_curve(b"ws-limit-point").unwrap().to_hex();
        let full_seeds: Vec<u8> =
            (0..u8::try_from(super::WATCHERS_PER_CONNECTION_MAX).unwrap()).collect();
        drop(insert_dummy_watchers(&mut subscriptions, "full-sub", &full_seeds));
        for (kind, filter) in [
            ("bolt11_mint_quote", valid_uuid),
            ("bolt11_melt_quote", valid_uuid),
            ("proof_state", valid_point.as_str()),
        ] {
            let reply = super::handle_text_message(
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": { "kind": kind, "subId": format!("lim-{kind}"), "filters": [filter] },
                    "id": 15,
                })
                .to_string(),
                now,
                &state,
                &mut subscriptions,
                &mut throttle,
                &sender,
            )
            .await;
            assert_eq!(
                parse_reply(&reply[0])["error"]["code"],
                super::JSONRPC_WATCHER_LIMIT_EXCEEDED
            );
            assert_eq!(parse_reply(&reply[0])["error"]["message"], "active watcher limit exceeded");
        }
        assert!(subscriptions.remove("full-sub"));

        for index in 0..super::SUBSCRIPTIONS_PER_CONNECTION_MAX {
            let seed = u8::try_from(index).unwrap();
            drop(insert_dummy_watchers(&mut subscriptions, &format!("sub-{index}"), &[seed]));
        }
        let max_subs_reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "unknown", "subId": "sub-extra", "filters": ["x"] },
                "id": 16,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&max_subs_reply[0])["error"]["code"],
            super::JSONRPC_SUBSCRIPTION_LIMIT_EXCEEDED
        );
        assert_eq!(
            parse_reply(&max_subs_reply[0])["error"]["message"],
            "active subscription limit exceeded"
        );
    }

    fn live_app_state(
        database: database::Pool,
        streams_per_hub_max: std::num::NonZeroUsize,
    ) -> (crate::state::AppState, features::watch::Watches) {
        let mut builder =
            features::watch::Builder::bounded(streams_per_hub_max, features::watch::IDLE_MAX);
        let mint_quote_watch = builder.hub::<features::mint::MintQuoteWatch>();
        let melt_quote_watch = builder.hub::<features::melt::MeltQuoteWatch>();
        let proof_state_watch = builder.hub::<features::swap::ProofStateWatch>();
        let watches = builder.build();
        let state = crate::state::AppState {
            database,
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info: std::sync::Arc::default(),
            operational_controls: features::operational_controls::ControlsCache::default(),
            mint_limits: features::mint::MintLimits::default(),
            melt_limits: features::melt::MeltLimits::default(),
            unix_seconds_now: || 1_700_000_000,
            mint_quote_watch,
            melt_quote_watch,
            proof_state_watch,
            lightning_node_info: crate::state::test_node_info(),
            trusted_proxies: std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        };
        (state, watches)
    }

    async fn wait_for_permits<W: features::watch::Watch>(
        hub: &features::watch::Hub<W>,
        count: std::num::NonZeroUsize,
    ) {
        for _ in 0..50 {
            if hub.reserve_many_subscriber(count).is_ok() {
                return;
            }
            tokio::task::yield_now().await;
        }
        assert!(hub.reserve_many_subscriber(count).is_ok(), "hub did not release {count} permits");
    }

    #[tokio::test]
    async fn batch_subscribe_orders_notifications_releases_permits_and_rejects_atomically() {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(4).unwrap(),
            wait,
        )
        .unwrap();
        let hundred = std::num::NonZeroUsize::new(100).unwrap();
        let (state, _watches) = live_app_state(database.clone(), hundred);

        let (mint_quote_ids, melt_quote_ids, issued_mint_quote_id) = database
            .write(async |connection| {
                let mut mint_quote_ids = Vec::with_capacity(100);
                let mut melt_quote_ids = Vec::with_capacity(100);
                let mut issued_mint_quote_id = None;
                let amount = database::types::PositiveBigint::try_from(16_i64).unwrap();
                let fee_reserve = database::types::NonNegativeBigint::try_from(1_i64).unwrap();
                let expires_in = std::time::Duration::from_hours(1);
                let expires_at = connection.now().get() + time::Duration::hours(1);
                for index in 0..100_u8 {
                    let bech32 = b"qpzry9x8gf2tvdw0";
                    let tag = format!(
                        "{}{}",
                        char::from(bech32[usize::from(index >> 4)]),
                        char::from(bech32[usize::from(index & 0x0f)])
                    );
                    let mint_uuid = database::types::Uuidv7::new(connection.now());
                    let mint_id = features::mint::QuoteId::parse(&mint_uuid.to_string()).unwrap();
                    let awaiting = database::queries::mint_quotes::create(
                        connection,
                        mint_id.digest(),
                        database::queries::keysets::MintUnit::Sat,
                        amount,
                        None,
                        None,
                        expires_in,
                    )
                    .await?;
                    let invoice = database::queries::mint_quotes::Bolt11Invoice::new(format!(
                        "lnbc160n1p0qqqqqq{tag}"
                    ))
                    .unwrap();
                    let payment_hash =
                        database::queries::mint_quotes::PaymentHash::new([index; 32]);
                    let unpaid = database::queries::mint_quotes::record_invoice(
                        connection,
                        &awaiting,
                        &invoice,
                        payment_hash,
                    )
                    .await?;
                    if index == 0 {
                        let batch =
                            database::queries::NonEmptyBatch::try_from_vec(vec![(&unpaid, amount)])
                                .unwrap();
                        let paid = database::queries::mint_quotes::mark_paid(connection, &batch)
                            .await?
                            .pop()
                            .unwrap();
                        database::queries::mint_quotes::record_issuance(connection, &paid, amount)
                            .await?;
                        issued_mint_quote_id = Some(mint_id);
                    }
                    mint_quote_ids.push(mint_id);

                    let melt_uuid = database::types::Uuidv7::new(connection.now());
                    let melt_id: features::melt::MeltQuoteId =
                        melt_uuid.to_string().parse().unwrap();
                    let melt_invoice = database::queries::mint_quotes::Bolt11Invoice::new(format!(
                        "lnbc160n1p0pppppp{tag}"
                    ))
                    .unwrap();
                    let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(melt_invoice) =
                        melt_invoice.into_kind()
                    else {
                        panic!("expected fixed bolt11 invoice");
                    };
                    let melt_hash = database::queries::mint_quotes::PaymentHash::new(
                        [index.wrapping_add(128); 32],
                    );
                    database::queries::melt_quotes::create(
                        connection,
                        melt_id.digest(),
                        database::queries::keysets::MintUnit::Sat,
                        amount,
                        fee_reserve,
                        &database::queries::melt_quotes::MeltRequest::Fixed(melt_invoice),
                        melt_hash,
                        expires_at,
                        expires_at,
                    )
                    .await?;
                    melt_quote_ids.push(melt_id);
                }
                Ok((mint_quote_ids, melt_quote_ids, issued_mint_quote_id))
            })
            .await
            .unwrap();

        let proof_points: Vec<cashu::Point> = (0..100_u32)
            .map(|index| {
                cashu::hash_to_curve(format!("ws-batch-proof-{index}").as_bytes()).unwrap()
            })
            .collect();

        let mint_digests = features::watch::KeyBatch::try_from_vec(
            mint_quote_ids.iter().copied().map(features::mint::QuoteId::digest).collect(),
        )
        .unwrap();
        let opened_mints = database::within(
            database::Budget::of(1),
            features::mint::watch_many(&state.database, &state.mint_quote_watch, mint_digests),
        )
        .await
        .unwrap();
        assert!(matches!(
            opened_mints,
            features::watch::OpenedMany::Watching(watchers) if watchers.len() == 100
        ));

        let melt_digests = features::watch::KeyBatch::try_from_vec(
            melt_quote_ids.iter().copied().map(features::melt::MeltQuoteId::digest).collect(),
        )
        .unwrap();
        let opened_melts = database::within(
            database::Budget::of(1),
            features::melt::watch_many(&state.database, &state.melt_quote_watch, melt_digests),
        )
        .await
        .unwrap();
        assert!(matches!(
            opened_melts,
            features::watch::OpenedMany::Watching(watchers) if watchers.len() == 100
        ));

        let proof_batch = features::watch::KeyBatch::try_from_vec(proof_points.clone()).unwrap();
        let opened_proofs = database::within(
            database::Budget::of(1),
            features::swap::watch_proof_states(
                &state.database,
                &state.proof_state_watch,
                proof_batch,
            ),
        )
        .await
        .unwrap();
        assert!(matches!(
            opened_proofs,
            features::watch::OpenedMany::Watching(watchers) if watchers.len() == 100
        ));

        let mut subscriptions = super::ActiveSubscriptions::new();
        let mut throttle = super::SubscriptionThrottle::new();
        let now = tokio::time::Instant::now();
        let (sender, _receiver) = tokio::sync::mpsc::channel(256);

        let missing_mint = "019e6d5a-2347-7000-8afa-051ae571f334".to_owned();
        let missing_mint_reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "mint-missing",
                    "filters": [
                        mint_quote_ids[1].to_hyphenated_string(),
                        missing_mint,
                        mint_quote_ids[2].to_hyphenated_string(),
                    ],
                },
                "id": 100,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&missing_mint_reply[0])["error"]["code"],
            super::JSONRPC_INVALID_PARAMS
        );
        assert_eq!(parse_reply(&missing_mint_reply[0])["error"]["message"], "mint quote not found");
        assert!(subscriptions.entries.is_empty());
        wait_for_permits(&state.mint_quote_watch, hundred).await;

        let held_one = state.mint_quote_watch.reserve().unwrap();
        let mint_filters_reversed: Vec<String> = mint_quote_ids
            .iter()
            .rev()
            .copied()
            .map(features::mint::QuoteId::to_hyphenated_string)
            .collect();
        let full_reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "mint-full",
                    "filters": mint_filters_reversed,
                },
                "id": 101,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&full_reply[0])["error"]["code"],
            super::JSONRPC_WATCH_CAPACITY_UNAVAILABLE
        );
        assert_eq!(parse_reply(&full_reply[0])["error"]["message"], "watch capacity unavailable");
        assert!(subscriptions.entries.is_empty());
        drop(held_one);
        wait_for_permits(&state.mint_quote_watch, hundred).await;

        let mint_replies = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "mint-100",
                    "filters": mint_filters_reversed,
                },
                "id": 102,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(mint_replies.len(), 101);
        assert_eq!(parse_reply(&mint_replies[0])["result"]["status"], "OK");
        for (expected_id, reply) in mint_quote_ids.iter().rev().zip(&mint_replies[1..]) {
            let parsed = parse_reply(reply);
            assert_eq!(parsed["params"]["subId"], "mint-100");
            assert_eq!(parsed["params"]["payload"]["quote"], expected_id.to_hyphenated_string());
            let expected_state =
                if Some(*expected_id) == issued_mint_quote_id { "ISSUED" } else { "UNPAID" };
            assert_eq!(parsed["params"]["payload"]["state"], expected_state);
        }
        assert_eq!(subscriptions.active_watcher_count(), 99);
        assert!(state.mint_quote_watch.reserve().is_ok());

        let unsub_mint = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "mint-100" },
                "id": 103,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&unsub_mint[0])["result"]["status"], "OK");
        assert_eq!(subscriptions.active_watcher_count(), 0);
        wait_for_permits(&state.mint_quote_watch, hundred).await;

        let terminal_only_replies = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "mint-terminal-only",
                    "filters": [issued_mint_quote_id.unwrap().to_hyphenated_string()],
                },
                "id": 1030,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(terminal_only_replies.len(), 2);
        assert_eq!(parse_reply(&terminal_only_replies[0])["result"]["status"], "OK");
        assert_eq!(parse_reply(&terminal_only_replies[1])["params"]["payload"]["state"], "ISSUED");
        assert_eq!(subscriptions.active_watcher_count(), 0);
        assert!(subscriptions.entries.is_empty());

        let unsub_terminal_only = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "mint-terminal-only" },
                "id": 1031,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&unsub_terminal_only[0])["result"]["status"], "OK");
        assert_eq!(parse_reply(&unsub_terminal_only[0])["result"]["subId"], "mint-terminal-only");

        let unsub_terminal_again = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "mint-terminal-only" },
                "id": 1032,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&unsub_terminal_again[0])["error"]["code"],
            super::JSONRPC_INVALID_PARAMS
        );
        assert_eq!(parse_reply(&unsub_terminal_again[0])["error"]["message"], "unknown subId");

        let missing_melt = "019e6d5a-2347-7000-8afa-051ae571f335".to_owned();
        let missing_melt_reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_melt_quote",
                    "subId": "melt-missing",
                    "filters": [melt_quote_ids[0].to_string(), missing_melt],
                },
                "id": 104,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&missing_melt_reply[0])["error"]["code"],
            super::JSONRPC_INVALID_PARAMS
        );
        assert_eq!(parse_reply(&missing_melt_reply[0])["error"]["message"], "melt quote not found");
        wait_for_permits(&state.melt_quote_watch, hundred).await;

        let melt_filters_reversed: Vec<String> =
            melt_quote_ids.iter().rev().map(ToString::to_string).collect();
        let melt_replies = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_melt_quote",
                    "subId": "melt-100",
                    "filters": melt_filters_reversed,
                },
                "id": 105,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(melt_replies.len(), 101);
        assert_eq!(parse_reply(&melt_replies[0])["result"]["status"], "OK");
        for (expected_id, reply) in melt_quote_ids.iter().rev().zip(&melt_replies[1..]) {
            let parsed = parse_reply(reply);
            assert_eq!(parsed["params"]["subId"], "melt-100");
            assert_eq!(parsed["params"]["payload"]["quote"], expected_id.to_string());
            assert_eq!(parsed["params"]["payload"]["state"], "UNPAID");
        }
        assert_eq!(subscriptions.active_watcher_count(), 100);
        assert!(subscriptions.remove("melt-100"));
        wait_for_permits(&state.melt_quote_watch, hundred).await;

        let proof_filters_reversed: Vec<String> =
            proof_points.iter().rev().map(cashu::Point::to_hex).collect();
        let proof_replies = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "proof_state",
                    "subId": "proof-100",
                    "filters": proof_filters_reversed,
                },
                "id": 106,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(proof_replies.len(), 101);
        assert_eq!(parse_reply(&proof_replies[0])["result"]["status"], "OK");
        for (expected_point, reply) in proof_points.iter().rev().zip(&proof_replies[1..]) {
            let parsed = parse_reply(reply);
            assert_eq!(parsed["params"]["subId"], "proof-100");
            assert_eq!(parsed["params"]["payload"]["Y"], expected_point.to_hex());
            assert_eq!(parsed["params"]["payload"]["state"], "UNSPENT");
        }
        assert_eq!(subscriptions.active_watcher_count(), 100);
        assert!(subscriptions.remove("proof-100"));
        wait_for_permits(&state.proof_state_watch, hundred).await;
    }

    #[test]
    fn subscription_throttle_bounds_burst_and_refills_over_time() {
        let start = tokio::time::Instant::now();
        let half = super::SUBSCRIPTION_CHURN_REFILL_INTERVAL / 2;
        let mut throttle = super::SubscriptionThrottle::new();

        let initial_burst_at = start + half;
        for _ in 0..super::SUBSCRIPTION_CHURN_BURST_MAX {
            assert!(throttle.try_take(initial_burst_at));
        }
        assert!(!throttle.try_take(initial_burst_at));
        assert!(!throttle.try_take(initial_burst_at + half));

        let one_step = initial_burst_at + super::SUBSCRIPTION_CHURN_REFILL_INTERVAL;
        assert!(throttle.try_take(one_step));
        assert!(!throttle.try_take(one_step));

        let one_and_half = one_step + super::SUBSCRIPTION_CHURN_REFILL_INTERVAL + half;
        assert!(throttle.try_take(one_and_half));
        assert!(!throttle.try_take(one_and_half));

        let two_steps = one_step + super::SUBSCRIPTION_CHURN_REFILL_INTERVAL * 2;
        assert!(throttle.try_take(two_steps));
        assert!(!throttle.try_take(two_steps));

        let exact_full = two_steps
            + super::SUBSCRIPTION_CHURN_REFILL_INTERVAL * super::SUBSCRIPTION_CHURN_BURST_MAX
            + half;
        for _ in 0..super::SUBSCRIPTION_CHURN_BURST_MAX {
            assert!(throttle.try_take(exact_full));
        }
        assert!(!throttle.try_take(exact_full));
        assert!(!throttle.try_take(exact_full + half));

        let long_after = exact_full
            + super::SUBSCRIPTION_CHURN_REFILL_INTERVAL * (super::SUBSCRIPTION_CHURN_BURST_MAX + 5)
            + half;
        for _ in 0..super::SUBSCRIPTION_CHURN_BURST_MAX {
            assert!(throttle.try_take(long_after));
        }
        assert!(!throttle.try_take(long_after));
        assert!(!throttle.try_take(long_after + half));

        let mut partial_to_full = super::SubscriptionThrottle::new();
        assert!(partial_to_full.try_take(start));
        let refilled_from_partial = start + super::SUBSCRIPTION_CHURN_REFILL_INTERVAL + half;
        for _ in 0..super::SUBSCRIPTION_CHURN_BURST_MAX {
            assert!(partial_to_full.try_take(refilled_from_partial));
        }
        assert!(!partial_to_full.try_take(refilled_from_partial));
        assert!(!partial_to_full.try_take(refilled_from_partial + half));
    }

    #[tokio::test]
    async fn handle_text_message_throttles_subscribe_churn_without_blocking_unsubscribe() {
        let state = test_app_state();
        let mut subscriptions = super::ActiveSubscriptions::new();
        let mut throttle = super::SubscriptionThrottle::new();
        let now = tokio::time::Instant::now();
        let (sender, _receiver) = tokio::sync::mpsc::channel(8);

        for index in 0..super::SUBSCRIPTION_CHURN_BURST_MAX {
            let reply = super::handle_text_message(
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": {
                        "kind": "unknown",
                        "subId": format!("churn-{index}"),
                        "filters": ["x"],
                    },
                    "id": i64::from(index),
                })
                .to_string(),
                now,
                &state,
                &mut subscriptions,
                &mut throttle,
                &sender,
            )
            .await;
            assert_eq!(parse_reply(&reply[0])["error"]["message"], "unsupported subscription kind");
        }

        let throttled_sub = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "unknown", "subId": "churn-over", "filters": ["x"] },
                "id": 100,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&throttled_sub[0])["error"]["code"],
            super::JSONRPC_RATE_LIMIT_EXCEEDED
        );
        assert_eq!(parse_reply(&throttled_sub[0])["error"]["message"], "rate limit exceeded");

        drop(insert_dummy_watchers(&mut subscriptions, "active-while-throttled", &[1]));
        let unthrottled_active_unsub = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "active-while-throttled" },
                "id": 101,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&unthrottled_active_unsub[0])["result"]["status"], "OK");
        assert_eq!(
            parse_reply(&unthrottled_active_unsub[0])["result"]["subId"],
            "active-while-throttled"
        );

        subscriptions.record_completed("completed-while-throttled".to_owned());
        let unthrottled_completed_unsub = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "completed-while-throttled" },
                "id": 1011,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&unthrottled_completed_unsub[0])["result"]["status"], "OK");
        assert_eq!(
            parse_reply(&unthrottled_completed_unsub[0])["result"]["subId"],
            "completed-while-throttled"
        );

        let missing_unsub_while_throttled = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "missing" },
                "id": 1012,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&missing_unsub_while_throttled[0])["error"]["code"],
            super::JSONRPC_INVALID_PARAMS
        );
        assert_eq!(
            parse_reply(&missing_unsub_while_throttled[0])["error"]["message"],
            "unknown subId"
        );

        let unknown_while_throttled = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "ping",
                "id": 102,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&unknown_while_throttled[0])["error"]["code"],
            super::JSONRPC_METHOD_NOT_FOUND
        );
    }

    #[tokio::test]
    async fn subscribe_deduplicates_before_watcher_limit_and_reports_refused_watch() {
        let state = test_app_state();
        let mut subscriptions = super::ActiveSubscriptions::new();
        let mut throttle = super::SubscriptionThrottle::new();
        let now = tokio::time::Instant::now();
        let (sender, _receiver) = tokio::sync::mpsc::channel(8);

        let uuid_a = "019e6d5a-2347-7000-8afa-051ae571f334";
        let uuid_b = "019e6d5a-2347-7000-8afa-051ae571f335";
        let point_a = cashu::hash_to_curve(b"ws-dedup-point-a").unwrap().to_hex();
        let point_b = cashu::hash_to_curve(b"ws-dedup-point-b").unwrap().to_hex();

        let almost_full: Vec<u8> =
            (0..u8::try_from(super::WATCHERS_PER_CONNECTION_MAX - 1).unwrap()).collect();
        drop(insert_dummy_watchers(&mut subscriptions, "almost-full", &almost_full));
        for (kind, first, second) in [
            ("bolt11_mint_quote", uuid_a, uuid_b),
            ("bolt11_melt_quote", uuid_a, uuid_b),
            ("proof_state", point_a.as_str(), point_b.as_str()),
        ] {
            let two_distinct = super::handle_text_message(
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": {
                        "kind": kind,
                        "subId": format!("distinct-{kind}"),
                        "filters": [first, second],
                    },
                    "id": 1,
                })
                .to_string(),
                now,
                &state,
                &mut subscriptions,
                &mut throttle,
                &sender,
            )
            .await;
            assert_eq!(
                parse_reply(&two_distinct[0])["error"]["code"],
                super::JSONRPC_WATCHER_LIMIT_EXCEEDED
            );
            assert_eq!(
                parse_reply(&two_distinct[0])["error"]["message"],
                "active watcher limit exceeded"
            );

            let two_identical = super::handle_text_message(
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": {
                        "kind": kind,
                        "subId": format!("dedup-{kind}"),
                        "filters": [first, first],
                    },
                    "id": 2,
                })
                .to_string(),
                now,
                &state,
                &mut subscriptions,
                &mut throttle,
                &sender,
            )
            .await;
            assert_eq!(
                parse_reply(&two_identical[0])["error"]["code"],
                super::JSONRPC_WATCH_CAPACITY_UNAVAILABLE
            );
            assert_eq!(
                parse_reply(&two_identical[0])["error"]["message"],
                "watch capacity unavailable"
            );
        }
        assert!(subscriptions.remove("almost-full"));
        assert!(subscriptions.entries.is_empty());
    }

    #[tokio::test]
    async fn subscribe_proof_states_batches_hundred_filters_and_missing_quote_releases_permits() {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let pool = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(4).unwrap(),
            wait,
        )
        .unwrap();
        let capacity = std::num::NonZeroUsize::new(100).unwrap();
        let mut builder = features::watch::Builder::bounded(capacity, features::watch::IDLE_MAX);
        let mint_quote_watch = builder.hub::<features::mint::MintQuoteWatch>();
        let melt_quote_watch = builder.hub::<features::melt::MeltQuoteWatch>();
        let proof_state_watch = builder.hub::<features::swap::ProofStateWatch>();
        let watches = builder.build();

        let state = crate::state::AppState {
            database: pool,
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info: std::sync::Arc::default(),
            operational_controls: features::operational_controls::ControlsCache::default(),
            mint_limits: features::mint::MintLimits::default(),
            melt_limits: features::melt::MeltLimits::default(),
            unix_seconds_now: || 0,
            mint_quote_watch: mint_quote_watch.clone(),
            melt_quote_watch,
            proof_state_watch: proof_state_watch.clone(),
            lightning_node_info: crate::state::test_node_info(),
            trusted_proxies: std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        };

        let mut subscriptions = super::ActiveSubscriptions::new();
        let mut throttle = super::SubscriptionThrottle::new();
        let now = tokio::time::Instant::now();
        let (sender, _receiver) = tokio::sync::mpsc::channel(8);

        let filters: Vec<String> = (0_u32..100)
            .map(|index| {
                let secret = format!("ws-batch-proof-{index}");
                cashu::hash_to_curve(secret.as_bytes()).unwrap().to_hex()
            })
            .collect();
        let replies = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "proof_state",
                    "subId": "batch-100",
                    "filters": filters,
                },
                "id": 1,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(replies.len(), 101);
        assert_eq!(parse_reply(&replies[0])["result"]["status"], "OK");
        assert_eq!(parse_reply(&replies[0])["result"]["subId"], "batch-100");
        for reply in &replies[1..] {
            let parsed = parse_reply(reply);
            assert_eq!(parsed["params"]["subId"], "batch-100");
            assert_eq!(parsed["params"]["payload"]["state"], "UNSPENT");
        }
        let one = std::num::NonZeroUsize::new(1).unwrap();
        assert!(matches!(
            proof_state_watch.reserve_many_subscriber(one),
            Err(features::watch::Refused::Full)
        ));

        assert!(subscriptions.remove("batch-100"));

        let missing_quote_reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "bolt11_mint_quote",
                    "subId": "missing-mint",
                    "filters": [
                        "019e6d5a-2347-7000-8afa-051ae571f334",
                        "019e6d5a-2347-7000-8afa-051ae571f335",
                    ],
                },
                "id": 2,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&missing_quote_reply[0])["error"]["code"],
            super::JSONRPC_INVALID_PARAMS
        );
        assert_eq!(
            parse_reply(&missing_quote_reply[0])["error"]["message"],
            "mint quote not found"
        );
        drop(mint_quote_watch.reserve_many_subscriber(capacity).unwrap());
        drop(watches);
    }

    #[tokio::test]
    async fn subscriptions_format_mint_melt_and_proof_payloads() {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let pool = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(2).unwrap(),
            wait,
        )
        .unwrap();

        let mint_quote_id =
            features::mint::QuoteId::parse("019e6d5a-2347-7000-8afa-051ae571f334").unwrap();
        let melt_quote_id =
            "019e6d5a-2347-7000-8afa-051ae571f335".parse::<features::melt::MeltQuoteId>().unwrap();
        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc160n1qqqqqq".to_owned())
                .unwrap();
        let database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(fixed_invoice) =
            invoice.clone().into_kind()
        else {
            unreachable!("lnbc160n1qqqqqq has a fixed amount");
        };
        let melt_request = database::queries::melt_quotes::MeltRequest::Fixed(fixed_invoice);
        let mint_payment_hash = database::queries::mint_quotes::PaymentHash::new([0x11; 32]);
        let melt_payment_hash = database::queries::mint_quotes::PaymentHash::new([0x22; 32]);
        let amount = database::types::PositiveBigint::try_from(16).unwrap();
        let fee_reserve = database::types::NonNegativeBigint::try_from(1).unwrap();

        let (awaiting, unpaid, melt_quote) = pool
            .write(async |connection| {
                let awaiting = database::queries::mint_quotes::create(
                    connection,
                    mint_quote_id.digest(),
                    database::queries::keysets::MintUnit::Sat,
                    amount,
                    None,
                    None,
                    std::time::Duration::from_mins(10),
                )
                .await?;
                let unpaid = database::queries::mint_quotes::record_invoice(
                    connection,
                    &awaiting,
                    &invoice,
                    mint_payment_hash,
                )
                .await?;
                let expires_at = connection.now().get() + std::time::Duration::from_mins(10);
                let melt_quote = database::queries::melt_quotes::create(
                    connection,
                    melt_quote_id.digest(),
                    database::queries::keysets::MintUnit::Sat,
                    amount,
                    fee_reserve,
                    &melt_request,
                    melt_payment_hash,
                    expires_at,
                    expires_at,
                )
                .await?;
                Ok((awaiting, unpaid, melt_quote))
            })
            .await
            .unwrap();

        assert!(
            <super::MintQuoteSubscription as super::Subscription>::format_payload(
                mint_quote_id,
                database::queries::mint_quotes::MintQuote::AwaitingInvoice(awaiting),
            )
            .is_none()
        );
        let mint_payload = <super::MintQuoteSubscription as super::Subscription>::format_payload(
            mint_quote_id,
            database::queries::mint_quotes::MintQuote::Unpaid(unpaid),
        )
        .unwrap();
        assert_eq!(mint_payload["quote"], mint_quote_id.to_hyphenated_string());
        assert_eq!(mint_payload["request"], "lnbc160n1qqqqqq");
        assert_eq!(mint_payload["state"], "UNPAID");

        let melt_payload = <super::MeltQuoteSubscription as super::Subscription>::format_payload(
            melt_quote_id,
            features::melt::MeltQuoteSnapshot { quote: melt_quote, change: Vec::new() },
        )
        .unwrap();
        assert_eq!(melt_payload["quote"], melt_quote_id.to_string());
        assert_eq!(melt_payload["request"], "lnbc160n1qqqqqq");
        assert_eq!(melt_payload["state"], "UNPAID");

        let point = cashu::hash_to_curve(b"ws-proof-spec-point").unwrap();
        let proof_payload = <super::ProofStateSubscription as super::Subscription>::format_payload(
            point,
            features::swap::CheckedProofState {
                hashed_secret: point,
                state: features::swap::TokenState::Pending,
            },
        )
        .unwrap();
        assert_eq!(proof_payload["Y"], point.to_hex());
        assert_eq!(proof_payload["state"], "PENDING");
    }

    struct FakeSocket {
        incoming:
            tokio::sync::mpsc::UnboundedReceiver<Result<axum::extract::ws::Message, axum::Error>>,
        outgoing: tokio::sync::mpsc::UnboundedSender<axum::extract::ws::Message>,
        stall_send: std::sync::Arc<std::sync::atomic::AtomicBool>,
        send_started: Option<tokio::sync::mpsc::UnboundedSender<()>>,
    }

    impl super::WsSocket for FakeSocket {
        async fn recv(&mut self) -> Option<Result<axum::extract::ws::Message, axum::Error>> {
            self.incoming.recv().await
        }

        async fn send(&mut self, message: axum::extract::ws::Message) -> Result<(), axum::Error> {
            if let Some(started) = &self.send_started {
                let _ = started.send(());
            }
            if self.stall_send.load(std::sync::atomic::Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            self.outgoing.send(message).map_err(axum::Error::new)
        }
    }

    #[tokio::test]
    async fn subscribe_returns_internal_error_on_database_failure() {
        let wait = database::WaitTimeout::new(std::time::Duration::from_millis(50)).unwrap();
        let database = database::testing::pool(
            "postgres://serialmint@127.0.0.1:1/serialmint",
            std::num::NonZeroU16::MIN,
            wait,
        )
        .unwrap();
        let two = std::num::NonZeroUsize::new(2).unwrap();
        let (state, _watches) = live_app_state(database, two);
        let mut subscriptions = super::ActiveSubscriptions::new();
        let mut throttle = super::SubscriptionThrottle::new();
        let now = tokio::time::Instant::now();
        let (sender, _receiver) = tokio::sync::mpsc::channel(8);

        let point = cashu::hash_to_curve(b"ws-db-error-point").unwrap().to_hex();
        let reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "proof_state",
                    "subId": "db-fail",
                    "filters": [point],
                },
                "id": 1,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&reply[0])["error"]["code"], super::JSONRPC_INTERNAL_ERROR);
        assert_eq!(parse_reply(&reply[0])["error"]["message"], "internal error");
        assert!(subscriptions.entries.is_empty());
        wait_for_permits(&state.proof_state_watch, two).await;
    }

    #[tokio::test]
    async fn serve_socket_stalled_write_times_out_and_releases_watch_permits() {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(4).unwrap(),
            wait,
        )
        .unwrap();
        let two = std::num::NonZeroUsize::new(2).unwrap();
        let (state, _watches) = live_app_state(database, two);

        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
        let stall_send = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let socket = FakeSocket {
            incoming: in_rx,
            outgoing: out_tx,
            stall_send: std::sync::Arc::clone(&stall_send),
            send_started: None,
        };
        let timeouts = super::SocketTimeouts::new(
            std::time::Duration::from_millis(60),
            std::time::Duration::from_millis(40),
            std::time::Duration::from_millis(30),
            features::watch::IDLE_MAX,
            super::UNSUBSCRIBED_IDLE_MAX,
        );
        let serve = tokio::spawn(super::serve_socket_with_timeouts(
            socket,
            state.clone(),
            draining,
            timeouts,
        ));

        let point_a = cashu::hash_to_curve(b"ws-stall-point-a").unwrap().to_hex();
        let point_b = cashu::hash_to_curve(b"ws-stall-point-b").unwrap().to_hex();
        in_tx
            .send(Ok(axum::extract::ws::Message::Text(
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": {
                        "kind": "proof_state",
                        "subId": "stall-sub",
                        "filters": [point_a, point_b],
                    },
                    "id": 1,
                })
                .to_string()
                .into(),
            )))
            .unwrap();

        let mut received_texts = 0_usize;
        while received_texts < 3 {
            let frame = tokio::time::timeout(std::time::Duration::from_secs(2), out_rx.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(frame, axum::extract::ws::Message::Text(_)) {
                received_texts += 1;
            }
        }
        let one = std::num::NonZeroUsize::new(1).unwrap();
        assert!(matches!(
            state.proof_state_watch.reserve_many_subscriber(one),
            Err(features::watch::Refused::Full)
        ));

        stall_send.store(true, std::sync::atomic::Ordering::SeqCst);
        tokio::time::timeout(std::time::Duration::from_secs(1), serve).await.unwrap().unwrap();
        wait_for_permits(&state.proof_state_watch, two).await;
        drop(in_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn serve_socket_draining_cancels_blocked_write_and_bounds_close_timeout() {
        let state = test_app_state();

        let tasks = stop::Tasks::new();
        let (draining, drain) = stop::Draining::within(&tasks);
        let (_in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        let (started_tx, mut started_rx) = tokio::sync::mpsc::unbounded_channel();
        let socket = FakeSocket {
            incoming: in_rx,
            outgoing: out_tx,
            stall_send: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            send_started: Some(started_tx),
        };
        let timeouts = super::SocketTimeouts::new(
            std::time::Duration::from_secs(10),
            std::time::Duration::from_millis(50),
            std::time::Duration::from_millis(10),
            features::watch::IDLE_MAX,
            super::UNSUBSCRIBED_IDLE_MAX,
        );
        let serve = tokio::spawn(super::serve_socket_with_timeouts(
            socket,
            state.clone(),
            draining,
            timeouts,
        ));
        tokio::time::timeout(std::time::Duration::from_secs(1), started_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let drain_started = tokio::time::Instant::now();
        drop(drain);
        tokio::time::timeout(std::time::Duration::from_secs(1), serve).await.unwrap().unwrap();
        assert_eq!(drain_started.elapsed(), std::time::Duration::ZERO);

        let tasks_close = stop::Tasks::new();
        let (draining_close, drain_close) = stop::Draining::within(&tasks_close);
        let (_in_tx_close, in_rx_close) = tokio::sync::mpsc::unbounded_channel();
        let (out_tx_close, _out_rx_close) = tokio::sync::mpsc::unbounded_channel();
        let (close_started_tx, mut close_started_rx) = tokio::sync::mpsc::unbounded_channel();
        let socket_close = FakeSocket {
            incoming: in_rx_close,
            outgoing: out_tx_close,
            stall_send: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            send_started: Some(close_started_tx),
        };
        let timeouts_close = super::SocketTimeouts::new(
            std::time::Duration::from_secs(10),
            std::time::Duration::from_millis(50),
            std::time::Duration::from_secs(30),
            features::watch::IDLE_MAX,
            super::UNSUBSCRIBED_IDLE_MAX,
        );
        let serve_close = tokio::spawn(super::serve_socket_with_timeouts(
            socket_close,
            state,
            draining_close,
            timeouts_close,
        ));
        drop(drain_close);
        tokio::time::timeout(std::time::Duration::from_secs(1), close_started_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let close_drain_started = tokio::time::Instant::now();
        tokio::time::timeout(std::time::Duration::from_secs(1), serve_close)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(close_drain_started.elapsed(), timeouts_close.close);
    }

    #[tokio::test(start_paused = true)]
    async fn serve_socket_heartbeat_resets_missed_pongs_on_text_ping_and_pong() {
        let state = test_app_state();
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
        let socket = FakeSocket {
            incoming: in_rx,
            outgoing: out_tx,
            stall_send: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            send_started: None,
        };
        let timeouts = super::SocketTimeouts::new(
            super::WRITE_TIMEOUT,
            super::CLOSE_WRITE_TIMEOUT,
            super::PING_INTERVAL,
            features::watch::IDLE_MAX,
            features::watch::IDLE_MAX,
        );
        let serve =
            tokio::spawn(super::serve_socket_with_timeouts(socket, state, draining, timeouts));
        let wait_limit = timeouts.ping_interval * 5;

        for _ in 0..2 {
            let frame = tokio::time::timeout(wait_limit, out_rx.recv()).await.unwrap().unwrap();
            assert!(matches!(frame, axum::extract::ws::Message::Ping(_)));
        }
        in_tx
            .send(Ok(axum::extract::ws::Message::Text(
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "unsubscribe",
                    "params": { "subId": "none" },
                    "id": 1,
                })
                .to_string()
                .into(),
            )))
            .unwrap();
        let reply = tokio::time::timeout(wait_limit, out_rx.recv()).await.unwrap().unwrap();
        assert!(matches!(reply, axum::extract::ws::Message::Text(_)));

        for _ in 0..2 {
            let frame = tokio::time::timeout(wait_limit, out_rx.recv()).await.unwrap().unwrap();
            assert!(matches!(frame, axum::extract::ws::Message::Ping(_)));
        }
        in_tx
            .send(Ok(axum::extract::ws::Message::Ping(axum::body::Bytes::from_static(b"hi"))))
            .unwrap();
        let pong = tokio::time::timeout(wait_limit, out_rx.recv()).await.unwrap().unwrap();
        assert!(matches!(
            pong,
            axum::extract::ws::Message::Pong(payload) if payload.as_ref() == b"hi"
        ));

        for _ in 0..2 {
            let frame = tokio::time::timeout(wait_limit, out_rx.recv()).await.unwrap().unwrap();
            assert!(matches!(frame, axum::extract::ws::Message::Ping(_)));
        }
        in_tx.send(Ok(axum::extract::ws::Message::Pong(axum::body::Bytes::new()))).unwrap();

        let mut pings_before_close = 0_u8;
        let close_frame = loop {
            let frame = tokio::time::timeout(wait_limit, out_rx.recv()).await.unwrap().unwrap();
            match frame {
                axum::extract::ws::Message::Ping(_) => pings_before_close += 1,
                axum::extract::ws::Message::Close(Some(close)) => break close,
                other => panic!("unexpected frame waiting for heartbeat close: {other:?}"),
            }
        };
        assert_eq!(pings_before_close, super::MISSED_PONGS_MAX);
        assert_eq!(close_frame.code, axum::extract::ws::close_code::AWAY);
        assert_eq!(close_frame.reason.as_str(), "heartbeat timeout");
        tokio::time::timeout(wait_limit, serve).await.unwrap().unwrap();
        drop(in_tx);
    }

    #[test]
    fn ws_limiter_counts_an_ipv6_network_of_64_bits_as_one_client() {
        let limits = super::WsLimits::new(
            std::num::NonZeroUsize::new(3).unwrap(),
            std::num::NonZeroUsize::new(1).unwrap(),
        );
        let limiter = super::WsLimiter::new(limits);
        let acquire = |text: &str| limiter.try_acquire(text.parse().unwrap());
        let _held = acquire("2001:db8:0:1::1").unwrap();
        let refused = acquire("2001:db8:0:1:ffff::2").err();
        assert_eq!(refused, Some(super::WsLimitRefusal::PerIpFull));
        let _neighbor = acquire("2001:db8:0:2::1").unwrap();
    }

    #[test]
    fn ws_limiter_enforces_global_and_per_ip_caps_and_evicts_zero_entries() {
        let limits = super::WsLimits::new(
            std::num::NonZeroUsize::new(3).unwrap(),
            std::num::NonZeroUsize::new(2).unwrap(),
        );
        let limiter = super::WsLimiter::new(limits);
        let ip_a: std::net::IpAddr = "198.51.100.10".parse().unwrap();
        let ip_a_mapped: std::net::IpAddr = "::ffff:198.51.100.10".parse().unwrap();
        let ip_b: std::net::IpAddr = "198.51.100.20".parse().unwrap();
        let ip_c: std::net::IpAddr = "2001:db8::1".parse().unwrap();

        let p1 = limiter.try_acquire(ip_a).unwrap();
        let p2 = limiter.try_acquire(ip_a_mapped).unwrap();
        assert_eq!(limiter.try_acquire(ip_a).err(), Some(super::WsLimitRefusal::PerIpFull));

        let p3 = limiter.try_acquire(ip_b).unwrap();
        assert_eq!(limiter.try_acquire(ip_c).err(), Some(super::WsLimitRefusal::GlobalFull));
        assert_eq!(limiter.try_acquire(ip_b).err(), Some(super::WsLimitRefusal::GlobalFull));
        assert_eq!(limiter.try_acquire(ip_a).err(), Some(super::WsLimitRefusal::PerIpFull));

        {
            let counts = limiter.per_ip.lock().unwrap();
            assert_eq!(counts.len(), 2);
            assert_eq!(counts.get(&ip_a), Some(&2));
            assert_eq!(counts.get(&ip_b), Some(&1));
        }

        drop(p1);
        {
            let counts = limiter.per_ip.lock().unwrap();
            assert_eq!(counts.len(), 2);
            assert_eq!(counts.get(&ip_a), Some(&1));
        }

        drop(p2);
        {
            let counts = limiter.per_ip.lock().unwrap();
            assert_eq!(counts.len(), 1);
            assert!(counts.get(&ip_a).is_none());
            assert_eq!(counts.get(&ip_b), Some(&1));
        }

        drop(p3);
        {
            let counts = limiter.per_ip.lock().unwrap();
            assert!(counts.is_empty());
        }
        assert_eq!(limiter.global.available_permits(), 3);
    }

    #[tokio::test]
    async fn process_text_message_refreshes_idle_only_on_valid_subscription_activity() {
        let state = test_app_state();
        let mut subscriptions = super::ActiveSubscriptions::new();
        let mut throttle = super::SubscriptionThrottle::new();
        let now = tokio::time::Instant::now();
        let (sender, _receiver) = tokio::sync::mpsc::channel(8);

        let invalid_json = super::process_text_message(
            "x",
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(invalid_json.idle_refresh, super::IdleRefresh::Keep);

        let unknown_method = super::process_text_message(
            &serde_json::json!({ "jsonrpc": "2.0", "method": "ping", "id": 1 }).to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(unknown_method.idle_refresh, super::IdleRefresh::Keep);

        let unknown_unsub = super::process_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "missing" },
                "id": 2,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(unknown_unsub.idle_refresh, super::IdleRefresh::Keep);

        assert!(!subscriptions.has_active());
        let _watchers = insert_dummy_watchers(&mut subscriptions, "active-1", &[1]);
        assert!(subscriptions.has_active());

        let valid_unsub = super::process_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "unsubscribe",
                "params": { "subId": "active-1" },
                "id": 3,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(valid_unsub.idle_refresh, super::IdleRefresh::Refresh);
        assert_eq!(parse_reply(&valid_unsub.replies[0])["result"]["status"], "OK");
        assert!(!subscriptions.has_active());

        for index in 0..super::SUBSCRIPTION_CHURN_BURST_MAX {
            let outcome = super::process_text_message(
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": {
                        "kind": "invalid_kind",
                        "subId": format!("bad-{index}"),
                        "filters": ["a"],
                    },
                    "id": index,
                })
                .to_string(),
                now,
                &state,
                &mut subscriptions,
                &mut throttle,
                &sender,
            )
            .await;
            assert_eq!(outcome.idle_refresh, super::IdleRefresh::Keep);
        }
        let throttled = super::process_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "proof_state",
                    "subId": "throttled",
                    "filters": ["a"],
                },
                "id": 999,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(throttled.idle_refresh, super::IdleRefresh::Keep);
        assert_eq!(
            parse_reply(&throttled.replies[0])["error"]["code"],
            super::JSONRPC_RATE_LIMIT_EXCEEDED
        );
    }

    #[tokio::test(start_paused = true)]
    async fn serve_socket_idle_timeout_ignores_keepalive_pings_and_rejected_text() {
        let state = test_app_state();
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
        let socket = FakeSocket {
            incoming: in_rx,
            outgoing: out_tx,
            stall_send: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            send_started: None,
        };
        let timeouts = super::SocketTimeouts::new(
            std::time::Duration::from_secs(10),
            std::time::Duration::from_secs(2),
            std::time::Duration::from_secs(30),
            std::time::Duration::from_secs(100),
            std::time::Duration::from_secs(100),
        );
        let started = tokio::time::Instant::now();
        let serve =
            tokio::spawn(super::serve_socket_with_timeouts(socket, state, draining, timeouts));
        let wait_limit = std::time::Duration::from_mins(1);

        let close_frame = loop {
            let frame = tokio::time::timeout(wait_limit, out_rx.recv()).await.unwrap().unwrap();
            match frame {
                axum::extract::ws::Message::Ping(_) => {
                    in_tx
                        .send(Ok(axum::extract::ws::Message::Pong(axum::body::Bytes::new())))
                        .unwrap();
                    in_tx
                        .send(Ok(axum::extract::ws::Message::Ping(axum::body::Bytes::from_static(
                            b"keepalive",
                        ))))
                        .unwrap();
                    in_tx
                        .send(Ok(axum::extract::ws::Message::Text("not-json".to_owned().into())))
                        .unwrap();
                },
                axum::extract::ws::Message::Pong(_) | axum::extract::ws::Message::Text(_) => {},
                axum::extract::ws::Message::Close(Some(close)) => break close,
                other => panic!("unexpected frame waiting for idle close: {other:?}"),
            }
        };
        assert_eq!(close_frame.code, axum::extract::ws::close_code::NORMAL);
        assert_eq!(close_frame.reason.as_str(), "connection idle timeout");
        assert_eq!(started.elapsed(), timeouts.idle_max);
        tokio::time::timeout(wait_limit, serve).await.unwrap().unwrap();
        drop(in_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn serve_socket_does_not_extend_idle_on_invalid_json_or_pong_when_unsubscribed() {
        let state = test_app_state();
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
        let socket = FakeSocket {
            incoming: in_rx,
            outgoing: out_tx,
            stall_send: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            send_started: None,
        };
        let timeouts = super::SocketTimeouts::DEFAULT;
        let started = tokio::time::Instant::now();
        let serve =
            tokio::spawn(super::serve_socket_with_timeouts(socket, state, draining, timeouts));

        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        in_tx.send(Ok(axum::extract::ws::Message::Text("x".into()))).unwrap();
        let error_reply = tokio::time::timeout(std::time::Duration::from_secs(5), out_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let axum::extract::ws::Message::Text(text) = error_reply else {
            panic!("expected parse error text reply, got {error_reply:?}");
        };
        assert_eq!(parse_reply(text.as_str())["error"]["code"], super::JSONRPC_PARSE_ERROR);

        let ping = tokio::time::timeout(std::time::Duration::from_secs(20), out_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(ping, axum::extract::ws::Message::Ping(_)));
        in_tx.send(Ok(axum::extract::ws::Message::Pong(axum::body::Bytes::new()))).unwrap();

        in_tx
            .send(Ok(axum::extract::ws::Message::Text(
                serde_json::json!({ "jsonrpc": "2.0", "method": "unknown", "id": 1 })
                    .to_string()
                    .into(),
            )))
            .unwrap();
        let method_reply = tokio::time::timeout(std::time::Duration::from_secs(5), out_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(method_reply, axum::extract::ws::Message::Text(_)));

        let close_frame = loop {
            let frame = tokio::time::timeout(std::time::Duration::from_secs(30), out_rx.recv())
                .await
                .unwrap()
                .unwrap();
            if let axum::extract::ws::Message::Close(Some(close)) = frame {
                break close;
            }
        };
        assert_eq!(close_frame.code, axum::extract::ws::close_code::NORMAL);
        assert_eq!(close_frame.reason.as_str(), "connection idle timeout");
        assert_eq!(started.elapsed(), super::UNSUBSCRIBED_IDLE_MAX);
        tokio::time::timeout(std::time::Duration::from_secs(5), serve).await.unwrap().unwrap();
        drop(in_tx);
    }

    #[tokio::test]
    async fn subscribe_deduplicates_across_sub_ids_and_releases_single_permit_on_unsubscribe() {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(4).unwrap(),
            wait,
        )
        .unwrap();
        let two = std::num::NonZeroUsize::new(2).unwrap();
        let one = std::num::NonZeroUsize::new(1).unwrap();
        let mut builder =
            features::watch::Builder::partitioned(two, one, features::watch::IDLE_MAX);
        let mint_quote_watch = builder.hub::<features::mint::MintQuoteWatch>();
        let melt_quote_watch = builder.hub::<features::melt::MeltQuoteWatch>();
        let proof_state_watch = builder.hub::<features::swap::ProofStateWatch>();
        let _watches = builder.build();
        let state = crate::state::AppState {
            database: database.clone(),
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info: std::sync::Arc::default(),
            operational_controls: features::operational_controls::ControlsCache::default(),
            mint_limits: features::mint::MintLimits::default(),
            melt_limits: features::melt::MeltLimits::default(),
            unix_seconds_now: || 1_700_000_000,
            mint_quote_watch: mint_quote_watch.clone(),
            melt_quote_watch,
            proof_state_watch: proof_state_watch.clone(),
            lightning_node_info: crate::state::test_node_info(),
            trusted_proxies: std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        };

        let mut subscriptions = super::ActiveSubscriptions::new();
        let mut throttle = super::SubscriptionThrottle::new();
        let now = tokio::time::Instant::now();
        let (sender, _receiver) = tokio::sync::mpsc::channel(16);
        let point = cashu::hash_to_curve(b"ws-cross-subid-dedup").unwrap().to_hex();

        let first = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "proof_state", "subId": "sub-1", "filters": [point] },
                "id": 1,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(first.len(), 2);
        assert_eq!(parse_reply(&first[0])["result"]["status"], "OK");
        assert_eq!(parse_reply(&first[1])["params"]["subId"], "sub-1");
        assert_eq!(parse_reply(&first[1])["params"]["payload"]["state"], "UNSPENT");
        assert_eq!(subscriptions.active_watcher_count(), 1);
        assert!(matches!(
            proof_state_watch.reserve_many_subscriber(one),
            Err(features::watch::Refused::Full)
        ));
        let rest_headroom = proof_state_watch.reserve().unwrap();
        drop(rest_headroom);

        let second = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": { "kind": "proof_state", "subId": "sub-2", "filters": [point] },
                "id": 2,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(second.len(), 2);
        assert_eq!(parse_reply(&second[0])["result"]["status"], "OK");
        assert_eq!(parse_reply(&second[1])["params"]["subId"], "sub-2");
        assert_eq!(parse_reply(&second[1])["params"]["payload"]["state"], "UNSPENT");
        assert_eq!(subscriptions.active_watcher_count(), 1);

        assert!(subscriptions.remove("sub-1"));
        assert_eq!(subscriptions.active_watcher_count(), 1);
        assert!(matches!(
            proof_state_watch.reserve_many_subscriber(one),
            Err(features::watch::Refused::Full)
        ));

        assert!(subscriptions.remove("sub-2"));
        assert_eq!(subscriptions.active_watcher_count(), 0);
        wait_for_permits(&proof_state_watch, one).await;
        let streams = [proof_state_watch.reserve().unwrap(), proof_state_watch.reserve().unwrap()];
        drop(streams);
    }

    #[tokio::test]
    async fn subscribe_watcher_task_exits_on_terminal_update_and_updates_active_subscriptions() {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(4).unwrap(),
            wait,
        )
        .unwrap();
        let two = std::num::NonZeroUsize::new(2).unwrap();
        let one = std::num::NonZeroUsize::new(1).unwrap();
        let mut builder =
            features::watch::Builder::partitioned(two, one, features::watch::IDLE_MAX);
        let mint_quote_watch = builder.hub::<features::mint::MintQuoteWatch>();
        let melt_quote_watch = builder.hub::<features::melt::MeltQuoteWatch>();
        let proof_state_watch = builder.hub::<features::swap::ProofStateWatch>();
        let watches = builder.build();
        let state = crate::state::AppState {
            database: database.clone(),
            mint_keys: std::sync::Arc::new(
                features::keysets::MintKeys::new(cashu::testing::seed()).unwrap(),
            ),
            mint_version: env!("CARGO_PKG_VERSION"),
            operator_info: std::sync::Arc::default(),
            operational_controls: features::operational_controls::ControlsCache::default(),
            mint_limits: features::mint::MintLimits::default(),
            melt_limits: features::melt::MeltLimits::default(),
            unix_seconds_now: || 1_700_000_000,
            mint_quote_watch: mint_quote_watch.clone(),
            melt_quote_watch,
            proof_state_watch,
            lightning_node_info: crate::state::test_node_info(),
            trusted_proxies: std::sync::Arc::new(features::forwarded::TrustedProxies::none()),
        };

        let amount = database::types::PositiveBigint::try_from(16_i64).unwrap();
        let (mint_id, unpaid) = database
            .write(async |connection| {
                let mint_uuid = database::types::Uuidv7::new(connection.now());
                let mint_id_str = mint_uuid.to_string();
                let mint_id = features::mint::QuoteId::parse(&mint_id_str).unwrap();
                let awaiting = database::queries::mint_quotes::create(
                    connection,
                    mint_id.digest(),
                    database::queries::keysets::MintUnit::Sat,
                    amount,
                    None,
                    None,
                    std::time::Duration::from_hours(1),
                )
                .await?;
                let invoice = database::queries::mint_quotes::Bolt11Invoice::new(
                    "lnbc160n1p0qqqqqqqp".to_owned(),
                )
                .unwrap();
                let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x42; 32]);
                let unpaid = database::queries::mint_quotes::record_invoice(
                    connection,
                    &awaiting,
                    &invoice,
                    payment_hash,
                )
                .await?;
                Ok::<_, database::Error>((mint_id_str, unpaid))
            })
            .await
            .unwrap();

        let mut subscriptions = super::ActiveSubscriptions::new();
        let mut throttle = super::SubscriptionThrottle::new();
        let now = tokio::time::Instant::now();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(16);

        for (request_id, sub_id) in [(1, "sub-1"), (2, "sub-2")] {
            let replies = super::handle_text_message(
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "method": "subscribe",
                    "params": {
                        "kind": "bolt11_mint_quote",
                        "subId": sub_id,
                        "filters": [mint_id],
                    },
                    "id": request_id,
                })
                .to_string(),
                now,
                &state,
                &mut subscriptions,
                &mut throttle,
                &sender,
            )
            .await;
            assert_eq!(replies.len(), 2);
            assert_eq!(parse_reply(&replies[0])["result"]["status"], "OK");
            assert_eq!(parse_reply(&replies[1])["params"]["subId"], sub_id);
            assert_eq!(parse_reply(&replies[1])["params"]["payload"]["state"], "UNPAID");
        }
        drop(sender);

        let paid = database
            .write(async |connection| {
                let batch = database::queries::NonEmptyBatch::try_from_vec(vec![(&unpaid, amount)])
                    .unwrap();
                let paid = database::queries::mint_quotes::mark_paid(connection, &batch)
                    .await?
                    .pop()
                    .unwrap();
                Ok::<_, database::Error>(paid)
            })
            .await
            .unwrap();
        watches.mark_all();
        assert_eq!(watches.read_changed(&database).await, features::watch::ReadOutcome::Succeeded);

        let paid_event = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        let super::WatcherEvent::Updated { key, generation, payload, is_last } = paid_event else {
            panic!("expected Updated event for PAID state");
        };
        assert!(!is_last);
        assert_eq!(payload["state"], "PAID");
        assert!(
            subscriptions.handle_watcher_update(key, generation + 1, &payload, is_last).is_none()
        );
        assert_eq!(
            subscriptions.handle_watcher_update(key, generation, &payload, is_last),
            Some(vec!["sub-1".to_owned(), "sub-2".to_owned()])
        );
        assert_eq!(subscriptions.active_watcher_count(), 1);

        database
            .write(async |connection| {
                database::queries::mint_quotes::record_issuance(connection, &paid, amount).await?;
                Ok::<_, database::Error>(())
            })
            .await
            .unwrap();
        watches.mark_all();
        assert_eq!(watches.read_changed(&database).await, features::watch::ReadOutcome::Succeeded);

        let issued_event = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        let super::WatcherEvent::Updated {
            key: issued_key,
            generation: issued_generation,
            payload: issued_payload,
            is_last: issued_is_last,
        } = issued_event
        else {
            panic!("expected Updated event for ISSUED state");
        };
        assert_eq!(issued_key, key);
        assert_eq!(issued_generation, generation);
        assert!(issued_is_last);
        assert_eq!(issued_payload["state"], "ISSUED");
        assert_eq!(
            subscriptions.handle_watcher_update(
                issued_key,
                issued_generation,
                &issued_payload,
                issued_is_last,
            ),
            Some(vec!["sub-1".to_owned(), "sub-2".to_owned()])
        );
        assert_eq!(subscriptions.active_watcher_count(), 0);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
                .await
                .unwrap()
                .is_none()
        );
        wait_for_permits(&mint_quote_watch, one).await;
        let streams = [mint_quote_watch.reserve().unwrap(), mint_quote_watch.reserve().unwrap()];
        drop(streams);
    }

    #[tokio::test]
    async fn serve_socket_waits_idle_max_while_subscribed_and_less_once_unsubscribed() {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();
        let database = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(4).unwrap(),
            wait,
        )
        .unwrap();
        let (state, _watches) = live_app_state(database, std::num::NonZeroUsize::MIN);
        let tasks = stop::Tasks::new();
        let (draining, _drain) = stop::Draining::within(&tasks);
        let (in_tx, in_rx) = tokio::sync::mpsc::unbounded_channel();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
        let socket = FakeSocket {
            incoming: in_rx,
            outgoing: out_tx,
            stall_send: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            send_started: None,
        };
        let timeouts = super::SocketTimeouts::new(
            super::WRITE_TIMEOUT,
            super::CLOSE_WRITE_TIMEOUT,
            super::PING_INTERVAL,
            features::watch::IDLE_MAX,
            std::time::Duration::from_millis(500),
        );
        let wait_max = std::time::Duration::from_secs(10);
        let request = |method: &str, params: serde_json::Value| {
            let request = serde_json::json!({
                "jsonrpc": "2.0",
                "method": method,
                "params": params,
                "id": 1,
            });
            Ok(axum::extract::ws::Message::Text(request.to_string().into()))
        };

        let point = cashu::hash_to_curve(b"ws-idle-point").unwrap().to_hex();
        let subscribe = serde_json::json!({
            "kind": "proof_state",
            "subId": "idle-sub",
            "filters": [point],
        });
        in_tx.send(request("subscribe", subscribe)).unwrap();
        let serve =
            tokio::spawn(super::serve_socket_with_timeouts(socket, state, draining, timeouts));
        let mut texts = Vec::new();
        while texts.len() < 2 {
            let frame = tokio::time::timeout(wait_max, out_rx.recv()).await.unwrap().unwrap();
            match frame {
                axum::extract::ws::Message::Text(text) => texts.push(parse_reply(text.as_str())),
                axum::extract::ws::Message::Ping(_) => {},
                other => panic!("unexpected frame while subscribing: {other:?}"),
            }
        }
        assert_eq!(texts[0]["result"]["status"], "OK");
        assert_eq!(texts[1]["params"]["payload"]["state"], "UNSPENT");

        let quiet = timeouts.unsubscribed_idle_max * 3;
        assert!(tokio::time::timeout(quiet, out_rx.recv()).await.is_err());

        let unsubscribed = tokio::time::Instant::now();
        in_tx.send(request("unsubscribe", serde_json::json!({ "subId": "idle-sub" }))).unwrap();
        let reply = tokio::time::timeout(wait_max, out_rx.recv()).await.unwrap().unwrap();
        let axum::extract::ws::Message::Text(text) = reply else {
            panic!("expected an unsubscribe reply, got {reply:?}");
        };
        assert_eq!(parse_reply(text.as_str())["result"]["status"], "OK");

        let closed = tokio::time::timeout(wait_max, out_rx.recv()).await.unwrap().unwrap();
        let axum::extract::ws::Message::Close(Some(close)) = closed else {
            panic!("expected an idle close, got {closed:?}");
        };
        assert_eq!(close.reason.as_str(), "connection idle timeout");
        assert!(unsubscribed.elapsed() >= timeouts.unsubscribed_idle_max);
        tokio::time::timeout(wait_max, serve).await.unwrap().unwrap();
        drop(in_tx);
    }

    #[tokio::test]
    async fn only_proof_state_filters_are_parsed_off_the_runtime_thread() {
        static OFFLOADED_THREAD: std::sync::OnceLock<std::thread::ThreadId> =
            std::sync::OnceLock::new();
        static INLINE_THREAD: std::sync::OnceLock<std::thread::ThreadId> =
            std::sync::OnceLock::new();

        struct Probe<const OFFLOAD: bool>;
        impl<const OFFLOAD: bool> super::Subscription for Probe<OFFLOAD> {
            type Watch = features::swap::ProofStateWatch;
            type Filter = cashu::Point;

            const OFFLOAD_FILTER_PARSING: bool = OFFLOAD;
            const INVALID_FILTER_MESSAGE: &'static str = "invalid proof Y point";
            const NOT_FOUND: super::NotFoundPolicy = super::NotFoundPolicy::Impossible;
            const SUBSCRIBE_FAILED_LOG: &'static str = "probe failed";

            fn parse_filter(raw: &str) -> Option<Self::Filter> {
                let thread = if OFFLOAD { &OFFLOADED_THREAD } else { &INLINE_THREAD };
                thread.set(std::thread::current().id()).unwrap();
                cashu::Point::from_hex(raw).ok()
            }

            fn watch_key(filter: Self::Filter) -> <Self::Watch as features::watch::Watch>::Key {
                filter
            }

            fn shared_key(key: &<Self::Watch as features::watch::Watch>::Key) -> super::WatchKey {
                super::WatchKey::ProofState(*key)
            }

            async fn open_many(
                state: &crate::state::AppState,
                keys: features::watch::KeyBatch<<Self::Watch as features::watch::Watch>::Key>,
            ) -> super::OpenedManyResult<Self::Watch> {
                features::swap::watch_proof_states(&state.database, &state.proof_state_watch, keys)
                    .await
            }

            fn format_payload(
                filter: Self::Filter,
                value: <Self::Watch as features::watch::Watch>::Value,
            ) -> Option<serde_json::Value> {
                super::ProofStateSubscription::format_payload(filter, value)
            }
        }

        const {
            assert!(<super::ProofStateSubscription as super::Subscription>::OFFLOAD_FILTER_PARSING);
            assert!(!<super::MintQuoteSubscription as super::Subscription>::OFFLOAD_FILTER_PARSING);
            assert!(!<super::MeltQuoteSubscription as super::Subscription>::OFFLOAD_FILTER_PARSING);
        }

        let state = test_app_state();
        let mut subscriptions = super::ActiveSubscriptions::new();
        let (sender, _receiver) = tokio::sync::mpsc::channel(8);

        let worker_thread = std::thread::current().id();
        let single_invalid =
            super::SubscribeFilters::try_from_vec(vec!["not-a-point".to_owned()]).unwrap();
        let offloaded_reply = super::subscribe::<Probe<true>>(
            super::RequestId::Integer(1),
            "probe-offloaded".to_owned(),
            single_invalid.clone(),
            &state,
            &mut subscriptions,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&offloaded_reply.replies[0])["error"]["code"],
            super::JSONRPC_INVALID_PARAMS
        );
        assert_eq!(offloaded_reply.idle_refresh, super::IdleRefresh::Keep);
        assert_ne!(OFFLOADED_THREAD.get().unwrap(), &worker_thread);

        let inline_reply = super::subscribe::<Probe<false>>(
            super::RequestId::Integer(2),
            "probe-inline".to_owned(),
            single_invalid,
            &state,
            &mut subscriptions,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&inline_reply.replies[0])["error"]["code"],
            super::JSONRPC_INVALID_PARAMS
        );
        assert_eq!(inline_reply.idle_refresh, super::IdleRefresh::Keep);
        assert_eq!(INLINE_THREAD.get().unwrap(), &worker_thread);

        assert!(subscriptions.entries.is_empty());
        assert_eq!(subscriptions.active_watcher_count(), 0);
    }

    #[tokio::test]
    async fn full_proof_filter_batch_validates_every_point_before_applying_watcher_limit() {
        let state = test_app_state();
        let mut subscriptions = super::ActiveSubscriptions::new();
        let mut throttle = super::SubscriptionThrottle::new();
        let now = tokio::time::Instant::now();
        let (sender, _receiver) = tokio::sync::mpsc::channel(8);
        let mut hundred_with_invalid: Vec<String> = (0..(features::keysets::ARRAY_LENGTH_MAX_USIZE
            - 1))
            .map(|i| {
                cashu::hash_to_curve(format!("ws-offload-pt-{i}").as_bytes()).unwrap().to_hex()
            })
            .collect();
        hundred_with_invalid.push("not-a-valid-secp256k1-point".to_owned());
        let invalid_reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "proof_state",
                    "subId": "proof-100-invalid",
                    "filters": hundred_with_invalid,
                },
                "id": 3,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(parse_reply(&invalid_reply[0])["error"]["code"], super::JSONRPC_INVALID_PARAMS);
        assert_eq!(parse_reply(&invalid_reply[0])["error"]["message"], "invalid proof Y point");
        assert!(subscriptions.entries.is_empty());

        let point_a = cashu::hash_to_curve(b"ws-offload-dedup-a").unwrap().to_hex();
        let point_b = cashu::hash_to_curve(b"ws-offload-dedup-b").unwrap().to_hex();
        let seed_limit = u8::try_from(super::WATCHERS_PER_CONNECTION_MAX - 1).unwrap();
        let seeds: Vec<u8> = (1..=seed_limit).collect();
        let _seed_watchers = insert_dummy_watchers(&mut subscriptions, "seed", &seeds);
        assert_eq!(subscriptions.active_watcher_count(), super::WATCHERS_PER_CONNECTION_MAX - 1);

        let hundred_duplicates = vec![point_a.clone(); features::keysets::ARRAY_LENGTH_MAX_USIZE];
        let dedup_reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "proof_state",
                    "subId": "proof-100-dedup",
                    "filters": hundred_duplicates,
                },
                "id": 4,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&dedup_reply[0])["error"]["code"],
            super::JSONRPC_WATCH_CAPACITY_UNAVAILABLE
        );
        assert_eq!(parse_reply(&dedup_reply[0])["error"]["message"], "watch capacity unavailable");

        let mut hundred_exceeding_limit =
            vec![point_a; features::keysets::ARRAY_LENGTH_MAX_USIZE - 1];
        hundred_exceeding_limit.push(point_b);
        let limit_reply = super::handle_text_message(
            &serde_json::json!({
                "jsonrpc": "2.0",
                "method": "subscribe",
                "params": {
                    "kind": "proof_state",
                    "subId": "proof-100-limit",
                    "filters": hundred_exceeding_limit,
                },
                "id": 5,
            })
            .to_string(),
            now,
            &state,
            &mut subscriptions,
            &mut throttle,
            &sender,
        )
        .await;
        assert_eq!(
            parse_reply(&limit_reply[0])["error"]["code"],
            super::JSONRPC_WATCHER_LIMIT_EXCEEDED
        );
        assert_eq!(
            parse_reply(&limit_reply[0])["error"]["message"],
            "active watcher limit exceeded"
        );
        assert!(!subscriptions.entries.contains_key("proof-100-limit"));
        assert_eq!(subscriptions.active_watcher_count(), super::WATCHERS_PER_CONNECTION_MAX - 1);
    }

    #[test]
    fn parse_and_dedup_filters_hundred_proof_states_preserves_order_dedup_and_error() {
        let max_items = features::keysets::ARRAY_LENGTH_MAX_USIZE;
        let points: Vec<cashu::Point> = (0..max_items)
            .map(|index| {
                cashu::hash_to_curve(format!("ws-parallel-filter-{index}").as_bytes()).unwrap()
            })
            .collect();
        let hexes: Vec<String> = points.iter().map(cashu::Point::to_hex).collect();

        let small_batch = super::SubscribeFilters::try_from_vec(hexes[..31].to_vec()).unwrap();
        let small_parsed =
            super::parse_and_dedup_filters::<super::ProofStateSubscription>(small_batch).unwrap();
        let small_points: Vec<cashu::Point> =
            small_parsed.iter().map(|(filter, _, _)| *filter).collect();
        assert_eq!(small_points, points[..31]);

        let full_batch = super::SubscribeFilters::try_from_vec(hexes.clone()).unwrap();
        let full_parsed =
            super::parse_and_dedup_filters::<super::ProofStateSubscription>(full_batch).unwrap();
        let full_points: Vec<cashu::Point> =
            full_parsed.iter().map(|(filter, _, _)| *filter).collect();
        assert_eq!(full_points, points);

        let mut with_duplicates = hexes.clone();
        with_duplicates[60] = hexes[5].clone();
        with_duplicates[95] = hexes[30].clone();
        let dedup_batch = super::SubscribeFilters::try_from_vec(with_duplicates).unwrap();
        let dedup_parsed =
            super::parse_and_dedup_filters::<super::ProofStateSubscription>(dedup_batch).unwrap();
        let dedup_points: Vec<cashu::Point> =
            dedup_parsed.iter().map(|(filter, _, _)| *filter).collect();
        let expected_dedup: Vec<cashu::Point> = points
            .iter()
            .enumerate()
            .filter_map(|(index, point)| (index != 60 && index != 95).then_some(*point))
            .collect();
        assert_eq!(dedup_points, expected_dedup);

        let mut with_invalid = hexes;
        with_invalid[20] = "not-a-valid-point".to_owned();
        with_invalid[85] = "also-invalid".to_owned();
        let invalid_batch = super::SubscribeFilters::try_from_vec(with_invalid).unwrap();
        assert!(
            super::parse_and_dedup_filters::<super::ProofStateSubscription>(invalid_batch)
                .is_none()
        );
    }
}
