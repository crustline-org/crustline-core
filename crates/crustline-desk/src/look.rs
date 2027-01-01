//! Asks the Hubs what the servers say now.

use anyhow::Result;
use crustline_client::gather::Question;
use crustline_client::hub::HubClient;
use crustline_client::hub_list::HubList;
use crustline_client::hubs::{HubChoice, Hubs};
use crustline_core::announcement::About;
use crustline_core::picture::{Picture, PictureHash, Size};
use crustline_core::record::Network;
use crustline_net::hub::{HubAddress, HubConnector};
use crustline_net::outgoing::AddressRange;
use crustline_outside::List;
use tokio::sync::Mutex;

use crate::content::{Content, Key};

/// A server as the Hubs describe it.
#[derive(Clone, Debug)]
pub struct Seen {
    pub key: Key,
    pub content: Content,
    /// The word of the server.
    pub players: u64,
    pub max_players: u64,
    /// How many of the Hubs return this version.
    pub hubs: usize,
    /// When the server signed it, in Unix milliseconds.
    pub at: u64,
    /// `false` if it has a join screen that could not be read.
    pub is_complete: bool,
    /// It runs no node. The official list of its multiplayer names it, and nothing but
    /// its name and its players is known.
    pub is_outside: bool,
}

impl Seen {
    fn outside(server: &crustline_outside::Server) -> Self {
        Self {
            key: Key {
                id: hex::encode(server.id().0),
                game: server.game.clone(),
            },
            content: Content::new(&server.name, &About::default(), None, None),
            players: server.players,
            max_players: server.max_players,
            hubs: 1,
            at: 0,
            is_complete: true,
            is_outside: true,
        }
    }
}

pub struct Look {
    hubs: Mutex<Hubs>,
    clients: Vec<HubClient>,
    /// For what is not a record.
    connectors: Vec<HubConnector>,
}

impl Look {
    pub fn new(network: Network, hubs: Vec<HubAddress>, allowed: Vec<AddressRange>) -> Self {
        let clients = hubs.iter().cloned();
        let clients = clients.map(|hub| HubClient::new(hub, network)).collect();
        let connectors = hubs.iter().cloned();
        let connectors = connectors.map(|hub| HubConnector::new(hub, network));
        let connectors = connectors.collect();
        let choice = HubChoice {
            wanted: hubs.len(),
            named: hubs,
            list: HubList::default(),
            allowed,
        };
        Self {
            hubs: Mutex::new(Hubs::new(choice, network, |note| eprintln!("{note}"))),
            clients,
            connectors,
        }
    }

    pub fn hub_count(&self) -> usize {
        self.clients.len()
    }

    pub async fn servers(&self) -> Result<Vec<Seen>> {
        let mut hubs = self.hubs.lock().await;
        let catalog = hubs.ask(&Question::Servers(None)).await?.catalog;
        let mut found = Vec::new();
        for server in &catalog.servers {
            let said = &server.announcement;
            let screen = if said.has_join_screen {
                let visited = hubs.ask(&Question::Visit(server.id)).await;
                let visited = visited.ok().and_then(|found| {
                    let mut same = found.catalog.servers.into_iter();
                    same.find(|visited| visited.announcement.game == said.game)
                });
                visited.and_then(|visited| visited.join_screen)
            } else {
                None
            };
            let project = server.project.zip(catalog.project_of(server));
            found.push(Seen {
                key: Key {
                    id: hex::encode(server.id.0),
                    game: said.game.clone(),
                },
                content: Content::new(&said.name, &said.about, screen.as_ref(), project),
                players: said.players,
                max_players: said.max_players,
                hubs: server.hubs.len(),
                at: server.ts,
                is_complete: screen.is_some() || !said.has_join_screen,
                is_outside: false,
            });
        }
        found.extend(self.outside().await);
        Ok(found)
    }

    /// The servers without a node, from the first Hub that reads their lists.
    async fn outside(&self) -> Vec<Seen> {
        for hub in &self.connectors {
            let list = match hub.get("outside", &[]).await {
                Ok(Some(file)) => List::read(&file),
                Ok(None) => continue,
                Err(error) => Err(error),
            };
            match list {
                Ok(list) => return list.servers.iter().map(Seen::outside).collect(),
                Err(error) => eprintln!("the servers without a node cannot be read: {error:#}"),
            }
        }
        Vec::new()
    }

    /// `None` if no Hub has it.
    pub async fn picture(&self, hash: PictureHash) -> Option<Picture> {
        for hub in &self.clients {
            // The larger limit holds for pictures of both sizes.
            if let Ok(Some(picture)) = hub.picture(hash, Size::Screen).await {
                return Some(picture);
            }
        }
        None
    }
}
