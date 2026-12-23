pub(super) struct PeerConnections {
    connections_per_ip_max: std::num::NonZeroUsize,
    pub(super) active: std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, usize>>,
}

impl PeerConnections {
    pub(super) fn new(connections_per_ip_max: std::num::NonZeroUsize) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            connections_per_ip_max,
            active: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    pub(super) fn try_acquire(
        self: &std::sync::Arc<Self>,
        ip: std::net::IpAddr,
    ) -> Option<PeerPermit> {
        let ip = features::forwarded::limit_key(ip);
        let mut active = self.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = active.entry(ip).or_insert(0);
        if *count >= self.connections_per_ip_max.get() {
            return None;
        }
        *count += 1;
        Some(PeerPermit { peers: std::sync::Arc::clone(self), ip })
    }
}

pub(super) struct PeerPermit {
    peers: std::sync::Arc<PeerConnections>,
    ip: std::net::IpAddr,
}

impl Drop for PeerPermit {
    fn drop(&mut self) {
        let mut active =
            self.peers.active.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match active.entry(self.ip) {
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                let count = entry.get_mut();
                assert!(*count > 0);
                *count -= 1;
                if *count == 0 {
                    let removed = entry.remove();
                    assert_eq!(removed, 0);
                }
            },
            std::collections::hash_map::Entry::Vacant(_) => {
                unreachable!("an active peer permit always has a map entry")
            },
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_ipv6_network_of_64_bits_shares_one_peer_s_connections() {
        let connections_per_ip_max = std::num::NonZeroUsize::new(2).unwrap();
        let peers = crate::serve::peers::PeerConnections::new(connections_per_ip_max);
        let acquire = |text: &str| peers.try_acquire(text.parse().unwrap());
        let first = acquire("2001:db8:0:1::1").unwrap();
        let second = acquire("2001:db8:0:1:ffff::2").unwrap();
        assert!(acquire("2001:db8:0:1:abcd::3").is_none());
        let neighbor = acquire("2001:db8:0:2::1").unwrap();
        drop(first);
        let third = acquire("2001:db8:0:1:abcd::3").unwrap();
        drop((second, third, neighbor));
        assert!(peers.active.lock().unwrap().is_empty());
    }
}
