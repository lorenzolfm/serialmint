const WARN_INTERVAL: std::time::Duration = std::time::Duration::from_mins(1);

const _: () = assert!(!WARN_INTERVAL.is_zero());

pub(super) struct Rejections {
    listener: telemetry::Listener,
    metrics: telemetry::ListenerRejectionMetrics,
    per_ip_cap: Throttle,
    peer_addr_unavailable: Throttle,
}

impl Rejections {
    pub(super) fn new(
        listener: telemetry::Listener,
        meter: &opentelemetry::metrics::Meter,
    ) -> Self {
        Self {
            listener,
            metrics: telemetry::ListenerRejectionMetrics::counted_from_zero(meter, listener),
            per_ip_cap: Throttle::default(),
            peer_addr_unavailable: Throttle::default(),
        }
    }

    pub(super) fn per_ip_cap(&mut self, peer: std::net::IpAddr) {
        let reason = telemetry::ListenerRejectionReason::PerIpCap;
        self.metrics.record_rejection(reason);
        if let Some(suppressed) = self.per_ip_cap.try_take(tokio::time::Instant::now()) {
            tracing::warn!(
                listener = self.listener.as_str(),
                reason = reason.as_str(),
                peer = %peer.to_canonical(),
                suppressed,
                "a connection past its address's cap was closed: if the peer is a proxy, list its \
                 network in TRUSTED_PROXIES"
            );
        }
    }

    pub(super) fn peer_addr_unavailable(&mut self, error: &std::io::Error) {
        let reason = telemetry::ListenerRejectionReason::PeerAddrUnavailable;
        self.metrics.record_rejection(reason);
        if let Some(suppressed) = self.peer_addr_unavailable.try_take(tokio::time::Instant::now()) {
            tracing::warn!(
                listener = self.listener.as_str(),
                reason = reason.as_str(),
                %error,
                suppressed,
                "a connection with no peer address was closed"
            );
        }
    }
}

#[derive(Default)]
struct Throttle {
    warned_at: Option<tokio::time::Instant>,
    suppressed: u64,
}

impl Throttle {
    fn try_take(&mut self, now: tokio::time::Instant) -> Option<u64> {
        if let Some(warned_at) = self.warned_at
            && now.saturating_duration_since(warned_at) < WARN_INTERVAL
        {
            self.suppressed += 1;
            return None;
        }
        self.warned_at = Some(now);
        Some(std::mem::take(&mut self.suppressed))
    }
}

#[cfg(test)]
mod tests {
    const PEER: std::net::IpAddr = std::net::IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 7));

    fn per_ip_cap_line(listener: &str, peer: &str, suppressed: u64) -> String {
        format!(
            " WARN serialmint::serve::rejections: a connection past its address's cap was closed: \
             if the peer is a proxy, list its network in TRUSTED_PROXIES listener=\"{listener}\" \
             reason=\"per_ip_cap\" peer={peer} suppressed={suppressed}"
        )
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_rejections_are_all_counted_and_warned_of_once_per_interval() {
        let observed = crate::testing::Observed::start();
        let mut rejections =
            crate::serve::rejections::Rejections::new(telemetry::Listener::Rest, &observed.meter());

        for _ in 0..100 {
            rejections.per_ip_cap(PEER);
        }
        assert_eq!(observed.warnings(), [per_ip_cap_line("rest", "192.0.2.7", 0)]);

        let last_moment = std::time::Duration::from_millis(1);
        let nearly = crate::serve::rejections::WARN_INTERVAL.checked_sub(last_moment).unwrap();
        tokio::time::advance(nearly).await;
        rejections.per_ip_cap(PEER);
        assert_eq!(observed.warnings().len(), 1);

        tokio::time::advance(last_moment).await;
        rejections.per_ip_cap(PEER);
        rejections.per_ip_cap(PEER);
        tokio::time::advance(crate::serve::rejections::WARN_INTERVAL).await;
        rejections.per_ip_cap(PEER);
        assert_eq!(
            observed.warnings(),
            [0, 100, 1].map(|suppressed| per_ip_cap_line("rest", "192.0.2.7", suppressed))
        );
        assert_eq!(observed.rejected("rest", "per_ip_cap"), 104);
        assert_eq!(observed.rejected("rest", "peer_addr_unavailable"), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn each_listener_and_reason_has_a_warning_of_its_own() {
        let observed = crate::testing::Observed::start();
        let meter = observed.meter();
        let rejections = |listener| crate::serve::rejections::Rejections::new(listener, &meter);
        let mut grpc = rejections(telemetry::Listener::Grpc);
        let mut admin_grpc = rejections(telemetry::Listener::AdminGrpc);

        let error = std::io::Error::other("no peer");
        for _ in 0..2 {
            grpc.peer_addr_unavailable(&error);
            grpc.per_ip_cap(PEER);
            admin_grpc.per_ip_cap(PEER);
        }

        let unavailable = " WARN serialmint::serve::rejections: a connection with no peer address \
                           was closed listener=\"grpc\" reason=\"peer_addr_unavailable\" \
                           error=no peer suppressed=0";
        assert_eq!(
            observed.warnings(),
            [
                unavailable.to_owned(),
                per_ip_cap_line("grpc", "192.0.2.7", 0),
                per_ip_cap_line("admin_grpc", "192.0.2.7", 0),
            ]
        );
        assert_eq!(observed.rejected("grpc", "peer_addr_unavailable"), 2);
        assert_eq!(observed.rejected("grpc", "per_ip_cap"), 2);
        assert_eq!(observed.rejected("admin_grpc", "per_ip_cap"), 2);
        assert_eq!(observed.rejected("admin_grpc", "peer_addr_unavailable"), 0);
    }

    #[tokio::test]
    async fn an_ipv4_mapped_peer_is_warned_of_as_the_ipv4_that_trusted_proxies_takes() {
        let observed = crate::testing::Observed::start();
        let mut rejections =
            crate::serve::rejections::Rejections::new(telemetry::Listener::Grpc, &observed.meter());
        rejections.per_ip_cap("::ffff:192.0.2.7".parse().unwrap());
        assert_eq!(observed.warnings(), [per_ip_cap_line("grpc", "192.0.2.7", 0)]);
    }
}
