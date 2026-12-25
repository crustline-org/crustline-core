//! What the node knows about its announcement at each Hub.

use std::sync::{Mutex, MutexGuard};

/// The Hubs of the server, in the order the owner chose.
pub struct HubBoard(Mutex<Vec<HubState>>);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HubState {
    pub address: String,
    /// When the Hub last accepted what the node sent.
    pub last_success: Option<u64>,
    /// When the last accepted announcement ends. `None` if there is none or
    /// if it was withdrawn.
    pub listed_until: Option<u64>,
    /// Why the latest attempt failed, if it did.
    pub failure: Option<Failure>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// When the first attempt in a row failed.
    pub since: u64,
    pub reason: String,
}

impl HubBoard {
    pub fn new(addresses: impl IntoIterator<Item = String>) -> Self {
        let hubs = addresses.into_iter().map(|address| HubState {
            address,
            ..HubState::default()
        });
        Self(Mutex::new(hubs.collect()))
    }

    pub fn hubs(&self) -> Vec<HubState> {
        self.lock().clone()
    }

    pub(crate) fn accepted(&self, hub: usize, listed_until: Option<u64>, now: u64) {
        if let Some(hub) = self.lock().get_mut(hub) {
            hub.last_success = Some(now);
            hub.listed_until = listed_until;
            hub.failure = None;
        }
    }

    pub(crate) fn failed(&self, hub: usize, reason: String, now: u64) {
        if let Some(hub) = self.lock().get_mut(hub) {
            let since = hub.failure.as_ref().map_or(now, |failure| failure.since);
            hub.failure = Some(Failure { since, reason });
        }
    }

    /// Every change is a single step, so a panic leaves nothing half done.
    fn lock(&self) -> MutexGuard<'_, Vec<HubState>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_keeps_its_beginning_and_what_the_hub_accepted_before() {
        let board = HubBoard::new(["https://hub.example".into()]);
        board.accepted(0, Some(900), 10);
        board.failed(0, "first".into(), 20);
        board.failed(0, "second".into(), 30);
        let hub = &board.hubs()[0];
        assert_eq!((hub.last_success, hub.listed_until), (Some(10), Some(900)));
        let failure = hub.failure.as_ref().unwrap();
        assert_eq!((failure.since, failure.reason.as_str()), (20, "second"));
        board.accepted(0, None, 40);
        assert_eq!(board.hubs()[0].failure, None);
        assert_eq!(board.hubs()[0].listed_until, None);
    }
}
