//! What the panel says about the node, as JSON for its page.

use std::net::IpAddr;

use crustline_core::announcement::{Announcement, Purpose, Transport};
use crustline_core::record::SubjectId;
use crustline_net::outgoing::is_public;
use serde::Serialize;

use crate::accounts::{Account, Ban, Totals};
use crate::hub_state::HubState;
use crate::settings::Visibility;

/// What does not change while the node runs.
pub struct Server {
    pub id: SubjectId,
    pub announcement: Announcement,
    pub visibility: Visibility,
}

#[derive(Serialize)]
pub struct Overview {
    server_id: String,
    version: &'static str,
    name: String,
    game: String,
    visibility: Visibility,
    /// `None` as long as no game reports to the node.
    players: Option<u64>,
    max_players: u64,
    addresses: Vec<AddressView>,
    started: u64,
    now: u64,
    known_players: u64,
    active_bans: u64,
    hubs: Vec<HubView>,
    checks: Vec<Check>,
}

#[derive(Serialize)]
struct AddressView {
    purpose: &'static str,
    transport: &'static str,
    host: String,
    port: u16,
}

#[derive(Serialize)]
struct HubView {
    address: String,
    state: Listing,
    last_success: Option<u64>,
    listed_until: Option<u64>,
    failing_since: Option<u64>,
    reason: Option<String>,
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
struct Check {
    level: Level,
    title: &'static str,
    text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Level {
    Good,
    Notice,
    Problem,
}

impl Overview {
    pub fn new(server: &Server, hubs: &[HubState], totals: Totals, started: u64, now: u64) -> Self {
        let announcement = &server.announcement;
        let hubs: Vec<_> = hubs.iter().map(|hub| HubView::new(hub, now)).collect();
        let addresses = announcement.endpoints.iter().map(|endpoint| AddressView {
            purpose: match endpoint.purpose {
                Purpose::Node => "sign_in",
                Purpose::Game => "game",
            },
            transport: match endpoint.transport {
                Transport::Udp => "UDP",
                Transport::Tcp => "TCP",
                Transport::Quic => "QUIC",
            },
            host: endpoint.host.clone(),
            port: endpoint.port,
        });
        let addresses: Vec<_> = addresses.collect();
        let checks = match server.visibility {
            Visibility::Public => {
                vec![check_hubs(&hubs), check_game(), check_addresses(&addresses)]
            }
            Visibility::Private => vec![private(), check_game()],
        };
        Self {
            server_id: hex::encode(server.id.0),
            version: env!("CARGO_PKG_VERSION"),
            name: announcement.name.clone(),
            game: announcement.game.clone(),
            visibility: server.visibility,
            players: None,
            max_players: announcement.max_players,
            checks,
            addresses,
            started,
            now,
            known_players: totals.players,
            active_bans: totals.active_bans,
            hubs,
        }
    }
}

impl HubView {
    fn new(hub: &HubState, now: u64) -> Self {
        let is_listed = hub.listed_until.is_some_and(|until| until > now);
        Self {
            address: hub.address.clone(),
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

fn check_hubs(hubs: &[HubView]) -> Check {
    let count = |state| hubs.iter().filter(|hub| hub.state == state).count();
    let (total, listed) = (hubs.len(), count(Listing::Listed));
    let shown = listed + count(Listing::Unreachable);
    let (level, text) = if total == 0 {
        (
            Level::Problem,
            "Your server is public, but has no Hub to publish to.".into(),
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

fn check_game() -> Check {
    Check {
        level: Level::Notice,
        title: "Game",
        text: "No game reports to the node, so the number of players is unknown.".into(),
    }
}

fn check_addresses(addresses: &[AddressView]) -> Check {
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
        None => Check {
            level: Level::Good,
            title,
            text: "The announced addresses are public. The node cannot see from here \
                   whether a firewall blocks them."
                .into(),
        },
    }
}

#[derive(Serialize)]
pub struct PlayerView {
    player: String,
    first_seen: u64,
    last_seen: u64,
    ban: Option<BanView>,
}

impl PlayerView {
    pub fn new(account: &Account, ban: Option<&Ban>, now: u64) -> Self {
        Self {
            player: hex::encode(account.player),
            first_seen: account.first_seen,
            last_seen: account.last_seen,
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
        let level = |hubs: &[HubView]| check_hubs(hubs).level;
        assert_eq!(level(&[hub(Some(11), false)]), Level::Good);
        assert_eq!(
            level(&[hub(Some(11), false), hub(None, true)]),
            Level::Notice
        );
        assert_eq!(level(&[hub(Some(11), true)]), Level::Notice);
        assert_eq!(level(&[hub(None, false)]), Level::Notice);
        assert_eq!(level(&[hub(None, true)]), Level::Problem);
        assert_eq!(level(&[]), Level::Problem);
    }

    #[test]
    fn a_local_address_is_a_problem() {
        let level = |host: &str| {
            let address = AddressView {
                purpose: "game",
                transport: "UDP",
                host: host.into(),
                port: 7777,
            };
            check_addresses(&[address]).level
        };
        assert_eq!(level("192.168.1.5"), Level::Problem);
        assert_eq!(level("localhost"), Level::Problem);
        assert_eq!(level("8.8.8.8"), Level::Good);
        assert_eq!(level("play.example.org"), Level::Good);
    }
}
