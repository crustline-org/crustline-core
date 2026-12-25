//! Which Hubs the command line asks: those that the user names, and others that
//! it finds or remembers.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, ensure};
use clap::Args;
use crustline_client::catalog::{Catalog, merge};
use crustline_client::finder::{Finder, Search};
use crustline_client::gather::{Answer, Outcome, Question, gather};
use crustline_client::hub::HubClient;
use crustline_client::hub_list::HubList;
use crustline_core::record::Network;
use crustline_net::hub::HubAddress;
use crustline_net::outgoing::AddressRange;
use crustline_net::system_clock;

/// After this time, the Hubs that have not finished are no longer waited for.
const PATIENCE: Duration = Duration::from_secs(4);

#[derive(Args)]
pub struct HubOptions {
    /// Hub to ask, such as https://192.0.2.1:8443#HUBID. Repeat it for
    /// several Hubs. Without the HubID, whoever answers is accepted. Not
    /// needed once the list has Hubs.
    #[arg(long = "hub", value_name = "ADDRESS")]
    named: Vec<HubAddress>,
    /// How many Hubs to ask. If fewer are named, others are found.
    #[arg(long, value_name = "NUMBER", default_value_t = 3)]
    ask: usize,
    /// File with the Hubs that have answered before. Another file of this kind
    /// can be used as well, one address per line.
    #[arg(long = "hub-list", value_name = "FILE", default_value = "hubs.txt")]
    list: PathBuf,
    /// Local network in which servers and Hubs may be, such as 192.168.1.0/24.
    /// Other addresses that are not public are refused, except those of --hub.
    #[arg(long = "allow-network", value_name = "NETWORK")]
    pub allowed: Vec<AddressRange>,
}

pub struct Hubs {
    /// Those that are asked.
    asked: Vec<HubClient>,
    finder: Finder,
    wanted: usize,
}

pub struct Found {
    pub catalog: Catalog,
    /// The identity records, which are not verified.
    pub identity: Vec<Vec<u8>>,
    /// How many Hubs were asked.
    pub asked: usize,
}

impl Hubs {
    pub fn new(options: HubOptions, network: Network) -> Result<Self> {
        let list = HubList::open(&options.list)?;
        let named = options.named.into_iter();
        Ok(Self {
            asked: named.map(|hub| HubClient::new(hub, network)).collect(),
            finder: Finder::new(network, options.allowed, list),
            wanted: options.ask,
        })
    }

    /// Asks all Hubs at once. One that fails does not affect the others. If all
    /// of them fail, others are looked for.
    pub async fn ask(&mut self, network: Network, question: &Question) -> Result<Found> {
        self.find(question, self.wanted.saturating_sub(self.asked.len()))
            .await?;
        ensure!(
            !self.asked.is_empty(),
            "no Hub is known or answers; name one with --hub"
        );
        let mut answers = self.gather(0, question).await;
        if !is_any_useful(&answers) {
            let first = self.asked.len();
            self.find(question, self.wanted.max(1)).await?;
            answers.extend(self.gather(first, question).await);
        }
        ensure!(is_any_useful(&answers), "no Hub could be read");
        let entries: Vec<_> = answers.into_iter().map(|answer| answer.entries).collect();
        let mut catalog = merge(network, &entries, system_clock());
        for (hub, code) in &catalog.refused {
            let address = self.asked[*hub].address();
            eprintln!("{address}: refused an announcement: {code}");
        }
        if let Question::Server(id) = question {
            // A Hub may answer with other servers than the one asked for.
            catalog.servers.retain(|server| server.id == *id);
        }
        let identity = entries.into_iter().flatten();
        Ok(Found {
            catalog,
            identity: identity.flat_map(|entry| entry.identity).collect(),
            asked: self.asked.len(),
        })
    }

    async fn find(&mut self, question: &Question, wanted: usize) -> Result<()> {
        let game = match question {
            Question::Servers(game) => game.as_deref(),
            Question::Server(_) => None,
        };
        let search = Search {
            present: &self.asked,
            game,
            wanted,
            ..Search::default()
        };
        let found = self.finder.find(search).await?;
        self.asked.extend(found);
        Ok(())
    }

    async fn gather(&self, first: usize, question: &Question) -> Vec<Answer> {
        let hubs = &self.asked[first..];
        let answers = gather(hubs.to_vec(), question, PATIENCE).await;
        for (hub, answer) in hubs.iter().zip(&answers) {
            let address = hub.address();
            match &answer.outcome {
                Outcome::Complete => {}
                Outcome::Failed(error) => eprintln!("{address}: {error:#}"),
                Outcome::Unfinished => {
                    eprintln!("{address}: too slow, some servers may be missing");
                }
            }
        }
        answers
    }

    /// Prepares for the day when the Hubs of today are gone. Comes last,
    /// because the user already has what they asked for.
    pub async fn remember(mut self, hints: Vec<HubAddress>) {
        let mut result = self.finder.remember(&self.asked);
        if result.is_ok() && self.finder.knows_few() {
            result = self.finder.learn(&self.asked, hints).await;
        }
        if let Err(error) = result {
            eprintln!("cannot remember the Hubs: {error:#}");
        }
    }
}

fn is_any_useful(answers: &[Answer]) -> bool {
    answers
        .iter()
        .any(|answer| !matches!(answer.outcome, Outcome::Failed(_)) || !answer.entries.is_empty())
}
