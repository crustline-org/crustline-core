//! Finds other Hubs to synchronize with.
//!
//! A signed announcement says where a Hub is, but anybody can sign one. So an
//! address is only a candidate until the Hub there has proven its identity,
//! and strangers can cause only a few connections (section 13.5 of the
//! architecture plan). Neighbours from the configuration are always kept.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use crustline_core::hub_announcement::SYNC;
use crustline_core::record::SubjectId;
use crustline_net::hub::{HubAddress, HubConnector};
use crustline_net::outgoing::{self, AddressRange, is_public, network_of};
use tokio::time::{Instant, timeout};

use crate::client::HttpPeer;
use crate::neighbour::{Context, Neighbour};
use crate::store::{KnownHub, MAX_SAMPLE, Scope, Store};
use crate::sync::Peer;

/// Most connections to candidates in one round.
const MAX_ATTEMPTS: usize = 8;
/// Most connections to unknown Hubs in one network (/24 or /48) per
/// [`BUDGET_WINDOW`], so that announcements cannot direct many Hubs at a victim.
const MAX_ATTEMPTS_PER_NETWORK: u32 = 4;
/// Most announcements that one round takes from the database.
const MAX_ANNOUNCED: usize = 32;
/// Failures in a row after which a neighbour is replaced.
const PATIENCE: u32 = 5;
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// A Hub in the address book is checked again after this time, in milliseconds.
const RECHECK: u64 = 6 * 3_600_000;

// In intervals between two synchronizations, which are one minute by default.

/// Between two rounds when no neighbour is missing.
const CALM: u32 = 10;
const BUDGET_WINDOW: u32 = 60;
/// How often the newest neighbour is replaced. Without this, nobody would read
/// a Hub that starts when all others already have enough neighbours. The older
/// ones stay, so that a flood of new Hubs cannot push them out.
const ROTATION: u32 = 60;
/// Before the second attempt with a candidate. Doubles each time.
const FIRST_PAUSE: u32 = 10;
const LONGEST_PAUSE: u32 = 24 * 60;
/// For Hubs that have answered before. The fault may be on this side.
const LONGEST_PAUSE_OF_KNOWN: u32 = 60;

pub(crate) struct Discovery {
    context: Context,
    /// The identity of this Hub.
    own: SubjectId,
    /// How many neighbours are wanted, with those from the configuration.
    wanted: usize,
    /// Networks that are not public, but may be connected to.
    allowed: Vec<AddressRange>,
    configured: Vec<Neighbour>,
    /// The oldest first.
    found: Vec<Found>,
    failures: HashMap<String, Failure>,
    /// Connections to each network, and since when they are counted.
    budgets: HashMap<IpAddr, (Instant, u32)>,
    last_change: Instant,
}

struct Found {
    neighbour: Neighbour,
    id: SubjectId,
    area: Option<IpAddr>,
    scope: Scope,
}

struct Failure {
    pause: Duration,
    until: Instant,
}

struct Candidate {
    address: HubAddress,
    is_known: bool,
    last_read: u64,
}

/// A Hub that has proven its identity just now.
struct Met {
    id: SubjectId,
    address: HubAddress,
    resolved: Vec<SocketAddr>,
    /// The network that probably belongs to one operator. `None` for local
    /// addresses.
    area: Option<IpAddr>,
    scope: Scope,
}

impl Discovery {
    pub fn new(
        context: Context,
        own: SubjectId,
        wanted: usize,
        allowed: Vec<AddressRange>,
        configured: Vec<Neighbour>,
    ) -> Self {
        Self {
            context,
            own,
            wanted,
            allowed,
            configured,
            found: Vec::new(),
            failures: HashMap::new(),
            budgets: HashMap::new(),
            last_change: Instant::now(),
        }
    }

    pub async fn run(mut self) {
        if self.wanted == 0 {
            // The neighbours from the configuration live as long as this.
            return std::future::pending().await;
        }
        loop {
            if let Err(error) = self.round().await {
                eprintln!("cannot look for other Hubs: {error:#}");
            }
            let is_full = self.found.len() >= self.places();
            let pause = if is_full { CALM } else { 1 };
            tokio::time::sleep(self.context.interval * pause).await;
        }
    }

    /// How many neighbours to find.
    fn places(&self) -> usize {
        self.wanted.saturating_sub(self.configured.len())
    }

    async fn round(&mut self) -> Result<()> {
        let now = Instant::now();
        self.failures
            .retain(|_, failure| failure.until + failure.pause > now);
        let window = self.context.interval * BUDGET_WINDOW;
        self.budgets.retain(|_, (since, _)| *since + window > now);
        self.drop_lost().await?;

        let mut may_replace = self.found.len() >= self.places()
            && self.places() >= 2
            && self.last_change.elapsed() >= self.context.interval * ROTATION;
        let mut attempts = 0;
        for candidate in self.candidates(may_replace).await? {
            let name = candidate.address.to_string();
            let failure = self.failures.get(&name);
            if failure.is_some_and(|failure| failure.until > Instant::now()) {
                continue;
            }
            if attempts == MAX_ATTEMPTS {
                break;
            }
            attempts += 1;
            match self.meet(&candidate).await {
                Ok(met) => {
                    self.failures.remove(&name);
                    let (id, address) = (met.id, name);
                    let remember =
                        move |store: &mut Store, now| store.remember_hub(id, &address, false, now);
                    self.context.hub.with_store(remember).await?;
                    self.consider(met, &mut may_replace).await?;
                }
                // Not reported: strangers decide how often this happens.
                Err(_) => self.note_failure(name, candidate.is_known),
            }
        }
        Ok(())
    }

    /// Makes room for others.
    async fn drop_lost(&mut self) -> Result<()> {
        let mut configured = Vec::new();
        for neighbour in &self.configured {
            configured.extend(neighbour.id().await);
        }
        let (kept, lost): (Vec<_>, Vec<_>) = std::mem::take(&mut self.found)
            .into_iter()
            .partition(|found| !found.neighbour.is_lost() && !configured.contains(&found.id));
        self.found = kept;
        for found in lost {
            if found.neighbour.is_lost() {
                self.note_failure(found.neighbour.name(), true);
            }
            self.part(found).await?;
        }
        Ok(())
    }

    async fn part(&mut self, found: Found) -> Result<()> {
        let name = found.neighbour.name();
        println!("no longer synchronizing with {name}");
        drop(found);
        let forget = move |store: &mut Store, _| store.forget_neighbour(&name);
        self.context.hub.with_store(forget).await
    }

    fn note_failure(&mut self, name: String, is_known: bool) {
        let longest = if is_known {
            LONGEST_PAUSE_OF_KNOWN
        } else {
            LONGEST_PAUSE
        };
        let interval = self.context.interval;
        let pause = match self.failures.get(&name) {
            Some(failure) => (failure.pause * 2).min(interval * longest),
            None => interval * FIRST_PAUSE,
        };
        let until = Instant::now() + pause;
        self.failures.insert(name, Failure { pause, until });
    }

    /// Addresses worth a connection, alternating between everybody who named
    /// them. A single neighbour thus cannot decide whom this Hub meets.
    async fn candidates(&self, may_replace: bool) -> Result<Vec<Candidate>> {
        let hub = &self.context.hub;
        let mut sources = Vec::new();
        let found = self.found.iter().map(|found| &found.neighbour);
        for neighbour in self.configured.iter().chain(found) {
            // Older Hubs do not answer this. Other failures show up in the
            // synchronization.
            let Ok(Ok(hubs)) = timeout(ANSWER_TIMEOUT, neighbour.peer.hubs()).await else {
                continue;
            };
            let wires: Vec<_> = hubs.into_iter().take(MAX_SAMPLE).flatten().collect();
            sources.push(
                hub.with_store(|store, now| take_in(store, wires, now))
                    .await?,
            );
        }
        let announced = hub.with_store(|store, now| {
            let ids = store.announced_hubs(MAX_ANNOUNCED, now)?;
            find_addresses(store, ids, now)
        });
        sources.push(announced.await?);
        let (known, now) = hub
            .with_store(|store, now| Ok((store.known_hubs()?, now)))
            .await?;
        let from_book = known.iter().filter_map(|known| {
            let address = known.address.parse().ok()?;
            Some((known.id, address))
        });
        sources.push(from_book.collect());

        let mut present = HashSet::from([self.own]);
        present.extend(self.found.iter().map(|found| found.id));
        for neighbour in &self.configured {
            present.extend(neighbour.id().await);
        }
        let is_calm = self.found.len() >= self.places() && !may_replace;
        let known: HashMap<SubjectId, KnownHub> =
            known.into_iter().map(|known| (known.id, known)).collect();
        let mut addresses = HashSet::new();
        let mut candidates = Vec::new();
        for (id, address) in alternate(sources) {
            let known = known.get(&id);
            let is_checked = known.is_some_and(|known| known.last_seen + RECHECK > now);
            if present.contains(&id)
                || (is_calm && is_checked)
                || !addresses.insert(address.to_string())
            {
                continue;
            }
            candidates.push(Candidate {
                is_known: known.is_some_and(|known| known.address == address.to_string()),
                last_read: known.map_or(0, |known| known.last_read),
                address,
            });
        }
        if may_replace {
            candidates.sort_by_key(|candidate| candidate.last_read);
        }
        Ok(candidates)
    }

    /// Connects to a candidate and asks who it is.
    async fn meet(&mut self, candidate: &Candidate) -> Result<Met> {
        let address = &candidate.address;
        let resolve = outgoing::resolve(address.host(), address.port(), &self.allowed);
        let resolved = timeout(RESOLVE_TIMEOUT, resolve).await??;
        // One address of each kind. A name could lead to very many.
        let v4 = resolved.iter().find(|address| address.is_ipv4());
        let v6 = resolved.iter().find(|address| address.is_ipv6());
        let resolved: Vec<_> = v4.into_iter().chain(v6).copied().collect();
        let ip = resolved.first().context("the name has no address")?.ip();
        let is_local = !is_public(ip);
        if !is_local && !candidate.is_known {
            for address in &resolved {
                self.spend(network_of(address.ip(), 24, 48))?;
            }
        }
        let ask = self.ask(address, &resolved);
        let (id, scope) = timeout(ANSWER_TIMEOUT, ask).await??;
        Ok(Met {
            id,
            address: address.clone().with_id(id),
            resolved,
            area: (!is_local).then(|| network_of(ip, 16, 32)),
            scope,
        })
    }

    async fn ask(
        &self,
        address: &HubAddress,
        resolved: &[SocketAddr],
    ) -> Result<(SubjectId, Scope)> {
        let network = self.context.network;
        let resolved = resolved.to_vec();
        let connector = HubConnector::new_resolved(address.clone(), network, resolved);
        let peer = HttpPeer::with_connector(connector, &self.context.scope);
        ensure!(
            peer.network().await? == network,
            "it belongs to another network"
        );
        let id = peer.id().await.context("the Hub has no identity")?;
        ensure!(id != self.own, "this is the own address");
        Ok((id, peer.scope().await?))
    }

    fn spend(&mut self, network: IpAddr) -> Result<()> {
        let (_, count) = self.budgets.entry(network).or_insert((Instant::now(), 0));
        ensure!(
            *count < MAX_ATTEMPTS_PER_NETWORK,
            "too many attempts in this network"
        );
        *count += 1;
        Ok(())
    }

    /// Makes the Hub a neighbour if there is a place for it, or if it may
    /// replace the newest one.
    async fn consider(&mut self, met: Met, may_replace: &mut bool) -> Result<()> {
        let places = self.places();
        let is_replacement = self.found.len() >= places;
        if is_replacement && !*may_replace {
            return Ok(());
        }
        let others = &self.found[..self.found.len() - usize::from(is_replacement)];
        // With a Hub for other games there is nothing to exchange. And if all
        // neighbours had only some of the games, others could be missing.
        let own = &self.context.scope;
        let is_partial = |scope: &Scope| !scope.covers(own);
        let partial = others.iter().filter(|found| is_partial(&found.scope));
        let is_suitable = met.scope.overlaps(own)
            && (!is_partial(&met.scope) || partial.count() < places / 2)
            && others.iter().all(|found| found.id != met.id)
            && (met.area.is_none() || others.iter().all(|found| found.area != met.area));
        if !is_suitable {
            return Ok(());
        }
        if is_replacement {
            *may_replace = false;
            if let Some(newest) = self.found.pop() {
                self.part(newest).await?;
            }
        }
        println!("synchronizing with {}", met.address.to_full_text());
        let network = self.context.network;
        let connect =
            || HubConnector::new_resolved(met.address.clone(), network, met.resolved.clone());
        self.found.push(Found {
            neighbour: Neighbour::start(&self.context, connect, Some(PATIENCE)),
            id: met.id,
            area: met.area,
            scope: met.scope,
        });
        self.last_change = Instant::now();
        Ok(())
    }
}

type Claim = (SubjectId, HubAddress);

/// Verifies what a neighbour says about other Hubs, like any other records.
fn take_in(store: &mut Store, wires: Vec<Vec<u8>>, now: u64) -> Result<Vec<Claim>> {
    let ids = wires
        .iter()
        .filter_map(|wire| crustline_core::record::Record::parse(wire).ok())
        .map(|record| record.subject_id());
    let mut ids: Vec<_> = ids.collect();
    ids.dedup();
    let wires: Vec<_> = wires.iter().map(Vec::as_slice).collect();
    store.publish(&wires, now)?;
    find_addresses(store, ids, now)
}

fn find_addresses(store: &Store, ids: Vec<SubjectId>, now: u64) -> Result<Vec<Claim>> {
    let mut claims = Vec::new();
    for id in ids {
        let Some(announcement) = store.hub_announcement(id, now)? else {
            continue;
        };
        if !announcement.has(SYNC) {
            continue;
        }
        let mut endpoints = announcement.endpoints.iter();
        let address = endpoints.find_map(|endpoint| {
            // Low ports belong to other services, which must not be disturbed.
            let is_possible = endpoint.port == 443 || endpoint.port >= 1024;
            let address = HubAddress::from_parts(&endpoint.host, endpoint.port);
            address.ok().filter(|_| is_possible)
        });
        claims.extend(address.map(|address| (id, address)));
    }
    Ok(claims)
}

/// Takes one item from each list in turn.
fn alternate<T>(lists: Vec<Vec<T>>) -> Vec<T> {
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
    use super::*;

    #[test]
    fn every_source_gets_its_turn() {
        let mixed = alternate(vec![vec![1, 2, 3], vec![], vec![4], vec![5, 6]]);
        assert_eq!(mixed, [1, 4, 5, 2, 6, 3]);
    }
}
