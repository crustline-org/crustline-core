//! The decisions, in a file beside a journal and the approved pictures.
//!
//! The pictures are kept because a Hub forgets one as soon as its server names
//! another, and then nobody could compare them.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use crustline_net::private_file;
use serde::{Deserialize, Serialize};

use crate::content::{Content, Edit, Gallery, Key, is_hidden, or_nothing};

const FILE: &str = "decisions.json";
const JOURNAL: &str = "journal.jsonl";
const PICTURES: &str = "pictures";
const LOCK: &str = "desk.lock";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub key: Key,
    /// What the server said when its pictures were approved.
    pub approved: Option<Content>,
    /// The last content whose pictures were refused. If there is an approved one as
    /// well, players still see those pictures.
    pub rejected: Option<Content>,
    /// What the server said at the last decision or edit.
    #[serde(default)]
    pub last: Option<Content>,
    #[serde(default)]
    pub edit: Edit,
    /// Never shown, whatever it says.
    pub is_blocked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// It has pictures that nobody has looked at.
    New,
    /// It has other pictures than those that were approved.
    Changed,
    Approved,
    /// Players see it without its pictures.
    Rejected,
    /// Players see it, and it has no pictures.
    Plain,
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Shows its pictures, and puts it above those that nobody has looked at.
    Approve,
    /// Shows none of its pictures. The server stays.
    Reject,
    /// Refuses only its new pictures. Players still see the approved ones.
    Keep,
    Block,
    Unblock,
    /// One place up in the list of the launcher.
    Up,
    Down,
}

/// What players get, as `crust-release approve` reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    /// Shows also servers that are not named, without pictures.
    pub open: bool,
    /// ServerIDs.
    pub refused: BTreeSet<String>,
    /// Pictures, for the page of their owner.
    pub rejected: BTreeSet<String>,
    pub servers: Vec<Listed>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    /// ServerID.
    pub id: String,
    /// New servers cannot take it.
    pub name: String,
    /// `None` if nothing was decided about it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cards: Option<Vec<Card>>,
}

/// The pictures that players see of a server in one game, and texts in place of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Card {
    pub game: String,
    #[serde(flatten)]
    pub about: CardAbout,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<CardScreen>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<CardProject>,
    /// Which pictures are not those of the server, for the page of its owner.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub edited: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CardAbout {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CardScreen {
    pub picture: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CardProject {
    pub id: String,
    #[serde(flatten)]
    pub about: CardAbout,
}

impl List {
    pub fn pictures(&self) -> impl Iterator<Item = &String> {
        let cards = self.servers.iter().flat_map(|server| &server.cards);
        cards.flatten().flat_map(|card| {
            let screen = card.screen.as_ref();
            let project = card.project.as_ref();
            let pictures = [
                card.about.picture.as_ref(),
                screen.and_then(|screen| screen.picture.as_ref()),
                project.and_then(|project| project.about.picture.as_ref()),
            ];
            pictures.into_iter().flatten()
        })
    }

    /// Whether players do not see the server, because it has the name of another one
    /// that is in the list.
    pub fn is_held(&self, id: &str, name: &str) -> bool {
        let name = plain(name);
        let is_listed = self.servers.iter().any(|server| server.id == id);
        let mut names = self.servers.iter().map(|server| plain(&server.name));
        !is_listed && !name.is_empty() && names.any(|other| other == name)
    }
}

/// Without what the eye does not notice. Launchers compare names in the same way.
fn plain(name: &str) -> String {
    let letters = name.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

#[derive(Default, Serialize, Deserialize)]
struct Contents {
    /// 0 is from when a rejected server was not shown at all.
    #[serde(default)]
    version: u32,
    /// In the order in which players see them.
    decisions: Vec<Decision>,
}

#[derive(Serialize, Deserialize)]
pub struct Note {
    /// Unix milliseconds.
    pub at: u64,
    /// An action, `edit`, `publish`, `sign` or `release`.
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
    /// About a server of which nothing is known.
    pub fn new(key: Key) -> Self {
        Self {
            key,
            approved: None,
            rejected: None,
            last: None,
            edit: Edit::default(),
            is_blocked: false,
        }
    }

    /// What players see. `now` is what the server says, or `None` if no Hub lists it.
    pub fn shown(&self, now: Option<&Content>) -> Option<Content> {
        let mut shown = now.or(self.base())?.clone();
        let card = self.card();
        let change = |own: &mut Option<String>, text: &Option<String>| {
            if let Some(text) = text {
                *own = or_nothing(text);
            }
        };
        if let Some(name) = &card.about.name {
            shown.name.clone_from(name);
        }
        change(&mut shown.mode, &card.about.mode);
        change(&mut shown.summary, &card.about.summary);
        shown.picture = card.about.picture;
        if let Some(screen) = &mut shown.screen {
            screen.picture = card.screen.and_then(|screen| screen.picture);
        }
        if let Some(tile) = &mut shown.project {
            let project = card.project.filter(|project| project.id == tile.id);
            let about = project.map(|project| project.about).unwrap_or_default();
            if let Some(name) = about.name {
                tile.name = name;
            }
            change(&mut tile.summary, &about.summary);
            tile.picture = about.picture;
        }
        Some(shown)
    }

    fn base(&self) -> Option<&Content> {
        let last = self.last.as_ref();
        last.or(self.approved.as_ref()).or(self.rejected.as_ref())
    }

    fn card(&self) -> Card {
        let gallery = self.approved.as_ref().map(Content::gallery);
        let edit = &self.edit;
        // The picture of the owner counts, also if it is none.
        let picture = |edit: &Option<String>, approved: Option<&String>| match edit {
            Some(own) => or_nothing(own),
            None => approved.cloned(),
        };
        let project = self.base().and_then(|base| base.project.as_ref());
        let project = project.map(|project| {
            let approved = gallery.and_then(|gallery| gallery.project);
            let approved = approved.filter(|(id, _)| *id == &project.id);
            CardProject {
                id: project.id.clone(),
                about: CardAbout {
                    name: edit.project_name.clone(),
                    mode: None,
                    summary: edit.project_summary.clone(),
                    picture: picture(&edit.project_picture, approved.map(|(_, hash)| hash)),
                },
            }
        });
        let screen = gallery.and_then(|gallery| gallery.screen);
        let edited = [
            ("picture", &edit.picture),
            ("project.picture", &edit.project_picture),
        ];
        let edited = edited.into_iter().filter(|(_, own)| own.is_some());
        Card {
            game: self.key.game.clone(),
            about: CardAbout {
                name: edit.name.clone(),
                mode: edit.mode.clone(),
                summary: edit.summary.clone(),
                picture: picture(&edit.picture, gallery.and_then(|gallery| gallery.picture)),
            },
            screen: screen.map(|hash| CardScreen {
                picture: Some(hash.clone()),
            }),
            project,
            edited: edited.map(|(name, _)| name.to_owned()).collect(),
        }
    }

    pub fn status(&self, now: Option<&Content>) -> Status {
        if self.is_blocked {
            return Status::Blocked;
        }
        let approved = self.approved.as_ref().map(Content::gallery);
        let rejected = self.rejected.as_ref().map(Content::gallery);
        let Some(now) = now.map(Content::gallery) else {
            return match (approved, rejected) {
                (Some(_), _) => Status::Approved,
                (None, Some(_)) => Status::Rejected,
                (None, None) => Status::Plain,
            };
        };
        let is_rejected = rejected == Some(now);
        match approved {
            // The change was refused, and the approved pictures stay.
            Some(approved) if is_rejected || covers(&approved, &now) => Status::Approved,
            Some(_) => Status::Changed,
            None if now.is_empty() => Status::Plain,
            None if is_rejected => Status::Rejected,
            None => Status::New,
        }
    }

    /// Whether the list names it, and so puts it above those that nobody has looked at.
    pub fn is_listed(&self) -> bool {
        !self.is_blocked && (self.approved.is_some() || self.edit != Edit::default())
    }
}

/// Whether nothing in `now` needs another look.
fn covers(approved: &Gallery, now: &Gallery) -> bool {
    (now.picture.is_none() || now.picture == approved.picture)
        && (now.screen.is_none() || now.screen == approved.screen)
        && (now.project.is_none() || now.project == approved.project)
}

impl Book {
    pub fn open(directory: &Path) -> Result<Self> {
        let context = || format!("cannot use {}", directory.display());
        fs::create_dir_all(directory.join(PICTURES)).with_context(context)?;
        let lock = File::create(directory.join(LOCK)).with_context(context)?;
        ensure!(lock.try_lock().is_ok(), "the desk is already open");
        let path = directory.join(FILE);
        let mut contents: Contents = match fs::read(&path) {
            // A damaged file must not look like an empty one: publishing it
            // would take every server out of the launcher.
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is damaged", path.display()))?,
            Err(error) if error.kind() == ErrorKind::NotFound => Contents::default(),
            Err(error) => return Err(error).with_context(context),
        };
        if contents.version == 0 {
            // They would come back to players by themselves.
            for decision in &mut contents.decisions {
                decision.is_blocked |= decision.approved.is_none() && decision.rejected.is_some();
            }
            contents.version = 1;
        }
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

    /// `content` is what the owner has looked at. Only decisions about
    /// pictures need it.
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
        if let Some(content) = content {
            decision.last = Some(content.clone());
        }
        let seen = || content.cloned().context("no Hub lists this server now");
        match action {
            Action::Approve => {
                decision.approved = Some(seen()?);
                decision.rejected = None;
                decision.is_blocked = false;
            }
            Action::Reject => {
                decision.rejected = Some(seen()?);
                decision.approved = None;
            }
            Action::Keep => {
                ensure!(decision.approved.is_some(), "nothing was approved");
                decision.rejected = Some(seen()?);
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
        self.save(decisions)
    }

    /// Puts words and pictures in place of those of a server. `content` is what it says
    /// now, if a Hub lists it.
    pub fn edit(
        &mut self,
        key: &Key,
        edit: Edit,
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
        if let Some(content) = content {
            decision.last = Some(content.clone());
        }
        decision.edit = edit;
        let shown = decision.shown(None);
        let shown = shown.context("no Hub lists this server now")?;
        self.note(&Note {
            at: now,
            action: "edit".into(),
            key: Some(key.clone()),
            content: Some(shown),
            version: None,
        })?;
        self.save(decisions)
    }

    /// What players are to get. Servers of the `published` list about which nothing was
    /// decided here stay in it, such as those of a list that was signed by hand.
    pub fn list(&self, published: Option<&List>) -> List {
        let decisions = &self.contents.decisions;
        let is_decided = |id: &String| decisions.iter().any(|made| made.key.id == *id);
        // Launchers do not read for which game a server is refused.
        let blocked = decisions.iter().filter(|decision| decision.is_blocked);
        let mut refused: BTreeSet<_> = blocked.map(|decision| decision.key.id.clone()).collect();
        let mut places = BTreeMap::new();
        let mut servers: Vec<Listed> = Vec::new();
        for decision in decisions.iter().filter(|decision| decision.is_listed()) {
            let id = &decision.key.id;
            if refused.contains(id) {
                continue;
            }
            let name = decision.shown(None).map(|shown| shown.name);
            let name = plain_name(&name.unwrap_or_default(), id);
            let place = *places.entry(id).or_insert_with(|| {
                servers.push(Listed {
                    id: id.clone(),
                    name,
                    cards: None,
                });
                servers.len() - 1
            });
            let cards = &mut servers[place].cards;
            cards.get_or_insert_default().push(decision.card());
        }
        let kept = published.into_iter().flat_map(|list| &list.servers);
        servers.extend(kept.filter(|server| !is_decided(&server.id)).cloned());
        let kept = published.into_iter().flat_map(|list| &list.refused);
        refused.extend(kept.filter(|id| !is_decided(id)).cloned());
        let mut list = List {
            open: true,
            refused,
            rejected: BTreeSet::new(),
            servers,
        };
        let rejected = decisions.iter().flat_map(|decision| &decision.rejected);
        let mut rejected: BTreeSet<_> = rejected.flat_map(Content::pictures).cloned().collect();
        for shown in list.pictures() {
            rejected.remove(shown);
        }
        list.rejected = rejected;
        list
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

    fn save(&mut self, decisions: Vec<Decision>) -> Result<()> {
        let contents = Contents {
            version: 1,
            decisions,
        };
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
        let edits = self.contents.decisions.iter();
        let edits = edits.flat_map(|decision| decision.edit.pictures());
        let used: BTreeSet<_> = contents.flat_map(Content::pictures).chain(edits).collect();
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

/// `crust-release` refuses a name with characters that nobody sees.
fn plain_name(name: &str, id: &str) -> String {
    let name: String = name.chars().filter(|c| !is_hidden(*c)).collect();
    let words: Vec<_> = name.split_whitespace().collect();
    if words.is_empty() {
        id.chars().take(8).collect()
    } else {
        words.join(" ")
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

    fn with_picture(name: &str, picture: &str) -> Content {
        Content {
            picture: Some(picture.into()),
            ..content(name)
        }
    }

    fn open() -> (tempfile::TempDir, Book) {
        let directory = tempfile::tempdir().unwrap();
        let book = Book::open(directory.path()).unwrap();
        (directory, book)
    }

    #[test]
    fn an_approval_counts_only_for_the_pictures_that_were_seen() {
        let (_directory, mut book) = open();
        let key = server_key("a", "game");
        let (old, new) = (with_picture("A", "aa"), with_picture("A", "bb"));
        book.decide(&key, Action::Approve, Some(&old), 1).unwrap();
        let status = |book: &Book, now| book.decision(&key).unwrap().status(now);
        assert_eq!(status(&book, Some(&old)), Status::Approved);
        assert_eq!(status(&book, Some(&new)), Status::Changed);
        assert_eq!(status(&book, None), Status::Approved);
        // Texts need no approval, and less than what was approved neither.
        let renamed = with_picture("B", "aa");
        let nothing = content("A");
        assert_eq!(status(&book, Some(&renamed)), Status::Approved);
        assert_eq!(status(&book, Some(&nothing)), Status::Approved);
        // Players still see the approved picture, but the new words.
        let shown = book
            .decision(&key)
            .unwrap()
            .shown(Some(&with_picture("B", "bb")));
        assert_eq!(shown, Some(with_picture("B", "aa")));

        book.decide(&key, Action::Reject, Some(&new), 2).unwrap();
        let third = with_picture("A", "cc");
        assert_eq!(status(&book, Some(&new)), Status::Rejected);
        assert_eq!(status(&book, Some(&third)), Status::New);
        assert_eq!(status(&book, Some(&nothing)), Status::Plain);
        let list = book.list(None);
        assert!(list.open && list.servers.is_empty() && list.refused.is_empty());
        assert_eq!(list.rejected, ["bb".to_owned()].into());
        assert!(book.decide(&key, Action::Approve, None, 3).is_err());
    }

    #[test]
    fn a_change_can_be_refused_without_losing_the_old_picture() {
        let (_directory, mut book) = open();
        let key = server_key("a", "game");
        let (old, new) = (with_picture("A", "aa"), with_picture("A", "bb"));
        assert!(book.decide(&key, Action::Keep, Some(&new), 1).is_err());
        book.decide(&key, Action::Approve, Some(&old), 1).unwrap();
        book.decide(&key, Action::Keep, Some(&new), 2).unwrap();
        let status = |book: &Book, now| book.decision(&key).unwrap().status(now);
        assert_eq!(status(&book, Some(&new)), Status::Approved);
        let third = with_picture("A", "cc");
        assert_eq!(status(&book, Some(&third)), Status::Changed);
        let list = book.list(None);
        assert_eq!(list.pictures().collect::<Vec<_>>(), ["aa"]);
        assert_eq!(list.rejected, ["bb".to_owned()].into());
    }

    #[test]
    fn an_edit_stays_when_the_server_changes() {
        let (_directory, mut book) = open();
        let key = server_key("a", "game");
        let said = |summary: &str| Content {
            summary: Some(summary.into()),
            project: Some(crate::content::Tile {
                id: "p".into(),
                name: "Theirs".into(),
                picture: Some("cd".into()),
                ..Default::default()
            }),
            ..with_picture("A", "ab")
        };
        let edit = Edit {
            summary: Some("Ours".into()),
            picture: Some(String::new()),
            project_picture: Some("ef".into()),
            ..Edit::default()
        };
        // Also before anything was approved.
        assert!(book.edit(&key, edit.clone(), None, 1).is_err());
        book.edit(&key, edit, Some(&said("One")), 1).unwrap();
        let card = book.list(None).servers.remove(0).cards.unwrap().remove(0);
        assert_eq!((card.about.name, card.about.picture), (None, None));
        assert_eq!(card.about.summary.as_deref(), Some("Ours"));
        assert_eq!(card.project.unwrap().about.picture.as_deref(), Some("ef"));
        assert_eq!(card.edited, ["picture", "project.picture"]);
        let decision = book.decision(&key).unwrap();
        assert_eq!(decision.status(Some(&said("One"))), Status::New);

        book.decide(&key, Action::Approve, Some(&said("Two")), 3)
            .unwrap();
        let shown = |book: &Book| {
            let shown = book.decision(&key).unwrap().shown(Some(&said("Three")));
            shown.unwrap()
        };
        let seen = shown(&book);
        assert_eq!(
            (seen.summary.as_deref(), seen.picture),
            (Some("Ours"), None)
        );
        book.edit(&key, Edit::default(), None, 4).unwrap();
        assert_eq!(shown(&book), said("Three"));
    }

    #[test]
    fn a_server_with_two_games_has_two_cards() {
        let (_directory, mut book) = open();
        for game in ["one", "two"] {
            let key = server_key("a", game);
            book.decide(&key, Action::Approve, Some(&content(game)), 1)
                .unwrap();
        }
        let list = book.list(None).servers;
        assert_eq!((list.len(), list[0].name.as_str()), (1, "one"));
        let games = list[0].cards.iter().flatten().map(|card| &card.game);
        assert_eq!(games.collect::<Vec<_>>(), ["one", "two"]);
    }

    #[test]
    fn what_was_signed_by_hand_stays_until_there_is_a_decision() {
        let (_directory, mut book) = open();
        let hand = List {
            refused: ["c".to_owned()].into(),
            servers: vec![Listed {
                id: "a".into(),
                name: "Quiet Shore".into(),
                cards: None,
            }],
            ..List::default()
        };
        let list = book.list(Some(&hand));
        assert_eq!(
            (&list.servers, &list.refused),
            (&hand.servers, &hand.refused)
        );
        assert!(list.is_held("b", "quiet SHORE!"));
        assert!(!list.is_held("a", "Quiet Shore") && !list.is_held("b", "🌊"));
        let decide = |book: &mut Book, id, action| {
            let content = content("A");
            book.decide(&server_key(id, "g"), action, Some(&content), 1)
                .unwrap();
        };
        decide(&mut book, "a", Action::Block);
        decide(&mut book, "c", Action::Unblock);
        let list = book.list(Some(&hand));
        assert_eq!(
            (list.servers, list.refused),
            (vec![], ["a".to_owned()].into())
        );
    }

    #[test]
    fn a_name_for_the_list_has_nothing_hidden() {
        assert_eq!(plain_name("One\n Two\u{202e}", "abababababab"), "One Two");
        assert_eq!(plain_name("\u{200b}", "abababababab"), "abababab");
    }

    /// The owner has made decisions with older versions.
    #[test]
    fn decisions_from_before_the_edits_can_be_read() {
        let old = r#"{"decisions":[{"key":{"id":"a","game":"g"},"approved":{"name":"A","mode":null,
            "summary":null,"languages":[],"picture":null,"screen":null,"project":null},
            "rejected":null,"is_blocked":false}]}"#;
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join(FILE), old).unwrap();
        let mut book = Book::open(directory.path()).unwrap();
        assert_eq!(book.list(None).servers.len(), 1);
        let key = server_key("a", "g");
        book.decide(&key, Action::Reject, Some(&content("A")), 1)
            .unwrap();
        assert!(book.list(None).refused.is_empty());
    }

    /// At that time, it meant that players do not see the server.
    #[test]
    fn a_server_that_was_rejected_long_ago_does_not_come_back() {
        let old = r#"{"decisions":[{"key":{"id":"a","game":"g"},"approved":null,
            "rejected":{"name":"A"},"is_blocked":false}]}"#;
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join(FILE), old).unwrap();
        let book = Book::open(directory.path()).unwrap();
        assert_eq!(book.list(None).refused, ["a".to_owned()].into());
    }

    #[test]
    fn a_blocked_server_is_not_listed_and_comes_back_as_it_was() {
        let directory = tempfile::tempdir().unwrap();
        let mut book = Book::open(directory.path()).unwrap();
        let key = server_key("a", "game");
        book.decide(&key, Action::Approve, Some(&content("A")), 1)
            .unwrap();
        book.decide(&key, Action::Block, None, 2).unwrap();
        assert_eq!(book.list(None).servers, []);
        let changed = content("B");
        assert_eq!(
            book.decision(&key).unwrap().status(Some(&changed)),
            Status::Blocked
        );
        book.decide(&key, Action::Unblock, None, 3).unwrap();
        assert_eq!(book.list(None).servers.len(), 1);
        // The list cannot say for which game a server is approved.
        book.decide(&server_key("a", "other"), Action::Block, None, 4)
            .unwrap();
        assert_eq!(book.list(None).servers, []);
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
        let names = |book: &Book| -> Vec<_> {
            book.list(None)
                .servers
                .into_iter()
                .map(|listed| listed.name)
                .collect()
        };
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
        assert_eq!(book.list(None).servers.len(), 1);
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
