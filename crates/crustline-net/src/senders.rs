//! Limits for each address, so that one sender cannot use up a server.
//!
//! Addresses are forgotten as soon as they are irrelevant for the limits.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// Most senders with an own budget. Further ones share a budget.
const MAX_SENDERS: usize = 100_000;

#[derive(Clone, Copy, Debug)]
pub struct SenderLimits {
    /// Connections at the same time. Further ones are closed.
    pub connections: usize,
    /// Requests at once, after a time without any.
    pub burst: u32,
    /// Requests per second in the long run.
    pub rate: u32,
}

impl Default for SenderLimits {
    /// Enough for a neighbour that reads a whole catalog.
    fn default() -> Self {
        Self {
            connections: 32,
            burst: 1000,
            rate: 50,
        }
    }
}

/// An IPv4 address, or an IPv6 network of the size that one customer gets.
/// `None` stands for all senders without an own budget.
type Sender = Option<IpAddr>;

fn sender(address: IpAddr) -> Sender {
    Some(match address.to_canonical() {
        IpAddr::V6(address) => Ipv6Addr::from(u128::from(address) >> 64 << 64).into(),
        address => address,
    })
}

struct Account {
    connections: usize,
    budget: f64,
    updated: Instant,
}

impl Account {
    fn new(limits: &SenderLimits, now: Instant) -> Self {
        Self {
            connections: 0,
            budget: limits.burst.into(),
            updated: now,
        }
    }

    fn refill(&mut self, limits: &SenderLimits, now: Instant) {
        let time = now.saturating_duration_since(self.updated).as_secs_f64();
        let budget = self.budget + time * f64::from(limits.rate);
        self.budget = budget.min(limits.burst.into());
        self.updated = now;
    }
}

pub(crate) struct Senders {
    limits: SenderLimits,
    max: usize,
    accounts: Mutex<HashMap<Sender, Account>>,
}

impl Senders {
    pub(crate) fn new(limits: SenderLimits) -> Arc<Self> {
        Self::with_max(limits, MAX_SENDERS)
    }

    fn with_max(limits: SenderLimits, max: usize) -> Arc<Self> {
        Arc::new(Self {
            limits,
            max,
            accounts: Mutex::default(),
        })
    }

    /// `None` if the sender has too many connections.
    pub(crate) fn connect(self: &Arc<Self>, address: IpAddr, now: Instant) -> Option<Place> {
        let mut accounts = self.lock();
        let mut sender = sender(address);
        if !accounts.contains_key(&sender) && accounts.len() >= self.max {
            self.retain_busy(&mut accounts, now);
            if accounts.len() >= self.max {
                sender = None;
            }
        }
        let account = accounts
            .entry(sender)
            .or_insert_with(|| Account::new(&self.limits, now));
        if account.connections >= self.limits.connections {
            return None;
        }
        account.connections += 1;
        Some(Place {
            senders: self.clone(),
            sender,
        })
    }

    /// Forgets senders for whom every limit is as on the first day.
    pub(crate) fn forget_idle(&self, now: Instant) {
        self.retain_busy(&mut self.lock(), now);
    }

    fn retain_busy(&self, accounts: &mut HashMap<Sender, Account>, now: Instant) {
        accounts.retain(|_, account| {
            account.refill(&self.limits, now);
            account.connections > 0 || account.budget < self.limits.burst.into()
        });
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Sender, Account>> {
        self.accounts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One connection of a sender. The place becomes free when this is dropped.
pub(crate) struct Place {
    senders: Arc<Senders>,
    sender: Sender,
}

impl Place {
    /// Whether the sender may cause this much work now. One is an ordinary
    /// request.
    pub(crate) fn spend(&self, cost: u32, now: Instant) -> bool {
        let limits = &self.senders.limits;
        let mut accounts = self.senders.lock();
        let Some(account) = accounts.get_mut(&self.sender) else {
            return false;
        };
        account.refill(limits, now);
        // With less, an expensive request could never be made.
        let cost = f64::from(cost.min(limits.burst));
        let is_enough = account.budget >= cost;
        if is_enough {
            account.budget -= cost;
        }
        is_enough
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some(account) = self.senders.lock().get_mut(&self.sender) {
            account.connections -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const LIMITS: SenderLimits = SenderLimits {
        connections: 2,
        burst: 10,
        rate: 5,
    };

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn the_budget_is_shared_by_connections_and_refills() {
        let (senders, now) = (Senders::new(LIMITS), Instant::now());
        let a = senders.connect(ip("192.0.2.1"), now).unwrap();
        let b = senders.connect(ip("192.0.2.1"), now).unwrap();
        assert!(a.spend(6, now));
        assert!(!b.spend(5, now));
        assert!(b.spend(4, now));
        assert!(!b.spend(1, now));
        assert!(b.spend(5, now + Duration::from_secs(1)));
        assert!(!b.spend(1, now + Duration::from_secs(1)));
        // Never more than the burst, but a request that costs more is possible.
        let later = now + Duration::from_secs(1000);
        assert!(a.spend(50, later));
        assert!(!a.spend(1, later));
        let other = senders.connect(ip("192.0.2.2"), now).unwrap();
        assert!(other.spend(10, now));
    }

    #[test]
    fn a_reconnection_does_not_renew_the_budget() {
        let (senders, now) = (Senders::new(LIMITS), Instant::now());
        let place = senders.connect(ip("192.0.2.1"), now).unwrap();
        assert!(place.spend(10, now));
        drop(place);
        senders.forget_idle(now);
        let place = senders.connect(ip("192.0.2.1"), now).unwrap();
        assert!(!place.spend(1, now));
    }

    #[test]
    fn connections_are_counted_by_network() {
        let (senders, now) = (Senders::new(LIMITS), Instant::now());
        let first = senders.connect(ip("2001:db8::1"), now);
        let _second = senders.connect(ip("2001:db8::ffff:2"), now).unwrap();
        assert!(senders.connect(ip("2001:db8::3"), now).is_none());
        assert!(senders.connect(ip("2001:db8:0:1::3"), now).is_some());
        drop(first);
        assert!(senders.connect(ip("2001:db8::3"), now).is_some());
        // The same IPv4 address in both notations.
        let _a = senders.connect(ip("192.0.2.1"), now).unwrap();
        let _b = senders.connect(ip("::ffff:192.0.2.1"), now).unwrap();
        assert!(senders.connect(ip("192.0.2.1"), now).is_none());
    }

    #[test]
    fn the_memory_is_bounded() {
        let (senders, now) = (Senders::with_max(LIMITS, 2), Instant::now());
        let a = senders.connect(ip("192.0.2.1"), now).unwrap();
        let _b = senders.connect(ip("192.0.2.2"), now).unwrap();
        // These two share what is left.
        let c = senders.connect(ip("192.0.2.3"), now).unwrap();
        let d = senders.connect(ip("192.0.2.4"), now).unwrap();
        assert!(c.spend(10, now));
        assert!(!d.spend(1, now));
        assert!(a.spend(10, now));
        drop((a, c, d));
        let later = now + Duration::from_secs(60);
        senders.forget_idle(later);
        assert_eq!(senders.lock().len(), 1);
    }
}
