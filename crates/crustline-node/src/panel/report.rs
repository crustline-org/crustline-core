//! What the panel says about the node, as JSON for its page.

use std::net::IpAddr;

use crustline_core::announcement::{Announcement, Kind, Purpose, Transport};
use crustline_core::record::SubjectId;
use crustline_net::outgoing::is_public;
use crustline_net::reach::Outcome;
use serde::Serialize;

use crate::accounts::{Account, Ban, Totals};
use crate::hub_state::{HubState, Reach};
use crate::protected::{RelayState, RelayView, Relays};
use crate::settings::{HostPort, Visibility};
use crate::status::{Reports, Status};

/// What does not change while the node runs.
pub struct Server {
    pub id: SubjectId,
    pub announcement: Announcement,
    pub visibility: Visibility,
    /// Where the game is asked for its state, if it can be.
    pub query: Option<HostPort>,
    pub reports: Reports,
    /// Those of a protected server.
    pub relays: Option<Relays>,
}

#[derive(Serialize)]
pub struct Overview {
    server_id: String,
    version: &'static str,
    name: String,
    game: String,
    visibility: Visibility,
    game_state: GameState,
    /// `None` if the game does not answer or cannot be asked.
    players: Option<u64>,
    max_players: u64,
    addresses: Vec<AddressView>,
    started: u64,
    now: u64,
    known_players: u64,
    active_bans: u64,
    hubs: Vec<HubView>,
    relays: Vec<RelayRow>,
    checks: Vec<Check>,
}

#[derive(Serialize)]
struct RelayRow {
    address: String,
    state: Tunnel,
    /// Between the node and the relay, there and back.
    round_trip_ms: Option<u64>,
    /// Why there is no tunnel.
    reason: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Tunnel {
    Opening,
    Open,
    Failed,
}

#[derive(Serialize)]
struct AddressView {
    is_relay: bool,
    purpose: &'static str,
    transport: &'static str,
    host: String,
    port: u16,
}

#[derive(Serialize)]
struct HubView {
    address: String,
    is_found: bool,
    state: Listing,
    last_success: Option<u64>,
    listed_until: Option<u64>,
    failing_since: Option<u64>,
    reason: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum GameState {
    /// The settings do not say where to ask.
    NotAsked,
    Answers,
    /// The Hubs do not show the server until the game answers.
    Silent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Listing {
    /// The first attempt has not ended yet.
    Waiting,
    Listed,
    /// The Hub does not answer, but still has a valid announcement.
    Unreachable,
    NotListed,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Check {
    pub level: Level,
    pub title: &'static str,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Good,
    Notice,
    Problem,
}

impl Overview {
    /// `updates` is missing if the installer does not manage the versions.
    pub fn new(
        server: &Server,
        hubs: &[HubState],
        totals: Totals,
        updates: Option<Check>,
        started: u64,
        now: u64,
    ) -> Self {
        let announcement = &server.announcement;
        let reach = hubs.iter().filter_map(|hub| hub.reach.as_ref());
        let reach: Vec<_> = reach
            .filter(|reach| reach.time + REACH_LIFETIME > now)
            .collect();
        let hubs: Vec<_> = hubs.iter().map(|hub| HubView::new(hub, now)).collect();
        let endpoints = match &server.relays {
            Some(relays) => relays.endpoints(),
            None => announcement.endpoints.clone(),
        };
        let relays = server.relays.iter().flat_map(Relays::view);
        let relays: Vec<_> = relays.map(RelayRow::new).collect();
        let addresses = endpoints.into_iter().map(|endpoint| AddressView {
            purpose: match endpoint.purpose {
                Purpose::Node => "sign_in",
                Purpose::Game => "game",
            },
            transport: match endpoint.transport {
                Transport::Udp => "UDP",
                Transport::Tcp => "TCP",
                Transport::Quic => "QUIC",
            },
            is_relay: endpoint.kind == Kind::Relay,
            host: endpoint.host,
            port: endpoint.port,
        });
        let addresses: Vec<_> = addresses.collect();
        let status = server.reports.borrow().clone();
        let game_state = match (&server.query, &status) {
            (_, None) => GameState::Silent,
            (None, Some(status)) if !status.is_told => GameState::NotAsked,
            (_, Some(_)) => GameState::Answers,
        };
        let status = status.unwrap_or_else(|| Status {
            name: announcement.name.clone(),
            players: 0,
            max_players: announcement.max_players,
            ..Status::default()
        });
        let game = check_game(game_state, server.query.as_ref());
        let mut checks = match server.visibility {
            Visibility::Public => vec![
                check_hubs(&hubs, game_state),
                game,
                check_addresses(&addresses, &reach),
            ],
            Visibility::Private => vec![private(), game],
            Visibility::Protected if relays.iter().all(|relay| relay.state != Tunnel::Open) => {
                // Without a relay, the Hubs cannot be reached either.
                vec![check_relays(&relays), game]
            }
            Visibility::Protected => vec![
                check_relays(&relays),
                check_hubs(&hubs, game_state),
                game,
                check_addresses(&addresses, &reach),
            ],
        };
        checks.extend(updates);
        Self {
            server_id: hex::encode(server.id.0),
            version: env!("CARGO_PKG_VERSION"),
            name: status.name,
            game: announcement.game.clone(),
            visibility: server.visibility,
            players: (game_state == GameState::Answers).then_some(status.players),
            max_players: status.max_players,
            game_state,
            checks,
            addresses,
            started,
            now,
            known_players: totals.players,
            active_bans: totals.active_bans,
            hubs,
            relays,
        }
    }
}

impl RelayRow {
    fn new(relay: RelayView) -> Self {
        let (state, round_trip, reason) = match relay.state {
            RelayState::Opening => (Tunnel::Opening, None, None),
            RelayState::Open { round_trip } => (Tunnel::Open, Some(round_trip), None),
            RelayState::Failed { reason } => (Tunnel::Failed, None, Some(reason)),
        };
        Self {
            address: relay.address,
            state,
            round_trip_ms: round_trip.map(|time| time.as_millis() as u64),
            reason,
        }
    }
}

/// How long the word of a Hub about the addresses counts, in milliseconds.
const REACH_LIFETIME: u64 = 15 * 60_000;

impl HubView {
    fn new(hub: &HubState, now: u64) -> Self {
        let is_listed = hub.listed_until.is_some_and(|until| until > now);
        Self {
            address: hub.address.clone(),
            is_found: hub.is_found,
            state: match (&hub.failure, is_listed) {
                (None, true) => Listing::Listed,
                (Some(_), true) => Listing::Unreachable,
                (None, false) if hub.last_success.is_none() => Listing::Waiting,
                (_, false) => Listing::NotListed,
            },
            last_success: hub.last_success,
            listed_until: hub.listed_until,
            failing_since: hub.failure.as_ref().map(|failure| failure.since),
            reason: hub.failure.as_ref().map(|failure| failure.reason.clone()),
        }
    }
}

fn private() -> Check {
    Check {
        level: Level::Good,
        title: "Server list",
        text: "Your server is private. No Hub is told about it.".into(),
    }
}

fn check_relays(relays: &[RelayRow]) -> Check {
    let count = |state| relays.iter().filter(|relay| relay.state == state).count();
    let (total, open) = (relays.len(), count(Tunnel::Open));
    let (level, text) = if open == total {
        (
            Level::Good,
            format!("{open} of {total} relays forward players. They do not see your address."),
        )
    } else if open > 0 {
        (
            Level::Notice,
            format!("Only {open} of {total} relays can be reached. Players use what is left."),
        )
    } else if count(Tunnel::Opening) > 0 {
        (
            Level::Notice,
            "The node is contacting the relays for the first time.".into(),
        )
    } else {
        (
            Level::Problem,
            "No relay can be reached, so nobody can join. The node keeps trying, and does not \
             show your address instead."
                .into(),
        )
    };
    Check {
        level,
        title: "Relays",
        text,
    }
}

fn check_hubs(hubs: &[HubView], game: GameState) -> Check {
    let count = |state| hubs.iter().filter(|hub| hub.state == state).count();
    let (total, listed) = (hubs.len(), count(Listing::Listed));
    let shown = listed + count(Listing::Unreachable);
    let (level, text) = if total == 0 {
        (
            Level::Problem,
            "Your server has no Hub to publish to, so no list shows it.".into(),
        )
    } else if game == GameState::Silent {
        (
            Level::Notice,
            "The Hubs show your server again as soon as the game answers.".into(),
        )
    } else if listed == total {
        (
            Level::Good,
            format!("{listed} of {total} Hubs show your server."),
        )
    } else if count(Listing::Waiting) > 0 {
        (
            Level::Notice,
            "The node is contacting the Hubs for the first time.".into(),
        )
    } else if shown > 0 {
        (
            Level::Notice,
            format!(
                "{listed} of {total} Hubs answer and show your server. Players who use \
                 the others may not find it."
            ),
        )
    } else {
        (
            Level::Problem,
            "No Hub shows your server. New players cannot find it. Check the internet \
             connection of this machine and the addresses of the Hubs."
                .into(),
        )
    };
    Check {
        level,
        title: "Server list",
        text,
    }
}

fn check_game(state: GameState, query: Option<&HostPort>) -> Check {
    let (level, text) = match (state, query) {
        (GameState::NotAsked, _) => (
            Level::Notice,
            "The node does not ask the game, so the number of players is unknown. For open.mp \
             and SA-MP, enter the query address in the settings."
                .into(),
        ),
        (GameState::Answers, None) => (
            Level::Good,
            "The game tells the node about its players.".into(),
        ),
        (GameState::Answers, Some(address)) => {
            (Level::Good, format!("The game answers at {address}."))
        }
        (GameState::Silent, None) => (
            Level::Problem,
            "The game no longer tells the node about its players. Check that it runs. Hubs \
             show a public server only while its game does."
                .into(),
        ),
        (GameState::Silent, Some(address)) => (
            Level::Problem,
            format!(
                "The game does not answer at {address}. Check that it runs and allows queries. \
                 Hubs show a public server only while its game answers."
            ),
        ),
    };
    Check {
        level,
        title: "Game",
        text,
    }
}

/// `reach` is what the Hubs say about the addresses. One Hub could be wrong or
/// lie, so a single good word keeps this from being a problem.
fn check_addresses(addresses: &[AddressView], reach: &[&Reach]) -> Check {
    let is_private = |address: &&AddressView| {
        address.host == "localhost"
            || address
                .host
                .parse()
                .is_ok_and(|address: IpAddr| !is_public(address))
    };
    let title = "Public address";
    match addresses.iter().find(is_private) {
        Some(AddressView { host, .. }) => Check {
            level: Level::Problem,
            title,
            text: format!(
                "Your server announces {host}, which exists only in a local network. \
                 Players on the internet cannot connect to it."
            ),
        },
        None => {
            let (level, text) = addresses
                .iter()
                .filter(|address| address.purpose == "sign_in")
                .filter_map(|address| check_from_outside(address, reach))
                .max_by_key(|(level, _)| *level as u8)
                .unwrap_or_else(|| {
                    let text = "The announced addresses are public. No Hub has checked yet \
                                whether a firewall blocks them.";
                    (Level::Good, text.into())
                });
            Check { level, title, text }
        }
    }
}

/// `None` if no Hub could try the address.
fn check_from_outside(address: &AddressView, reach: &[&Reach]) -> Option<(Level, String)> {
    let AddressView { host, port, .. } = address;
    // What a Hub says about any other address is not shown.
    let outcomes: Vec<_> = reach
        .iter()
        .flat_map(|reach| &reach.checked)
        .filter(|checked| checked.host == *host && checked.port == *port)
        .map(|checked| checked.outcome)
        .filter(|outcome| outcome.is_conclusive())
        .collect();
    let total = outcomes.len();
    if total == 0 {
        return None;
    }
    let at = format_address(host, *port);
    let failures = outcomes
        .iter()
        .filter(|outcome| **outcome != Outcome::Reachable);
    // A Hub that must not tell details says only that it has failed.
    let Some(failure) = failures
        .clone()
        .min_by_key(|outcome| **outcome == Outcome::Unreachable)
    else {
        let text = format!(
            "Players can sign in at {at}. {total} of {total} Hubs reached it from outside. They \
             cannot check the port of the game itself."
        );
        return Some((Level::Good, text));
    };
    let failed = failures.count();
    if failed < total {
        let text = format!(
            "{} of {total} Hubs reached {at} from outside. Some players may be unable to sign in.",
            total - failed
        );
        return Some((Level::Notice, text));
    }
    if address.is_relay {
        let text = format!(
            "Players cannot sign in through the relay at {at}. Whoever runs it has to open its \
             TCP and UDP ports in the firewall of that machine and of its hosting provider."
        );
        return Some((Level::Problem, text));
    }
    let reason = match failure {
        Outcome::Refused => {
            "The machine there refuses connections. Check that the port is forwarded to this \
             machine and that the node listens on it."
        }
        Outcome::OtherProgram => {
            "Another program answers there. Forward the port to the node, or choose another port."
        }
        Outcome::OtherServer => {
            "Another Crustline server answers there. Check the address and where the port is \
             forwarded to."
        }
        _ => {
            "Open this TCP port in the firewall of the machine and of the hosting provider. \
             Behind a router, also forward it to this machine."
        }
    };
    let mut text = format!("Players cannot sign in at {at}. {reason}");
    // Whether the owner has announced a wrong address.
    let observed = reach.iter().filter_map(|reach| reach.observed);
    let mut observed = observed.filter(|observed| is_public(*observed));
    if let (Ok(announced), Some(observed)) = (host.parse::<IpAddr>(), observed.next())
        && announced.is_ipv4() == observed.is_ipv4()
        && announced != observed
    {
        text.push_str(&format!(
            " The Hubs see this machine at {observed}, so the announced address may be wrong."
        ));
    }
    Some((Level::Problem, text))
}

fn format_address(host: &str, port: u16) -> String {
    match host.parse() {
        Ok(IpAddr::V6(ip)) => format!("[{ip}]:{port}"),
        _ => format!("{host}:{port}"),
    }
}

#[derive(Serialize)]
pub struct PlayerView {
    player: String,
    nickname: Option<String>,
    first_seen: u64,
    last_seen: u64,
    /// Came in through the door and is still there. Nobody can say it of those
    /// who came another way.
    is_inside: bool,
    ban: Option<BanView>,
}

impl PlayerView {
    pub fn new(account: &Account, ban: Option<&Ban>, is_inside: bool, now: u64) -> Self {
        Self {
            player: hex::encode(account.player),
            nickname: account.nickname.clone(),
            first_seen: account.first_seen,
            last_seen: account.last_seen,
            is_inside,
            ban: ban.map(|ban| BanView::new(ban, now)),
        }
    }
}

#[derive(Serialize)]
pub struct BanView {
    player: String,
    reason: String,
    created: u64,
    expires: Option<u64>,
    lifted: Option<u64>,
    is_active: bool,
}

impl BanView {
    pub fn new(ban: &Ban, now: u64) -> Self {
        Self {
            player: hex::encode(ban.player),
            reason: ban.reason.clone(),
            created: ban.created,
            expires: ban.expires,
            lifted: ban.lifted,
            is_active: ban.is_active(now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crustline_net::reach::Checked;

    use crate::hub_state::Failure;

    fn hub(listed_until: Option<u64>, is_failing: bool) -> HubView {
        let failure = is_failing.then(|| Failure {
            since: 5,
            reason: "down".into(),
        });
        let state = HubState {
            address: "https://hub.example".into(),
            last_success: listed_until.map(|_| 1),
            listed_until,
            failure,
            ..HubState::default()
        };
        HubView::new(&state, 10)
    }

    #[test]
    fn a_hub_shows_the_server_until_the_announcement_ends() {
        assert_eq!(hub(None, false).state, Listing::Waiting);
        assert_eq!(hub(Some(11), false).state, Listing::Listed);
        assert_eq!(hub(Some(11), true).state, Listing::Unreachable);
        assert_eq!(hub(Some(10), true).state, Listing::NotListed);
        assert_eq!(hub(None, true).state, Listing::NotListed);
    }

    #[test]
    fn it_is_a_problem_only_if_no_hub_shows_the_server() {
        let level = |hubs: &[HubView]| check_hubs(hubs, GameState::NotAsked).level;
        assert_eq!(level(&[hub(Some(11), false)]), Level::Good);
        assert_eq!(
            level(&[hub(Some(11), false), hub(None, true)]),
            Level::Notice
        );
        assert_eq!(level(&[hub(Some(11), true)]), Level::Notice);
        assert_eq!(level(&[hub(None, false)]), Level::Notice);
        assert_eq!(level(&[hub(None, true)]), Level::Problem);
        assert_eq!(level(&[]), Level::Problem);
        let silent = check_hubs(&[hub(None, true)], GameState::Silent);
        assert_eq!(silent.level, Level::Notice, "the game is the problem");
    }

    #[test]
    fn one_relay_is_enough() {
        let level = |states: &[Tunnel]| {
            let relays = states.iter().map(|state| RelayRow {
                address: "relay.example:7445".into(),
                state: *state,
                round_trip_ms: None,
                reason: None,
            });
            check_relays(&relays.collect::<Vec<_>>()).level
        };
        assert_eq!(level(&[Tunnel::Open, Tunnel::Open]), Level::Good);
        assert_eq!(level(&[Tunnel::Open, Tunnel::Failed]), Level::Notice);
        assert_eq!(level(&[Tunnel::Opening, Tunnel::Failed]), Level::Notice);
        assert_eq!(level(&[Tunnel::Failed]), Level::Problem);
    }

    #[test]
    fn a_local_address_is_a_problem() {
        let level = |host: &str| {
            let address = AddressView {
                is_relay: false,
                purpose: "game",
                transport: "UDP",
                host: host.into(),
                port: 7777,
            };
            check_addresses(&[address], &[]).level
        };
        assert_eq!(level("192.168.1.5"), Level::Problem);
        assert_eq!(level("localhost"), Level::Problem);
        assert_eq!(level("8.8.8.8"), Level::Good);
        assert_eq!(level("play.example.org"), Level::Good);
    }

    fn from_outside(outcomes: &[Outcome]) -> Check {
        try_address(false, outcomes)
    }

    fn try_address(is_relay: bool, outcomes: &[Outcome]) -> Check {
        let address = AddressView {
            is_relay,
            purpose: "sign_in",
            transport: "TCP",
            host: "8.8.8.8".into(),
            port: 7443,
        };
        let reach = |outcome: &Outcome| Reach {
            time: 1,
            observed: Some("9.9.9.9".parse().unwrap()),
            checked: vec![Checked {
                host: "8.8.8.8".into(),
                port: 7443,
                outcome: *outcome,
            }],
        };
        let reach: Vec<_> = outcomes.iter().map(reach).collect();
        check_addresses(&[address], &reach.iter().collect::<Vec<_>>())
    }

    #[test]
    fn a_closed_port_is_a_problem_only_if_no_hub_gets_through() {
        use Outcome::*;
        assert_eq!(from_outside(&[Reachable, Reachable]).level, Level::Good);
        assert_eq!(from_outside(&[Reachable, Timeout]).level, Level::Notice);
        assert_eq!(from_outside(&[Timeout, Refused]).level, Level::Problem);
        assert_eq!(from_outside(&[Reachable, NotChecked]).level, Level::Good);
        assert_eq!(from_outside(&[NotChecked, RateLimited]), from_outside(&[]));
    }

    #[test]
    fn the_owner_reads_what_to_do() {
        use Outcome::*;
        for (outcome, advice) in [
            (Timeout, "firewall"),
            (Refused, "refuses"),
            (OtherProgram, "Another program"),
            (OtherServer, "Another Crustline server"),
            (Unreachable, "firewall"),
        ] {
            let text = from_outside(&[Unreachable, outcome]).text;
            assert!(text.contains(advice), "{text}");
            assert!(text.contains("8.8.8.8:7443"), "{text}");
            assert!(text.contains("9.9.9.9"), "{text}");
        }
    }

    #[test]
    fn a_closed_relay_is_not_the_firewall_of_the_owner() {
        let check = try_address(true, &[Outcome::Timeout]);
        assert_eq!(check.level, Level::Problem);
        assert!(check.text.contains("Whoever runs it"), "{}", check.text);
        assert!(!check.text.contains("9.9.9.9"), "{}", check.text);
    }

    #[test]
    fn a_hub_cannot_put_other_addresses_into_the_panel() {
        let address = AddressView {
            is_relay: false,
            purpose: "sign_in",
            transport: "TCP",
            host: "8.8.8.8".into(),
            port: 7443,
        };
        let reach = Reach {
            time: 1,
            observed: None,
            checked: vec![Checked {
                host: "evil.example".into(),
                port: 1,
                outcome: Outcome::Refused,
            }],
        };
        let check = check_addresses(&[address], &[&reach]);
        assert_eq!(check, from_outside(&[]));
    }
}
