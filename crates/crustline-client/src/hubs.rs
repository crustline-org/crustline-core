//! Which Hubs a program asks: those that the user names, and others that it
//! finds or remembers.

use std::time::Duration;

use crate::catalog::{Catalog, merge};
use crate::finder::{Finder, Search};
use crate::gather::{Answer, Outcome, Question, gather};
use crate::hub::HubClient;
use crate::hub_list::HubList;
use anyhow::{Result, ensure};
use crustline_core::record::Network;
use crustline_net::hub::HubAddress;
use crustline_net::outgoing::AddressRange;
use crustline_net::system_clock;

/// After this time, the Hubs that have not finished are no longer waited for.
const PATIENCE: Duration = Duration::from_secs(4);

/// Which Hubs to use.
pub struct HubChoice {
    /// Always asked.
    pub named: Vec<HubAddress>,
    /// How many to ask. If fewer are named, others are found.
    pub wanted: usize,
    /// Hubs that have answered before.
    pub list: HubList,
    /// Networks that are not public, but in which servers and Hubs may be.
    pub allowed: Vec<AddressRange>,
}

/// Hears what went wrong with single Hubs. The others make up for it, so it is
/// not an error.
pub type OnNote = fn(&str);

pub struct Hubs {
    /// Those that are asked.
    asked: Vec<HubClient>,
    finder: Finder,
    wanted: usize,
    network: Network,
    allowed: Vec<AddressRange>,
    on_note: OnNote,
}

pub struct Found {
    pub catalog: Catalog,
    /// The identity records, which are not verified.
    pub identity: Vec<Vec<u8>>,
    /// How many Hubs were asked.
    pub asked: usize,
}

impl Hubs {
    pub fn new(choice: HubChoice, network: Network, on_note: OnNote) -> Self {
        let named = choice.named.into_iter();
        Self {
            asked: named.map(|hub| HubClient::new(hub, network)).collect(),
            finder: Finder::new(network, choice.allowed.clone(), choice.list),
            wanted: choice.wanted,
            network,
            allowed: choice.allowed,
            on_note,
        }
    }

    pub fn network(&self) -> Network {
        self.network
    }

    pub fn allowed(&self) -> &[AddressRange] {
        &self.allowed
    }

    pub(crate) fn note(&self, text: &str) {
        (self.on_note)(text);
    }

    /// Asks all Hubs at once. One that fails does not affect the others. If all
    /// of them fail, others are looked for.
    pub async fn ask(&mut self, question: &Question) -> Result<Found> {
        self.find(question, self.wanted.saturating_sub(self.asked.len()))
            .await?;
        ensure!(
            !self.asked.is_empty(),
            "no Hub is known or answers; name another one"
        );
        let mut answers = self.gather(0, question).await;
        if !is_any_useful(&answers) {
            let first = self.asked.len();
            self.find(question, self.wanted.max(1)).await?;
            answers.extend(self.gather(first, question).await);
        }
        ensure!(is_any_useful(&answers), "no Hub could be read");
        let entries: Vec<_> = answers.into_iter().map(|answer| answer.entries).collect();
        let mut catalog = merge(self.network, &entries, system_clock());
        for (hub, code) in &catalog.refused {
            let address = self.asked[*hub].address();
            self.note(&format!("{address}: refused an announcement: {code}"));
        }
        if let Question::Server(id) | Question::Visit(id) = question {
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
            Question::Server(_) | Question::Visit(_) => None,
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
                Outcome::Failed(error) => self.note(&format!("{address}: {error:#}")),
                Outcome::Unfinished => {
                    self.note(&format!("{address}: too slow, some servers may be missing"));
                }
            }
        }
        answers
    }

    /// Prepares for the day when the Hubs of today are gone. Comes last,
    /// because the user already has what they asked for.
    pub async fn remember(&mut self, hints: Vec<HubAddress>) {
        let mut result = self.finder.remember(&self.asked);
        if result.is_ok() && self.finder.knows_few() {
            result = self.finder.learn(&self.asked, hints).await;
        }
        if let Err(error) = result {
            self.note(&format!("cannot remember the Hubs: {error:#}"));
        }
    }
}

fn is_any_useful(answers: &[Answer]) -> bool {
    answers
        .iter()
        .any(|answer| !matches!(answer.outcome, Outcome::Failed(_)) || !answer.entries.is_empty())
}
