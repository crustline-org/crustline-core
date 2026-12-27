//! Merges the catalogs of several Hubs into one that can be trusted.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crustline_core::Code;
use crustline_core::announcement::Announcement;
use crustline_core::profile::JoinScreen;
use crustline_core::project::Project;
use crustline_core::record::{Network, Record, RecordHash, Signer, SubjectId};
use crustline_core::verifier::Verifier;

use crate::hub::Entry;

/// A server whose identity and announcement have been verified.
#[derive(Clone)]
pub struct Server {
    pub id: SubjectId,
    pub announcement: Announcement,
    /// The signed record of the announcement.
    pub record: Record,
    /// When the server signed the announcement, in Unix milliseconds.
    pub ts: u64,
    /// Hubs that returned this version, by their index in the input.
    pub hubs: BTreeSet<usize>,
    /// The project in [`Catalog::projects`] to which the server belongs. Both
    /// have confirmed it.
    pub project: Option<SubjectId>,
    /// How the server looks while a player waits to come in. Only if the Hubs were
    /// asked with [`crate::gather::Question::Visit`].
    pub join_screen: Option<JoinScreen>,
}

/// A project with at least one server in the catalog.
#[derive(Clone)]
pub struct ListedProject {
    /// The server that leads the project.
    pub id: SubjectId,
    pub project: Project,
}

#[derive(Default)]
pub struct Catalog {
    /// Ordered by ServerID, then by game.
    pub servers: Vec<Server>,
    /// In the same order.
    pub projects: Vec<ListedProject>,
    /// Announcements that failed verification, with the index of the Hub. A
    /// Hub that is behind the others causes some without any bad intent.
    pub refused: Vec<(usize, Code)>,
}

/// A server, the tag of its record, which names the game, and the type.
type Key = ([u8; 32], Vec<u8>, String);

/// Generation and time, then the hash, of which the lower one wins.
type Version = (u64, u64, std::cmp::Reverse<RecordHash>);

/// Verifies what each Hub returned and keeps the newest announcement of each
/// server for each game. No Hub can add a server, change one, or hide what another returns.
pub fn merge(network: Network, answers: &[Vec<Entry>], now: u64) -> Catalog {
    let mut verifier = Verifier::new(network);
    // All identity records come first, so that a key replaced according to one
    // Hub is not accepted from another. The announcement shows the result.
    for wire in answers.iter().flatten().flat_map(|entry| &entry.identity) {
        let _ = verifier.process(wire, now);
    }
    let mut catalog = Catalog::default();
    let mut newest: BTreeMap<Key, (Version, Record, BTreeSet<usize>)> = BTreeMap::new();
    let mut seen = HashMap::new();
    for (hub, entry) in answers
        .iter()
        .enumerate()
        .flat_map(|(hub, entries)| entries.iter().map(move |entry| (hub, entry)))
    {
        for wire in &entry.announcements {
            // Most Hubs return the same records, so each is verified once.
            let result = seen
                .entry(wire)
                .or_insert_with(|| verifier.process(wire, now));
            let record = match result {
                Ok(record) => record,
                Err(code) => {
                    catalog.refused.push((hub, *code));
                    continue;
                }
            };
            let Signer::Slot { generation, .. } = record.signer() else {
                continue;
            };
            let version = (*generation, record.ts(), std::cmp::Reverse(record.hash()));
            let key = (
                record.subject_id().0,
                record.tag().to_vec(),
                record.kind().to_owned(),
            );
            match newest.get_mut(&key) {
                Some((known, _, hubs)) if *known == version => {
                    hubs.insert(hub);
                }
                Some((known, _, _)) if *known > version => {}
                _ => {
                    newest.insert(key, (version, record.clone(), BTreeSet::from([hub])));
                }
            }
        }
    }
    // A deletion is a version as well. It is dropped only here, because it
    // has to displace the older versions first.
    let mut screens = HashMap::new();
    for (_, record, hubs) in newest.into_values() {
        if let Some(announcement) = Announcement::from_record(&record) {
            catalog.servers.push(Server {
                id: record.subject_id(),
                announcement,
                ts: record.ts(),
                hubs,
                record,
                project: None,
                join_screen: None,
            });
        } else if let Some(project) = Project::from_record(&record) {
            let id = record.subject_id();
            catalog.projects.push(ListedProject { id, project });
        } else if let Some(screen) = JoinScreen::from_record(&record) {
            screens.insert((record.subject_id(), record.tag().to_vec()), screen);
        }
    }
    for server in &mut catalog.servers {
        if server.announcement.has_join_screen {
            let game = server.announcement.game.clone().into_bytes();
            server.join_screen = screens.remove(&(server.id, game));
        }
    }
    catalog.join_projects();
    catalog
}

impl Catalog {
    /// Puts servers into the projects that name them.
    fn join_projects(&mut self) {
        let known: HashMap<_, _> = self
            .projects
            .iter()
            .map(|listed| ((listed.id, listed.project.game.as_str()), &listed.project))
            .collect();
        let mut used = HashSet::new();
        for server in &mut self.servers {
            let game = server.announcement.game.as_str();
            server.project = server.announcement.project.filter(|id| {
                let project = known.get(&(*id, game));
                project.is_some_and(|project| project.includes(server.id))
            });
            used.extend(server.project.map(|id| (id, game.to_owned())));
        }
        self.projects
            .retain(|listed| used.contains(&(listed.id, listed.project.game.clone())));
    }

    /// The project of a server in this catalog.
    pub fn project_of(&self, server: &Server) -> Option<&Project> {
        let id = server.project?;
        let game = &server.announcement.game;
        let mut projects = self.projects.iter();
        let listed = projects.find(|listed| listed.id == id && listed.project.game == *game);
        listed.map(|listed| &listed.project)
    }
}
