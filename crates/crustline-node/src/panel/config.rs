//! What the owner can change in the panel: a part of the settings file.
//!
//! Settings that could keep the node from starting, such as the ports it
//! listens on, are not among it, because the panel would be gone as well.

use std::net::IpAddr;
use std::sync::Arc;

use anyhow::Result;
use crustline_net::hub::HubAddress;
use crustline_relay::address::RelayAddress;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use crate::home::Home;
use crate::settings::{
    HostPort, QuerySettings, Settings, Visibility, default_encoding, parse_encoding,
};

const MAX_NAME: usize = 64;
/// The game is the tag of a record.
const MAX_GAME: usize = 64;
const MAX_HUBS: usize = 16;
/// Each of them has two addresses in the announcement.
const MAX_RELAYS: usize = 4;
pub(super) const MAX_PLAYERS: u64 = 100_000;

/// The settings of an installed node.
pub struct Config {
    pub home: Home,
    /// Is told when the node has to start again with new settings.
    pub changed: Arc<Notify>,
}

/// What the page shows and sends back, as people write it.
#[derive(Debug, Serialize, Deserialize)]
pub struct Form {
    /// Identifies the settings that the owner saw before the change.
    revision: String,
    /// Empty for the name that the game gives.
    name: String,
    game: String,
    /// Where the game is asked for its name and players. Empty if it cannot be.
    query_address: String,
    query_encoding: String,
    address: String,
    /// Empty for the host of `address`.
    sign_in_address: String,
    max_players: u64,
    visibility: Visibility,
    hubs: Vec<String>,
    /// Used only by a protected server.
    relays: Vec<String>,
}

#[derive(Debug)]
pub enum Refusal {
    Invalid(String),
    /// The file has changed since the owner opened the page.
    Outdated,
    Internal(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Refusal {
    fn from(error: E) -> Self {
        Self::Internal(error.into())
    }
}

impl Config {
    pub fn read(&self) -> Result<Form> {
        let settings = Settings::load(&self.home.settings())?;
        let sign_in_address = settings.sign_in_address.as_ref();
        let query = settings.query.as_ref();
        let encoding = query.map_or_else(default_encoding, |query| query.encoding);
        Ok(Form {
            revision: revision(&settings)?,
            address: settings.address.to_string(),
            sign_in_address: sign_in_address.map_or_else(String::new, HostPort::to_string),
            max_players: settings.max_players,
            visibility: settings.visibility,
            hubs: settings.hubs.iter().map(HubAddress::to_full_text).collect(),
            relays: settings
                .relays
                .iter()
                .map(RelayAddress::to_string)
                .collect(),
            query_address: query.map_or_else(String::new, |query| query.address.to_string()),
            query_encoding: encoding.name().into(),
            name: settings.name.unwrap_or_default(),
            game: settings.game,
        })
    }

    /// Saves the settings. The caller restarts the node with
    /// [`Self::changed`].
    pub fn write(&self, form: &Form) -> Result<(), Refusal> {
        self.change(&form.revision, |settings| form.apply(settings))
    }

    /// Changes the settings, unless the owner saw other ones.
    pub(super) fn change(
        &self,
        seen: &str,
        apply: impl FnOnce(&mut Settings) -> Result<(), String>,
    ) -> Result<(), Refusal> {
        let file = self.home.settings();
        let mut settings = Settings::load(&file)?;
        if revision(&settings)? != seen {
            return Err(Refusal::Outdated);
        }
        apply(&mut settings).map_err(Refusal::Invalid)?;
        settings.save(&file)?;
        Ok(())
    }
}

pub(super) fn revision(settings: &Settings) -> Result<String> {
    Ok(hex::encode(Sha256::digest(toml::to_string(settings)?)))
}

impl Form {
    fn apply(&self, settings: &mut Settings) -> Result<(), String> {
        let query = match self.query_address.trim() {
            "" => None,
            text => Some(QuerySettings {
                address: parse_address("The query address", text)?,
                encoding: parse_encoding(&self.query_encoding)
                    .map_err(|_| "The encoding is unknown.")?,
                unknown: settings
                    .query
                    .as_ref()
                    .map(|query| query.unknown.clone())
                    .unwrap_or_default(),
            }),
        };
        let name = parse_name(&self.name, query.is_some())?;
        let game = self.game.trim();
        let is_game = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
        if game.is_empty() || game.len() > MAX_GAME || !game.chars().all(is_game) {
            return Err(
                "The game must be an identifier such as org.example.game, with letters, digits, \
                 dots and dashes."
                    .into(),
            );
        }
        if self.max_players > MAX_PLAYERS {
            return Err(format!("At most {MAX_PLAYERS} players are possible."));
        }
        let address = parse_address("The game address", &self.address)?;
        let sign_in_address = match self.sign_in_address.trim() {
            "" => None,
            text => Some(parse_address("The sign-in address", text)?),
        };
        settings.hubs = parse_hubs(&self.hubs)?;
        settings.name = name;
        settings.query = query;
        settings.game = game.into();
        settings.address = address;
        settings.sign_in_address = sign_in_address;
        settings.max_players = self.max_players;
        settings.visibility = self.visibility;
        settings.relays = parse_relays(&self.relays)?;
        settings
            .check()
            .map_err(|error| format!("This is not possible: {error}."))
    }
}

/// `None` if the game gives the name.
pub(super) fn parse_name(text: &str, asks_game: bool) -> Result<Option<String>, String> {
    let name = text.trim();
    if name.is_empty() && !asks_game {
        return Err("The server needs a name, unless the game is asked for it.".into());
    }
    if name.chars().count() > MAX_NAME || name.contains(char::is_control) {
        return Err(format!(
            "The name must be one line of at most {MAX_NAME} characters."
        ));
    }
    Ok((!name.is_empty()).then(|| name.into()))
}

pub(super) fn parse_address(title: &str, text: &str) -> Result<HostPort, String> {
    let address: Option<HostPort> = text.trim().parse().ok();
    address
        .filter(|address| is_host(&address.host))
        .ok_or_else(|| format!("{title} must look like 192.0.2.7:27015 or play.example.org:27015."))
}

fn is_host(host: &str) -> bool {
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    host.parse::<IpAddr>().is_ok() || (host.len() <= 253 && host.split('.').all(is_label))
}

fn parse_hubs(lines: &[String]) -> Result<Vec<HubAddress>, String> {
    let mut hubs = Vec::new();
    for line in lines.iter().map(|line| line.trim()) {
        if line.is_empty() {
            continue;
        }
        let hub: HubAddress = line
            .parse()
            .map_err(|error| format!("The Hub {line} is not valid: {error:#}."))?;
        if !hubs.contains(&hub) {
            hubs.push(hub);
        }
    }
    if hubs.len() > MAX_HUBS {
        return Err(format!("At most {MAX_HUBS} Hubs are possible."));
    }
    Ok(hubs)
}

fn parse_relays(lines: &[String]) -> Result<Vec<RelayAddress>, String> {
    let mut relays = Vec::new();
    for line in lines.iter().map(|line| line.trim()) {
        if line.is_empty() {
            continue;
        }
        let relay: RelayAddress = line
            .parse()
            .map_err(|error| format!("The relay {line} is not valid: {error:#}."))?;
        if !relays.contains(&relay) {
            relays.push(relay);
        }
    }
    if relays.len() > MAX_RELAYS {
        return Err(format!("At most {MAX_RELAYS} relays are possible."));
    }
    Ok(relays)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
        name = "Test"
        game = "org.example.game"
        address = "192.0.2.7:27015"
        visibility = "private"
        listen = "0.0.0.0:7000"

        [later]
        answer = 42
    "#;

    fn config(directory: &tempfile::TempDir) -> Config {
        let home = Home::new(directory.path());
        std::fs::create_dir(directory.path().join("config")).unwrap();
        std::fs::write(home.settings(), FILE).unwrap();
        Config {
            home,
            changed: Arc::default(),
        }
    }

    #[test]
    fn a_change_keeps_what_the_panel_does_not_show() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(&directory);
        let mut form = config.read().unwrap();
        form.name = "  New name ".into();
        form.sign_in_address = "play.example.org:7000".into();
        form.hubs = ["https://192.0.2.1:8443", "", "https://192.0.2.1:8443"]
            .map(String::from)
            .into();
        config.write(&form).unwrap();
        let settings = Settings::load(&config.home.settings()).unwrap();
        assert_eq!(settings.name.as_deref(), Some("New name"));
        assert_eq!(settings.hubs.len(), 1);
        assert_eq!(settings.sign_in_address().host, "play.example.org");
        assert_eq!(settings.listen.port(), 7000);
        assert_eq!(settings.unknown["later"]["answer"].as_integer(), Some(42));
    }

    #[test]
    fn a_game_that_is_asked_can_give_the_name() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(&directory);
        let mut form = config.read().unwrap();
        form.name = String::new();
        form.query_address = "127.0.0.1:7777".into();
        form.query_encoding = "windows-1251".into();
        config.write(&form).unwrap();
        let settings = Settings::load(&config.home.settings()).unwrap();
        assert_eq!(settings.name, None);
        let form = config.read().unwrap();
        assert_eq!(form.query_address, "127.0.0.1:7777");
        assert_eq!(form.query_encoding, "windows-1251");
    }

    #[test]
    fn a_change_made_elsewhere_is_not_lost() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(&directory);
        let form = config.read().unwrap();
        std::fs::write(config.home.settings(), FILE.replace("Test", "Other")).unwrap();
        assert!(matches!(config.write(&form), Err(Refusal::Outdated)));
        let settings = Settings::load(&config.home.settings()).unwrap();
        assert_eq!(settings.name.as_deref(), Some("Other"));
    }

    #[test]
    fn mistakes_change_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let config = config(&directory);
        let mistakes: [fn(&mut Form); 11] = [
            |form| form.name = " ".into(),
            |form| form.name = "x".repeat(65),
            |form| form.name = "a\nb".into(),
            |form| form.game = "two words".into(),
            |form| form.address = "192.0.2.7".into(),
            |form| form.address = "http://example.org:80".into(),
            |form| form.sign_in_address = "-".into(),
            |form| form.max_players = 100_001,
            |form| form.hubs = vec!["http://hub.example".into()],
            |form| form.relays = vec!["relay.example:7445".into()],
            |form| form.visibility = Visibility::Protected,
        ];
        for (index, mistake) in mistakes.into_iter().enumerate() {
            let mut form = config.read().unwrap();
            mistake(&mut form);
            let result = config.write(&form);
            assert!(matches!(result, Err(Refusal::Invalid(_))), "{index}");
        }
        assert_eq!(
            std::fs::read_to_string(config.home.settings()).unwrap(),
            FILE
        );
    }
}
