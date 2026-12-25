//! The address book: Hubs that have answered before.
//!
//! It is a text file with one address per line, followed by the time of the
//! last answer. People can pass such files on. Addresses in it are candidates
//! like any others: each Hub still has to prove its identity.

use std::fmt::Write;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use crustline_net::hub::HubAddress;
use crustline_net::private_file;

/// Most Hubs in the list. Those that have not answered for longest are dropped.
const MAX_HUBS: usize = 200;

#[derive(Debug, Default)]
pub struct HubList {
    /// `None` keeps the list in memory only.
    path: Option<PathBuf>,
    hubs: Vec<(HubAddress, u64)>,
}

impl HubList {
    /// Reads a list. Without the file, the list is empty. Lines that make no
    /// sense are skipped.
    pub fn open(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        let hubs = text.lines().filter_map(|line| {
            let mut words = line.split_whitespace();
            let address = words.next()?.parse().ok()?;
            let last_seen = words.next().and_then(|time| time.parse().ok());
            Some((address, last_seen.unwrap_or(0)))
        });
        Ok(Self {
            path: Some(path.to_owned()),
            hubs: hubs.take(MAX_HUBS).collect(),
        })
    }

    pub fn len(&self) -> usize {
        self.hubs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hubs.is_empty()
    }

    /// The Hubs that answered most recently come first.
    pub fn addresses(&self) -> Vec<HubAddress> {
        let mut hubs = self.hubs.clone();
        hubs.sort_by_key(|(_, last_seen)| std::cmp::Reverse(*last_seen));
        hubs.into_iter().map(|(address, _)| address).collect()
    }

    /// Notes that these Hubs have proven their identity just now. Only
    /// addresses with a HubID are kept.
    pub fn remember(&mut self, seen: impl IntoIterator<Item = HubAddress>, now: u64) -> Result<()> {
        let mut is_changed = false;
        for address in seen {
            if address.id().is_none() {
                continue;
            }
            // The same Hub at another address, or another one at this address.
            self.hubs.retain(|(known, _)| {
                known.id() != address.id() && known.to_string() != address.to_string()
            });
            self.hubs.push((address, now));
            is_changed = true;
        }
        if !is_changed {
            return Ok(());
        }
        self.hubs
            .sort_by_key(|(_, last_seen)| std::cmp::Reverse(*last_seen));
        self.hubs.truncate(MAX_HUBS);
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mut text = String::new();
        for (address, last_seen) in &self.hubs {
            writeln!(text, "{} {last_seen}", address.to_full_text())?;
        }
        private_file::write(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(host: u8, id: u8) -> HubAddress {
        let id = hex::encode([id; 32]);
        format!("https://192.0.2.{host}:8443#{id}").parse().unwrap()
    }

    #[test]
    fn the_list_survives_and_keeps_one_address_per_hub() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hubs.txt");
        let mut list = HubList::open(&path).unwrap();
        assert!(list.is_empty());
        list.remember([address(1, 1), address(2, 2)], 10).unwrap();
        list.remember([address(3, 1)], 20).unwrap();
        let again = HubList::open(&path).unwrap();
        assert_eq!(again.addresses(), [address(3, 1), address(2, 2)]);
    }

    #[test]
    fn a_list_written_by_hand_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hubs.txt");
        let text = "# friends\n\nhttps://hub.example:8443\nnonsense\nhttps://192.0.2.1:8443 soon\n";
        std::fs::write(&path, text).unwrap();
        let mut list = HubList::open(&path).unwrap();
        assert_eq!(list.len(), 2);
        // Whoever answered at an address replaces the entry without a HubID.
        list.remember([address(1, 1)], 5).unwrap();
        let addresses = HubList::open(&path).unwrap().addresses();
        assert_eq!(addresses.len(), 2);
        assert_eq!(addresses[0], address(1, 1));
    }

    #[test]
    fn the_list_is_bounded() {
        let mut list = HubList::default();
        for index in 0..=MAX_HUBS as u64 {
            let id = hex::encode([[index as u8; 16], [1; 16]].concat());
            let address = format!("https://hub{index}.example:8443#{id}");
            list.remember([address.parse().unwrap()], index).unwrap();
        }
        assert_eq!(list.len(), MAX_HUBS);
        let addresses = list.addresses();
        assert!(addresses.iter().all(|hub| hub.host() != "hub0.example"));
    }
}
