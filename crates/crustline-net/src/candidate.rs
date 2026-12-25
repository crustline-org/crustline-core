//! Hubs that somebody has named, before they have proven anything.
//!
//! An address in a signed announcement is only a claim of its author. These
//! rules decide whether it may be tried, and are the same for Hubs, servers
//! and players.

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, Result};
use crustline_core::hub_announcement::HubAnnouncement;

use crate::hub::HubAddress;
use crate::outgoing::{self, AddressRange, is_public, network_of};

const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);

/// The first address in an announcement that may be tried.
pub fn announced_address(announcement: &HubAnnouncement) -> Option<HubAddress> {
    announcement.endpoints.iter().find_map(|endpoint| {
        // Low ports belong to other services, which must not be disturbed.
        let is_possible = endpoint.port == 443 || endpoint.port >= 1024;
        let address = HubAddress::from_parts(&endpoint.host, endpoint.port);
        address.ok().filter(|_| is_possible)
    })
}

/// Where a candidate is in the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// At most one address of each kind. A name could lead to very many.
    pub resolved: Vec<SocketAddr>,
    /// The network (/16 or /32) that probably belongs to one operator. `None`
    /// for local addresses, which only the user of this program can permit.
    pub area: Option<IpAddr>,
}

impl Route {
    /// Finds the way to an address that a stranger chose.
    pub async fn find(address: &HubAddress, allowed: &[AddressRange]) -> Result<Self> {
        let resolve = outgoing::resolve(address.host(), address.port(), allowed);
        let resolved = tokio::time::timeout(RESOLVE_TIMEOUT, resolve).await??;
        let v4 = resolved.iter().find(|address| address.is_ipv4());
        let v6 = resolved.iter().find(|address| address.is_ipv6());
        let resolved: Vec<_> = v4.into_iter().chain(v6).copied().collect();
        let ip = resolved.first().context("the name has no address")?.ip();
        Ok(Self {
            area: is_public(ip).then(|| network_of(ip, 16, 32)),
            resolved,
        })
    }
}

/// Takes one item from each list in turn, so that nobody who names many Hubs
/// displaces those named by others.
pub fn alternate<T>(lists: Vec<Vec<T>>) -> Vec<T> {
    let mut lists: Vec<_> = lists.into_iter().map(VecDeque::from).collect();
    let mut result = Vec::new();
    while !lists.is_empty() {
        result.extend(lists.iter_mut().filter_map(VecDeque::pop_front));
        lists.retain(|list| !list.is_empty());
    }
    result
}

#[cfg(test)]
mod tests {
    use crustline_core::hub_announcement::HubEndpoint;

    use super::*;

    #[test]
    fn every_source_gets_its_turn() {
        let mixed = alternate(vec![vec![1, 2, 3], vec![], vec![4], vec![5, 6]]);
        assert_eq!(mixed, [1, 4, 5, 2, 6, 3]);
    }

    #[test]
    fn ports_of_other_services_are_skipped() {
        let endpoint = |host: &str, port| HubEndpoint {
            host: host.into(),
            port,
        };
        let address = |endpoints| {
            announced_address(&HubAnnouncement {
                endpoints,
                capabilities: Vec::new(),
                games: None,
            })
        };
        let found = address(vec![
            endpoint("192.0.2.1", 22),
            endpoint("user@192.0.2.1", 8443),
            endpoint("192.0.2.1/path?", 8443),
            endpoint("2001:db8::1", 8443),
        ]);
        assert_eq!(found.unwrap().to_string(), "https://[2001:db8::1]:8443");
        assert_eq!(address(vec![endpoint("192.0.2.1", 25)]), None);
    }
}
