pub const RATE_LIMITED_METRIC: &str = telemetry::QUOTE_RATE_LIMITED_METRIC;

pub const MINT_PER_IP_BURST_DEFAULT: std::num::NonZeroU32 = std::num::NonZeroU32::new(10).unwrap();
pub const MINT_PER_IP_REFILL_MILLIS_DEFAULT: std::num::NonZeroU64 =
    std::num::NonZeroU64::new(6_000).unwrap();
pub const MINT_GLOBAL_BURST_DEFAULT: std::num::NonZeroU32 = std::num::NonZeroU32::new(40).unwrap();
pub const MINT_GLOBAL_REFILL_MILLIS_DEFAULT: std::num::NonZeroU64 =
    std::num::NonZeroU64::new(500).unwrap();

pub const MELT_PER_IP_BURST_DEFAULT: std::num::NonZeroU32 = std::num::NonZeroU32::new(20).unwrap();
pub const MELT_PER_IP_REFILL_MILLIS_DEFAULT: std::num::NonZeroU64 =
    std::num::NonZeroU64::new(3_000).unwrap();
pub const MELT_GLOBAL_BURST_DEFAULT: std::num::NonZeroU32 = std::num::NonZeroU32::new(80).unwrap();
pub const MELT_GLOBAL_REFILL_MILLIS_DEFAULT: std::num::NonZeroU64 =
    std::num::NonZeroU64::new(250).unwrap();

const MELT_PAYMENT_DEFAULT: EndpointQuoteLimits = EndpointQuoteLimits::new(
    BucketConfig::new(
        std::num::NonZeroU32::new(10).unwrap(),
        std::time::Duration::from_millis(5_000),
    ),
    BucketConfig::new(
        std::num::NonZeroU32::new(40).unwrap(),
        std::time::Duration::from_millis(500),
    ),
    PER_IP_ENTRIES_MAX_DEFAULT,
);

const REQUESTS_DEFAULT: EndpointQuoteLimits = EndpointQuoteLimits::new(
    BucketConfig::new(
        std::num::NonZeroU32::new(200).unwrap(),
        std::time::Duration::from_millis(100),
    ),
    BucketConfig::new(
        std::num::NonZeroU32::new(2_000).unwrap(),
        std::time::Duration::from_millis(1),
    ),
    PER_IP_ENTRIES_MAX_DEFAULT,
);

pub const PER_IP_ENTRIES_LIMIT_MAX: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(65_536).unwrap();

pub const PER_IP_ENTRIES_MAX_DEFAULT: PerIpEntriesMax =
    PerIpEntriesMax::new(std::num::NonZeroUsize::new(4_096).unwrap());

const CLEANUP_ROWS_PER_HOUR_MAX: u64 = 25_000;
const MILLIS_PER_HOUR: u64 = 3_600_000;

const _: () = {
    let [b0, b1, b2, b3] = MINT_GLOBAL_BURST_DEFAULT.get().to_le_bytes();
    let burst = u64::from_le_bytes([b0, b1, b2, b3, 0, 0, 0, 0]);
    assert!(
        MILLIS_PER_HOUR.div_ceil(MINT_GLOBAL_REFILL_MILLIS_DEFAULT.get()) + burst
            < CLEANUP_ROWS_PER_HOUR_MAX
    );
};
const _: () = {
    let [b0, b1, b2, b3] = MELT_GLOBAL_BURST_DEFAULT.get().to_le_bytes();
    let burst = u64::from_le_bytes([b0, b1, b2, b3, 0, 0, 0, 0]);
    assert!(
        MILLIS_PER_HOUR.div_ceil(MELT_GLOBAL_REFILL_MILLIS_DEFAULT.get()) + burst
            < CLEANUP_ROWS_PER_HOUR_MAX
    );
};
const _: () =
    assert!(MINT_GLOBAL_REFILL_MILLIS_DEFAULT.get() > MELT_GLOBAL_REFILL_MILLIS_DEFAULT.get());
const _: () = assert!(MINT_PER_IP_BURST_DEFAULT.get() <= MINT_GLOBAL_BURST_DEFAULT.get());
const _: () = assert!(MELT_PER_IP_BURST_DEFAULT.get() <= MELT_GLOBAL_BURST_DEFAULT.get());
const _: () =
    assert!(MINT_PER_IP_REFILL_MILLIS_DEFAULT.get() >= MINT_GLOBAL_REFILL_MILLIS_DEFAULT.get());
const _: () =
    assert!(MELT_PER_IP_REFILL_MILLIS_DEFAULT.get() >= MELT_GLOBAL_REFILL_MILLIS_DEFAULT.get());
const _: () = assert!(
    MELT_PAYMENT_DEFAULT.per_ip.refill_interval.as_nanos()
        >= MELT_PAYMENT_DEFAULT.global.refill_interval.as_nanos()
);
const _: () = assert!(
    REQUESTS_DEFAULT.per_ip.refill_interval.as_nanos()
        >= REQUESTS_DEFAULT.global.refill_interval.as_nanos()
);
const _: () = assert!(PER_IP_ENTRIES_MAX_DEFAULT.get() <= PER_IP_ENTRIES_LIMIT_MAX.get());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BucketConfigError {
    ZeroRefillInterval,
}

impl std::fmt::Display for BucketConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ZeroRefillInterval => formatter.write_str("refill interval must be non-zero"),
        }
    }
}

impl std::error::Error for BucketConfigError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerIpEntriesError {
    ExceedsMax { max: std::num::NonZeroUsize },
}

impl std::fmt::Display for PerIpEntriesError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ExceedsMax { max } => write!(formatter, "at most {max}"),
        }
    }
}

impl std::error::Error for PerIpEntriesError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointQuoteLimitsError {
    PerIpBurstExceedsGlobal,
}

impl std::fmt::Display for EndpointQuoteLimitsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PerIpBurstExceedsGlobal => {
                formatter.write_str("per-IP burst must not exceed global burst")
            },
        }
    }
}

impl std::error::Error for EndpointQuoteLimitsError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerIpEntriesMax(std::num::NonZeroUsize);

impl PerIpEntriesMax {
    #[must_use]
    pub const fn new(value: std::num::NonZeroUsize) -> Self {
        assert!(value.get() <= PER_IP_ENTRIES_LIMIT_MAX.get());
        Self(value)
    }

    pub const fn try_new(value: std::num::NonZeroUsize) -> Result<Self, PerIpEntriesError> {
        if value.get() > PER_IP_ENTRIES_LIMIT_MAX.get() {
            return Err(PerIpEntriesError::ExceedsMax { max: PER_IP_ENTRIES_LIMIT_MAX });
        }
        Ok(Self(value))
    }

    #[must_use]
    pub const fn get(self) -> usize {
        self.0.get()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BucketConfig {
    burst: std::num::NonZeroU32,
    refill_interval: std::time::Duration,
}

impl BucketConfig {
    #[must_use]
    pub const fn new(burst: std::num::NonZeroU32, refill_interval: std::time::Duration) -> Self {
        assert!(!refill_interval.is_zero());
        Self { burst, refill_interval }
    }

    pub const fn try_new(
        burst: std::num::NonZeroU32,
        refill_interval: std::time::Duration,
    ) -> Result<Self, BucketConfigError> {
        if refill_interval.is_zero() {
            return Err(BucketConfigError::ZeroRefillInterval);
        }
        Ok(Self { burst, refill_interval })
    }

    #[must_use]
    pub const fn burst(self) -> std::num::NonZeroU32 {
        self.burst
    }

    #[must_use]
    pub const fn refill_interval(self) -> std::time::Duration {
        self.refill_interval
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndpointQuoteLimits {
    per_ip: BucketConfig,
    global: BucketConfig,
    per_ip_entries_max: PerIpEntriesMax,
}

impl EndpointQuoteLimits {
    #[must_use]
    pub const fn new(
        per_ip: BucketConfig,
        global: BucketConfig,
        per_ip_entries_max: PerIpEntriesMax,
    ) -> Self {
        assert!(per_ip.burst.get() <= global.burst.get());
        assert!(per_ip_entries_max.get() <= PER_IP_ENTRIES_LIMIT_MAX.get());
        Self { per_ip, global, per_ip_entries_max }
    }

    pub const fn try_new(
        per_ip: BucketConfig,
        global: BucketConfig,
        per_ip_entries_max: PerIpEntriesMax,
    ) -> Result<Self, EndpointQuoteLimitsError> {
        if per_ip.burst.get() > global.burst.get() {
            return Err(EndpointQuoteLimitsError::PerIpBurstExceedsGlobal);
        }
        assert!(per_ip_entries_max.get() <= PER_IP_ENTRIES_LIMIT_MAX.get());
        Ok(Self { per_ip, global, per_ip_entries_max })
    }

    #[must_use]
    pub const fn per_ip(self) -> BucketConfig {
        self.per_ip
    }

    #[must_use]
    pub const fn global(self) -> BucketConfig {
        self.global
    }

    #[must_use]
    pub const fn per_ip_entries_max(self) -> PerIpEntriesMax {
        self.per_ip_entries_max
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuoteLimits {
    pub mint: EndpointQuoteLimits,
    pub melt: EndpointQuoteLimits,
    pub melt_payment: EndpointQuoteLimits,
    pub requests: EndpointQuoteLimits,
}

impl QuoteLimits {
    pub const DEFAULT: Self = Self {
        mint: EndpointQuoteLimits::new(
            BucketConfig::new(
                MINT_PER_IP_BURST_DEFAULT,
                std::time::Duration::from_millis(MINT_PER_IP_REFILL_MILLIS_DEFAULT.get()),
            ),
            BucketConfig::new(
                MINT_GLOBAL_BURST_DEFAULT,
                std::time::Duration::from_millis(MINT_GLOBAL_REFILL_MILLIS_DEFAULT.get()),
            ),
            PER_IP_ENTRIES_MAX_DEFAULT,
        ),
        melt: EndpointQuoteLimits::new(
            BucketConfig::new(
                MELT_PER_IP_BURST_DEFAULT,
                std::time::Duration::from_millis(MELT_PER_IP_REFILL_MILLIS_DEFAULT.get()),
            ),
            BucketConfig::new(
                MELT_GLOBAL_BURST_DEFAULT,
                std::time::Duration::from_millis(MELT_GLOBAL_REFILL_MILLIS_DEFAULT.get()),
            ),
            PER_IP_ENTRIES_MAX_DEFAULT,
        ),
        melt_payment: MELT_PAYMENT_DEFAULT,
        requests: REQUESTS_DEFAULT,
    };
}

const fn refusal_detail(
    endpoint: telemetry::QuoteEndpoint,
    scope: telemetry::QuoteRateLimitScope,
) -> &'static str {
    match (endpoint, scope) {
        (telemetry::QuoteEndpoint::MintQuote, telemetry::QuoteRateLimitScope::PerIp) => {
            "too many mint quote requests from this address, try again"
        },
        (telemetry::QuoteEndpoint::MintQuote, telemetry::QuoteRateLimitScope::Global) => {
            "too many mint quote requests, try again"
        },
        (telemetry::QuoteEndpoint::MeltQuote, telemetry::QuoteRateLimitScope::PerIp) => {
            "too many melt quote requests from this address, try again"
        },
        (telemetry::QuoteEndpoint::MeltQuote, telemetry::QuoteRateLimitScope::Global) => {
            "too many melt quote requests, try again"
        },
        (telemetry::QuoteEndpoint::Melt, telemetry::QuoteRateLimitScope::PerIp) => {
            "too many melt requests from this address, try again"
        },
        (telemetry::QuoteEndpoint::Melt, telemetry::QuoteRateLimitScope::Global) => {
            "too many melt requests, try again"
        },
        (telemetry::QuoteEndpoint::AnyRequest, telemetry::QuoteRateLimitScope::PerIp) => {
            "too many requests from this address, try again"
        },
        (telemetry::QuoteEndpoint::AnyRequest, telemetry::QuoteRateLimitScope::Global) => {
            "too many requests, try again"
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QuoteLimitRefusal {
    scope: telemetry::QuoteRateLimitScope,
    retry_after: std::num::NonZeroU64,
}

#[derive(Clone, Copy, Debug)]
struct DrainingBucket {
    tokens: u32,
    last_refill: tokio::time::Instant,
}

impl DrainingBucket {
    fn from_full_take(config: BucketConfig, now: tokio::time::Instant) -> Self {
        let tokens = config.burst.get() - 1;
        assert!(tokens < config.burst.get());
        Self { tokens, last_refill: now }
    }

    fn refill(self, config: BucketConfig, now: tokio::time::Instant) -> TokenBucket {
        assert!(self.tokens < config.burst.get());
        let elapsed = now.saturating_duration_since(self.last_refill);
        let interval_nanos = config.refill_interval.as_nanos();
        assert!(interval_nanos > 0);
        let gained = elapsed.as_nanos() / interval_nanos;
        let missing = u128::from(config.burst.get() - self.tokens);
        if gained >= missing {
            return TokenBucket::Full;
        }
        let gained_u32 =
            u32::try_from(gained).unwrap_or_else(|_| unreachable!("gained < burst fits in u32"));
        let consumed = config.refill_interval.checked_mul(gained_u32).unwrap_or_else(|| {
            unreachable!("gained * refill_interval <= elapsed fits in Duration")
        });
        assert!(consumed <= elapsed);
        let tokens = self.tokens + gained_u32;
        let last_refill = self.last_refill + consumed;
        assert!(tokens < config.burst.get());
        TokenBucket::Draining(Self { tokens, last_refill })
    }

    fn take(&mut self) {
        assert!(self.tokens > 0);
        self.tokens -= 1;
    }

    fn retry_after(self, config: BucketConfig, now: tokio::time::Instant) -> std::num::NonZeroU64 {
        assert_eq!(self.tokens, 0);
        let elapsed = now.saturating_duration_since(self.last_refill);
        assert!(elapsed < config.refill_interval);
        let remaining = config
            .refill_interval
            .checked_sub(elapsed)
            .unwrap_or_else(|| unreachable!("elapsed < refill_interval"));
        assert!(!remaining.is_zero());
        retry_after_seconds(remaining)
    }

    fn full_at(self, config: BucketConfig, epoch: tokio::time::Instant) -> EpochNanos {
        assert!(self.tokens < config.burst.get());
        let missing = i128::from(config.burst.get() - self.tokens);
        let EpochNanos(last_refill) = EpochNanos::new(self.last_refill, epoch);
        let full_at = missing
            .checked_mul(signed_nanos(config.refill_interval))
            .and_then(|wait| last_refill.checked_add(wait))
            .unwrap_or_else(|| unreachable!("2^32 intervals under 2^94 ns each fit in i128"));
        EpochNanos(full_at)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct EpochNanos(i128);

impl EpochNanos {
    fn new(instant: tokio::time::Instant, epoch: tokio::time::Instant) -> Self {
        let after = signed_nanos(instant.saturating_duration_since(epoch));
        let before = signed_nanos(epoch.saturating_duration_since(instant));
        Self(after - before)
    }
}

fn signed_nanos(duration: std::time::Duration) -> i128 {
    i128::try_from(duration.as_nanos())
        .unwrap_or_else(|_| unreachable!("a Duration is under 2^94 ns"))
}

#[derive(Clone, Copy, Debug)]
enum TokenBucket {
    Full,
    Draining(DrainingBucket),
}

impl TokenBucket {
    const fn new() -> Self {
        Self::Full
    }

    const fn is_empty(self) -> bool {
        matches!(self, Self::Draining(DrainingBucket { tokens: 0, .. }))
    }

    fn refill(&mut self, config: BucketConfig, now: tokio::time::Instant) {
        let Self::Draining(bucket) = *self else {
            return;
        };
        *self = bucket.refill(config, now);
    }

    fn take(&mut self, config: BucketConfig, now: tokio::time::Instant) {
        match self {
            Self::Full => {
                *self = Self::Draining(DrainingBucket::from_full_take(config, now));
            },
            Self::Draining(bucket) => {
                bucket.take();
            },
        }
    }

    fn retry_after(self, config: BucketConfig, now: tokio::time::Instant) -> std::num::NonZeroU64 {
        let Self::Draining(bucket) = self else {
            unreachable!("retry_after is only computed for an empty bucket");
        };
        bucket.retry_after(config, now)
    }
}

fn retry_after_seconds(wait: std::time::Duration) -> std::num::NonZeroU64 {
    assert!(!wait.is_zero());
    let whole = wait.as_secs();
    let rounded = if wait.subsec_nanos() > 0 { whole.saturating_add(1) } else { whole };
    std::num::NonZeroU64::new(rounded)
        .unwrap_or_else(|| unreachable!("non-zero wait rounds to at least one second"))
}

struct LimiterState {
    global: TokenBucket,
    per_ip: std::collections::HashMap<std::net::IpAddr, DrainingBucket>,
    epoch: tokio::time::Instant,
    by_full_at: std::collections::BTreeSet<(EpochNanos, std::net::IpAddr)>,
}

impl LimiterState {
    fn new(epoch: tokio::time::Instant) -> Self {
        Self {
            global: TokenBucket::new(),
            per_ip: std::collections::HashMap::new(),
            epoch,
            by_full_at: std::collections::BTreeSet::new(),
        }
    }

    fn refill_client(
        &mut self,
        config: BucketConfig,
        client: std::net::IpAddr,
        now: tokio::time::Instant,
    ) -> TokenBucket {
        let Some(tracked) = self.per_ip.get_mut(&client) else {
            return TokenBucket::Full;
        };
        let full_at = tracked.full_at(config, self.epoch);
        let bucket = tracked.refill(config, now);
        match bucket {
            TokenBucket::Full => {
                self.per_ip.remove(&client);
                let unindexed = self.by_full_at.remove(&(full_at, client));
                assert!(unindexed);
            },
            TokenBucket::Draining(refilled) => {
                assert_eq!(refilled.full_at(config, self.epoch), full_at);
                *tracked = refilled;
            },
        }
        bucket
    }

    fn make_room(&mut self, config: BucketConfig, entries_max: usize, now: tokio::time::Instant) {
        if self.per_ip.len() < entries_max {
            return;
        }
        let now = EpochNanos::new(now, self.epoch);
        while self.by_full_at.first().is_some_and(|&(full_at, _)| full_at <= now) {
            self.evict_closest_to_full(config);
        }
        if self.per_ip.len() >= entries_max {
            self.evict_closest_to_full(config);
        }
        assert!(self.per_ip.len() < entries_max);
    }

    fn evict_closest_to_full(&mut self, config: BucketConfig) {
        let Some((full_at, ip)) = self.by_full_at.pop_first() else {
            unreachable!("only a non-empty index is evicted from");
        };
        let evicted = self.per_ip.remove(&ip);
        assert_eq!(evicted.map(|bucket| bucket.full_at(config, self.epoch)), Some(full_at));
    }

    fn take_client(
        &mut self,
        config: BucketConfig,
        client: std::net::IpAddr,
        now: tokio::time::Instant,
    ) {
        let taken = match self.per_ip.entry(client) {
            std::collections::hash_map::Entry::Occupied(mut occupied) => {
                let unindexed =
                    self.by_full_at.remove(&(occupied.get().full_at(config, self.epoch), client));
                assert!(unindexed);
                occupied.get_mut().take();
                *occupied.get()
            },
            std::collections::hash_map::Entry::Vacant(vacant) => {
                *vacant.insert(DrainingBucket::from_full_take(config, now))
            },
        };
        let indexed = self.by_full_at.insert((taken.full_at(config, self.epoch), client));
        assert!(indexed);
    }
}

#[derive(Clone)]
pub(crate) struct QuoteLimiter {
    endpoint: telemetry::QuoteEndpoint,
    limits: EndpointQuoteLimits,
    trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
    state: std::sync::Arc<std::sync::Mutex<LimiterState>>,
    metrics: telemetry::QuoteRateLimitMetrics,
}

impl QuoteLimiter {
    pub(crate) fn new(
        endpoint: telemetry::QuoteEndpoint,
        limits: EndpointQuoteLimits,
        trusted_proxies: std::sync::Arc<features::forwarded::TrustedProxies>,
    ) -> Self {
        assert!(limits.per_ip.burst.get() <= limits.global.burst.get());
        assert!(!limits.per_ip.refill_interval.is_zero());
        assert!(!limits.global.refill_interval.is_zero());
        assert!(limits.per_ip_entries_max.get() <= PER_IP_ENTRIES_LIMIT_MAX.get());
        let metrics = telemetry::QuoteRateLimitMetrics::new(&telemetry::meter());
        Self {
            endpoint,
            limits,
            trusted_proxies,
            state: std::sync::Arc::new(std::sync::Mutex::new(LimiterState::new(
                tokio::time::Instant::now(),
            ))),
            metrics,
        }
    }

    pub(crate) fn check(
        &self,
        headers: &axum::http::HeaderMap,
        peer: Option<crate::rest::PeerAddress>,
    ) -> Result<(), crate::rest::cashu::CashuRefusal> {
        let Some(crate::rest::PeerAddress(peer)) = peer else {
            tracing::error!(
                endpoint = self.endpoint.as_str(),
                "a rate limited request arrived with no peer address"
            );
            return Err(crate::rest::cashu::CashuRefusal::internal());
        };
        let lines = headers
            .get_all(features::forwarded::HEADER)
            .iter()
            .map(axum::http::HeaderValue::as_bytes);
        let client = features::forwarded::client_address(peer, lines, &self.trusted_proxies);
        assert_eq!(client, client.to_canonical());
        self.try_acquire(client).map_err(|refusal| {
            self.metrics.record_rejection(self.endpoint, refusal.scope);
            crate::rest::cashu::CashuRefusal::too_many_requests_after(
                refusal_detail(self.endpoint, refusal.scope),
                refusal.retry_after,
            )
        })
    }

    fn try_acquire(&self, client: std::net::IpAddr) -> Result<(), QuoteLimitRefusal> {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = tokio::time::Instant::now();
        self.try_acquire_locked(&mut state, client, now)
    }

    #[cfg(test)]
    fn try_acquire_at(
        &self,
        client: std::net::IpAddr,
        now: tokio::time::Instant,
    ) -> Result<(), QuoteLimitRefusal> {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        self.try_acquire_locked(&mut state, client, now)
    }

    fn try_acquire_locked(
        &self,
        state: &mut LimiterState,
        client: std::net::IpAddr,
        now: tokio::time::Instant,
    ) -> Result<(), QuoteLimitRefusal> {
        let client = features::forwarded::limit_key(client);
        assert_eq!(client, features::forwarded::limit_key(client));
        let entries_max = self.limits.per_ip_entries_max.get();
        assert!(entries_max <= PER_IP_ENTRIES_LIMIT_MAX.get());
        assert!(state.per_ip.len() <= entries_max);

        let bucket = state.refill_client(self.limits.per_ip, client, now);
        assert_eq!(state.per_ip.len(), state.by_full_at.len());
        if bucket.is_empty() {
            return Err(QuoteLimitRefusal {
                scope: telemetry::QuoteRateLimitScope::PerIp,
                retry_after: bucket.retry_after(self.limits.per_ip, now),
            });
        }

        state.global.refill(self.limits.global, now);
        if state.global.is_empty() {
            return Err(QuoteLimitRefusal {
                scope: telemetry::QuoteRateLimitScope::Global,
                retry_after: state.global.retry_after(self.limits.global, now),
            });
        }

        if !state.per_ip.contains_key(&client) {
            state.make_room(self.limits.per_ip, entries_max, now);
        }

        state.global.take(self.limits.global, now);
        state.take_client(self.limits.per_ip, client, now);
        assert_eq!(state.per_ip.len(), state.by_full_at.len());
        assert!(state.per_ip.len() <= entries_max);
        Ok(())
    }

    #[cfg(test)]
    fn tracked_ip_count(&self) -> usize {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).per_ip.len()
    }
}

pub(crate) async fn enforce(
    axum::extract::State(limiter): axum::extract::State<QuoteLimiter>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let peer = request.extensions().get::<crate::rest::PeerAddress>().copied();
    if let Err(refusal) = limiter.check(request.headers(), peer) {
        return axum::response::IntoResponse::into_response(refusal);
    }
    next.run(request).await
}

pub(crate) async fn enforce_beside_probes(
    limiter: axum::extract::State<QuoteLimiter>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if crate::rest::PROBE_PATHS.contains(&request.uri().path()) {
        return next.run(request).await;
    }
    enforce(limiter, request, next).await
}

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse as _;

    fn ip(text: &str) -> std::net::IpAddr {
        text.parse().unwrap()
    }

    fn no_proxies() -> std::sync::Arc<features::forwarded::TrustedProxies> {
        std::sync::Arc::new(features::forwarded::TrustedProxies::none())
    }

    fn endpoint_limits(
        per_ip_burst: u32,
        per_ip_refill_ms: u64,
        global_burst: u32,
        global_refill_ms: u64,
        per_ip_entries_max: usize,
    ) -> super::EndpointQuoteLimits {
        super::EndpointQuoteLimits::new(
            super::BucketConfig::new(
                std::num::NonZeroU32::new(per_ip_burst).unwrap(),
                std::time::Duration::from_millis(per_ip_refill_ms),
            ),
            super::BucketConfig::new(
                std::num::NonZeroU32::new(global_burst).unwrap(),
                std::time::Duration::from_millis(global_refill_ms),
            ),
            super::PerIpEntriesMax::new(std::num::NonZeroUsize::new(per_ip_entries_max).unwrap()),
        )
    }

    #[test]
    fn per_ip_throttling_refills_and_isolates_distinct_clients() {
        let limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MintQuote,
            endpoint_limits(2, 2_000, 10, 500, 16),
            no_proxies(),
        );
        let start = tokio::time::Instant::now();
        let alice = ip("203.0.113.10");
        let bob = ip("203.0.113.11");

        assert_eq!(limiter.try_acquire_at(alice, start), Ok(()));
        assert_eq!(limiter.try_acquire_at(alice, start), Ok(()));
        let refused = limiter.try_acquire_at(alice, start).unwrap_err();
        assert_eq!(refused.scope, telemetry::QuoteRateLimitScope::PerIp);
        assert_eq!(refused.retry_after.get(), 2);

        assert_eq!(limiter.try_acquire_at(bob, start), Ok(()));

        let partial = start + std::time::Duration::from_millis(500);
        let rounded_up = limiter.try_acquire_at(alice, partial).unwrap_err();
        assert_eq!(rounded_up.scope, telemetry::QuoteRateLimitScope::PerIp);
        assert_eq!(rounded_up.retry_after.get(), 2);

        let halfway = start + std::time::Duration::from_millis(1_100);
        let still_refused = limiter.try_acquire_at(alice, halfway).unwrap_err();
        assert_eq!(still_refused.scope, telemetry::QuoteRateLimitScope::PerIp);
        assert_eq!(still_refused.retry_after.get(), 1);

        let refilled = start + std::time::Duration::from_millis(2_000);
        assert_eq!(limiter.try_acquire_at(alice, refilled), Ok(()));
        let exhausted_again = limiter.try_acquire_at(alice, refilled).unwrap_err();
        assert_eq!(exhausted_again.scope, telemetry::QuoteRateLimitScope::PerIp);
    }

    #[test]
    fn global_throttling_caps_distinct_ips_without_consuming_per_ip_tokens() {
        let limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MeltQuote,
            endpoint_limits(2, 1_000, 3, 2_000, 16),
            no_proxies(),
        );
        let start = tokio::time::Instant::now();

        assert_eq!(limiter.try_acquire_at(ip("198.51.100.1"), start), Ok(()));
        assert_eq!(limiter.try_acquire_at(ip("198.51.100.2"), start), Ok(()));
        assert_eq!(limiter.try_acquire_at(ip("198.51.100.3"), start), Ok(()));

        let fourth = ip("198.51.100.4");
        let refused = limiter.try_acquire_at(fourth, start).unwrap_err();
        assert_eq!(refused.scope, telemetry::QuoteRateLimitScope::Global);
        assert_eq!(refused.retry_after.get(), 2);
        assert_eq!(limiter.tracked_ip_count(), 3);

        let refilled = start + std::time::Duration::from_millis(2_000);
        assert_eq!(limiter.try_acquire_at(fourth, refilled), Ok(()));

        let cleanup_limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MeltQuote,
            endpoint_limits(1, 100, 2, 1_000, 16),
            no_proxies(),
        );
        let first = ip("198.51.100.10");
        let second = ip("198.51.100.11");
        assert_eq!(cleanup_limiter.try_acquire_at(first, start), Ok(()));
        let later = start + std::time::Duration::from_millis(200);
        assert_eq!(cleanup_limiter.try_acquire_at(second, later), Ok(()));
        assert_eq!(cleanup_limiter.tracked_ip_count(), 2);
        let global_refused = cleanup_limiter.try_acquire_at(first, later).unwrap_err();
        assert_eq!(global_refused.scope, telemetry::QuoteRateLimitScope::Global);
        assert_eq!(cleanup_limiter.tracked_ip_count(), 1);
    }

    #[test]
    fn per_ip_map_evicts_idle_full_buckets_and_stays_bounded_under_ip_flood() {
        let limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MintQuote,
            endpoint_limits(1, 1_000, 100, 10, 3),
            no_proxies(),
        );
        let start = tokio::time::Instant::now();

        assert_eq!(limiter.try_acquire_at(ip("192.0.2.1"), start), Ok(()));
        assert_eq!(
            limiter.try_acquire_at(ip("192.0.2.2"), start + std::time::Duration::from_millis(100)),
            Ok(())
        );
        assert_eq!(
            limiter.try_acquire_at(ip("192.0.2.3"), start + std::time::Duration::from_millis(200)),
            Ok(())
        );
        assert_eq!(limiter.tracked_ip_count(), 3);

        let after_two_refilled = start + std::time::Duration::from_millis(1_150);
        assert_eq!(limiter.try_acquire_at(ip("192.0.2.4"), after_two_refilled), Ok(()));
        assert_eq!(limiter.tracked_ip_count(), 2);

        let burst_time = start + std::time::Duration::from_millis(1_160);
        for host in 10_u8..30_u8 {
            let client = std::net::IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, host));
            assert_eq!(limiter.try_acquire_at(client, burst_time), Ok(()));
            assert!(limiter.tracked_ip_count() <= 3);
        }
    }

    #[test]
    fn per_ip_map_evicts_closest_to_full_retains_throttled_and_preserves_existing_ip() {
        let start = tokio::time::Instant::now();
        for host in 1_u8..=20_u8 {
            let limiter = super::QuoteLimiter::new(
                telemetry::QuoteEndpoint::MintQuote,
                endpoint_limits(1, 10_000, 100, 10, 2),
                no_proxies(),
            );
            let oldest = std::net::IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, host));
            let newer = std::net::IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, host + 50));
            let incoming = std::net::IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, host + 100));

            assert_eq!(limiter.try_acquire_at(oldest, start), Ok(()));
            assert_eq!(
                limiter.try_acquire_at(newer, start + std::time::Duration::from_millis(10)),
                Ok(())
            );
            assert_eq!(
                limiter.try_acquire_at(incoming, start + std::time::Duration::from_millis(20)),
                Ok(())
            );
            assert_eq!(limiter.tracked_ip_count(), 2);
            let newer_refused = limiter
                .try_acquire_at(newer, start + std::time::Duration::from_millis(30))
                .unwrap_err();
            assert_eq!(newer_refused.scope, telemetry::QuoteRateLimitScope::PerIp);
            assert_eq!(
                limiter.try_acquire_at(oldest, start + std::time::Duration::from_millis(40)),
                Ok(())
            );
        }

        let burst_limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MintQuote,
            endpoint_limits(4, 10_000, 100, 10, 2),
            no_proxies(),
        );
        let attacker = ip("203.0.113.10");
        let casual = ip("203.0.113.20");
        let incoming = ip("203.0.113.30");
        for _ in 0..4 {
            assert_eq!(burst_limiter.try_acquire_at(attacker, start), Ok(()));
        }
        assert_eq!(
            burst_limiter.try_acquire_at(casual, start + std::time::Duration::from_millis(100)),
            Ok(())
        );
        assert_eq!(
            burst_limiter.try_acquire_at(incoming, start + std::time::Duration::from_millis(200)),
            Ok(())
        );
        let attacker_still_throttled = burst_limiter
            .try_acquire_at(attacker, start + std::time::Duration::from_millis(300))
            .unwrap_err();
        assert_eq!(attacker_still_throttled.scope, telemetry::QuoteRateLimitScope::PerIp);

        for host in 1_u8..=20_u8 {
            let tie_limiter = super::QuoteLimiter::new(
                telemetry::QuoteEndpoint::MintQuote,
                endpoint_limits(1, 10_000, 100, 10, 2),
                no_proxies(),
            );
            let lower = std::net::IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, host));
            let higher = std::net::IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, host + 50));
            let third = std::net::IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, host + 100));
            assert_eq!(tie_limiter.try_acquire_at(higher, start), Ok(()));
            assert_eq!(tie_limiter.try_acquire_at(lower, start), Ok(()));
            assert_eq!(tie_limiter.try_acquire_at(third, start), Ok(()));
            let higher_refused = tie_limiter.try_acquire_at(higher, start).unwrap_err();
            assert_eq!(higher_refused.scope, telemetry::QuoteRateLimitScope::PerIp);
            assert_eq!(tie_limiter.try_acquire_at(lower, start), Ok(()));
        }

        let limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MintQuote,
            endpoint_limits(2, 10_000, 10, 10, 2),
            no_proxies(),
        );
        let alice = ip("203.0.113.1");
        let bob = ip("203.0.113.2");
        assert_eq!(limiter.try_acquire_at(alice, start), Ok(()));
        assert_eq!(
            limiter.try_acquire_at(bob, start + std::time::Duration::from_millis(10)),
            Ok(())
        );
        assert_eq!(limiter.tracked_ip_count(), 2);
        assert_eq!(
            limiter.try_acquire_at(bob, start + std::time::Duration::from_millis(20)),
            Ok(())
        );
        assert_eq!(limiter.tracked_ip_count(), 2);
    }

    fn scan_and_make_room(
        model: &mut std::collections::HashMap<std::net::IpAddr, super::DrainingBucket>,
        config: super::BucketConfig,
        entries_max: usize,
        now: tokio::time::Instant,
    ) {
        model.retain(|_, bucket| {
            matches!(bucket.refill(config, now), super::TokenBucket::Draining(_))
        });
        if model.len() < entries_max {
            return;
        }
        let closest = *model
            .iter()
            .min_by_key(|&(ip, bucket)| {
                let missing = u128::from(config.burst.get() - bucket.tokens);
                let elapsed = now.saturating_duration_since(bucket.last_refill).as_nanos();
                (missing * config.refill_interval.as_nanos() - elapsed, *ip)
            })
            .unwrap()
            .0;
        model.remove(&closest);
    }

    #[test]
    fn indexed_eviction_tracks_the_same_ips_as_a_full_scan() {
        const ENTRIES_MAX: usize = 8;
        const STEPS: u32 = 20_000;

        let limits = endpoint_limits(3, 100, u32::MAX, 1, ENTRIES_MAX);
        let limiter =
            super::QuoteLimiter::new(telemetry::QuoteEndpoint::MintQuote, limits, no_proxies());
        let mut model = std::collections::HashMap::new();
        let mut now = tokio::time::Instant::now();
        let mut random = 276_u32;
        let mut next = |bound: u32| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 16) % bound
        };
        let (mut refusals, mut evictions) = (0_u32, 0_u32);
        for _ in 0..STEPS {
            let pause = if next(50) == 0 { next(400) } else { next(4) * 5 };
            now += std::time::Duration::from_millis(u64::from(pause));
            let client = std::net::IpAddr::V4(std::net::Ipv4Addr::from_bits(next(14)));

            let bucket = model
                .remove(&client)
                .map_or(super::TokenBucket::Full, |bucket: super::DrainingBucket| {
                    bucket.refill(limits.per_ip(), now)
                });
            let taken = match bucket {
                super::TokenBucket::Full => {
                    if model.len() >= ENTRIES_MAX {
                        evictions += 1;
                        scan_and_make_room(&mut model, limits.per_ip(), ENTRIES_MAX, now);
                    }
                    Some(super::DrainingBucket::from_full_take(limits.per_ip(), now))
                },
                super::TokenBucket::Draining(mut draining) if draining.tokens > 0 => {
                    draining.take();
                    Some(draining)
                },
                super::TokenBucket::Draining(empty) => {
                    refusals += 1;
                    model.insert(client, empty);
                    None
                },
            };
            assert_eq!(limiter.try_acquire_at(client, now).is_ok(), taken.is_some());
            model.extend(taken.map(|bucket| (client, bucket)));

            let state = limiter.state.lock().unwrap();
            let tracked: std::collections::BTreeSet<_> = state.per_ip.keys().collect();
            assert_eq!(tracked, model.keys().collect());
            let index: std::collections::BTreeSet<_> = state
                .per_ip
                .iter()
                .map(|(&ip, bucket)| (bucket.full_at(limits.per_ip(), state.epoch), ip))
                .collect();
            assert_eq!(index, state.by_full_at);
        }
        assert!(refusals > 100, "{refusals} refusals");
        assert!(evictions > 100, "{evictions} evictions");
    }

    #[test]
    fn full_at_is_exact_on_both_sides_of_the_epoch_and_at_extreme_limits() {
        let config = endpoint_limits(3, 100, 3, 100, 1).per_ip();
        let earlier = tokio::time::Instant::now();
        let later = earlier + std::time::Duration::from_nanos(7);
        let bucket = super::DrainingBucket { tokens: 1, last_refill: later };
        assert_eq!(bucket.full_at(config, earlier), super::EpochNanos(200_000_007));
        let bucket = super::DrainingBucket { tokens: 1, last_refill: earlier };
        assert_eq!(bucket.full_at(config, later), super::EpochNanos(199_999_993));

        let extreme = super::BucketConfig::new(std::num::NonZeroU32::MAX, std::time::Duration::MAX);
        let limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MintQuote,
            super::EndpointQuoteLimits::new(
                extreme,
                extreme,
                super::PerIpEntriesMax::new(std::num::NonZeroUsize::new(2).unwrap()),
            ),
            no_proxies(),
        );
        let drained = ip("203.0.113.1");
        let casual = ip("203.0.113.2");
        let incoming = ip("203.0.113.3");
        for client in [drained, drained, casual, incoming] {
            assert_eq!(limiter.try_acquire_at(client, later), Ok(()));
        }
        let state = limiter.state.lock().unwrap();
        assert!(state.per_ip.contains_key(&drained));
        assert!(!state.per_ip.contains_key(&casual));
        assert!(state.per_ip.contains_key(&incoming));
    }

    fn eviction_nanos_at_capacity(entries_max: u32) -> u128 {
        const ROUNDS: u32 = 5;
        const EVICTIONS_PER_ROUND: u32 = 200;

        let limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MintQuote,
            endpoint_limits(10, 2_000, u32::MAX, 500, usize::try_from(entries_max).unwrap()),
            no_proxies(),
        );
        let start = tokio::time::Instant::now();
        let acquire = |sequence: u32| {
            let client = std::net::IpAddr::V4(std::net::Ipv4Addr::from_bits(sequence));
            let now = start + std::time::Duration::from_nanos(u64::from(sequence));
            assert_eq!(limiter.try_acquire_at(client, now), Ok(()));
        };
        (0..entries_max).for_each(acquire);
        let fastest = (0..ROUNDS)
            .map(|round| {
                let first = entries_max + round * EVICTIONS_PER_ROUND;
                let begun = std::time::Instant::now();
                (first..first + EVICTIONS_PER_ROUND).for_each(acquire);
                begun.elapsed()
            })
            .min()
            .unwrap();
        assert_eq!(limiter.tracked_ip_count(), usize::try_from(entries_max).unwrap());
        fastest.as_nanos() / u128::from(EVICTIONS_PER_ROUND)
    }

    #[test]
    fn eviction_at_capacity_does_not_scan_every_tracked_ip() {
        const ENTRIES_RATIO: u32 = 128;
        const TIME_RATIO_MAX: u128 = 16;

        let large = u32::try_from(super::PER_IP_ENTRIES_LIMIT_MAX.get()).unwrap();
        let small_nanos = eviction_nanos_at_capacity(large / ENTRIES_RATIO);
        let large_nanos = eviction_nanos_at_capacity(large);
        assert!(
            large_nanos < small_nanos * TIME_RATIO_MAX,
            "{ENTRIES_RATIO} times the entries took {small_nanos} ns, then {large_nanos} ns"
        );
    }

    #[tokio::test]
    async fn check_extracts_trusted_proxy_ip_ignores_untrusted_and_rejects_missing_peer() {
        let trusted: std::sync::Arc<features::forwarded::TrustedProxies> =
            std::sync::Arc::new("127.0.0.1/32".parse().unwrap());
        let limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MintQuote,
            endpoint_limits(1, 5_000, 10, 500, 16),
            trusted,
        );

        let missing_peer =
            limiter.check(&axum::http::HeaderMap::new(), None).unwrap_err().into_response();
        assert_eq!(missing_peer.status(), axum::http::StatusCode::INTERNAL_SERVER_ERROR);

        let mut headers_a = axum::http::HeaderMap::new();
        headers_a.insert("x-forwarded-for", "203.0.113.50".parse().unwrap());
        let mut headers_b = axum::http::HeaderMap::new();
        headers_b.insert("x-forwarded-for", "203.0.113.51".parse().unwrap());
        let proxy_peer = Some(crate::rest::PeerAddress(ip("127.0.0.1")));

        assert!(limiter.check(&headers_a, proxy_peer).is_ok());
        assert!(limiter.check(&headers_b, proxy_peer).is_ok());

        let throttled = limiter.check(&headers_a, proxy_peer).unwrap_err().into_response();
        assert_eq!(throttled.status(), axum::http::StatusCode::TOO_MANY_REQUESTS);
        assert!(throttled.headers().get(axum::http::header::RETRY_AFTER).is_some());
        let body = axum::body::to_bytes(throttled.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "detail": "too many mint quote requests from this address, try again",
                "code": crate::rest::cashu::GENERIC_ERROR_CODE,
            })
        );

        let untrusted_limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MeltQuote,
            endpoint_limits(1, 5_000, 10, 500, 16),
            no_proxies(),
        );
        assert!(untrusted_limiter.check(&headers_a, proxy_peer).is_ok());
        let ignored_xff =
            untrusted_limiter.check(&headers_b, proxy_peer).unwrap_err().into_response();
        assert_eq!(ignored_xff.status(), axum::http::StatusCode::TOO_MANY_REQUESTS);
    }

    #[test]
    fn quote_limits_validation_rejects_zero_refill_excess_entries_and_per_ip_exceeding_global() {
        let zero_err =
            super::BucketConfig::try_new(std::num::NonZeroU32::MIN, std::time::Duration::ZERO)
                .unwrap_err();
        assert_eq!(zero_err, super::BucketConfigError::ZeroRefillInterval);
        assert_eq!(zero_err.to_string(), "refill interval must be non-zero");

        let at_limit = super::PerIpEntriesMax::try_new(super::PER_IP_ENTRIES_LIMIT_MAX).unwrap();
        assert_eq!(at_limit.get(), super::PER_IP_ENTRIES_LIMIT_MAX.get());
        let over_limit =
            std::num::NonZeroUsize::new(super::PER_IP_ENTRIES_LIMIT_MAX.get() + 1).unwrap();
        let entries_err = super::PerIpEntriesMax::try_new(over_limit).unwrap_err();
        assert_eq!(
            entries_err,
            super::PerIpEntriesError::ExceedsMax { max: super::PER_IP_ENTRIES_LIMIT_MAX }
        );
        assert_eq!(entries_err.to_string(), format!("at most {}", super::PER_IP_ENTRIES_LIMIT_MAX));

        let big = super::BucketConfig::new(
            std::num::NonZeroU32::new(5).unwrap(),
            std::time::Duration::from_secs(1),
        );
        let small = super::BucketConfig::new(
            std::num::NonZeroU32::new(4).unwrap(),
            std::time::Duration::from_secs(1),
        );
        let min_entries = super::PerIpEntriesMax::new(std::num::NonZeroUsize::MIN);
        let burst_err = super::EndpointQuoteLimits::try_new(big, small, min_entries).unwrap_err();
        assert_eq!(burst_err, super::EndpointQuoteLimitsError::PerIpBurstExceedsGlobal);
        assert_eq!(burst_err.to_string(), "per-IP burst must not exceed global burst");
        assert_eq!(
            super::EndpointQuoteLimits::try_new(small, small, min_entries),
            Ok(super::EndpointQuoteLimits::new(small, small, min_entries))
        );
    }

    #[tokio::test]
    async fn enforce_middleware_forwards_allowed_and_short_circuits_throttled() {
        use axum::handler::Handler as _;
        use tower::ServiceExt as _;

        let limiter = super::QuoteLimiter::new(
            telemetry::QuoteEndpoint::MintQuote,
            endpoint_limits(1, 5_000, 10, 500, 16),
            no_proxies(),
        );
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let handler_calls = std::sync::Arc::clone(&calls);
        let router = axum::Router::new().route(
            "/v1/mint/quote/bolt11",
            axum::routing::post(
                (move || {
                    let handler_calls = std::sync::Arc::clone(&handler_calls);
                    async move {
                        handler_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        axum::http::StatusCode::CREATED
                    }
                })
                .layer(axum::middleware::from_fn_with_state(limiter, super::enforce)),
            ),
        );

        let peer = crate::rest::PeerAddress(ip("203.0.113.9"));
        let mut first = axum::http::Request::post("/v1/mint/quote/bolt11")
            .body(axum::body::Body::empty())
            .unwrap();
        first.extensions_mut().insert(peer);
        let response = router.clone().oneshot(first).await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::CREATED);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        let mut second = axum::http::Request::post("/v1/mint/quote/bolt11")
            .body(axum::body::Body::empty())
            .unwrap();
        second.extensions_mut().insert(peer);
        let throttled = router.oneshot(second).await.unwrap();
        assert_eq!(throttled.status(), axum::http::StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
