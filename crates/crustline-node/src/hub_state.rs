//! What the node knows about its announcement at each Hub.

use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard};

use crustline_net::hub::HubAddress;
use crustline_net::outgoing::{AddressRange, is_public};
use crustline_net::reach::Checked;

/// The Hubs of the server: first those that the owner chose, in their order,
/// then those that the node found.
#[derive(Default)]
pub struct HubBoard(Mutex<Board>);

#[derive(Default)]
struct Board {
    hubs: Vec<(HubKey, HubState)>,
    next: usize,
}

/// Names an entry of the board. Never used again after the entry is removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HubKey(usize);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HubState {
    pub address: String,
    /// The address with the HubID, after the Hub has proven its identity.
    pub proven: Option<HubAddress>,
    /// Whether the node found the Hub, instead of the owner.
    pub is_found: bool,
    /// When the Hub last accepted what the node sent.
    pub last_success: Option<u64>,
    /// When the last accepted announcement ends. `None` if there is none or
    /// if it was withdrawn.
    pub listed_until: Option<u64>,
    /// Why the latest attempt failed, if it did.
    pub failure: Option<Failure>,
    /// Whether the Hub could reach the server, if it has tried.
    pub reach: Option<Reach>,
}

/// The word of one Hub about the addresses of the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reach {
    pub time: u64,
    /// From where the Hub sees this machine.
    pub observed: Option<IpAddr>,
    pub checked: Vec<Checked>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// When the first attempt in a row failed.
    pub since: u64,
    pub reason: String,
}

impl HubBoard {
    pub fn add(&self, address: String, is_found: bool) -> HubKey {
        let mut board = self.lock();
        let key = HubKey(board.next);
        board.next += 1;
        let state = HubState {
            address,
            is_found,
            ..HubState::default()
        };
        board.hubs.push((key, state));
        key
    }

    pub(crate) fn remove(&self, hub: HubKey) {
        self.lock().hubs.retain(|(key, _)| *key != hub);
    }

    pub fn hubs(&self) -> Vec<HubState> {
        let board = self.lock();
        board.hubs.iter().map(|(_, state)| state.clone()).collect()
    }

    /// The Hubs that show the server and answer, for players who look for more
    /// Hubs. `own` is the public address of the Hub inside this node, which the
    /// node itself reaches at a local one. Other local addresses are useful
    /// only within the networks in `allowed`.
    pub fn for_players(
        &self,
        own: Option<&HubAddress>,
        allowed: &[AddressRange],
        now: u64,
    ) -> Vec<HubAddress> {
        let hubs = self.hubs().into_iter().filter(|hub| {
            hub.failure.is_none() && hub.listed_until.is_some_and(|until| until > now)
        });
        let hubs = hubs.filter_map(|hub| hub.proven);
        let hubs = hubs.map(|hub| match own {
            Some(own) if own.id() == hub.id() => own.clone(),
            _ => hub,
        });
        let is_useful = |hub: &HubAddress| match hub.host().parse() {
            Ok(ip) => is_public(ip) || allowed.iter().any(|range| range.contains(ip)),
            Err(_) => hub.host() != "localhost",
        };
        hubs.filter(is_useful).collect()
    }

    /// Whether the Hub has failed all the time since then.
    pub(crate) fn has_failed_since(&self, hub: HubKey, time: u64) -> bool {
        let board = self.lock();
        let mut hubs = board.hubs.iter().filter(|(key, _)| *key == hub);
        hubs.any(|(_, state)| {
            let failure = state.failure.as_ref();
            failure.is_some_and(|failure| failure.since <= time)
        })
    }

    pub fn accepted(
        &self,
        hub: HubKey,
        proven: Option<HubAddress>,
        listed_until: Option<u64>,
        now: u64,
    ) {
        self.change(hub, |hub| {
            hub.proven = proven;
            hub.last_success = Some(now);
            hub.listed_until = listed_until;
            hub.failure = None;
        });
    }

    pub(crate) fn failed(&self, hub: HubKey, reason: String, now: u64) {
        self.change(hub, |hub| {
            let since = hub.failure.as_ref().map_or(now, |failure| failure.since);
            hub.failure = Some(Failure { since, reason });
        });
    }

    /// Returns whether the Hub has said something else before.
    pub(crate) fn reached(&self, hub: HubKey, reach: Reach) -> bool {
        let mut is_news = false;
        self.change(hub, |hub| {
            let before = hub.reach.as_ref().map(|before| &before.checked);
            is_news = before != Some(&reach.checked);
            hub.reach = Some(reach);
        });
        is_news
    }

    fn change(&self, hub: HubKey, action: impl FnOnce(&mut HubState)) {
        let mut board = self.lock();
        if let Some((_, state)) = board.hubs.iter_mut().find(|(key, _)| *key == hub) {
            action(state);
        }
    }

    /// Every change is a single step, so a panic leaves nothing half done.
    fn lock(&self) -> MutexGuard<'_, Board> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_keeps_its_beginning_and_what_the_hub_accepted_before() {
        let board = HubBoard::default();
        let hub = board.add("https://hub.example".into(), false);
        board.accepted(hub, None, Some(900), 10);
        assert!(!board.has_failed_since(hub, 15));
        board.failed(hub, "first".into(), 20);
        board.failed(hub, "second".into(), 30);
        let state = &board.hubs()[0];
        assert_eq!(
            (state.last_success, state.listed_until),
            (Some(10), Some(900))
        );
        let failure = state.failure.as_ref().unwrap();
        assert_eq!((failure.since, failure.reason.as_str()), (20, "second"));
        assert!(!board.has_failed_since(hub, 19));
        assert!(board.has_failed_since(hub, 20));
        board.accepted(hub, None, None, 40);
        assert_eq!(board.hubs()[0].failure, None);
        assert_eq!(board.hubs()[0].listed_until, None);
    }

    #[test]
    fn only_hubs_that_work_are_told_to_players() {
        let board = HubBoard::default();
        let address = |host| {
            let id = "ab".repeat(32);
            let address: HubAddress = format!("https://{host}#{id}").parse().unwrap();
            Some(address)
        };
        let add = |host: &str| board.add(format!("https://{host}"), true);
        let [good, gone, withdrawn, replaced] = [
            "good.example",
            "gone.example",
            "left.example",
            "old.example",
        ]
        .map(add);
        board.accepted(good, address("good.example"), Some(900), 10);
        board.accepted(gone, address("gone.example"), Some(900), 10);
        board.failed(gone, "down".into(), 20);
        board.accepted(withdrawn, address("left.example"), None, 10);
        board.accepted(replaced, address("old.example"), Some(900), 10);
        board.remove(replaced);
        let told = |now| board.for_players(None, &[], now);
        assert_eq!(told(100), [address("good.example").unwrap()]);
        assert_eq!(told(900), []);
        assert_eq!(board.hubs().len(), 3);
    }

    #[test]
    fn players_are_not_sent_to_local_addresses() {
        let board = HubBoard::default();
        let address = |host: &str, id: u8| -> HubAddress {
            let id = hex::encode([id; 32]);
            format!("https://{host}#{id}").parse().unwrap()
        };
        for (host, id) in [("127.0.0.1", 1), ("192.168.1.5", 2), ("localhost", 3)] {
            let hub = board.add(format!("https://{host}"), false);
            board.accepted(hub, Some(address(host, id)), Some(900), 10);
        }
        let own = address("own.example", 1);
        let local = ["192.168.1.0/24".parse().unwrap()];
        assert_eq!(board.for_players(None, &[], 20), []);
        assert_eq!(
            board.for_players(Some(&own), &local, 20),
            [own, address("192.168.1.5", 2)]
        );
    }
}
