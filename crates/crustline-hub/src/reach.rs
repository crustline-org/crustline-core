//! Tells a server whether its announced address can be reached from outside.
//!
//! The Hub connects like a player and lets the server prove its key. Anybody
//! can announce any address, so this must not become a tool against others
//! (section 13.5 of the architecture plan, threats T-19 and T-25):
//!
//! - Only addresses from a valid announcement are tried, and only public ones
//!   that do not belong to this machine.
//! - A name is looked up once, and the connection goes to the result.
//! - An address from which the request came can be tried freely. Any other one
//!   is tried once per minute, a few in each network, and without details in
//!   the answer.
//! - Ports of other well-known services are not tried.

use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Extension, Router};
use crustline_client::join::{Impostor, NodeConnection, Target};
use crustline_core::announcement::{self, Announcement, Purpose, Transport};
use crustline_core::cbor::{self, Value};
use crustline_core::record::{Network, Record, SubjectId};
use crustline_net::hub::HubAddress;
use crustline_net::outgoing::{AddressRange, is_own, is_public, network_of, resolve};
use crustline_net::reach::{Checked, Outcome, PATH, Report};
use crustline_net::server::Sender;
use crustline_net::system_clock;
use tokio::time::error::Elapsed;

use crate::http::Hub;

const MAX_BODY: usize = 64;
/// For one address, with the search for it.
const TIMEOUT: Duration = Duration::from_secs(8);
/// Most addresses of one server. Further ones are left out.
const MAX_ADDRESSES: usize = 4;
/// How long a result answers the same question again.
const REPEAT: Duration = Duration::from_secs(15);
/// Most results that are kept.
const MAX_JOBS: usize = 10_000;
/// Most servers that are checked at the same time.
const MAX_RUNNING: usize = 32;
/// The same for requests from one network, and for requests whose origin is
/// unknown because another server passes them on.
const MAX_RUNNING_PER_NETWORK: usize = 2;
const MAX_RUNNING_UNKNOWN: usize = 16;

/// Between two attempts with an address from which no request came.
const FOREIGN_INTERVAL: Duration = Duration::from_secs(60);
/// Most such addresses in one network, and altogether, within that time.
const MAX_FOREIGN_PER_NETWORK: usize = 10;
const MAX_FOREIGN: usize = 300;

pub struct Checker {
    hub: Arc<Hub>,
    network: Network,
    /// Networks that are not public, but may be contacted.
    allowed: Vec<AddressRange>,
    /// The public address of this Hub, which a router may hold.
    own: Option<HubAddress>,
    state: Mutex<Checks>,
}

#[derive(Default)]
struct Checks {
    jobs: HashMap<(SubjectId, Option<IpAddr>), Job>,
    /// How many are running for each network.
    running: HashMap<Option<IpAddr>, usize>,
    foreign: Foreign,
}

struct Job {
    started: Instant,
    /// `None` while it is running.
    checked: Option<Vec<Checked>>,
}

/// What a server has published, as far as a check needs it.
struct Published {
    identity: Vec<Vec<u8>>,
    addresses: Vec<(String, u16)>,
}

impl Checker {
    /// Local addresses are contacted only within `allowed`. `own` is where
    /// others reach this Hub.
    pub fn new(
        hub: Arc<Hub>,
        network: Network,
        allowed: Vec<AddressRange>,
        own: Option<HubAddress>,
    ) -> Arc<Self> {
        Arc::new(Self {
            hub,
            network,
            allowed,
            own,
            state: Mutex::default(),
        })
    }

    /// Returns `None` if the server has no announcement here. Otherwise begins
    /// a check, or tells how the latest one has ended.
    async fn ask(
        self: &Arc<Self>,
        server: SubjectId,
        sender: Option<IpAddr>,
    ) -> Result<Option<Report>> {
        let Some(published) = self.published(server).await? else {
            return Ok(None);
        };
        let key = (server, sender);
        let known = self
            .lock()
            .find_or_begin(key, &published.addresses, Instant::now());
        let checked = match known {
            Known::Result(checked) => Some(checked),
            Known::Nothing => None,
            Known::Begun => {
                let checker = self.clone();
                tokio::spawn(async move { checker.check(key, published).await });
                None
            }
        };
        Ok(Some(Report {
            observed: sender,
            checked,
        }))
    }

    async fn published(&self, server: SubjectId) -> Result<Option<Published>> {
        let read = move |store: &mut crate::store::Store, now| {
            let Some(identity) = store.identity(server)? else {
                return Ok(None);
            };
            let page = store.records(announcement::KIND, server, None, now)?;
            Ok(Some((identity, page.wires)))
        };
        let Some((identity, wires)) = self.hub.with_store(read).await? else {
            return Ok(None);
        };
        let announcements = wires.iter().filter_map(|wire| {
            let record = Record::parse(wire).ok()?;
            Announcement::from_record(&record)
        });
        let mut endpoints: Vec<_> = announcements
            .flat_map(|announcement| announcement.endpoints)
            .filter(|endpoint| {
                endpoint.purpose == Purpose::Node && endpoint.transport == Transport::Tcp
            })
            .collect();
        endpoints.sort_by_key(|endpoint| endpoint.priority);
        let mut addresses = Vec::new();
        for endpoint in endpoints {
            let address = (endpoint.host, endpoint.port);
            if addresses.len() < MAX_ADDRESSES && !addresses.contains(&address) {
                addresses.push(address);
            }
        }
        let mut records = vec![identity.inception];
        records.extend(identity.delegations);
        Ok((!addresses.is_empty()).then_some(Published {
            identity: records,
            addresses,
        }))
    }

    async fn check(&self, key: (SubjectId, Option<IpAddr>), published: Published) {
        // Ends the job even if something panics.
        let mut running = Running {
            checker: self,
            key,
            checked: Vec::new(),
        };
        let (server, sender) = key;
        let target = Target {
            network: self.network,
            server,
            identity: &published.identity,
        };
        for (host, port) in published.addresses {
            let attempt = self.check_address(&target, sender, &host, port);
            let outcome = attempt.await;
            running.checked.push(Checked {
                host,
                port,
                outcome,
            });
        }
    }

    async fn check_address(
        &self,
        target: &Target<'_>,
        sender: Option<IpAddr>,
        host: &str,
        port: u16,
    ) -> Outcome {
        if !is_allowed_port(port) {
            return Outcome::NotChecked;
        }
        let resolved = tokio::time::timeout(TIMEOUT, resolve(host, port, &self.allowed)).await;
        let Ok(Ok(addresses)) = resolved else {
            return Outcome::NotChecked;
        };
        // One attempt. The address of the sender is certainly the right one.
        let of_sender = addresses
            .iter()
            .find(|address| Some(address.ip()) == sender);
        let Some(address) = of_sender.or(addresses.first()).copied() else {
            return Outcome::NotChecked;
        };
        let is_allowed = self.is_allowed(address.ip());
        if !is_allowed && self.is_own(address.ip()).await {
            return Outcome::NotChecked;
        }
        // From within the same network, this would not be a look from outside.
        if !is_allowed && sender.is_some_and(|sender| !is_public(sender)) {
            return Outcome::NotChecked;
        }
        if Some(address.ip()) == sender {
            return try_address(target, address).await;
        }
        let permit = self
            .lock()
            .foreign
            .request(target.server, address, Instant::now());
        match permit {
            Permit::Refused => Outcome::RateLimited,
            Permit::Known(outcome) => outcome,
            Permit::Granted => {
                let outcome = without_details(try_address(target, address).await);
                self.lock().foreign.finish(address.ip(), outcome);
                outcome
            }
        }
    }

    fn is_allowed(&self, address: IpAddr) -> bool {
        self.allowed.iter().any(|range| range.contains(address))
    }

    async fn is_own(&self, address: IpAddr) -> bool {
        if is_own(address) {
            return true;
        }
        let Some(own) = &self.own else {
            return false;
        };
        if let Ok(own) = own.host().parse::<IpAddr>() {
            return own == address;
        }
        let own = resolve(own.host(), own.port(), &self.allowed);
        match tokio::time::timeout(TIMEOUT, own).await {
            Ok(Ok(own)) => own.iter().any(|own| own.ip() == address),
            _ => false,
        }
    }

    /// Every change is a single step, so a panic leaves nothing half done.
    fn lock(&self) -> MutexGuard<'_, Checks> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Running<'a> {
    checker: &'a Checker,
    key: (SubjectId, Option<IpAddr>),
    checked: Vec<Checked>,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let checked = std::mem::take(&mut self.checked);
        self.checker.lock().finish(self.key, checked);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Known {
    Result(Vec<Checked>),
    /// A check is running, or there is no room for one.
    Nothing,
    /// The caller has to do the check.
    Begun,
}

fn origin(sender: Option<IpAddr>) -> Option<IpAddr> {
    sender.map(|sender| network_of(sender, 24, 48))
}

impl Checks {
    /// A result for other addresses than the present ones does not count.
    fn find_or_begin(
        &mut self,
        key: (SubjectId, Option<IpAddr>),
        addresses: &[(String, u16)],
        now: Instant,
    ) -> Known {
        self.jobs.retain(|_, job| {
            job.checked.is_none() || now.saturating_duration_since(job.started) < REPEAT
        });
        if let Some(job) = self.jobs.get(&key) {
            let Some(checked) = &job.checked else {
                return Known::Nothing;
            };
            let present = addresses.iter().map(|(host, port)| (host, *port));
            if present.eq(checked.iter().map(|known| (&known.host, known.port))) {
                return Known::Result(checked.clone());
            }
        }
        let origin = origin(key.1);
        let most = match origin {
            Some(_) => MAX_RUNNING_PER_NETWORK,
            None => MAX_RUNNING_UNKNOWN,
        };
        let running = self.running.get(&origin).copied().unwrap_or(0);
        let all: usize = self.running.values().sum();
        if running >= most || all >= MAX_RUNNING || self.jobs.len() >= MAX_JOBS {
            return Known::Nothing;
        }
        *self.running.entry(origin).or_default() += 1;
        let job = Job {
            started: now,
            checked: None,
        };
        self.jobs.insert(key, job);
        Known::Begun
    }

    fn finish(&mut self, key: (SubjectId, Option<IpAddr>), checked: Vec<Checked>) {
        let origin = origin(key.1);
        if let Some(running) = self.running.get_mut(&origin) {
            *running -= 1;
            if *running == 0 {
                self.running.remove(&origin);
            }
        }
        if let Some(job) = self.jobs.get_mut(&key) {
            job.checked = Some(checked);
        }
    }
}

/// Attempts with addresses from which no request came. An attacker can make
/// the Hub send no more than this to a victim.
#[derive(Default)]
struct Foreign(HashMap<IpAddr, Attempt>);

struct Attempt {
    started: Instant,
    server: SubjectId,
    port: u16,
    outcome: Option<Outcome>,
}

#[derive(Debug, PartialEq, Eq)]
enum Permit {
    Granted,
    Refused,
    /// The same question was answered a moment ago.
    Known(Outcome),
}

impl Foreign {
    fn request(&mut self, server: SubjectId, address: SocketAddr, now: Instant) -> Permit {
        let ip = address.ip().to_canonical();
        self.0
            .retain(|_, attempt| now.saturating_duration_since(attempt.started) < FOREIGN_INTERVAL);
        if let Some(attempt) = self.0.get(&ip) {
            let is_same = attempt.server == server && attempt.port == address.port();
            let outcome = attempt.outcome.filter(|_| is_same);
            return outcome.map_or(Permit::Refused, Permit::Known);
        }
        let network = |ip| network_of(ip, 24, 48);
        let neighbours = self
            .0
            .keys()
            .filter(|other| network(**other) == network(ip));
        if neighbours.count() >= MAX_FOREIGN_PER_NETWORK || self.0.len() >= MAX_FOREIGN {
            return Permit::Refused;
        }
        let attempt = Attempt {
            started: now,
            server,
            port: address.port(),
            outcome: None,
        };
        self.0.insert(ip, attempt);
        Permit::Granted
    }

    fn finish(&mut self, address: IpAddr, outcome: Outcome) {
        if let Some(attempt) = self.0.get_mut(&address.to_canonical()) {
            attempt.outcome = Some(outcome);
        }
    }
}

/// What a request from elsewhere may learn. More would help to scan strangers.
fn without_details(outcome: Outcome) -> Outcome {
    match outcome {
        Outcome::Reachable | Outcome::NotChecked | Outcome::RateLimited => outcome,
        _ => Outcome::Unreachable,
    }
}

/// Ports above 1023 at which other services usually listen.
const OTHER_SERVICES: [u16; 14] = [
    1433, 1521, 2049, 2375, 3306, 3389, 5060, 5432, 5900, 6379, 6667, 9200, 11211, 27017,
];

fn is_allowed_port(port: u16) -> bool {
    port == 443 || (port >= 1024 && !OTHER_SERVICES.contains(&port))
}

async fn try_address(target: &Target<'_>, address: SocketAddr) -> Outcome {
    let attempt = async {
        let mut connection = NodeConnection::open(address).await?;
        connection.begin(target, system_clock()).await.map(drop)
    };
    match tokio::time::timeout(TIMEOUT, attempt).await {
        Ok(Ok(())) => Outcome::Reachable,
        Ok(Err(error)) => classify(&error),
        Err(_) => Outcome::Timeout,
    }
}

fn classify(error: &anyhow::Error) -> Outcome {
    if error.is::<Impostor>() {
        return Outcome::OtherServer;
    }
    if error.is::<Elapsed>() {
        return Outcome::Timeout;
    }
    match error.downcast_ref::<io::Error>().map(io::Error::kind) {
        Some(ErrorKind::ConnectionRefused) => Outcome::Refused,
        Some(ErrorKind::TimedOut | ErrorKind::HostUnreachable) => Outcome::Timeout,
        // Such as a Hub without IPv6.
        Some(ErrorKind::NetworkUnreachable | ErrorKind::AddrNotAvailable) => Outcome::NotChecked,
        _ => Outcome::OtherProgram,
    }
}

/// Belongs beside [`crate::http::router`]. Requests that did not come through
/// [`crustline_net::server::serve`] have no known sender.
pub fn router(checker: Arc<Checker>) -> Router {
    Router::new()
        .route(&format!("/crustline/v1/{PATH}"), post(answer))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(checker)
}

async fn answer(
    State(checker): State<Arc<Checker>>,
    sender: Option<Extension<Sender>>,
    body: Bytes,
) -> Response {
    let Some(server) = read_request(&body) else {
        return (StatusCode::BAD_REQUEST, "expected an array of one ServerID").into_response();
    };
    let sender = sender.map(|Extension(Sender(address))| address);
    match checker.ask(server, sender).await {
        Ok(Some(report)) => {
            let kind = [(header::CONTENT_TYPE, "application/cbor")];
            (kind, cbor::encode(&report.to_value())).into_response()
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            eprintln!("request failed: {error:#}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn read_request(body: &[u8]) -> Option<SubjectId> {
    match cbor::decode(body).ok()? {
        Value::Array(items) => match &items[..] {
            [Value::Bytes(id)] => Some(SubjectId(id.as_slice().try_into().ok()?)),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: SubjectId = SubjectId([1; 32]);
    const B: SubjectId = SubjectId([2; 32]);

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn at(text: &str) -> SocketAddr {
        SocketAddr::new(ip(text), 7443)
    }

    #[test]
    fn a_foreign_address_is_tried_once_in_a_while() {
        let (mut foreign, now) = (Foreign::default(), Instant::now());
        assert_eq!(foreign.request(A, at("1.1.1.1"), now), Permit::Granted);
        assert_eq!(foreign.request(A, at("1.1.1.1"), now), Permit::Refused);
        foreign.finish(ip("1.1.1.1"), Outcome::Reachable);
        let known = Permit::Known(Outcome::Reachable);
        assert_eq!(foreign.request(A, at("1.1.1.1"), now), known);
        // Neither another server nor another port brings a second attempt.
        assert_eq!(foreign.request(B, at("1.1.1.1"), now), Permit::Refused);
        let other_port = SocketAddr::new(ip("1.1.1.1"), 7444);
        assert_eq!(foreign.request(A, other_port, now), Permit::Refused);
        let later = now + FOREIGN_INTERVAL;
        assert_eq!(foreign.request(B, at("1.1.1.1"), later), Permit::Granted);
    }

    #[test]
    fn a_foreign_network_has_a_budget() {
        for (prefix, other) in [("1.1.1.", "1.1.2.1"), ("2a01:4f8:0:", "2a01:4f8:1::1")] {
            let (mut foreign, now) = (Foreign::default(), Instant::now());
            let suffix = if prefix.contains(':') { "::1" } else { "" };
            let mut request = |number: usize| {
                let address = format!("{prefix}{number}{suffix}");
                foreign.request(A, at(&address), now)
            };
            for number in 1..=MAX_FOREIGN_PER_NETWORK {
                assert_eq!(request(number), Permit::Granted);
            }
            assert_eq!(request(MAX_FOREIGN_PER_NETWORK + 1), Permit::Refused);
            assert_eq!(foreign.request(A, at(other), now), Permit::Granted);
        }
    }

    #[test]
    fn all_foreign_networks_share_a_budget() {
        let (mut foreign, now) = (Foreign::default(), Instant::now());
        let mut request = |number: usize| {
            let address = format!("1.{}.{}.1", number / 256, number % 256);
            foreign.request(A, at(&address), now)
        };
        for number in 0..MAX_FOREIGN {
            assert_eq!(request(number), Permit::Granted);
        }
        assert_eq!(request(MAX_FOREIGN), Permit::Refused);
    }

    #[test]
    fn a_result_is_repeated_for_a_while() {
        let (mut checks, now) = (Checks::default(), Instant::now());
        let key = (A, Some(ip("1.1.1.1")));
        assert_eq!(checks.find_or_begin(key, &[], now), Known::Begun);
        // Even a check that takes long is not begun twice.
        let later = now + 2 * REPEAT;
        assert_eq!(checks.find_or_begin(key, &[], later), Known::Nothing);
        checks.finish(key, Vec::new());
        assert_eq!(
            checks.find_or_begin(key, &[], now),
            Known::Result(Vec::new())
        );
        assert_eq!(checks.find_or_begin(key, &[], later), Known::Begun);
    }

    #[test]
    fn one_network_cannot_occupy_the_hub() {
        let (mut checks, now) = (Checks::default(), Instant::now());
        let key = |server, address| (SubjectId([server; 32]), Some(ip(address)));
        for server in 0..MAX_RUNNING_PER_NETWORK as u8 {
            let key = key(server, "1.1.1.1");
            assert_eq!(checks.find_or_begin(key, &[], now), Known::Begun);
        }
        let neighbour = key(100, "1.1.1.2");
        assert_eq!(checks.find_or_begin(neighbour, &[], now), Known::Nothing);
        let other = key(100, "1.1.2.1");
        assert_eq!(checks.find_or_begin(other, &[], now), Known::Begun);
        checks.finish(key(0, "1.1.1.1"), Vec::new());
        assert_eq!(checks.find_or_begin(neighbour, &[], now), Known::Begun);
    }

    #[test]
    fn ports_of_other_services_are_not_tried() {
        for port in [0, 22, 25, 80, 1023, 3306, 6379] {
            assert!(!is_allowed_port(port), "{port}");
        }
        for port in [443, 1024, 7443, 65535] {
            assert!(is_allowed_port(port), "{port}");
        }
    }

    #[tokio::test]
    async fn the_hub_does_not_check_its_own_machine() {
        let store = crate::store::Store::in_memory(Network([1; 8])).unwrap();
        let hub = Arc::new(Hub::new(store, system_clock));
        let own = HubAddress::from_parts("1.1.1.1", 8443).unwrap();
        let checker = Checker::new(hub, Network([1; 8]), Vec::new(), Some(own));
        let target = Target {
            network: Network([1; 8]),
            server: A,
            identity: &[],
        };
        assert!(checker.is_own(ip("1.1.1.1")).await, "behind a router");
        assert!(checker.is_own(ip("127.0.0.1")).await);
        assert!(!checker.is_own(ip("1.0.0.1")).await);
        for sender in [None, Some(ip("1.1.1.1")), Some(ip("8.8.8.8"))] {
            let outcome = checker.check_address(&target, sender, "1.1.1.1", 7443);
            assert_eq!(outcome.await, Outcome::NotChecked);
        }
        // Whoever asks from the same local network is not outside.
        let outcome = checker.check_address(&target, Some(ip("192.168.1.2")), "1.0.0.1", 7443);
        assert_eq!(outcome.await, Outcome::NotChecked);
        assert!(checker.lock().foreign.0.is_empty());
    }
}
