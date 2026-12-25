//! Decides whether a program may connect to an address that a stranger chose.
//!
//! Anybody can sign a record with any address in it. Without these rules, a
//! record could make a program send requests into the network of its user
//! (section 13.5 of the architecture plan, rules E1, E2 and E7). Addresses
//! from the configuration of the operator do not need them.

use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::str::FromStr;

use anyhow::{Context, Result, ensure};

/// All addresses whose first `length` bits are the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddressRange {
    first: IpAddr,
    length: u32,
}

impl AddressRange {
    const fn v4(a: u8, b: u8, c: u8, d: u8, length: u32) -> Self {
        let first = IpAddr::V4(Ipv4Addr::new(a, b, c, d));
        Self { first, length }
    }

    const fn v6(a: u16, b: u16, length: u32) -> Self {
        let first = IpAddr::V6(Ipv6Addr::new(a, b, 0, 0, 0, 0, 0, 0));
        Self { first, length }
    }

    /// An IPv4 address written as IPv6 is not in any range of IPv4.
    pub fn contains(&self, address: IpAddr) -> bool {
        let (first, address, width) = match (self.first, address) {
            (IpAddr::V4(first), IpAddr::V4(address)) => {
                (first.to_bits().into(), address.to_bits().into(), 32)
            }
            (IpAddr::V6(first), IpAddr::V6(address)) => (first.to_bits(), address.to_bits(), 128),
            _ => return false,
        };
        let difference: u128 = first ^ address;
        // Without a result, the range contains every address.
        difference.checked_shr(width - self.length).unwrap_or(0) == 0
    }
}

/// Reads `192.168.1.0/24` or a single address.
impl FromStr for AddressRange {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let (first, length) = match text.split_once('/') {
            Some((first, length)) => (first, Some(length)),
            None => (text, None),
        };
        let first: IpAddr = first.parse().context("expected an IP address")?;
        let (bits, width) = match first {
            IpAddr::V4(first) => (first.to_bits().into(), 32),
            IpAddr::V6(first) => (first.to_bits(), 128),
        };
        let length = match length {
            Some(length) => {
                ensure!(
                    length.bytes().all(|byte| byte.is_ascii_digit()),
                    "expected a number after the slash"
                );
                length
                    .parse()
                    .context("expected a number after the slash")?
            }
            None => width,
        };
        ensure!(length <= width, "the number after the slash is too large");
        let rest = width - length;
        ensure!(
            bits.trailing_zeros() >= rest,
            "this address is not the first one of its network"
        );
        Ok(Self { first, length })
    }
}

/// The network of this size that contains the address, by its first address.
pub fn network_of(address: IpAddr, v4_length: u32, v6_length: u32) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V4(address) => {
            let mask = u32::MAX.checked_shl(32 - v4_length).unwrap_or(0);
            Ipv4Addr::from_bits(address.to_bits() & mask).into()
        }
        IpAddr::V6(address) => {
            let mask = u128::MAX.checked_shl(128 - v6_length).unwrap_or(0);
            Ipv6Addr::from_bits(address.to_bits() & mask).into()
        }
    }
}

const NOT_PUBLIC_V4: [AddressRange; 16] = [
    AddressRange::v4(0, 0, 0, 0, 8),
    AddressRange::v4(10, 0, 0, 0, 8),
    AddressRange::v4(100, 64, 0, 0, 10),
    AddressRange::v4(127, 0, 0, 0, 8),
    // Metadata service of a cloud provider at a public address.
    AddressRange::v4(168, 63, 129, 16, 32),
    AddressRange::v4(169, 254, 0, 0, 16),
    AddressRange::v4(172, 16, 0, 0, 12),
    AddressRange::v4(192, 0, 0, 0, 24),
    AddressRange::v4(192, 0, 2, 0, 24),
    AddressRange::v4(192, 88, 99, 0, 24),
    AddressRange::v4(192, 168, 0, 0, 16),
    AddressRange::v4(198, 18, 0, 0, 15),
    AddressRange::v4(198, 51, 100, 0, 24),
    AddressRange::v4(203, 0, 113, 0, 24),
    AddressRange::v4(224, 0, 0, 0, 4),
    AddressRange::v4(240, 0, 0, 0, 4),
];

/// Everything outside this range is reserved, local or for many receivers.
const PUBLIC_V6: AddressRange = AddressRange::v6(0x2000, 0, 3);

const NOT_PUBLIC_V6: [AddressRange; 4] = [
    // Special protocols, among them Teredo, which contains IPv4 addresses.
    AddressRange::v6(0x2001, 0, 23),
    AddressRange::v6(0x2001, 0xdb8, 32),
    // 6to4, which contains IPv4 addresses.
    AddressRange::v6(0x2002, 0, 16),
    AddressRange::v6(0x3fff, 0, 20),
];

/// Whether the address can belong to a server on the public internet.
pub fn is_public(address: IpAddr) -> bool {
    let is_in = |ranges: &[AddressRange]| ranges.iter().any(|range| range.contains(address));
    match address {
        IpAddr::V4(_) => !is_in(&NOT_PUBLIC_V4),
        IpAddr::V6(v6) => {
            // ISATAP puts an IPv4 address behind these two groups.
            let [_, _, _, _, a, b, _, _] = v6.segments();
            let is_isatap = matches!(a, 0 | 0x200) && b == 0x5efe;
            PUBLIC_V6.contains(address) && !is_in(&NOT_PUBLIC_V6) && !is_isatap
        }
    }
}

/// Whether the address belongs to this machine, which is so if a socket can
/// have it. Behind a router, the public address does not.
pub fn is_own(address: IpAddr) -> bool {
    UdpSocket::bind((address, 0)).is_ok()
}

/// Names that lead into a local network or nowhere.
const INTERNAL_NAMES: [&str; 14] = [
    "arpa",
    "corp",
    "home",
    "internal",
    "intranet",
    "invalid",
    "lan",
    "local",
    "localdomain",
    "localhost",
    "mail",
    "onion",
    "private",
    "test",
];

/// Finds the addresses of a host that a stranger named.
///
/// Connect to the result and not to the name: a second query could return
/// something else. Apart from public addresses, only those in `allowed` are
/// accepted. One other address among the results is enough for a refusal.
pub async fn resolve(host: &str, port: u16, allowed: &[AddressRange]) -> Result<Vec<SocketAddr>> {
    resolve_with(host, port, allowed, |name| async move {
        Ok(tokio::net::lookup_host((name, port)).await?.collect())
    })
    .await
}

async fn resolve_with<F>(
    host: &str,
    port: u16,
    allowed: &[AddressRange],
    query: impl FnOnce(String) -> F,
) -> Result<Vec<SocketAddr>>
where
    F: Future<Output = io::Result<Vec<SocketAddr>>>,
{
    let addresses = if let Ok(address) = host.parse() {
        vec![SocketAddr::new(address, port)]
    } else {
        let name = host.strip_suffix('.').unwrap_or(host);
        let is_internal = name.rsplit_once('.').is_none_or(|(_, last)| {
            let mut internal = INTERNAL_NAMES.iter();
            internal.any(|name| last.eq_ignore_ascii_case(name))
        });
        ensure!(!is_internal, "the name is not one of the public internet");
        // The dot at the end keeps the system from adding a local domain.
        query(format!("{name}.")).await?
    };
    ensure!(!addresses.is_empty(), "the name has no address");
    for address in &addresses {
        let ip = address.ip();
        ensure!(
            is_public(ip) || allowed.iter().any(|range| range.contains(ip)),
            "{ip} is not a public address, and its network is not allowed"
        );
    }
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(text: &str) -> AddressRange {
        text.parse().unwrap()
    }

    fn found(addresses: &[&str]) -> io::Result<Vec<SocketAddr>> {
        let address = |text: &&str| SocketAddr::new(text.parse().unwrap(), 7443);
        Ok(addresses.iter().map(address).collect())
    }

    async fn resolve_to(host: &str, addresses: &[&str]) -> Result<Vec<SocketAddr>> {
        resolve_with(host, 7443, &[], |_| async { found(addresses) }).await
    }

    #[test]
    fn neighbouring_addresses_are_in_one_network() {
        let network = |text: &str| network_of(text.parse().unwrap(), 24, 48).to_string();
        assert_eq!(network("192.0.2.7"), "192.0.2.0");
        assert_eq!(network("::ffff:192.0.2.7"), "192.0.2.0");
        assert_eq!(network("2001:db8:1:2::3"), "2001:db8:1::");
        assert_eq!(
            network_of("1.2.3.4".parse().unwrap(), 0, 0).to_string(),
            "0.0.0.0"
        );
    }

    #[test]
    fn only_addresses_of_the_public_internet_are_public() {
        for address in [
            "1.1.1.1",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.167.255.255",
            "192.169.0.0",
            "223.255.255.255",
            "2001:200::1",
            "2606:4700:4700::1111",
            "2a01:4f8::1",
        ] {
            assert!(is_public(address.parse().unwrap()), "{address}");
        }
        for address in [
            // This machine and local networks.
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "127.255.255.255",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.0.1",
            "::",
            "::1",
            "fc00::1",
            "fdff::1",
            "fe80::1",
            "fec0::1",
            // Many receivers.
            "224.0.0.1",
            "239.255.255.255",
            "255.255.255.255",
            "ff02::1",
            // Documentation, tests and reserved ranges.
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "240.0.0.1",
            "100::1",
            "2001:db8::1",
            "3fff::1",
            "4000::1",
            // Metadata services of cloud providers.
            "169.254.169.254",
            "100.100.100.200",
            "168.63.129.16",
            "fd00:ec2::254",
            // IPv4 within IPv6. The last ones contain 1.1.1.1.
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "64:ff9b:1::7f00:1",
            "2002:7f00:1::1",
            "2001:0:7f00:1::1",
            "2606:4700::5efe:7f00:1",
            "2606:4700::200:5efe:7f00:1",
            "::ffff:1.1.1.1",
            "64:ff9b::101:101",
            "2002:101:101::1",
        ] {
            assert!(!is_public(address.parse().unwrap()), "{address}");
        }
    }

    #[test]
    fn this_machine_knows_its_own_addresses() {
        assert!(is_own("127.0.0.1".parse().unwrap()));
        assert!(!is_own("192.0.2.1".parse().unwrap()));
    }

    #[test]
    fn a_range_contains_what_begins_with_the_same_bits() {
        let contains = |text, address: &str| range(text).contains(address.parse().unwrap());
        assert!(contains("192.168.1.0/24", "192.168.1.255"));
        assert!(!contains("192.168.1.0/24", "192.168.2.0"));
        assert!(contains("10.1.2.3", "10.1.2.3"));
        assert!(!contains("10.1.2.3", "10.1.2.4"));
        assert!(contains("0.0.0.0/0", "255.255.255.255"));
        assert!(!contains("0.0.0.0/0", "::1"));
        assert!(!contains("127.0.0.0/8", "::ffff:127.0.0.1"));
        assert!(contains("fd00::/8", "fdff::1"));
        assert!(contains("::1", "::1"));
        assert!(contains("::/0", "fe80::1"));
    }

    #[test]
    fn mistakes_in_a_range_are_noticed() {
        for text in [
            "",
            "10.0.0.0/33",
            "::/129",
            "10.0.0.0/",
            "10.0.0.0/+8",
            "10.0.0.0/-1",
            "home/8",
        ] {
            assert!(text.parse::<AddressRange>().is_err(), "{text}");
        }
        // Probably meant to be another network.
        assert!("192.168.1.5/24".parse::<AddressRange>().is_err());
    }

    #[tokio::test]
    async fn an_address_is_used_as_it_is() {
        let ask = |_| async { panic!("asked for an address") };
        let result = resolve_with("1.1.1.1", 7443, &[], ask).await.unwrap();
        assert_eq!(result, found(&["1.1.1.1"]).unwrap());
        let ask = |_| async { panic!("asked for an address") };
        assert!(resolve_with("127.0.0.1", 7443, &[], ask).await.is_err());
    }

    #[tokio::test]
    async fn local_addresses_need_permission() {
        let allowed = [range("192.168.1.0/24")];
        assert!(resolve("192.168.1.7", 7443, &allowed).await.is_ok());
        assert!(resolve("192.168.2.7", 7443, &allowed).await.is_err());
        assert!(resolve("127.0.0.1", 7443, &allowed).await.is_err());
        let ask = |_| async { found(&["1.1.1.1", "192.168.1.7"]) };
        let result = resolve_with("play.example.org", 7443, &allowed, ask).await;
        assert_eq!(result.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_name_with_one_local_address_is_refused() {
        let good = resolve_to("play.example.org", &["1.1.1.1", "2a01:4f8::1"]).await;
        assert_eq!(good.unwrap(), found(&["1.1.1.1", "2a01:4f8::1"]).unwrap());
        for bad in ["127.0.0.1", "::ffff:10.0.0.1"] {
            let result = resolve_to("play.example.org", &["1.1.1.1", bad]).await;
            assert!(result.is_err(), "{bad}");
        }
        assert!(resolve_to("play.example.org", &[]).await.is_err());
    }

    #[tokio::test]
    async fn a_name_is_not_completed_with_a_local_domain() {
        let ask = |name| async move {
            assert_eq!(name, "play.example.org.");
            found(&["1.1.1.1"])
        };
        for name in ["play.example.org", "play.example.org."] {
            resolve_with(name, 7443, &[], ask).await.unwrap();
        }
    }

    #[tokio::test]
    async fn internal_names_are_not_looked_up() {
        for name in [
            "",
            ".",
            "router",
            "router.",
            "localhost",
            "a.localhost",
            "printer.local",
            "PRINTER.LOCAL.",
            "metadata.google.internal",
            "nas.lan",
            "nas.home.arpa",
            // Other ways to write 127.0.0.1.
            "2130706433",
            "0x7f000001",
        ] {
            let ask = |_| async { panic!("asked for {name}") };
            assert!(resolve_with(name, 7443, &[], ask).await.is_err(), "{name}");
        }
        // Looks internal only at first sight.
        assert!(resolve_to("local.example.org", &["1.1.1.1"]).await.is_ok());
    }
}
