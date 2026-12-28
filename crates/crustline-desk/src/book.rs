//! The decisions, in a file beside a journal and the approved pictures.
//!
//! The pictures are kept because a Hub forgets one as soon as its server names
//! another, and then nobody could compare them.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use crustline_net::private_file;
use serde::{Deserialize, Serialize};

use crate::content::{Content, Key};

const FILE: &str = "decisions.json";
const JOURNAL: &str = "journal.jsonl";
const PICTURES: &str = "pictures";
const LOCK: &str = "desk.lock";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub key: Key,
    /// What players may see.
    pub approved: Option<Content>,
    /// The last content that was refused.
    pub rejected: Option<Content>,
    /// Never shown, whatever it says.
    pub is_blocked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    New,
    /// It says something else than what was approved.
    Changed,
    Approved,
    Rejected,
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Approve,
    Reject,
    Block,
    Unblock,
    /// One place up in the list of the launcher.
    Up,
    Down,
}

/// One approved server, as it is to be published.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    /// ServerID.
    pub id: String,
    /// Only for people who read the list.
    pub name: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Contents {
    /// In the order in which players see them.
    decisions: Vec<Decision>,
}

#[derive(Serialize, Deserialize)]
pub struct Note {
    /// Unix milliseconds.
    pub at: u64,
    /// An action, `publish`, `sign` or `release`.
    pub action: String,
    pub key: Option<Key>,
    pub content: Option<Content>,
    /// Of a release.
    #[serde(default)]
    pub version: Option<String>,
}

pub struct Book {
    directory: PathBuf,
    contents: Contents,
    /// Two programs would overwrite each other's decisions.
    _lock: File,
}

impl Decision {
    fn new(key: Key) -> Self {
        Self {
            key,
            approved: None,
            rejected: None,
            is_blocked: false,
        }
    }

    /// `now` is what the server says, or `None` if no Hub lists it.
    pub fn status(&self, now: Option<&Content>) -> Status {
        if self.is_blocked {
            return Status::Blocked;
        }
        match (now, &self.approved, &self.rejected) {
            (None, Some(_), _) => Status::Approved,
            (Some(now), Some(approved), _) if now == approved => Status::Approved,
            (Some(now), _, Some(rejected)) if now == rejected => Status::Rejected,
            (None, None, Some(_)) => Status::Rejected,
            (_, Some(_), _) => Status::Changed,
            (_, None, _) => Status::New,
        }
    }
}

impl Book {
    pub fn open(directory: &Path) -> Result<Self> {
        let context = || format!("cannot use {}", directory.display());
        fs::create_dir_all(directory.join(PICTURES)).with_context(context)?;
        let lock = File::create(directory.join(LOCK)).with_context(context)?;
        ensure!(lock.try_lock().is_ok(), "the desk is already open");
        let path = directory.join(FILE);
        let contents = match fs::read(&path) {
            // A damaged file must not look like an empty one: publishing it
            // would take every server out of the launcher.
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is damaged", path.display()))?,
            Err(error) if error.kind() == ErrorKind::NotFound => Contents::default(),
            Err(error) => return Err(error).with_context(context),
        };
        Ok(Self {
            directory: directory.into(),
            contents,
            _lock: lock,
        })
    }

    pub fn decisions(&self) -> &[Decision] {
        &self.contents.decisions
    }

    pub fn decision(&self, key: &Key) -> Option<&Decision> {
        let mut decisions = self.contents.decisions.iter();
        decisions.find(|decision| decision.key == *key)
    }

    /// `content` is what the owner has looked at. Only approving and rejecting
    /// need it.
    pub fn decide(
        &mut self,
        key: &Key,
        action: Action,
        content: Option<&Content>,
        now: u64,
    ) -> Result<()> {
        let mut decisions = self.contents.decisions.clone();
        let index = decisions.iter().position(|decision| decision.key == *key);
        let index = index.unwrap_or_else(|| {
            decisions.push(Decision::new(key.clone()));
            decisions.len() - 1
        });
        let decision = &mut decisions[index];
        let seen = || content.cloned().context("no Hub lists this server now");
        match action {
            Action::Approve => {
                decision.approved = Some(seen()?);
                decision.rejected = None;
                decision.is_blocked = false;
            }
            // Players see what a server says now, whatever was approved. So it
            // has to leave the list as a whole.
            Action::Reject => {
                decision.rejected = Some(seen()?);
                decision.approved = None;
            }
            Action::Block => decision.is_blocked = true,
            Action::Unblock => decision.is_blocked = false,
            Action::Up | Action::Down => {
                let is_neighbour = |other: &Decision| other.is_listed();
                let other = if action == Action::Up {
                    decisions[..index].iter().rposition(is_neighbour)
                } else {
                    let after = decisions[index + 1..].iter().position(is_neighbour);
                    after.map(|place| index + 1 + place)
                };
                let Some(other) = other else {
                    return Ok(());
                };
                decisions.swap(index, other);
            }
        }
        // First the journal, so that no decision is without a note.
        let name = serde_json::to_value(action)?;
        self.note(&Note {
            at: now,
            action: name.as_str().unwrap_or_default().into(),
            key: Some(key.clone()),
            content: content.cloned(),
            version: None,
        })?;
        self.save(Contents { decisions })
    }

    /// The servers that players may see. The list names a server and not its
    /// games, so one that is blocked for a game is left out completely.
    pub fn list(&self) -> Vec<Listed> {
        let decisions = || self.contents.decisions.iter();
        let is_blocked = |id: &str| {
            let mut same = decisions().filter(|decision| decision.key.id == id);
            same.any(|decision| decision.is_blocked)
        };
        let mut listed: Vec<Listed> = Vec::new();
        for decision in decisions() {
            let id = &decision.key.id;
            if let Some(content) = &decision.approved
                && !is_blocked(id)
                && listed.iter().all(|other| other.id != *id)
            {
                listed.push(Listed {
                    id: id.clone(),
                    name: content.name.clone(),
                });
            }
        }
        listed
    }

    pub fn note_publication(&self, now: u64) -> Result<()> {
        self.note(&Note {
            at: now,
            action: "publish".into(),
            key: None,
            content: None,
            version: None,
        })
    }

    /// `action` is `sign` or `release`.
    pub fn note_release(&self, action: &str, version: &str, now: u64) -> Result<()> {
        self.note(&Note {
            at: now,
            action: action.into(),
            key: None,
            content: None,
            version: Some(version.into()),
        })
    }

    /// The last notes, the newest first.
    pub fn journal(&self, limit: usize) -> Result<Vec<Note>> {
        let text = match fs::read_to_string(self.directory.join(JOURNAL)) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error).context("cannot read the journal"),
        };
        // A line that was cut off by a crash is skipped.
        let notes = text.lines().rev();
        let notes = notes.filter_map(|line| serde_json::from_str(line).ok());
        Ok(notes.take(limit).collect())
    }

    /// `hash` has 64 hexadecimal digits.
    pub fn picture(&self, hash: &str) -> Option<Vec<u8>> {
        fs::read(self.directory.join(PICTURES).join(hash)).ok()
    }

    pub fn keep_picture(&self, hash: &str, bytes: &[u8]) -> Result<()> {
        private_file::write(&self.directory.join(PICTURES).join(hash), bytes)
    }

    fn note(&self, note: &Note) -> Result<()> {
        let mut line = serde_json::to_vec(note)?;
        line.push(b'\n');
        let path = self.directory.join(JOURNAL);
        let file = OpenOptions::new().create(true).append(true).open(path);
        file.and_then(|mut file| file.write_all(&line))
            .context("cannot write the journal")
    }

    fn save(&mut self, contents: Contents) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(&contents)?;
        private_file::write(&self.directory.join(FILE), &bytes)?;
        self.contents = contents;
        self.drop_pictures();
        Ok(())
    }

    /// Keeps only the pictures that a decision still names.
    fn drop_pictures(&self) {
        let decisions = self.contents.decisions.iter();
        let contents =
            decisions.flat_map(|decision| decision.approved.iter().chain(&decision.rejected));
        let used: BTreeSet<_> = contents.flat_map(Content::pictures).collect();
        for file in fs::read_dir(self.directory.join(PICTURES))
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = file.file_name().to_string_lossy().into_owned();
            if !used.contains(&name) {
                // It only takes up space.
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

impl Decision {
    fn is_listed(&self) -> bool {
        self.approved.is_some() && !self.is_blocked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server_key(id: &str, game: &str) -> Key {
        Key {
            id: id.into(),
            game: game.into(),
        }
    }

    fn content(name: &str) -> Content {
        Content {
            name: name.into(),
            ..Content::default()
        }
    }

    #[test]
    fn an_approval_counts_only_for_what_was_seen() {
        let directory = tempfile::tempdir().unwrap();
        let mut book = Book::open(directory.path()).unwrap();
        let key = server_key("a", "game");
        let (old, new) = (content("Old"), content("New"));
        book.decide(&key, Action::Approve, Some(&old), 1).unwrap();
        let status = |book: &Book, now| book.decision(&key).unwrap().status(now);
        assert_eq!(status(&book, Some(&old)), Status::Approved);
        assert_eq!(status(&book, Some(&new)), Status::Changed);
        assert_eq!(status(&book, None), Status::Approved);

        book.decide(&key, Action::Reject, Some(&new), 2).unwrap();
        assert_eq!(status(&book, Some(&new)), Status::Rejected);
        assert_eq!(status(&book, Some(&content("Third"))), Status::New);
        assert_eq!(book.list(), []);
        assert!(book.decide(&key, Action::Approve, None, 3).is_err());
    }

    #[test]
    fn a_blocked_server_is_not_listed_and_comes_back_as_it_was() {
        let directory = tempfile::tempdir().unwrap();
        let mut book = Book::open(directory.path()).unwrap();
        let key = server_key("a", "game");
        book.decide(&key, Action::Approve, Some(&content("A")), 1)
            .unwrap();
        book.decide(&key, Action::Block, None, 2).unwrap();
        assert_eq!(book.list(), []);
        let changed = content("B");
        assert_eq!(
            book.decision(&key).unwrap().status(Some(&changed)),
            Status::Blocked
        );
        book.decide(&key, Action::Unblock, None, 3).unwrap();
        assert_eq!(book.list().len(), 1);
        // The list cannot say for which game a server is approved.
        book.decide(&server_key("a", "other"), Action::Block, None, 4)
            .unwrap();
        assert_eq!(book.list(), []);
    }

    #[test]
    fn the_order_skips_what_is_not_listed() {
        let directory = tempfile::tempdir().unwrap();
        let mut book = Book::open(directory.path()).unwrap();
        for id in ["a", "b", "c"] {
            book.decide(&server_key(id, "g"), Action::Approve, Some(&content(id)), 1)
                .unwrap();
        }
        book.decide(&server_key("b", "g"), Action::Block, None, 2)
            .unwrap();
        book.decide(&server_key("c", "g"), Action::Up, None, 3)
            .unwrap();
        let names =
            |book: &Book| -> Vec<_> { book.list().into_iter().map(|listed| listed.name).collect() };
        assert_eq!(names(&book), ["c", "a"]);
        book.decide(&server_key("c", "g"), Action::Up, None, 4)
            .unwrap();
        assert_eq!(names(&book), ["c", "a"]);
        book.decide(&server_key("c", "g"), Action::Down, None, 5)
            .unwrap();
        assert_eq!(names(&book), ["a", "c"]);
    }

    #[test]
    fn decisions_survive_and_damage_is_not_an_empty_book() {
        let directory = tempfile::tempdir().unwrap();
        let key = server_key("a", "game");
        let mut book = Book::open(directory.path()).unwrap();
        assert!(Book::open(directory.path()).is_err());
        book.decide(&key, Action::Approve, Some(&content("A")), 1)
            .unwrap();
        book.note_publication(2).unwrap();
        drop(book);

        let book = Book::open(directory.path()).unwrap();
        assert_eq!(book.list().len(), 1);
        let actions: Vec<_> = book
            .journal(9)
            .unwrap()
            .into_iter()
            .map(|note| note.action)
            .collect();
        assert_eq!(actions, ["publish", "approve"]);
        drop(book);
        fs::write(directory.path().join(FILE), "{").unwrap();
        assert!(Book::open(directory.path()).is_err());
    }

    #[test]
    fn a_picture_is_kept_while_a_decision_names_it() {
        let directory = tempfile::tempdir().unwrap();
        let mut book = Book::open(directory.path()).unwrap();
        let key = server_key("a", "game");
        let with = Content {
            picture: Some("ab".into()),
            ..content("A")
        };
        book.keep_picture("ab", b"file").unwrap();
        book.decide(&key, Action::Approve, Some(&with), 1).unwrap();
        assert!(book.picture("ab").is_some());
        book.decide(&key, Action::Approve, Some(&content("A")), 2)
            .unwrap();
        assert!(book.picture("ab").is_none());
    }
}
