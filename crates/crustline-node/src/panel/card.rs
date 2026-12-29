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
use crate::settings::{Settings, Visibility, read_picture};

/// A picture in Base64 and the texts.
pub(super) const MAX_BODY: usize = Size::List.max_bytes() / 3 * 4 + 8192;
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
    languages: Vec<String>,
    mode: String,
    summary: String,
    /// A PNG or JPEG file in Base64, or empty for none.
    picture: String,
    /// Whether the Hubs are told about the server. Its address is then known,
    /// also after this has been turned off again.
    is_public: bool,
}

impl Card {
    pub fn read(config: &Config) -> Result<Self> {
        let file = config.home.settings();
        let settings = Settings::load(&file)?;
        let about = &settings.about;
        let picture = about.picture.as_deref().and_then(|path| {
            let read = read_picture(path, directory(&file).ok()?, Size::List);
            // The node has told the owner in its log.
            Some(STANDARD.encode(read.ok()?.bytes()))
        });
        Ok(Self {
            revision: revision(&settings)?,
            asks_game: settings.query.is_some(),
            address: settings.address.to_string(),
            max_players: settings.max_players,
            languages: about.languages.clone(),
            mode: about.mode.clone().unwrap_or_default(),
            summary: about.summary.clone().unwrap_or_default(),
            picture: picture.unwrap_or_default(),
            is_public: settings.visibility == Visibility::Public,
            name: settings.name.unwrap_or_default(),
        })
    }

    pub fn write(&self, config: &Config) -> Result<(), Refusal> {
        let picture = match self.picture.as_str() {
            "" => None,
            text => Some(read(text).map_err(Refusal::Invalid)?),
        };
        // Before the settings name it. Nothing uses the file until then.
        let path = picture.map(|picture| save(&picture, &config.home.settings()));
        let path = path.transpose()?;
        config.change(&self.revision, |settings| self.apply(settings, path))?;
        // The card is saved. A file that stays behind does no harm.
        tidy(&config.home.settings())
            .unwrap_or_else(|error| eprintln!("old pictures stay: {error:#}"));
        Ok(())
    }

    fn apply(&self, settings: &mut Settings, picture: Option<PathBuf>) -> Result<(), String> {
        if settings.visibility == Visibility::Protected {
            return Err("The address of this server is hidden, so it is managed only here.".into());
        }
        let name = parse_name(&self.name, settings.query.is_some())?;
        if self.max_players > MAX_PLAYERS {
            return Err(format!("At most {MAX_PLAYERS} players are possible."));
        }
        let text = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        settings.address = parse_address("The game address", &self.address)?;
        settings.name = name;
        settings.max_players = self.max_players;
        settings.about.languages = self.languages.clone();
        settings.about.mode = text(&self.mode);
        settings.about.summary = text(&self.summary);
        settings.about.picture = picture;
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
    let present = Settings::load(settings)?.about.picture;
    for entry in std::fs::read_dir(directory(settings)?)? {
        let name = entry?.file_name();
        let is_ours = name.to_str().is_some_and(|name| name.starts_with(PICTURE));
        if is_ours && present.as_deref() != Some(Path::new(&name)) {
            std::fs::remove_file(directory(settings)?.join(name))?;
        }
    }
    Ok(())
}
