//! Merges the catalogs of several Hubs into one that can be trusted.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crustline_core::Code;
use crustline_core::announcement::Announcement;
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
}

#[derive(Default)]
pub struct Catalog {
    /// Ordered by ServerID, then by game.
    pub servers: Vec<Server>,
    /// Announcements that failed verification, with the index of the Hub. A
    /// Hub that is behind the others causes some without any bad intent.
    pub refused: Vec<(usize, Code)>,
}

/// A server and the tag of its announcement, which names the game.
type Key = ([u8; 32], Vec<u8>);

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
            let key = (record.subject_id().0, record.tag().to_vec());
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
    for (_, record, hubs) in newest.into_values() {
        if let Some(announcement) = Announcement::from_record(&record) {
            catalog.servers.push(Server {
                id: record.subject_id(),
                announcement,
                ts: record.ts(),
                hubs,
                record,
            });
        }
    }
    catalog
}
