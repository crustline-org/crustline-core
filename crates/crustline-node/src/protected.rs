//! A server whose address nobody should know: everything between the node and
//! the internet goes through relays.
//!
//! There is no way back to the direct one. While no relay can be reached, the
//! server is offline.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use crustline_client::hub::HubClient;
use crustline_core::announcement::{Endpoint, Kind, Purpose, Transport};
use crustline_core::record::Network;
use crustline_net::hub::{HubAddress, HubConnector};
use crustline_net::identity::LocalIdentity;
use crustline_relay::address::RelayAddress;
use crustline_relay::tunnel::{Credentials, Link, Ports, State, Targets, keep};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, watch};
use tokio::task::JoinSet;

use crate::settings::SIGN_IN_PORT;
use crate::status::{Reports, changed};

/// After an error that may last, such as too many open files.
const PAUSE: Duration = Duration::from_millis(200);

/// The tunnels to all relays of the owner.
#[derive(Clone, Default)]
pub struct Relays(Arc<Vec<Relay>>);

struct Relay {
    address: RelayAddress,
    state: watch::Receiver<State>,
}

/// What the owner should know about one relay.
pub struct RelayView {
    /// Without the RelayID.
    pub address: String,
    pub state: RelayState,
}

pub enum RelayState {
    Opening,
    Open { round_trip: Duration },
    Failed { reason: String },
}

/// Ends all connections when it is dropped.
pub struct Protected {
    relays: Relays,
    changed: Arc<Notify>,
    tasks: JoinSet<()>,
}

impl Relays {
    /// Where players can connect now. The first relay of the owner comes first.
    pub fn endpoints(&self) -> Vec<Endpoint> {
        let mut endpoints = Vec::new();
        for (priority, relay) in (0..).zip(self.0.iter()) {
            let State::Open(link) = &*relay.state.borrow() else {
                continue;
            };
            let Ports { sign_in, game } = link.ports();
            let ports = [
                (Purpose::Node, Transport::Tcp, sign_in),
                (Purpose::Game, Transport::Udp, game),
            ];
            endpoints.extend(ports.map(|(purpose, transport, port)| Endpoint {
                kind: Kind::Relay,
                purpose,
                transport,
                host: relay.address.host.clone(),
                port,
                priority,
            }));
        }
        endpoints
    }

    pub fn view(&self) -> Vec<RelayView> {
        let views = self.0.iter().map(|relay| RelayView {
            address: relay.address.host_and_port(),
            state: match &*relay.state.borrow() {
                State::Opening => RelayState::Opening,
                State::Open(link) => RelayState::Open {
                    round_trip: link.round_trip(),
                },
                State::Failed(reason) => RelayState::Failed {
                    reason: reason.clone(),
                },
            },
        });
        views.collect()
    }

    /// The first tunnel that is open.
    fn link(&self) -> Option<Link> {
        self.0
            .iter()
            .find_map(|relay| match &*relay.state.borrow() {
                State::Open(link) => Some(link.clone()),
                _ => None,
            })
    }
}

impl Protected {
    /// Opens tunnels to all of the relays and keeps them.
    pub fn start(relays: &[RelayAddress], identity: &LocalIdentity, targets: Targets) -> Self {
        let credentials = Arc::new(Credentials::new(identity));
        let changed = Arc::new(Notify::new());
        let mut tasks = JoinSet::new();
        let wish = Ports {
            sign_in: SIGN_IN_PORT,
            game: targets.game.port(),
        };
        let relays = relays.iter().map(|address| {
            let (sender, state) = watch::channel(State::Opening);
            let credentials = credentials.clone();
            tasks.spawn(keep(address.clone(), credentials, targets, wish, sender));
            let name = address.host_and_port();
            tasks.spawn(report(name, state.clone(), changed.clone()));
            Relay {
                address: address.clone(),
                state,
            }
        });
        Self {
            relays: Relays(Arc::new(relays.collect())),
            changed,
            tasks,
        }
    }

    pub fn relays(&self) -> Relays {
        self.relays.clone()
    }

    /// A Hub that sees only the address of a relay.
    pub async fn hub(&mut self, address: HubAddress, network: Network) -> Result<HubClient> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let by = listener.local_addr()?;
        let connector = HubConnector::new_forwarded(address.clone(), network, by)
            .with_context(|| format!("{address} cannot be used behind a relay"))?;
        self.tasks
            .spawn(lead_to_hub(listener, address, self.relays()));
        Ok(HubClient::with_connector(connector, network))
    }

    /// Adds where players connect to what the game reports. While that is
    /// nowhere, there is nothing to announce.
    pub fn reports(&mut self, mut game: Reports) -> Reports {
        let (sender, reports) = watch::channel(None);
        let (relays, news) = (self.relays(), self.changed.clone());
        self.tasks.spawn(async move {
            loop {
                let endpoints = relays.endpoints();
                let mut status = game.borrow_and_update().clone();
                status = status.filter(|_| !endpoints.is_empty());
                if let Some(status) = &mut status {
                    status.endpoints = endpoints;
                }
                sender.send_if_modified(|old| {
                    let is_changed = *old != status;
                    *old = status;
                    is_changed
                });
                tokio::select! {
                    () = changed(&mut game) => {}
                    () = news.notified() => {}
                }
            }
        });
        reports
    }
}

/// Writes changes to the log and passes them on.
async fn report(name: String, mut state: watch::Receiver<State>, news: Arc<Notify>) {
    let mut last = String::new();
    while state.changed().await.is_ok() {
        match &*state.borrow_and_update() {
            State::Opening => {}
            State::Open(link) => {
                let Ports { sign_in, game } = link.ports();
                println!("relay {name}: open, game on port {game}, sign-in on port {sign_in}");
                last.clear();
            }
            // An attempt that fails like the one before is not news.
            State::Failed(reason) if *reason == last => {}
            State::Failed(reason) => {
                eprintln!("relay {name}: {reason}");
                last.clone_from(reason);
            }
        }
        news.notify_one();
    }
}

async fn lead_to_hub(listener: TcpListener, hub: HubAddress, relays: Relays) {
    let mut connections = JoinSet::new();
    loop {
        while connections.try_join_next().is_some() {}
        match listener.accept().await {
            Ok((stream, _)) => {
                let (hub, relays) = (hub.clone(), relays.clone());
                connections.spawn(async move {
                    if let Err(error) = connect(stream, &hub, &relays).await {
                        eprintln!("{hub}: {error:#}");
                    }
                });
            }
            Err(_) => tokio::time::sleep(PAUSE).await,
        }
    }
}

async fn connect(stream: TcpStream, hub: &HubAddress, relays: &Relays) -> Result<()> {
    let link = relays.link().context("no relay can be reached")?;
    link.reach_hub(hub.host(), hub.port(), stream).await
}

/// Finds the game on this machine or in its local network.
pub async fn find_game(host: &str, port: u16) -> Result<SocketAddr> {
    let found = tokio::net::lookup_host((host, port)).await;
    let found: Vec<_> = found
        .with_context(|| format!("the game address {host} is not found"))?
        .collect();
    let v4 = found.iter().find(|address| address.is_ipv4());
    let address = v4.or(found.first());
    address
        .copied()
        .with_context(|| format!("{host} has no address"))
}
