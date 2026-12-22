//! Who is asking: the address of the client behind the trusted proxies.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use axum::http::HeaderMap;
use ipnet::{IpNet, Ipv4Net, Ipv6Net};

const FORWARDED_FOR: &str = "x-forwarded-for";

/// `::ffff:0.0.0.0`, the first IPv4 address in its IPv6 form. After
/// [`canonical`] only a range with all of them contains it.
const ALL_MAPPED: IpAddr = IpAddr::V6(Ipv4Addr::UNSPECIFIED.to_ipv6_mapped());

/// An entry of the trusted proxies that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidProxy {
    /// Not an address.
    #[error("{0:?} is neither an IP address nor a CIDR range")]
    Malformed(String),
    /// With everybody trusted, the client chooses its own address.
    #[error("{0:?} trusts every address: name only your proxies")]
    Everyone(String),
}

/// The proxies whose `X-Forwarded-For` is believed. Empty by default: the
/// header is ignored and the client is whoever opened the connection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustedProxies(Vec<IpNet>);

impl TrustedProxies {
    /// Reads IP addresses and CIDR ranges.
    ///
    /// # Errors
    /// [`InvalidProxy`] for the first entry that is malformed or would trust
    /// every address.
    pub fn parse<'a>(entries: impl IntoIterator<Item = &'a str>) -> Result<Self, InvalidProxy> {
        entries
            .into_iter()
            .map(|entry| {
                let network = entry
                    .parse::<IpNet>()
                    .or_else(|_| entry.parse::<IpAddr>().map(IpNet::from))
                    .map_err(|_| InvalidProxy::Malformed(entry.to_owned()))?;
                let network = canonical(network);
                // Also a range that covers every IPv4 address in its IPv6 form.
                if network.prefix_len() == 0 || network.contains(&ALL_MAPPED) {
                    return Err(InvalidProxy::Everyone(entry.to_owned()));
                }
                Ok(network)
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    /// Whether no proxy is trusted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn contains(&self, ip: IpAddr) -> bool {
        self.0.iter().any(|network| network.contains(&ip))
    }

    /// The address of the client of a connection opened by `peer`.
    ///
    /// Each proxy appends the address it saw, so only the right end of the
    /// header is known to be true: it is read from there while the addresses
    /// are trusted, and the first other one is the client. What is to its
    /// left was written by the client.
    pub(crate) fn client(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        let mut client = peer.to_canonical();
        let mut hops = headers
            .get_all(FORWARDED_FOR)
            .iter()
            .rev()
            .flat_map(|line| line.as_bytes().rsplit(|byte| *byte == b','))
            .map(address);
        while self.contains(client) {
            let Some(Some(hop)) = hops.next() else {
                break;
            };
            client = hop;
        }
        client
    }
}

/// An IPv4 range written as IPv6 (`::ffff:10.0.0.0/104`) is that IPv4 range:
/// the addresses compared with it are canonical too.
fn canonical(network: IpNet) -> IpNet {
    let ipv4 = |network: Ipv6Net| {
        let prefix = network.prefix_len().checked_sub(96)?;
        Ipv4Net::new(network.addr().to_ipv4_mapped()?, prefix).ok()
    };
    match network {
        IpNet::V6(v6) => ipv4(v6).map_or(network, IpNet::V4),
        IpNet::V4(_) => network,
    }
}

fn address(hop: &[u8]) -> Option<IpAddr> {
    let ip: IpAddr = std::str::from_utf8(hop).ok()?.trim().parse().ok()?;
    Some(ip.to_canonical())
}

/// The part of `ip` that one customer cannot change at will: a home or a
/// phone gets a whole IPv6 /64.
pub(crate) fn subscriber(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() >> 64 << 64).into(),
        ip @ IpAddr::V4(_) => ip,
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderName, HeaderValue};

    use super::*;

    fn forwarded(lines: &[&str]) -> HeaderMap {
        let line = |line: &&str| {
            let value = HeaderValue::from_bytes(line.as_bytes()).expect("header");
            (HeaderName::from_static(FORWARDED_FOR), value)
        };
        lines.iter().map(line).collect()
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("address")
    }

    fn trusted() -> TrustedProxies {
        TrustedProxies::parse(["10.0.0.0/8", "192.0.2.1", "fd00::/8"]).expect("proxies")
    }

    #[track_caller]
    fn assert_client(proxies: &TrustedProxies, peer: &str, lines: &[&str], expected: &str) {
        let client = proxies.client(ip(peer), &forwarded(lines));
        assert_eq!(client, ip(expected), "{peer} {lines:?}");
    }

    #[test]
    fn without_trusted_proxies_the_header_is_ignored() {
        let nobody = TrustedProxies::default();
        assert!(nobody.is_empty());
        assert_client(&nobody, "10.0.0.1", &["203.0.113.7"], "10.0.0.1");
        assert_client(&nobody, "::ffff:10.0.0.1", &[], "10.0.0.1");
    }

    #[test]
    fn a_direct_client_cannot_choose_its_address() {
        assert_client(&trusted(), "198.51.100.9", &["203.0.113.7"], "198.51.100.9");
    }

    #[test]
    fn the_client_is_the_first_untrusted_address_from_the_right() {
        for (lines, expected) in [
            (&["203.0.113.7"][..], "203.0.113.7"),
            (&["1.1.1.1, 203.0.113.7"], "203.0.113.7"),
            (&["1.1.1.1,203.0.113.7 , 10.9.9.9,192.0.2.1"], "203.0.113.7"),
            // Several lines are one list.
            (&["1.1.1.1", "203.0.113.7, 10.0.0.2"], "203.0.113.7"),
            (&["203.0.113.7", "10.0.0.2"], "203.0.113.7"),
            (&["::ffff:203.0.113.7"], "203.0.113.7"),
            (&["1.1.1.1, ::ffff:10.0.0.3"], "1.1.1.1"),
            (&["2001:db8::1, fd00::2"], "2001:db8::1"),
            // Everybody is trusted: the farthest one.
            (&["10.0.0.7, 10.0.0.8"], "10.0.0.7"),
            (&[], "10.0.0.1"),
        ] {
            assert_client(&trusted(), "10.0.0.1", lines, expected);
            assert_client(&trusted(), "::ffff:10.0.0.1", lines, expected);
        }
    }

    #[test]
    fn a_malformed_entry_ends_the_walk() {
        for (lines, expected) in [
            (&["203.0.113.7, unknown"][..], "10.0.0.1"),
            (&["203.0.113.7, evil, 10.0.0.2"], "10.0.0.2"),
            (&["203.0.113.7", ""], "10.0.0.1"),
            (&["203.0.113.7,"], "10.0.0.1"),
            (&["203.0.113.7:4711"], "10.0.0.1"),
            (&["203.0.113.7, \u{e9}"], "10.0.0.1"),
            // What is beyond the client does not matter.
            (&["garbage, 203.0.113.7"], "203.0.113.7"),
        ] {
            assert_client(&trusted(), "10.0.0.1", lines, expected);
        }
    }

    #[test]
    fn entries_are_addresses_or_ranges_but_never_everybody() {
        let mapped = TrustedProxies::parse(["::ffff:10.0.0.1"]).expect("mapped");
        assert_client(&mapped, "10.0.0.1", &["203.0.113.7"], "203.0.113.7");
        let range = TrustedProxies::parse(["::ffff:10.0.0.0/104"]).expect("mapped range");
        assert_client(&range, "10.9.0.1", &["203.0.113.7"], "203.0.113.7");
        assert_client(&range, "11.0.0.1", &["203.0.113.7"], "11.0.0.1");
        for entry in ["", "caddy", "10.0.0.0/33", "10.0.0.1:80"] {
            let error = TrustedProxies::parse(["10.0.0.1", entry]);
            assert_eq!(error, Err(InvalidProxy::Malformed(entry.to_owned())));
        }
        for entry in [
            "0.0.0.0/0",
            "::/0",
            "::ffff:0.0.0.0/96",
            "::ffff:10.0.0.1/96",
            "::ffff:0:0/95",
            "::/1",
        ] {
            let error = TrustedProxies::parse([entry]);
            assert_eq!(error, Err(InvalidProxy::Everyone(entry.to_owned())));
        }
    }

    #[test]
    fn a_subscriber_is_an_ipv4_address_or_an_ipv6_64() {
        let home = subscriber(ip("2001:db8:1:2:aaaa::1"));
        assert_eq!(home, ip("2001:db8:1:2::"));
        assert_eq!(home, subscriber(ip("2001:db8:1:2:ffff:ffff:ffff:ffff")));
        assert_ne!(home, subscriber(ip("2001:db8:1:3::1")));
        assert_eq!(subscriber(ip("203.0.113.7")), ip("203.0.113.7"));
        assert_eq!(subscriber(ip("::ffff:203.0.113.7")), ip("203.0.113.7"));
    }
}
