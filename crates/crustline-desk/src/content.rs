//! What players see of a server. Its owner can change all of it at any time, so
//! an approval counts for this content and not for the server in general.

use crustline_core::announcement::About;
use crustline_core::profile::JoinScreen;
use crustline_core::project::Project;
use crustline_core::record::SubjectId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// What one server says about one of its games.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    /// ServerID, 64 hexadecimal digits.
    pub id: String,
    pub game: String,
}

/// A signed list may leave out what is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Content {
    pub name: String,
    pub mode: Option<String>,
    pub summary: Option<String>,
    pub languages: Vec<String>,
    /// SHA-256 of the picture for the list.
    pub picture: Option<String>,
    /// While a player waits to come in.
    pub screen: Option<Screen>,
    /// The tile under which the server appears, if it belongs to a project.
    pub project: Option<Tile>,
}

/// What a project shows. The server that leads it can change that.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tile {
    pub id: String,
    pub name: String,
    pub mode: Option<String>,
    pub summary: Option<String>,
    pub picture: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Screen {
    pub title: Option<String>,
    pub texts: Vec<String>,
    pub picture: Option<String>,
}

/// What the owner of the launcher has put in place of the words of the server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Edit {
    /// `None` leaves the word of the server, and an empty text shows nothing.
    pub summary: Option<String>,
    /// The same for the picture for the list.
    pub picture: Option<String>,
}

impl Edit {
    pub fn apply(&self, mut content: Content) -> Content {
        let or_nothing = |text: &String| Some(text.clone()).filter(|text| !text.is_empty());
        if let Some(summary) = &self.summary {
            content.summary = or_nothing(summary);
        }
        if let Some(picture) = &self.picture {
            content.picture = or_nothing(picture);
        }
        content
    }
}

impl Content {
    /// `screen` and `project` only if they count for this server.
    pub fn new(
        name: &str,
        about: &About,
        screen: Option<&JoinScreen>,
        project: Option<(SubjectId, &Project)>,
    ) -> Self {
        Self {
            name: name.into(),
            mode: about.mode.clone(),
            summary: about.summary.clone(),
            languages: about.languages.clone(),
            picture: about.picture.map(|hash| hex::encode(hash.0)),
            screen: screen.map(|screen| Screen {
                title: screen.title.clone(),
                texts: screen.texts.clone(),
                picture: screen.picture.map(|hash| hex::encode(hash.0)),
            }),
            project: project.map(|(id, project)| Tile {
                id: hex::encode(id.0),
                name: project.name.clone(),
                mode: project.about.mode.clone(),
                summary: project.about.summary.clone(),
                picture: project.about.picture.map(|hash| hex::encode(hash.0)),
            }),
        }
    }

    /// Names exactly this content, so that a decision is never about something
    /// that appeared after the page was drawn.
    pub fn fingerprint(&self) -> String {
        let bytes = serde_json::to_vec(self).expect("texts can be written as JSON");
        hex::encode(Sha256::digest(bytes))
    }

    pub fn pictures(&self) -> impl Iterator<Item = &String> {
        let screen = self.screen.as_ref();
        let screen = screen.and_then(|screen| screen.picture.as_ref());
        let project = self.project.as_ref();
        let project = project.and_then(|project| project.picture.as_ref());
        self.picture.iter().chain(screen).chain(project)
    }

    /// Whether a text has characters that nobody sees, or that turn the text
    /// around. They can make a name look like that of another server.
    pub fn has_hidden_characters(&self) -> bool {
        let screen = self.screen.iter();
        let screen = screen.flat_map(|screen| screen.title.iter().chain(&screen.texts));
        let project = self.project.iter();
        let project = project.flat_map(|project| {
            let texts = [&project.name].into_iter().chain(&project.mode);
            texts.chain(&project.summary)
        });
        let texts = [&self.name].into_iter().chain(&self.mode);
        let mut texts = texts.chain(&self.summary).chain(screen).chain(project);
        texts.any(|text| text.chars().any(is_hidden))
    }
}

pub(crate) fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_change_has_another_fingerprint() {
        let one = Content {
            name: "One".into(),
            ..Content::default()
        };
        let mut other = one.clone();
        other.screen = Some(Screen::default());
        assert_ne!(one.fingerprint(), other.fingerprint());
        assert_eq!(one.fingerprint(), one.clone().fingerprint());
    }

    #[test]
    fn hidden_characters_are_found_in_every_text() {
        let mut content = Content {
            name: "Тихий берег 🌊".into(),
            ..Content::default()
        };
        assert!(!content.has_hidden_characters());
        content.screen = Some(Screen {
            texts: vec!["fine".into(), "a\u{202e}b".into()],
            ..Screen::default()
        });
        assert!(content.has_hidden_characters());
    }
}
