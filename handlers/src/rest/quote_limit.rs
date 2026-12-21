pub const RATE_LIMITED_METRIC: &str = telemetry::QUOTE_RATE_LIMITED_METRIC;

pub const MINT_PER_IP_BURST_DEFAULT: std::num::NonZeroU32 = std::num::NonZeroU32::new(10).unwrap();
pub const MINT_PER_IP_REFILL_MILLIS_DEFAULT: std::num::NonZeroU64 =
    std::num::NonZeroU64::new(2_000).unwrap();
pub const MINT_GLOBAL_BURST_DEFAULT: std::num::NonZeroU32 = std::num::NonZeroU32::new(20).unwrap();
pub const MINT_GLOBAL_REFILL_MILLIS_DEFAULT: std::num::NonZeroU64 =
    std::num::NonZeroU64::new(500).unwrap();

pub const MELT_PER_IP_BURST_DEFAULT: std::num::NonZeroU32 = std::num::NonZeroU32::new(20).unwrap();
pub const MELT_PER_IP_REFILL_MILLIS_DEFAULT: std::num::NonZeroU64 =
    std::num::NonZeroU64::new(1_000).unwrap();
pub const MELT_GLOBAL_BURST_DEFAULT: std::num::NonZeroU32 = std::num::NonZeroU32::new(40).unwrap();
pub const MELT_GLOBAL_REFILL_MILLIS_DEFAULT: std::num::NonZeroU64 =
    std::num::NonZeroU64::new(250).unwrap();

pub const PER_IP_ENTRIES_MAX_DEFAULT: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(4_096).unwrap();

const CLEANUP_ROWS_PER_HOUR_MAX: u64 = 25_000;
const MILLIS_PER_HOUR: u64 = 3_600_000;

const _: () =
    assert!(MILLIS_PER_HOUR / MINT_GLOBAL_REFILL_MILLIS_DEFAULT.get() < CLEANUP_ROWS_PER_HOUR_MAX);
const _: () =
    assert!(MILLIS_PER_HOUR / MELT_GLOBAL_REFILL_MILLIS_DEFAULT.get() < CLEANUP_ROWS_PER_HOUR_MAX);
const _: () =
    assert!(MINT_GLOBAL_REFILL_MILLIS_DEFAULT.get() > MELT_GLOBAL_REFILL_MILLIS_DEFAULT.get());
const _: () = assert!(MINT_PER_IP_BURST_DEFAULT.get() <= MINT_GLOBAL_BURST_DEFAULT.get());
const _: () = assert!(MELT_PER_IP_BURST_DEFAULT.get() <= MELT_GLOBAL_BURST_DEFAULT.get());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuoteLimitsError {
    ZeroRefillInterval,
    PerIpBurstExceedsGlobal,
}

impl std::fmt::Display for QuoteLimitsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ZeroRefillInterval => formatter.write_str("refill interval must be non-zero"),
            Self::PerIpBurstExceedsGlobal => {
                formatter.write_str("per-IP burst must not exceed global burst")
            },
        }
    }
}

impl std::error::Error for QuoteLimitsError {}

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
    ) -> Result<Self, QuoteLimitsError> {
        if refill_interval.is_zero() {
            return Err(QuoteLimitsError::ZeroRefillInterval);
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
    per_ip_entries_max: std::num::NonZeroUsize,
}

impl EndpointQuoteLimits {
    #[must_use]
    pub const fn new(
        per_ip: BucketConfig,
        global: BucketConfig,
        per_ip_entries_max: std::num::NonZeroUsize,
    ) -> Self {
        assert!(per_ip.burst.get() <= global.burst.get());
        Self { per_ip, global, per_ip_entries_max }
    }

    pub const fn try_new(
        per_ip: BucketConfig,
        global: BucketConfig,
        per_ip_entries_max: std::num::NonZeroUsize,
    ) -> Result<Self, QuoteLimitsError> {
        if per_ip.burst.get() > global.burst.get() {
            return Err(QuoteLimitsError::PerIpBurstExceedsGlobal);
        }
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
    pub const fn per_ip_entries_max(self) -> std::num::NonZeroUsize {
        self.per_ip_entries_max
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuoteLimits {
    pub mint: EndpointQuoteLimits,
    pub melt: EndpointQuoteLimits,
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
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuoteEndpoint {
    MintQuote,
    MeltQuote,
}

impl QuoteEndpoint {
    const fn as_str(self) -> &'static str {
        match self {
            Self::MintQuote => "mint_quote",
            Self::MeltQuote => "melt_quote",
        }
    }

    const fn refusal_detail(self, scope: LimitScope) -> &'static str {
        match (self, scope) {
            (Self::MintQuote, LimitScope::PerIp) => {
                "too many mint quote requests from this address, try again"
            },
            (Self::MintQuote, LimitScope::Global) => "too many mint quote requests, try again",
            (Self::MeltQuote, LimitScope::PerIp) => {
                "too many melt quote requests from this address, try again"
            },
            (Self::MeltQuote, LimitScope::Global) => "too many melt quote requests, try again",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LimitScope {
    PerIp,
    Global,
}

impl LimitScope {
    const fn as_str(self) -> &'static str {
        match self {
            Self::PerIp => "per_ip",
            Self::Global => "global",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QuoteLimitRefusal {
    scope: LimitScope,
    retry_after: std::num::NonZeroU64,
}

#[derive(Clone, Copy, Debug)]
enum TokenBucket {
    Full,
    Draining { tokens: u32, last_refill: tokio::time::Instant },
}

impl TokenBucket {
    const fn new() -> Self {
        Self::Full
    }

    const fn is_full(self) -> bool {
        matches!(self, Self::Full)
    }

    const fn is_empty(self) -> bool {
        matches!(self, Self::Draining { tokens: 0, .. })
    }

    fn refill(&mut self, config: BucketConfig, now: tokio::time::Instant) {
        let Self::Draining { mut tokens, mut last_refill } = *self else {
            return;
        };
        assert!(tokens < config.burst.get());
        let elapsed = now.saturating_duration_since(last_refill);
        let interval_nanos = config.refill_interval.as_nanos();
        assert!(interval_nanos > 0);
        let gained = elapsed.as_nanos() / interval_nanos;
        let missing = u128::from(config.burst.get() - tokens);
        if gained >= missing {
            *self = Self::Full;
            return;
        }
        let gained_u32 =
            u32::try_from(gained).unwrap_or_else(|_| unreachable!("gained < burst fits in u32"));
        let consumed = config.refill_interval.checked_mul(gained_u32).unwrap_or_else(|| {
            unreachable!("gained * refill_interval <= elapsed fits in Duration")
        });
        assert!(consumed <= elapsed);
        tokens += gained_u32;
        last_refill += consumed;
        assert!(tokens < config.burst.get());
        *self = Self::Draining { tokens, last_refill };
    }

    fn take(&mut self, config: BucketConfig, now: tokio::time::Instant) {
        match *self {
            Self::Full => {
                *self = Self::Draining { tokens: config.burst.get() - 1, last_refill: now };
            },
            Self::Draining { tokens, last_refill } => {
                assert!(tokens > 0);
                *self = Self::Draining { tokens: tokens - 1, last_refill };
            },
        }
    }

    fn retry_after(self, config: BucketConfig, now: tokio::time::Instant) -> std::num::NonZeroU64 {
        let Self::Draining { tokens: 0, last_refill } = self else {
            unreachable!("retry_after is only computed for an empty bucket");
        };
        let elapsed = now.saturating_duration_since(last_refill);
        let remaining = config.refill_interval.saturating_sub(elapsed);
        retry_after_seconds(remaining)
    }

    const fn last_refill(self) -> Option<tokio::time::Instant> {
        match self {
            Self::Full => None,
            Self::Draining { last_refill, .. } => Some(last_refill),
        }
    }
}

fn retry_after_seconds(wait: std::time::Duration) -> std::num::NonZeroU64 {
    let whole = wait.as_secs();
    let rounded = if wait.subsec_nanos() > 0 { whole.saturating_add(1) } else { whole };
    std::num::NonZeroU64::new(rounded).unwrap_or(std::num::NonZeroU64::MIN)
}

struct LimiterState {
    global: TokenBucket,
    per_ip: std::collections::HashMap<std::net::IpAddr, TokenBucket>,
}

#[derive(Clone)]
pub(crate) struct QuoteLimiter {
    endpoint: QuoteEndpoint,
    limits: EndpointQuoteLimits,
    state: std::sync::Arc<std::sync::Mutex<LimiterState>>,
    metrics: telemetry::QuoteRateLimitMetrics,
}

impl QuoteLimiter {
    pub(crate) fn new(endpoint: QuoteEndpoint, limits: EndpointQuoteLimits) -> Self {
        let metrics = telemetry::QuoteRateLimitMetrics::new(&telemetry::meter());
        Self {
            endpoint,
            limits,
            state: std::sync::Arc::new(std::sync::Mutex::new(LimiterState {
                global: TokenBucket::new(),
                per_ip: std::collections::HashMap::new(),
            })),
            metrics,
        }
    }

    pub(crate) fn check(
        &self,
        headers: &axum::http::HeaderMap,
        peer: Option<axum::extract::Extension<crate::rest::PeerAddress>>,
        trusted_proxies: &features::forwarded::TrustedProxies,
    ) -> Result<(), crate::rest::cashu::CashuRefusal> {
        let Some(axum::extract::Extension(crate::rest::PeerAddress(peer))) = peer else {
            tracing::error!(
                endpoint = self.endpoint.as_str(),
                "a quote request arrived with no peer address"
            );
            return Err(crate::rest::cashu::CashuRefusal::internal());
        };
        let lines = headers
            .get_all(features::forwarded::HEADER)
            .iter()
            .map(axum::http::HeaderValue::as_bytes);
        let client = features::forwarded::client_address(peer, lines, trusted_proxies);
        self.try_acquire_at(client, tokio::time::Instant::now()).map_err(|refusal| {
            self.metrics.record_rejection(self.endpoint.as_str(), refusal.scope.as_str());
            crate::rest::cashu::CashuRefusal::too_many_requests_after(
                self.endpoint.refusal_detail(refusal.scope),
                refusal.retry_after,
            )
        })
    }

    fn try_acquire_at(
        &self,
        client: std::net::IpAddr,
        now: tokio::time::Instant,
    ) -> Result<(), QuoteLimitRefusal> {
        let client = client.to_canonical();
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let existing_full = if let Some(bucket) = state.per_ip.get_mut(&client) {
            bucket.refill(self.limits.per_ip, now);
            if bucket.is_empty() {
                return Err(QuoteLimitRefusal {
                    scope: LimitScope::PerIp,
                    retry_after: bucket.retry_after(self.limits.per_ip, now),
                });
            }
            bucket.is_full()
        } else {
            false
        };

        state.global.refill(self.limits.global, now);
        if state.global.is_empty() {
            if existing_full {
                let removed = state.per_ip.remove(&client);
                assert!(removed.is_some());
            }
            return Err(QuoteLimitRefusal {
                scope: LimitScope::Global,
                retry_after: state.global.retry_after(self.limits.global, now),
            });
        }

        if !state.per_ip.contains_key(&client)
            && state.per_ip.len() >= self.limits.per_ip_entries_max.get()
        {
            let per_ip_config = self.limits.per_ip;
            state.per_ip.retain(|_, bucket| {
                bucket.refill(per_ip_config, now);
                !bucket.is_full()
            });
            if state.per_ip.len() >= self.limits.per_ip_entries_max.get() {
                let stalest = state
                    .per_ip
                    .iter()
                    .min_by_key(|(_, bucket)| bucket.last_refill())
                    .map(|(ip, _)| *ip);
                let Some(evict) = stalest else {
                    unreachable!("per_ip map is non-empty when at capacity");
                };
                let removed = state.per_ip.remove(&evict);
                assert!(removed.is_some());
            }
            assert!(state.per_ip.len() < self.limits.per_ip_entries_max.get());
        }

        state.global.take(self.limits.global, now);
        state.per_ip.entry(client).or_insert_with(TokenBucket::new).take(self.limits.per_ip, now);
        assert!(state.per_ip.len() <= self.limits.per_ip_entries_max.get());
        Ok(())
    }

    #[cfg(test)]
    fn tracked_ip_count(&self) -> usize {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).per_ip.len()
    }
}

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse as _;

    fn ip(text: &str) -> std::net::IpAddr {
        text.parse().unwrap()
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
            std::num::NonZeroUsize::new(per_ip_entries_max).unwrap(),
        )
    }

    #[test]
    fn per_ip_throttling_refills_and_isolates_distinct_clients() {
        let limiter = super::QuoteLimiter::new(
            super::QuoteEndpoint::MintQuote,
            endpoint_limits(2, 2_000, 10, 500, 16),
        );
        let start = tokio::time::Instant::now();
        let alice = ip("203.0.113.10");
        let bob = ip("203.0.113.11");

        assert_eq!(limiter.try_acquire_at(alice, start), Ok(()));
        assert_eq!(limiter.try_acquire_at(alice, start), Ok(()));
        let refused = limiter.try_acquire_at(alice, start).unwrap_err();
        assert_eq!(refused.scope, super::LimitScope::PerIp);
        assert_eq!(refused.retry_after.get(), 2);

        assert_eq!(limiter.try_acquire_at(bob, start), Ok(()));

        let partial = start + std::time::Duration::from_millis(500);
        let rounded_up = limiter.try_acquire_at(alice, partial).unwrap_err();
        assert_eq!(rounded_up.scope, super::LimitScope::PerIp);
        assert_eq!(rounded_up.retry_after.get(), 2);

        let halfway = start + std::time::Duration::from_millis(1_100);
        let still_refused = limiter.try_acquire_at(alice, halfway).unwrap_err();
        assert_eq!(still_refused.scope, super::LimitScope::PerIp);
        assert_eq!(still_refused.retry_after.get(), 1);

        let refilled = start + std::time::Duration::from_millis(2_000);
        assert_eq!(limiter.try_acquire_at(alice, refilled), Ok(()));
        let exhausted_again = limiter.try_acquire_at(alice, refilled).unwrap_err();
        assert_eq!(exhausted_again.scope, super::LimitScope::PerIp);
    }

    #[test]
    fn global_throttling_caps_distinct_ips_without_consuming_per_ip_tokens() {
        let limiter = super::QuoteLimiter::new(
            super::QuoteEndpoint::MeltQuote,
            endpoint_limits(2, 1_000, 3, 2_000, 16),
        );
        let start = tokio::time::Instant::now();

        assert_eq!(limiter.try_acquire_at(ip("198.51.100.1"), start), Ok(()));
        assert_eq!(limiter.try_acquire_at(ip("198.51.100.2"), start), Ok(()));
        assert_eq!(limiter.try_acquire_at(ip("198.51.100.3"), start), Ok(()));

        let fourth = ip("198.51.100.4");
        let refused = limiter.try_acquire_at(fourth, start).unwrap_err();
        assert_eq!(refused.scope, super::LimitScope::Global);
        assert_eq!(refused.retry_after.get(), 2);
        assert_eq!(limiter.tracked_ip_count(), 3);

        let refilled = start + std::time::Duration::from_millis(2_000);
        assert_eq!(limiter.try_acquire_at(fourth, refilled), Ok(()));

        let cleanup_limiter = super::QuoteLimiter::new(
            super::QuoteEndpoint::MeltQuote,
            endpoint_limits(1, 100, 2, 1_000, 16),
        );
        let first = ip("198.51.100.10");
        let second = ip("198.51.100.11");
        assert_eq!(cleanup_limiter.try_acquire_at(first, start), Ok(()));
        let later = start + std::time::Duration::from_millis(200);
        assert_eq!(cleanup_limiter.try_acquire_at(second, later), Ok(()));
        assert_eq!(cleanup_limiter.tracked_ip_count(), 2);
        let global_refused = cleanup_limiter.try_acquire_at(first, later).unwrap_err();
        assert_eq!(global_refused.scope, super::LimitScope::Global);
        assert_eq!(cleanup_limiter.tracked_ip_count(), 1);
    }

    #[test]
    fn per_ip_map_evicts_idle_full_buckets_and_stays_bounded_under_ip_flood() {
        let limiter = super::QuoteLimiter::new(
            super::QuoteEndpoint::MintQuote,
            endpoint_limits(1, 1_000, 100, 10, 3),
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
    fn per_ip_map_evicts_stalest_entry_and_preserves_existing_ip_at_capacity() {
        let start = tokio::time::Instant::now();
        for host in 1_u8..=20_u8 {
            let limiter = super::QuoteLimiter::new(
                super::QuoteEndpoint::MintQuote,
                endpoint_limits(1, 10_000, 100, 10, 2),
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
            assert_eq!(newer_refused.scope, super::LimitScope::PerIp);
            assert_eq!(
                limiter.try_acquire_at(oldest, start + std::time::Duration::from_millis(40)),
                Ok(())
            );
        }

        let limiter = super::QuoteLimiter::new(
            super::QuoteEndpoint::MintQuote,
            endpoint_limits(2, 10_000, 10, 10, 2),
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

    #[tokio::test]
    async fn check_extracts_trusted_proxy_ip_ignores_untrusted_and_rejects_missing_peer() {
        let limiter = super::QuoteLimiter::new(
            super::QuoteEndpoint::MintQuote,
            endpoint_limits(1, 5_000, 10, 500, 16),
        );
        let trusted: features::forwarded::TrustedProxies = "127.0.0.1/32".parse().unwrap();
        let none = features::forwarded::TrustedProxies::none();

        let missing_peer =
            limiter.check(&axum::http::HeaderMap::new(), None, &none).unwrap_err().into_response();
        assert_eq!(missing_peer.status(), axum::http::StatusCode::INTERNAL_SERVER_ERROR);

        let mut headers_a = axum::http::HeaderMap::new();
        headers_a.insert("x-forwarded-for", "203.0.113.50".parse().unwrap());
        let mut headers_b = axum::http::HeaderMap::new();
        headers_b.insert("x-forwarded-for", "203.0.113.51".parse().unwrap());
        let proxy_peer = Some(axum::extract::Extension(crate::rest::PeerAddress(ip("127.0.0.1"))));

        assert!(limiter.check(&headers_a, proxy_peer, &trusted).is_ok());
        assert!(limiter.check(&headers_b, proxy_peer, &trusted).is_ok());

        let throttled =
            limiter.check(&headers_a, proxy_peer, &trusted).unwrap_err().into_response();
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
            super::QuoteEndpoint::MeltQuote,
            endpoint_limits(1, 5_000, 10, 500, 16),
        );
        assert!(untrusted_limiter.check(&headers_a, proxy_peer, &none).is_ok());
        let ignored_xff =
            untrusted_limiter.check(&headers_b, proxy_peer, &none).unwrap_err().into_response();
        assert_eq!(ignored_xff.status(), axum::http::StatusCode::TOO_MANY_REQUESTS);
    }

    #[test]
    fn quote_limits_validation_rejects_zero_refill_and_per_ip_exceeding_global() {
        assert_eq!(
            super::BucketConfig::try_new(std::num::NonZeroU32::MIN, std::time::Duration::ZERO,),
            Err(super::QuoteLimitsError::ZeroRefillInterval)
        );
        let big = super::BucketConfig::new(
            std::num::NonZeroU32::new(5).unwrap(),
            std::time::Duration::from_secs(1),
        );
        let small = super::BucketConfig::new(
            std::num::NonZeroU32::new(4).unwrap(),
            std::time::Duration::from_secs(1),
        );
        assert_eq!(
            super::EndpointQuoteLimits::try_new(big, small, std::num::NonZeroUsize::MIN),
            Err(super::QuoteLimitsError::PerIpBurstExceedsGlobal)
        );
        assert_eq!(
            super::EndpointQuoteLimits::try_new(small, small, std::num::NonZeroUsize::MIN),
            Ok(super::EndpointQuoteLimits::new(small, small, std::num::NonZeroUsize::MIN))
        );
        assert_eq!(super::QuoteEndpoint::MintQuote.as_str(), "mint_quote");
        assert_eq!(super::QuoteEndpoint::MeltQuote.as_str(), "melt_quote");
        assert_eq!(super::LimitScope::PerIp.as_str(), "per_ip");
        assert_eq!(super::LimitScope::Global.as_str(), "global");
    }
}
