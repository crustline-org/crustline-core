//! What players see of the server in a list, for a panel on another machine.
//!
//! It is a small part of the settings. Everything else, such as the Hubs and
//! where the game is asked, stays with the owner of this machine.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use crustline_core::picture::{Format, Picture, Size};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use super::config::{Config, MAX_PLAYERS, Refusal, parse_address, parse_name, revision};
use crate::settings::{AboutSettings, ProjectSettings, Settings, Visibility, read_picture};

/// Two pictures in Base64, the texts, and the servers of a project.
pub(super) const MAX_BODY: usize = Size::List.max_bytes() / 3 * 8 + 32 * 1024;
/// Beside the settings, without its ending.
const PICTURE: &str = "panel-picture";

#[derive(Debug, Serialize, Deserialize)]
pub struct Card {
    /// Identifies the settings that the panel saw before the change.
    revision: String,
    /// Empty for the name that the game gives.
    name: String,
    /// Whether the game gives the name and the number of players.
    #[serde(default)]
    asks_game: bool,
    address: String,
    max_players: u64,
    #[serde(flatten)]
    look: Look,
    /// Of an owner with several servers.
    #[serde(default)]
    project: Option<Project>,
    /// Whether the Hubs are told about the server. Its address is then known,
    /// also after this has been turned off again.
    is_public: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Look {
    languages: Vec<String>,
    mode: String,
    summary: String,
    /// A PNG or JPEG file in Base64, or empty for none.
    picture: String,
}

/// One server leads the project and says everything about it. The others have
/// only its `id`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum Project {
    Member {
        id: String,
    },
    Leader {
        name: String,
        /// The ServerIDs of the others.
        servers: Vec<String>,
        #[serde(flatten)]
        look: Look,
    },
}

impl Look {
    fn read(about: &AboutSettings, settings: &Path) -> Self {
        let picture = about.picture.as_deref().and_then(|path| {
            let read = read_picture(path, directory(settings).ok()?, Size::List);
            // The node has told the owner in its log.
            Some(STANDARD.encode(read.ok()?.bytes()))
        });
        Self {
            languages: about.languages.clone(),
            mode: about.mode.clone().unwrap_or_default(),
            summary: about.summary.clone().unwrap_or_default(),
            picture: picture.unwrap_or_default(),
        }
    }

    /// Before the settings name it. Nothing uses the file until then.
    fn save_picture(&self, settings: &Path) -> Result<Option<PathBuf>, Refusal> {
        if self.picture.is_empty() {
            return Ok(None);
        }
        let picture = read(&self.picture).map_err(Refusal::Invalid)?;
        Ok(Some(save(&picture, settings)?))
    }

    fn apply(&self, about: &mut AboutSettings, picture: Option<PathBuf>) {
        let text = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        about.languages = self.languages.clone();
        about.mode = text(&self.mode);
        about.summary = text(&self.summary);
        about.picture = picture;
    }
}

impl Project {
    fn read(project: &ProjectSettings, settings: &Path) -> Self {
        match &project.id {
            Some(id) => Self::Member { id: id.clone() },
            None => Self::Leader {
                name: project.name.clone().unwrap_or_default(),
                servers: project.servers.clone(),
                look: Look::read(&project.about, settings),
            },
        }
    }

    /// Keeps what this version does not know.
    fn to_settings(
        &self,
        present: Option<&ProjectSettings>,
        picture: Option<PathBuf>,
    ) -> ProjectSettings {
        let mut settings = ProjectSettings::default();
        if let Some(present) = present {
            settings.about.unknown = present.about.unknown.clone();
        }
        match self {
            Self::Member { id } => settings.id = Some(id.clone()),
            Self::Leader {
                name,
                servers,
                look,
            } => {
                settings.name = Some(name.trim().into());
                settings.servers = servers.clone();
                look.apply(&mut settings.about, picture);
            }
        }
        settings
    }
}

impl Card {
    pub fn read(config: &Config) -> Result<Self> {
        let file = config.home.settings();
        let settings = Settings::load(&file)?;
        Ok(Self {
            revision: revision(&settings)?,
            asks_game: settings.query.is_some(),
            address: settings.address.to_string(),
            max_players: settings.max_players,
            look: Look::read(&settings.about, &file),
            project: settings
                .project
                .as_ref()
                .map(|project| Project::read(project, &file)),
            is_public: settings.visibility == Visibility::Public,
            name: settings.name.unwrap_or_default(),
        })
    }

    pub fn write(&self, config: &Config) -> Result<(), Refusal> {
        let file = config.home.settings();
        let picture = self.look.save_picture(&file)?;
        let of_project = match &self.project {
            Some(Project::Leader { look, .. }) => look.save_picture(&file)?,
            _ => None,
        };
        config.change(&self.revision, |settings| {
            self.apply(settings, picture, of_project)
        })?;
        // The card is saved. A file that stays behind does no harm.
        tidy(&file).unwrap_or_else(|error| eprintln!("old pictures stay: {error:#}"));
        Ok(())
    }

    fn apply(
        &self,
        settings: &mut Settings,
        picture: Option<PathBuf>,
        of_project: Option<PathBuf>,
    ) -> Result<(), String> {
        if settings.visibility == Visibility::Protected {
            return Err("The address of this server is hidden, so it is managed only here.".into());
        }
        let name = parse_name(&self.name, settings.query.is_some())?;
        if self.max_players > MAX_PLAYERS {
            return Err(format!("At most {MAX_PLAYERS} players are possible."));
        }
        settings.address = parse_address("The game address", &self.address)?;
        settings.name = name;
        settings.max_players = self.max_players;
        self.look.apply(&mut settings.about, picture);
        let project = self.project.as_ref();
        settings.project =
            project.map(|project| project.to_settings(settings.project.as_ref(), of_project));
        settings.visibility = if self.is_public {
            Visibility::Public
        } else {
            Visibility::Private
        };
        settings
            .check()
            .map_err(|error| format!("This is not possible: {error}."))
    }
}

fn read(text: &str) -> Result<Picture, String> {
    let bytes = STANDARD.decode(text);
    let bytes = bytes.map_err(|_| "The picture is malformed.".to_owned())?;
    Picture::new(bytes, Size::List).map_err(|error| format!("This cannot be the picture: {error}."))
}

/// Returns the path for the settings, which starts at their directory. The name
/// has the hash, so that the present picture stays until the settings change.
fn save(picture: &Picture, settings: &Path) -> Result<PathBuf> {
    let ending = match picture.format() {
        Format::Png => "png",
        Format::Jpeg => "jpg",
    };
    let hash = hex::encode(&picture.hash().0[..8]);
    let name = format!("{PICTURE}-{hash}.{ending}");
    let directory = directory(settings)?;
    let mut file = NamedTempFile::new_in(directory)?;
    file.write_all(picture.bytes())?;
    file.persist(directory.join(&name))?;
    Ok(name.into())
}

fn directory(settings: &Path) -> Result<&Path> {
    settings.parent().context("the settings need a directory")
}

/// Removes the pictures of earlier cards.
fn tidy(settings: &Path) -> Result<()> {
    let present = Settings::load(settings)?;
    let of_project = present.project.and_then(|project| project.about.picture);
    let present = [present.about.picture, of_project];
    for entry in std::fs::read_dir(directory(settings)?)? {
        let name = entry?.file_name();
        let is_ours = name.to_str().is_some_and(|name| name.starts_with(PICTURE));
        let is_used = present
            .iter()
            .flatten()
            .any(|used| used == Path::new(&name));
        if is_ours && !is_used {
            std::fs::remove_file(directory(settings)?.join(name))?;
        }
    }
    Ok(())
}
