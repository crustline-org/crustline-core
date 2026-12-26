//! Who has sent packets to a server.
//!
//! A relay forwards the packets of the game only to somebody who has sent one
//! before. A server therefore cannot reach arbitrary addresses through it.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use crustline_net::outgoing::network_of;

/// A player who has been silent for this long has left.
pub const SILENCE: Duration = Duration::from_secs(3 * 60);

/// Most players of one server at the same time, and those with the same
/// address.
const MAX_FLOWS: usize = 4096;
const MAX_SAME_ADDRESS: usize = 64;
/// Packets that one player may send per second, in the long run and at once.
/// Games send some hundreds at most.
const RATE: f64 = 2000.0;
const BURST: f64 = 2000.0;

/// Counts what each address has, so that one cannot take all places.
pub struct Crowd {
    total: usize,
    present: HashMap<IpAddr, usize>,
    max_total: usize,
    max_same: usize,
}

impl Crowd {
    pub fn new(max_total: usize, max_same: usize) -> Self {
        Self {
            total: 0,
            present: HashMap::new(),
            max_total,
            max_same,
        }
    }

    /// Whether there is a place. It has to be given back with [`Self::leave`].
    pub fn enter(&mut self, address: IpAddr) -> bool {
        let place = place(address);
        let same = self.present.get(&place).copied().unwrap_or_default();
        let is_possible = self.total < self.max_total && same < self.max_same;
        if is_possible {
            self.total += 1;
            self.present.insert(place, same + 1);
        }
        is_possible
    }

    pub fn leave(&mut self, address: IpAddr) {
        let place = place(address);
        if let Some(same) = self.present.get_mut(&place) {
            *same -= 1;
            self.total -= 1;
            if *same == 0 {
                self.present.remove(&place);
            }
        }
    }
}

/// One IPv4 address, or an IPv6 network of the size that one customer gets.
fn place(address: IpAddr) -> IpAddr {
    network_of(address.to_canonical(), 32, 64)
}

pub struct Flows {
    /// By the address as the node knows it.
    flows: HashMap<SocketAddr, Flow>,
    crowd: Crowd,
}

struct Flow {
    /// The address as this system writes it. A socket for both versions of IP
    /// writes an IPv4 address as IPv6.
    address: SocketAddr,
    last: Instant,
    /// How many packets may still come at once.
    budget: f64,
}

impl Default for Flows {
    fn default() -> Self {
        Self {
            flows: HashMap::new(),
            crowd: Crowd::new(MAX_FLOWS, MAX_SAME_ADDRESS),
        }
    }
}

impl Flows {
    /// Whether to forward a packet that has come from this address.
    pub fn arrive(&mut self, address: SocketAddr, now: Instant) -> bool {
        let player = canonical(address);
        if let Some(flow) = self.flows.get_mut(&player) {
            let elapsed = now.saturating_duration_since(flow.last).as_secs_f64();
            flow.budget = (flow.budget + elapsed * RATE).min(BURST);
            flow.last = now;
            let is_possible = flow.budget >= 1.0;
            if is_possible {
                flow.budget -= 1.0;
            }
            return is_possible;
        }
        let is_possible = self.crowd.enter(player.ip());
        if is_possible {
            let flow = Flow {
                address,
                last: now,
                budget: BURST - 1.0,
            };
            self.flows.insert(player, flow);
        }
        is_possible
    }

    /// Where to send a packet for this player.
    pub fn find(&self, player: SocketAddr) -> Option<SocketAddr> {
        self.flows.get(&player).map(|flow| flow.address)
    }

    pub fn forget_silent(&mut self, now: Instant) {
        let is_silent = |flow: &Flow| now.saturating_duration_since(flow.last) > SILENCE;
        for (player, _) in self.flows.extract_if(|_, flow| is_silent(flow)) {
            self.crowd.leave(player.ip());
        }
    }
}

fn canonical(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip().to_canonical(), address.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn only_those_who_came_are_answered() {
        let (mut flows, now) = (Flows::default(), Instant::now());
        let (player, mapped) = (address("192.0.2.7:9"), address("[::ffff:192.0.2.7]:9"));
        assert_eq!(flows.find(player), None);
        assert!(flows.arrive(mapped, now));
        assert_eq!(flows.find(player), Some(mapped));
        assert_eq!(flows.find(address("192.0.2.7:10")), None);
        flows.forget_silent(now + SILENCE);
        assert!(flows.find(player).is_some());
        flows.forget_silent(now + SILENCE + Duration::from_secs(1));
        assert_eq!(flows.find(player), None);
        assert_eq!(flows.crowd.total, 0);
    }

    #[test]
    fn one_player_cannot_flood_the_server() {
        let (mut flows, now) = (Flows::default(), Instant::now());
        let player = address("192.0.2.7:9");
        let mut arrive = |now| (0..10_000).filter(|_| flows.arrive(player, now)).count();
        assert_eq!(arrive(now), BURST as usize);
        assert_eq!(arrive(now + Duration::from_millis(500)), 1000);
    }

    #[test]
    fn one_address_cannot_take_all_places() {
        let (mut flows, now) = (Flows::default(), Instant::now());
        let ports = |flows: &mut Flows, ip: &str| {
            let ip = ip.parse().unwrap();
            let addresses = (1..=100).map(|port| SocketAddr::new(ip, port));
            addresses.filter(|from| flows.arrive(*from, now)).count()
        };
        assert_eq!(ports(&mut flows, "192.0.2.7"), MAX_SAME_ADDRESS);
        assert_eq!(ports(&mut flows, "192.0.2.8"), MAX_SAME_ADDRESS);
        assert_eq!(ports(&mut flows, "2001:db8::1"), MAX_SAME_ADDRESS);
        assert_eq!(ports(&mut flows, "2001:db8::2"), 0);
    }
}
