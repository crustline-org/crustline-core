//! Finds more Hubs than those that the user has named.
//!
//! Hubs, game servers and lists only propose addresses. A Hub counts as found
//! after it has proven its identity.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::net::IpAddr;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use crustline_core::hub_announcement::{CATALOG, HubAnnouncement};
use crustline_core::record::{Network, SubjectId};
use crustline_core::verifier::Verifier;
use crustline_net::candidate::{Route, alternate, announced_address};
use crustline_net::hub::{HubAddress, HubConnector};
use crustline_net::outgoing::AddressRange;
use crustline_net::{random, system_clock};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout_at};

use crate::hub::HubClient;
use crate::hub_list::HubList;

/// Most Hubs that one other Hub can name at once.
const MAX_NAMED: usize = 16;
/// Most candidates that are tried at the same time, and in one search.
const MAX_PARALLEL: usize = 8;
const MAX_ATTEMPTS: usize = 24;
/// For the answers of those who know other Hubs, and again for the candidates.
const PATIENCE: Duration = Duration::from_secs(3);
/// A Hub that failed is not tried again for this long.
const FAILURE_PAUSE: Duration = Duration::from_secs(30 * 60);
/// With fewer Hubs in the list, a program should look for others.
const ENOUGH_KNOWN: usize = 10;

/// Finds Hubs and remembers those that have proven their identity.
pub struct Finder {
    network: Network,
    /// Networks that are not public, but may be connected to.
    allowed: Vec<AddressRange>,
    list: HubList,
    failures: HashMap<String, Instant>,
}

/// What to look for.
#[derive(Default)]
pub struct Search<'a> {
    /// Hubs that are in use. They are asked for others and not found again.
    pub present: &'a [HubClient],
    /// Addresses from elsewhere, such as a game server.
    pub hints: Vec<HubAddress>,
    /// The Hubs have to store servers of this game.
    pub game: Option<&'a str>,
    /// Stops as soon as there are this many.
    pub wanted: usize,
}

struct Met {
    client: HubClient,
    id: SubjectId,
    /// The network that probably belongs to one operator.
    area: Option<IpAddr>,
    has_game: bool,
}

impl Finder {
    pub fn new(network: Network, allowed: Vec<AddressRange>, list: HubList) -> Self {
        Self {
            network,
            allowed,
            list,
            failures: HashMap::new(),
        }
    }

    /// Whether the list has too few Hubs to find others when these are gone.
    pub fn knows_few(&self) -> bool {
        self.list.len() < ENOUGH_KNOWN
    }

    /// Adds those of the Hubs to the list that have proven their identity.
    pub fn remember(&mut self, hubs: &[HubClient]) -> Result<()> {
        let proven = hubs.iter().filter_map(HubClient::proven_address);
        self.list.remember(proven, system_clock())
    }

    /// Does not find this Hub for a while, although it may prove its identity.
    pub fn avoid(&mut self, hub: &HubAddress) {
        let until = Instant::now() + FAILURE_PAUSE;
        self.failures.insert(hub.to_string(), until);
    }

    /// Looks for Hubs. Those in different networks are preferred, because one
    /// operator could run all Hubs in the same one.
    pub async fn find(&mut self, search: Search<'_>) -> Result<Vec<HubClient>> {
        if search.wanted == 0 {
            return Ok(Vec::new());
        }
        let known = shuffled(self.list.addresses())?;
        let (named, areas) = self.ask(search.present).await;
        let mut lists = vec![known, search.hints];
        lists.extend(named);
        let met = self.meet_all(
            alternate(lists),
            search.present,
            areas,
            search.game,
            search.wanted,
        );
        met.await
    }

    /// Adds Hubs to the list that are not in it yet, without using them.
    pub async fn learn(&mut self, present: &[HubClient], hints: Vec<HubAddress>) -> Result<()> {
        let known: HashSet<_> = self.list.addresses().iter().map(HubAddress::id).collect();
        let (mut lists, areas) = self.ask(present).await;
        lists.push(hints);
        let mut candidates = alternate(lists);
        candidates.retain(|hub| hub.id().is_none() || !known.contains(&hub.id()));
        let wanted = ENOUGH_KNOWN.saturating_sub(self.list.len());
        self.meet_all(candidates, present, areas, None, wanted)
            .await?;
        Ok(())
    }

    /// Asks Hubs for others. Also returns their networks.
    async fn ask(&self, hubs: &[HubClient]) -> (Vec<Vec<HubAddress>>, Vec<IpAddr>) {
        let deadline = Instant::now() + PATIENCE;
        let named = hubs
            .iter()
            .cloned()
            .map(|hub| async move { hub.hubs().await });
        let routes = hubs.iter().cloned().map(|hub| {
            let allowed = self.allowed.clone();
            async move { Route::find(hub.address(), &allowed).await }
        });
        let (named, routes) = tokio::join!(all_until(deadline, named), all_until(deadline, routes));
        // Older Hubs name no others, and one that fails does not affect the
        // rest.
        let named = named.into_iter();
        let areas = routes.into_iter().filter_map(|route| route.area);
        (
            named.map(|named| read(self.network, named)).collect(),
            areas.collect(),
        )
    }

    async fn meet_all(
        &mut self,
        candidates: Vec<HubAddress>,
        present: &[HubClient],
        mut areas: Vec<IpAddr>,
        game: Option<&str>,
        wanted: usize,
    ) -> Result<Vec<HubClient>> {
        let now = Instant::now();
        self.failures.retain(|_, until| *until > now);
        let mut ids: HashSet<_> = present.iter().filter_map(HubClient::id).collect();
        let mut names: HashSet<_> = present
            .iter()
            .map(|hub| hub.address().to_string())
            .collect();
        let mut candidates = candidates
            .into_iter()
            .filter(|hub| {
                let name = hub.to_string();
                let is_present = hub.id().is_some_and(|id| ids.contains(&id));
                !is_present && !self.failures.contains_key(&name) && names.insert(name)
            })
            .take(MAX_ATTEMPTS)
            .collect::<Vec<_>>()
            .into_iter();

        let (mut found, mut spare, mut proven) = (Vec::new(), Vec::new(), Vec::new());
        let mut unanswered = HashSet::new();
        let mut tasks = JoinSet::new();
        let deadline = Instant::now() + PATIENCE;
        while found.len() < wanted {
            while tasks.len() < MAX_PARALLEL
                && let Some(hub) = candidates.next()
            {
                unanswered.insert(hub.to_string());
                let game = game.map(String::from);
                tasks.spawn(meet(hub, self.network, self.allowed.clone(), game));
            }
            let Ok(Some(result)) = timeout_at(deadline, tasks.join_next()).await else {
                break;
            };
            let Ok(met) = result? else {
                continue;
            };
            unanswered.remove(&met.client.address().to_string());
            proven.extend(met.client.proven_address());
            if !met.has_game || !ids.insert(met.id) {
                continue;
            }
            match met.area {
                Some(area) if areas.contains(&area) => spare.push(met.client),
                area => {
                    areas.extend(area);
                    found.push(met.client);
                }
            }
        }
        // If the search ended early, the others may just have been slower.
        if found.len() < wanted {
            let until = Instant::now() + FAILURE_PAUSE;
            let failed = unanswered.into_iter().map(|name| (name, until));
            self.failures.extend(failed);
            spare.truncate(wanted - found.len());
            found.extend(spare);
        }
        self.list.remember(proven, system_clock())?;
        Ok(found)
    }
}

/// The results of those that are ready in time.
async fn all_until<T: Send + 'static>(
    deadline: Instant,
    tasks: impl Iterator<Item = impl Future<Output = Result<T>> + Send + 'static>,
) -> Vec<T> {
    let mut tasks: JoinSet<_> = tasks.collect();
    let mut results = Vec::new();
    while let Ok(Some(result)) = timeout_at(deadline, tasks.join_next()).await {
        results.extend(result.ok().and_then(Result::ok));
    }
    results
}

/// Verifies the announcements that a Hub returned.
fn read(network: Network, named: Vec<Vec<Vec<u8>>>) -> Vec<HubAddress> {
    let named = named.into_iter().take(MAX_NAMED);
    named
        .filter_map(|records| {
            let mut verifier = Verifier::new(network);
            let mut last = None;
            for wire in &records {
                last = Some(verifier.process(wire, system_clock()).ok()?);
            }
            let record = last?;
            let announcement = HubAnnouncement::from_record(&record)?;
            let address = announced_address(&announcement)?;
            announcement
                .has(CATALOG)
                .then(|| address.with_id(record.subject_id()))
        })
        .collect()
}

/// Connects to a candidate, which has to prove its identity.
async fn meet(
    address: HubAddress,
    network: Network,
    allowed: Vec<AddressRange>,
    game: Option<String>,
) -> Result<Met> {
    ensure!(address.is_encrypted(), "the Hub cannot prove its identity");
    let Route { resolved, area } = Route::find(&address, &allowed).await?;
    let connector = HubConnector::new_resolved(address, network, resolved);
    let client = HubClient::with_connector(connector, network);
    let games = client.games().await?;
    let id = client.id().context("the Hub has no identity")?;
    let has_game = match (game, games) {
        (Some(game), Some(games)) => games.contains(&game.into_bytes()),
        _ => true,
    };
    Ok(Met {
        client,
        id,
        area,
        has_game,
    })
}

/// In a random order, so that Hubs that are gone do not always come first.
fn shuffled<T>(items: Vec<T>) -> Result<Vec<T>> {
    let keyed = items.into_iter().map(|item| Ok((random::<8>()?, item)));
    let mut keyed = keyed.collect::<Result<Vec<_>>>()?;
    keyed.sort_by_key(|(key, _)| *key);
    Ok(keyed.into_iter().map(|(_, item)| item).collect())
}
