pub const HEADER: &str = "x-forwarded-for";

pub const NETWORKS_MAX: usize = 64;

pub const HOPS_MAX: usize = 64;

const NONE: &str = "none";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Network {
    first: std::net::IpAddr,
    prefix: u8,
}

const fn width(address: std::net::IpAddr) -> u8 {
    match address {
        std::net::IpAddr::V4(_) => 32,
        std::net::IpAddr::V6(_) => 128,
    }
}

impl Network {
    #[must_use]
    pub fn contains(self, address: std::net::IpAddr) -> bool {
        assert!(self.prefix <= width(self.first), "{self:?}: a prefix fits its address");
        match (self.first, address) {
            (std::net::IpAddr::V4(first), std::net::IpAddr::V4(address)) => {
                let mask = u32::MAX.checked_shl(32 - u32::from(self.prefix)).unwrap_or(0);
                u32::from(address) & mask == u32::from(first)
            },
            (std::net::IpAddr::V6(first), std::net::IpAddr::V6(address)) => {
                let mask = u128::MAX.checked_shl(128 - u32::from(self.prefix)).unwrap_or(0);
                u128::from(address) & mask == u128::from(first)
            },
            (std::net::IpAddr::V4(_), std::net::IpAddr::V6(_))
            | (std::net::IpAddr::V6(_), std::net::IpAddr::V4(_)) => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkError {
    NotAnAddress(String),
    NotAPrefix(String),
    PrefixTooLong { prefix: u8, width: u8 },
    HostBits(String),
    Ipv4Mapped(String),
}

impl std::fmt::Display for NetworkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAnAddress(text) => write!(formatter, "{text:?} isn't an IP address"),
            Self::NotAPrefix(text) => {
                write!(formatter, "{text:?} isn't a prefix length: digits, with no leading zero")
            },
            Self::PrefixTooLong { prefix, width } => {
                write!(formatter, "a prefix of {prefix} bits, in an address of {width}")
            },
            Self::HostBits(text) => {
                write!(formatter, "{text} sets bits past its prefix: name its first address")
            },
            Self::Ipv4Mapped(text) => write!(formatter, "{text} is IPv4-mapped: write it as IPv4"),
        }
    }
}

impl std::error::Error for NetworkError {}

impl std::str::FromStr for Network {
    type Err = NetworkError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let first: std::net::IpAddr =
            address.parse().map_err(|_| NetworkError::NotAnAddress(address.to_owned()))?;
        if let std::net::IpAddr::V6(v6) = first
            && v6.to_ipv4_mapped().is_some()
        {
            return Err(NetworkError::Ipv4Mapped(text.to_owned()));
        }
        let width = width(first);
        let prefix = match prefix {
            None => width,
            Some(prefix) => {
                let parsed = match prefix.as_bytes() {
                    [b'0'] => Some(0),
                    [b'1'..=b'9', ..] => prefix.parse().ok(),
                    _ => None,
                };
                parsed.ok_or_else(|| NetworkError::NotAPrefix(prefix.to_owned()))?
            },
        };
        if prefix > width {
            return Err(NetworkError::PrefixTooLong { prefix, width });
        }
        let network = Self { first, prefix };
        if network.contains(first) {
            Ok(network)
        } else {
            Err(NetworkError::HostBits(text.to_owned()))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedProxies(Vec<Network>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustedProxiesError {
    Network(NetworkError),
    Empty,
    TooMany(usize),
}

impl std::fmt::Display for TrustedProxiesError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Network(error) => error.fmt(formatter),
            Self::Empty => write!(
                formatter,
                "networks are separated by one comma, with none empty, or the list is {NONE:?}"
            ),
            Self::TooMany(count) => {
                write!(formatter, "{count} networks, and at most {NETWORKS_MAX} are trusted")
            },
        }
    }
}

impl std::error::Error for TrustedProxiesError {}

impl std::str::FromStr for TrustedProxies {
    type Err = TrustedProxiesError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == NONE {
            return Ok(Self(Vec::new()));
        }
        let count = text.split(',').count();
        if count > NETWORKS_MAX {
            return Err(TrustedProxiesError::TooMany(count));
        }
        let mut networks = Vec::with_capacity(count);
        for network in text.split(',') {
            if network.is_empty() {
                return Err(TrustedProxiesError::Empty);
            }
            networks.push(network.parse().map_err(TrustedProxiesError::Network)?);
        }
        assert_eq!(networks.len(), count);
        Ok(Self(networks))
    }
}

impl TrustedProxies {
    #[must_use]
    pub const fn none() -> Self {
        Self(Vec::new())
    }

    #[must_use]
    pub fn trusts(&self, address: std::net::IpAddr) -> bool {
        let address = address.to_canonical();
        assert!(self.0.len() <= NETWORKS_MAX, "{} networks", self.0.len());
        self.0.iter().any(|network| network.contains(address))
    }
}

const LIMIT_PREFIX_V6: u8 = 64;

const _: () = assert!(LIMIT_PREFIX_V6 > 0);
const _: () = assert!(LIMIT_PREFIX_V6 < 128);

#[must_use]
pub fn limit_key(address: std::net::IpAddr) -> std::net::IpAddr {
    match address.to_canonical() {
        std::net::IpAddr::V4(address) => std::net::IpAddr::V4(address),
        std::net::IpAddr::V6(address) => {
            let mask = u128::MAX << (128 - u32::from(LIMIT_PREFIX_V6));
            std::net::IpAddr::V6(std::net::Ipv6Addr::from(u128::from(address) & mask))
        },
    }
}

const GARBLED: &str = "";

#[must_use]
pub fn client_address<'header>(
    peer: std::net::IpAddr,
    lines: impl DoubleEndedIterator<Item = &'header [u8]>,
    trusted: &TrustedProxies,
) -> std::net::IpAddr {
    let peer = peer.to_canonical();
    if !trusted.trusts(peer) {
        return peer;
    }
    let client = 'walk: {
        let mut last = peer;
        let hops =
            lines.rev().flat_map(|line| std::str::from_utf8(line).unwrap_or(GARBLED).rsplit(','));
        for (walked, entry) in hops.enumerate() {
            assert!(walked <= HOPS_MAX, "{walked} hops walked");
            assert!(trusted.trusts(last), "{last}: the walk reads past trusted hops only");
            if walked == HOPS_MAX {
                break 'walk last;
            }
            let entry = entry.trim_matches([' ', '\t']);
            let Ok(address) = entry.parse::<std::net::IpAddr>() else {
                break 'walk last;
            };
            let address = address.to_canonical();
            if !trusted.trusts(address) {
                break 'walk address;
            }
            last = address;
        }
        last
    };
    assert_eq!(client, client.to_canonical(), "a client's address is canonical");
    client
}

#[cfg(test)]
mod tests {
    fn ip(text: &str) -> std::net::IpAddr {
        text.parse().unwrap()
    }

    fn trusted(text: &str) -> crate::forwarded::TrustedProxies {
        text.parse().unwrap()
    }

    fn client(peer: &str, lines: &[&str], proxies: &str) -> std::net::IpAddr {
        let lines = lines.iter().map(|line| line.as_bytes());
        crate::forwarded::client_address(ip(peer), lines, &trusted(proxies))
    }

    #[test]
    fn a_limit_counts_an_ipv6_network_of_64_bits_as_one_client() {
        let key = |text| crate::forwarded::limit_key(ip(text));
        assert_eq!(key("2001:db8:0:1::1"), ip("2001:db8:0:1::"));
        assert_eq!(key("2001:db8:0:1:ffff:ffff:ffff:ffff"), key("2001:db8:0:1::1"));
        assert_ne!(key("2001:db8:0:2::1"), key("2001:db8:0:1::1"));
        assert_eq!(key("203.0.113.7"), ip("203.0.113.7"));
        assert_eq!(key("::ffff:203.0.113.7"), ip("203.0.113.7"));
        assert_ne!(key("203.0.113.8"), key("203.0.113.7"));
        for address in ["2001:db8:0:1::1", "203.0.113.7", "::1"] {
            assert_eq!(crate::forwarded::limit_key(key(address)), key(address), "{address}");
        }
    }

    #[test]
    fn a_peer_that_isn_t_trusted_is_the_client_whatever_its_header_says() {
        assert_eq!(client("203.0.113.7", &["198.51.100.4"], "none"), ip("203.0.113.7"));
        assert_eq!(client("203.0.113.7", &["198.51.100.4"], "10.0.0.0/8"), ip("203.0.113.7"));
        assert_eq!(client("::ffff:203.0.113.7", &[], "none"), ip("203.0.113.7"));
    }

    #[test]
    fn behind_trusted_proxies_the_client_is_the_first_address_from_the_right_that_isn_t_one() {
        let proxies = "10.0.0.0/8,fd00::/8";

        assert_eq!(client("10.0.0.5", &["198.51.100.4"], proxies), ip("198.51.100.4"));
        let chain = ["192.0.2.1, 198.51.100.4, 10.1.2.3"];
        assert_eq!(client("10.0.0.5", &chain, proxies), ip("198.51.100.4"));
        let lines = ["192.0.2.1, 198.51.100.4", "10.1.2.3,fd00::7"];
        assert_eq!(client("fd00::1", &lines, proxies), ip("198.51.100.4"));
        assert_eq!(client("10.0.0.5", &["2001:db8::9"], proxies), ip("2001:db8::9"));
        assert_eq!(client("10.0.0.5", &["::ffff:198.51.100.4"], proxies), ip("198.51.100.4"));
        assert_eq!(client("::ffff:10.0.0.5", &["198.51.100.4"], proxies), ip("198.51.100.4"));
        assert_eq!(client("10.0.0.5", &["\t198.51.100.4 "], proxies), ip("198.51.100.4"));
    }

    #[test]
    fn with_no_header_or_only_trusted_hops_the_leftmost_trusted_one_is_the_client() {
        let proxies = "10.0.0.0/8";

        assert_eq!(client("10.0.0.5", &[], proxies), ip("10.0.0.5"));
        assert_eq!(client("10.0.0.5", &["10.9.9.9, 10.1.2.3"], proxies), ip("10.9.9.9"));
    }

    #[test]
    fn a_garbled_hop_stops_the_walk_at_the_last_trusted_one() {
        let proxies = "10.0.0.0/8";
        let garbled = [
            "198.51.100.4:443",
            "[2001:db8::9]",
            "[2001:db8::9]:443",
            "unknown",
            "",
            "198.51.100.4 198.51.100.5",
            "fe80::1%eth0",
            "010.1.2.3",
            "198.51.100.04",
        ];

        for entry in garbled {
            let line = format!("192.0.2.1, {entry}, 10.1.2.3");
            assert_eq!(client("10.0.0.5", &[&line], proxies), ip("10.1.2.3"), "{entry:?}");
            assert_eq!(client("10.0.0.5", &[entry], proxies), ip("10.0.0.5"), "{entry:?}");
        }
        let lines = [b"192.0.2.1".as_slice(), b"\xff10.1.2.3", b"10.1.2.3"];
        let found =
            crate::forwarded::client_address(ip("10.0.0.5"), lines.into_iter(), &trusted(proxies));
        assert_eq!(found, ip("10.1.2.3"));
    }

    #[test]
    fn the_walk_stops_at_its_bound_at_the_last_trusted_hop() {
        let proxies = "10.0.0.0/8";
        let hops = |count: usize| {
            let trusted = (0..count).map(|index| format!("10.0.0.{}", index + 1));
            std::iter::once("198.51.100.4".to_owned()).chain(trusted).collect::<Vec<_>>().join(",")
        };
        let max = crate::forwarded::HOPS_MAX;

        assert_eq!(client("10.0.0.200", &[&hops(max - 1)], proxies), ip("198.51.100.4"));
        assert_eq!(client("10.0.0.200", &[&hops(max)], proxies), ip("10.0.0.1"));
        assert_eq!(client("10.0.0.200", &[&hops(max + 1)], proxies), ip("10.0.0.2"));
    }

    #[test]
    fn a_network_holds_the_addresses_under_its_prefix_and_no_others() {
        let network: crate::forwarded::Network = "10.0.0.0/8".parse().unwrap();
        assert!(network.contains(ip("10.0.0.0")));
        assert!(network.contains(ip("10.255.255.255")));
        assert!(!network.contains(ip("11.0.0.0")));
        assert!(!network.contains(ip("9.255.255.255")));
        assert!(!network.contains(ip("::ffff:10.0.0.1")));

        let host: crate::forwarded::Network = "192.0.2.1".parse().unwrap();
        assert!(host.contains(ip("192.0.2.1")));
        assert!(!host.contains(ip("192.0.2.0")));
        assert!(!host.contains(ip("192.0.2.2")));
        let every: crate::forwarded::Network = "0.0.0.0/0".parse().unwrap();
        assert!(every.contains(ip("255.255.255.255")));
        assert!(!every.contains(ip("::")));
        let v6: crate::forwarded::Network = "fd00::/8".parse().unwrap();
        assert!(v6.contains(ip("fdff:ffff::1")));
        assert!(!v6.contains(ip("fe00::")));
        let every_v6: crate::forwarded::Network = "::/0".parse().unwrap();
        assert!(every_v6.contains(ip("ffff::1")));
        let one_v6: crate::forwarded::Network = "2001:db8::1/128".parse().unwrap();
        assert!(one_v6.contains(ip("2001:db8::1")));
        assert!(!one_v6.contains(ip("2001:db8::")));
    }

    #[test]
    fn a_network_is_its_first_address_and_a_prefix_that_fits_it() {
        let refused = [
            ("10.0.0.1/8", "10.0.0.1/8 sets bits past its prefix: name its first address"),
            ("fd00::1/8", "fd00::1/8 sets bits past its prefix: name its first address"),
            ("10.0.0.0/33", "a prefix of 33 bits, in an address of 32"),
            ("::/129", "a prefix of 129 bits, in an address of 128"),
            ("10.0.0.0/08", "\"08\" isn't a prefix length: digits, with no leading zero"),
            ("10.0.0.0/+8", "\"+8\" isn't a prefix length: digits, with no leading zero"),
            ("10.0.0.0/8x", "\"8x\" isn't a prefix length: digits, with no leading zero"),
            ("10.0.0.0/", "\"\" isn't a prefix length: digits, with no leading zero"),
            ("10.0.0.0/1000", "\"1000\" isn't a prefix length: digits, with no leading zero"),
            ("10.0.0.0/256", "\"256\" isn't a prefix length: digits, with no leading zero"),
            ("10.0.0/8", "\"10.0.0\" isn't an IP address"),
            (" 10.0.0.0/8", "\" 10.0.0.0\" isn't an IP address"),
            ("::ffff:10.0.0.0/104", "::ffff:10.0.0.0/104 is IPv4-mapped: write it as IPv4"),
        ];
        for (text, error) in refused {
            let refused = text.parse::<crate::forwarded::Network>().unwrap_err();
            assert_eq!(refused.to_string(), error, "{text}");
        }
        assert!("0.0.0.0/0".parse::<crate::forwarded::Network>().is_ok());
        assert!("10.0.0.0/32".parse::<crate::forwarded::Network>().is_ok());
    }

    #[test]
    fn trusted_proxies_are_none_or_a_list_of_networks() {
        assert_eq!(trusted("none"), crate::forwarded::TrustedProxies::none());
        assert_eq!(trusted("10.0.0.0/8,fd00::/8").0.len(), 2);
        let full = vec!["10.0.0.0/8"; crate::forwarded::NETWORKS_MAX].join(",");
        assert_eq!(trusted(&full).0.len(), crate::forwarded::NETWORKS_MAX);

        let refused = [
            (
                "10.0.0.0/8,",
                "networks are separated by one comma, with none empty, or the list is \"none\"",
            ),
            ("10.0.0.0/8, fd00::/8", "\" fd00::\" isn't an IP address"),
            ("none,10.0.0.0/8", "\"none\" isn't an IP address"),
            ("", "networks are separated by one comma, with none empty, or the list is \"none\""),
        ];
        for (text, error) in refused {
            let refused = text.parse::<crate::forwarded::TrustedProxies>().unwrap_err();
            assert_eq!(refused.to_string(), error, "{text}");
        }
        let over = vec!["10.0.0.0/8"; crate::forwarded::NETWORKS_MAX + 1].join(",");
        let refused = over.parse::<crate::forwarded::TrustedProxies>().unwrap_err();
        assert_eq!(refused.to_string(), "65 networks, and at most 64 are trusted");
    }

    #[test]
    fn trusts_canonicalizes_ipv4_mapped_addresses() {
        let proxies = trusted("127.0.0.1/32,10.0.0.0/8");
        assert!(proxies.trusts(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)));
        assert!(
            proxies.trusts(std::net::IpAddr::V6(std::net::Ipv4Addr::LOCALHOST.to_ipv6_mapped()))
        );
        assert!(proxies.trusts(std::net::IpAddr::V4(std::net::Ipv4Addr::new(10, 1, 2, 3))));
        assert!(!proxies.trusts(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 2))));
        assert!(
            !crate::forwarded::TrustedProxies::none()
                .trusts(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        );
    }
}
