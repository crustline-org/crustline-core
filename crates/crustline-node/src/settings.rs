//! The settings file of an installed node.
//!
//! ```toml
//! name = "My server"
//! game = "org.example.game"
//! address = "192.0.2.7:27015"
//! max_players = 50
//! visibility = "public"
//! hubs = ["https://192.0.2.1:8443#<HubID>"]
//! publish_to = 5
//!
//! [about]
//! languages = ["en"]
//! mode = "Roleplay"
//! picture = "picture.png"
//!
//! [join]
//! title = "Welcome"
//! picture = "join.jpg"
//!
//! [game_certificate]
//! file = "cert.der"
//! name = "my-server"
//!
//! [hub]
//! enabled = false
//!
//! [panel]
//! enabled = true
//! listen = "127.0.0.1:0"
//!
//! [remote_panel]
//! address = "https://panel.example"
//!
//! [local_api]
//! listen = "127.0.0.1:7444"
//! ```
//!
//! `[update]` says when updates are installed, see [`crate::updates`].
//!
//! For a server whose address nobody should know. `address` is then where the
//! node reaches the game, and is not published:
//!
//! ```toml
//! address = "127.0.0.1:27015"
//! visibility = "protected"
//! relays = ["relay.example.org:7445#<RelayID>"]
//! ```
//!
//! For an SA-MP or open.mp server, this replaces `name` and `max_players`:
//!
//! ```toml
//! [query]
//! address = "127.0.0.1:7777"
//! encoding = "windows-1251"
//! ```

use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, bail, ensure};
use crustline_core::announcement::About;
use crustline_core::join::GameCertificate;
use crustline_core::picture::{Picture, Size};
use crustline_core::profile::{Colour, JoinScreen};
use crustline_core::project::Project;
use crustline_core::record::SubjectId;
use crustline_net::hub::HubAddress;
use crustline_relay::address::RelayAddress;
use encoding_rs::Encoding;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use tempfile::NamedTempFile;

use crate::updates::UpdateSettings;

/// The port for players who sign in (TCP). Those who enter the game through the
/// node use the same number (UDP).
pub const SIGN_IN_PORT: u16 = 7443;
/// The port for the game server on the same machine.
pub const LOCAL_API_PORT: u16 = 7444;
/// The port of a Hub.
pub const HUB_PORT: u16 = 8443;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Name of the server, for people. Not needed if the game is asked for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Identifier of the game, such as `org.example.game`.
    pub game: String,
    /// Public address of the game server (UDP). With [`Visibility::Protected`],
    /// where the node reaches it, which nobody else is told.
    pub address: HostPort,
    #[serde(default)]
    pub max_players: u64,
    /// There is no default, because publishing an address cannot be undone.
    pub visibility: Visibility,
    #[serde(default, with = "hub_addresses")]
    pub hubs: Vec<HubAddress>,
    /// Through which relays players come with [`Visibility::Protected`]. The
    /// first one is preferred.
    #[serde(
        default,
        with = "relay_addresses",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub relays: Vec<RelayAddress>,
    /// How many Hubs should show the server. If `hubs` has fewer, the node finds
    /// the others by itself. With 0 it uses only `hubs`.
    #[serde(default = "publish_to", skip_serializing_if = "is_default_number")]
    pub publish_to: usize,
    /// Where to listen for players who sign in (TCP).
    #[serde(default = "sign_in_listen")]
    pub listen: SocketAddr,
    /// Public address for the sign-in, if it is not the host of `address` with
    /// the port of `listen`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_address: Option<HostPort>,
    /// How to ask the game for its name and players.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<QuerySettings>,
    /// What helps people to choose the server.
    #[serde(default, skip_serializing_if = "AboutSettings::is_empty")]
    pub about: AboutSettings,
    /// How the server looks while a player waits to come in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<JoinSettings>,
    /// For a game with an encrypted connection of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_certificate: Option<CertificateSettings>,
    /// For a game server that knows nothing of Crustline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<DoorSettings>,
    /// For an owner with several servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectSettings>,
    #[serde(default)]
    pub hub: HubSettings,
    #[serde(default)]
    pub panel: PanelSettings,
    /// A panel on another machine that may manage this server too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_panel: Option<RemotePanelSettings>,
    #[serde(default)]
    pub local_api: LocalApiSettings,
    #[serde(default, skip_serializing_if = "DeviceSettings::is_default")]
    pub devices: DeviceSettings,
    /// Not there until the owner has chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateSettings>,
    /// What this version does not know. A newer version may have written it before
    /// the node went back to this one, so it is accepted here and in every table,
    /// and kept when the file is saved.
    #[serde(flatten)]
    pub unknown: toml::Table,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    /// The Hubs are told the address of the server, and everybody can see it.
    Public,
    /// No Hub is told anything.
    Private,
    /// The Hubs are told only the addresses of relays.
    Protected,
}

/// Whoever runs that panel can ban players and change the card of the server,
/// so there is no default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemotePanelSettings {
    /// Such as `https://panel.example`.
    pub address: String,
    /// What this version does not know, see [`Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

/// For servers that answer the SA-MP query protocol.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuerySettings {
    /// Where the game server answers this machine (UDP).
    pub address: HostPort,
    /// Encoding of a name that is not UTF-8.
    #[serde(default = "default_encoding", with = "encoding_name")]
    pub encoding: &'static Encoding,
    /// What this version does not know, see [`Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

/// What launchers show beside the name. All of it is optional.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AboutSettings {
    /// Codes such as `en`, the main one first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    /// How it is played, in a word or two.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// One short line that says what awaits the player.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// A PNG or JPEG file. A relative path starts at the settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<PathBuf>,
    /// What this version does not know, see [`Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

impl AboutSettings {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Without the picture, which has to be read first.
    pub fn to_about(&self) -> About {
        About {
            languages: self.languages.clone(),
            mode: self.mode.clone(),
            summary: self.summary.clone(),
            picture: None,
        }
    }

    /// Others would leave out what is not allowed, and the owner would wonder.
    fn check(&self, table: &str) -> Result<()> {
        ensure!(
            self.languages.len() <= About::MAX_LANGUAGES,
            "[{table}] has more than {} languages",
            About::MAX_LANGUAGES
        );
        for code in &self.languages {
            ensure!(
                About::is_language(code),
                "[{table}] has the language {code:?}, but expected a code such as \"en\""
            );
        }
        let length = self.mode.as_ref().map_or(0, |mode| mode.chars().count());
        ensure!(
            length <= About::MAX_MODE,
            "the mode in [{table}] has {length} characters, but at most {} are allowed",
            About::MAX_MODE
        );
        ensure!(
            self.summary.as_deref().is_none_or(About::is_summary),
            "the summary in [{table}] must be one line of at most {} characters",
            About::MAX_SUMMARY
        );
        Ok(())
    }
}

/// Reads the file of a picture. A relative path starts at `directory`.
pub fn read_picture(path: &Path, directory: &Path, size: Size) -> Result<Picture> {
    let path = directory.join(path);
    let file = fs::File::open(&path)
        .with_context(|| format!("cannot open the picture {}", path.display()))?;
    // Not more than needed to see that it is too large.
    let mut bytes = Vec::new();
    file.take(size.max_bytes() as u64 + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("cannot read the picture {}", path.display()))?;
    Picture::new(bytes, size).with_context(|| format!("{} cannot be the picture", path.display()))
}

/// How the server looks while a player waits to come in. Without this table,
/// the program of the player shows its own screen.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JoinSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Tips or news, each in one line.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub texts: Vec<String>,
    /// A PNG or JPEG file for the background. A relative path starts at the
    /// settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<PathBuf>,
    /// Such as `#102030`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    /// What this version does not know, see [`Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

impl JoinSettings {
    /// Without the picture, which has to be read first.
    pub fn to_screen(&self) -> Result<JoinScreen> {
        ensure!(
            self.title.as_deref().is_none_or(JoinScreen::is_title),
            "the title in [join] must be one line of at most {} characters",
            JoinScreen::MAX_TITLE
        );
        ensure!(
            self.texts.len() <= JoinScreen::MAX_TEXTS,
            "[join] has more than {} texts",
            JoinScreen::MAX_TEXTS
        );
        ensure!(
            self.texts.iter().all(|text| JoinScreen::is_text(text)),
            "each text in [join] must be one line of at most {} characters",
            JoinScreen::MAX_TEXT
        );
        Ok(JoinScreen {
            title: self.title.clone(),
            texts: self.texts.clone(),
            picture: None,
            background: self.background.as_deref().map(read_colour).transpose()?,
            accent: self.accent.as_deref().map(read_colour).transpose()?,
        })
    }
}

/// By what the game of a player recognizes the game server. Players get it when
/// they sign in, so they need no file from the owner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CertificateSettings {
    /// In DER. A relative path starts at the settings.
    pub file: PathBuf,
    /// The name in the certificate.
    pub name: String,
    /// What this version does not know, see [`Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

/// A UDP port of the node through which players who have signed in reach the
/// game. All of it is optional, an empty table is enough.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DoorSettings {
    /// By default the address and port where players sign in, so that the owner
    /// has one number to open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listen: Option<SocketAddr>,
    /// If players reach the door through another port, for example at a router.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_port: Option<NonZeroU16>,
    /// Where this machine reaches the game (UDP). By default 127.0.0.1 with the
    /// port of the public address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game: Option<HostPort>,
    /// What this version does not know, see [`Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

impl CertificateSettings {
    /// Reads the file. A relative path starts at `directory`.
    pub fn read(&self, directory: &Path) -> Result<GameCertificate> {
        let path = directory.join(&self.file);
        let file = fs::File::open(&path)
            .with_context(|| format!("cannot open the certificate {}", path.display()))?;
        let mut certificate = Vec::new();
        // Not more than needed to see that it is too large.
        file.take(GameCertificate::MAX_CERTIFICATE as u64 + 1)
            .read_to_end(&mut certificate)
            .with_context(|| format!("cannot read the certificate {}", path.display()))?;
        let read = GameCertificate {
            certificate,
            name: self.name.clone(),
        };
        ensure!(
            read.is_plausible(),
            "{} with the name {:?} cannot be the certificate of the game. It has to be in DER, \
             not in PEM, with up to {} KiB",
            path.display(),
            self.name,
            GameCertificate::MAX_CERTIFICATE / 1024
        );
        Ok(read)
    }
}

fn read_colour(text: &str) -> Result<Colour> {
    let mut colour = [0; 3];
    text.strip_prefix('#')
        .and_then(|digits| hex::decode_to_slice(digits, &mut colour).ok())
        .with_context(|| {
            format!("[join] has the colour {text:?}, but expected one such as \"#102030\"")
        })?;
    Ok(Colour(colour))
}

/// The project to which the server belongs. One server leads it: it has the
/// name of the project and names the others. These have only `id`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectSettings {
    /// The ServerID of the server that leads the project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The ServerIDs of the other servers.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<String>,
    /// `languages`, `mode`, `summary` and `picture` of the whole project. What this version
    /// does not know is kept there too, see [`Settings`].
    #[serde(flatten)]
    pub about: AboutSettings,
}

/// What a server says about its project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Membership {
    /// The server leads this project.
    Leader(Project),
    Member(SubjectId),
}

impl Membership {
    /// The ServerID that names the project, for the announcement of `server`.
    pub fn id(&self, server: SubjectId) -> SubjectId {
        match self {
            Self::Leader(_) => server,
            Self::Member(id) => *id,
        }
    }
}

impl ProjectSettings {
    const MAX_NAME: usize = 128;

    /// `server` is the one that has these settings.
    pub fn membership(&self, server: SubjectId, game: &str) -> Result<Membership> {
        let others = self.servers.iter().map(|id| read_id(id));
        let others = others.collect::<Result<Vec<_>>>()?;
        let name = match (&self.id, &self.name) {
            (Some(id), None) => {
                ensure!(
                    others.is_empty()
                        && self.about.to_about() == About::default()
                        && self.about.picture.is_none(),
                    "[project] has `id`, so the server with that ServerID says everything else"
                );
                return read_id(id).map(Membership::Member);
            }
            (None, Some(name)) => name.trim(),
            _ => bail!("[project] needs either `name` or the `id` of the server that leads it"),
        };
        ensure!(
            !name.is_empty()
                && name.chars().count() <= Self::MAX_NAME
                && !name.contains(char::is_control),
            "the name in [project] must be one line of at most {} characters",
            Self::MAX_NAME
        );
        let mut servers = vec![server];
        for id in others {
            if !servers.contains(&id) {
                servers.push(id);
            }
        }
        ensure!(
            servers.len() <= Project::MAX_SERVERS,
            "[project] has more than {} servers",
            Project::MAX_SERVERS
        );
        Ok(Membership::Leader(Project {
            name: name.into(),
            game: game.into(),
            servers,
            about: self.about.to_about(),
        }))
    }
}

fn read_id(text: &str) -> Result<SubjectId> {
    let mut id = [0; 32];
    hex::decode_to_slice(text, &mut id).with_context(|| {
        format!("[project] has {text:?}, but a ServerID has 64 hexadecimal digits")
    })?;
    Ok(SubjectId(id))
}

pub fn default_encoding() -> &'static Encoding {
    encoding_rs::WINDOWS_1252
}

pub fn parse_encoding(text: &str) -> Result<&'static Encoding> {
    Encoding::for_label(text.as_bytes()).context("unknown encoding")
}

mod encoding_name {
    use super::*;

    pub fn serialize<S: Serializer>(
        encoding: &&'static Encoding,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(encoding.name())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<&'static Encoding, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse_encoding(&text).map_err(|error| de::Error::custom(format!("{text:?}: {error}")))
    }
}

/// A Hub that runs inside the node. It is off unless the owner turns it on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HubSettings {
    pub enabled: bool,
    pub listen: SocketAddr,
    /// Where others reach the Hub, if it is not the host of the server with the
    /// port of `listen`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_address: Option<HostPort>,
    /// Store only servers of these games. Empty for all games.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub games: Vec<String>,
    /// What this version does not know, see [`Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

impl Default for HubSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            listen: (Ipv4Addr::UNSPECIFIED, HUB_PORT).into(),
            public_address: None,
            games: Vec::new(),
            unknown: toml::Table::new(),
        }
    }
}

/// Which computers players may come from.
///
/// With `check = "tpm2"` only computers with a hardware TPM 2.0 chip come in,
/// and a ban reaches the computer and not only the key of the player. The
/// check is off until the owner turns it on: the program for players cannot
/// answer it yet.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    pub check: DeviceCheckKind,
    /// A directory with the root certificates (`*.der`) of the chip
    /// manufacturers that the owner trusts. Needed for the check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roots: Option<PathBuf>,
    /// What this version does not know, see [`Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

impl DeviceSettings {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceCheckKind {
    /// Every computer comes in.
    #[default]
    Off,
    /// Only computers with a hardware TPM 2.0 chip.
    Tpm2,
}

/// The web page for the owner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelSettings {
    pub enabled: bool,
    /// Only addresses of this machine are possible. Port 0 is a random one.
    pub listen: SocketAddr,
    /// What this version does not know, see [`Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

impl Default for PanelSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            listen: (Ipv4Addr::LOCALHOST, 0).into(),
            unknown: toml::Table::new(),
        }
    }
}

/// Where the game server and its adapters reach the node. Nothing listens there
/// until the owner adds an adapter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalApiSettings {
    /// Only addresses of this machine are possible.
    pub listen: SocketAddr,
    /// What this version does not know, see [`Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

impl Default for LocalApiSettings {
    fn default() -> Self {
        Self {
            listen: (Ipv4Addr::LOCALHOST, LOCAL_API_PORT).into(),
            unknown: toml::Table::new(),
        }
    }
}

/// Section 5 of the architecture plan explains the number.
pub const PUBLISH_TO: usize = 5;

fn publish_to() -> usize {
    PUBLISH_TO
}

fn is_default_number(number: &usize) -> bool {
    *number == PUBLISH_TO
}

pub fn sign_in_listen() -> SocketAddr {
    (Ipv4Addr::UNSPECIFIED, SIGN_IN_PORT).into()
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("cannot read the settings {}", path.display()))?;
        let settings: Self =
            toml::from_str(&text).with_context(|| format!("{} has a mistake", path.display()))?;
        ensure!(
            settings.name.is_some() || settings.query.is_some(),
            "{} needs a name or a [query] table",
            path.display()
        );
        settings
            .check()
            .with_context(|| format!("{} has a mistake", path.display()))?;
        Ok(settings)
    }

    /// What does not fit together. A server that should be hidden must not start
    /// if something would show its address.
    pub fn check(&self) -> Result<()> {
        self.about.check("about")?;
        if let Some(join) = &self.join {
            join.to_screen()?;
        }
        if let Some(project) = &self.project {
            project.about.check("project")?;
            // The identity of this server does not matter for mistakes.
            project.membership(SubjectId([0; 32]), &self.game)?;
        }
        ensure!(
            self.devices.check == DeviceCheckKind::Off || self.devices.roots.is_some(),
            "the device check needs `roots` in [devices]: without the root certificates of chip \
             manufacturers, no computer could pass it"
        );
        if let Some(remote) = &self.remote_panel {
            crate::remote::origin(&remote.address).context("the address in [remote_panel]")?;
        }
        if self.visibility != Visibility::Protected {
            return Ok(());
        }
        ensure!(
            self.remote_panel.is_none(),
            "a protected server cannot have a [remote_panel], because that would see its address"
        );
        ensure!(
            self.door.is_none(),
            "a protected server cannot have a [door], because relays do not lead to it"
        );
        ensure!(
            !self.relays.is_empty(),
            "a protected server needs at least one relay"
        );
        ensure!(
            !self.hub.enabled,
            "a protected server cannot have a Hub of its own, because every Hub shows its address"
        );
        ensure!(
            self.hubs.iter().all(HubAddress::is_encrypted),
            "a protected server can use only Hubs that start with https://"
        );
        Ok(())
    }

    /// Where to listen for players who sign in. Those of a protected server come
    /// through the node itself, and nobody else may find it.
    pub fn sign_in_listen(&self) -> SocketAddr {
        match self.visibility {
            Visibility::Protected => (Ipv4Addr::LOCALHOST, self.listen.port()).into(),
            Visibility::Public | Visibility::Private => self.listen,
        }
    }

    /// Where the door listens and where it leads, if there is one.
    pub fn door(&self) -> Option<(SocketAddr, HostPort)> {
        let door = self.door.as_ref()?;
        let listen = door.listen.unwrap_or_else(|| self.sign_in_listen());
        let default = || HostPort {
            host: Ipv4Addr::LOCALHOST.to_string(),
            port: self.address.port,
        };
        Some((listen, door.game.clone().unwrap_or_else(default)))
    }

    /// Replaces the file in one step. Comments in it are lost.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        let directory = path.parent().context("the settings need a directory")?;
        let mut file = NamedTempFile::new_in(directory)
            .with_context(|| format!("cannot write to {}", directory.display()))?;
        file.write_all(text.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    /// The names of all settings that this version does not know.
    pub fn unknown_names(&self) -> Vec<String> {
        let mut names: Vec<_> = self.unknown.keys().cloned().collect();
        let tables = [
            ("query", self.query.as_ref().map(|query| &query.unknown)),
            ("about", Some(&self.about.unknown)),
            ("join", self.join.as_ref().map(|join| &join.unknown)),
            (
                "game_certificate",
                self.game_certificate.as_ref().map(|it| &it.unknown),
            ),
            ("door", self.door.as_ref().map(|door| &door.unknown)),
            (
                "project",
                self.project.as_ref().map(|project| &project.about.unknown),
            ),
            ("hub", Some(&self.hub.unknown)),
            ("panel", Some(&self.panel.unknown)),
            (
                "remote_panel",
                self.remote_panel.as_ref().map(|panel| &panel.unknown),
            ),
            ("local_api", Some(&self.local_api.unknown)),
            ("update", self.update.as_ref().map(|update| &update.unknown)),
        ];
        for (table, unknown) in tables {
            let unknown = unknown.into_iter().flat_map(toml::Table::keys);
            names.extend(unknown.map(|name| format!("{table}.{name}")));
        }
        names
    }

    /// Where the Hub is announced to other Hubs. `None` if it is not: the owner
    /// of a private server has not agreed to publish any address.
    pub fn hub_address(&self) -> Option<HostPort> {
        let is_reachable = self.hub.public_address.is_some() || !self.hub.listen.ip().is_loopback();
        if self.visibility != Visibility::Public || !is_reachable {
            return None;
        }
        let default = || HostPort {
            host: self.address.host.clone(),
            port: self.hub.listen.port(),
        };
        Some(self.hub.public_address.clone().unwrap_or_else(default))
    }

    /// Where players sign in.
    pub fn sign_in_address(&self) -> HostPort {
        let default = || HostPort {
            host: self.address.host.clone(),
            port: self.listen.port(),
        };
        self.sign_in_address.clone().unwrap_or_else(default)
    }
}

/// An address such as `192.0.2.7:27015` or `[2001:db8::1]:27015`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostPort {
    pub host: String,
    pub port: u16,
}

impl FromStr for HostPort {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let (host, port) = text.rsplit_once(':').context("expected HOST:PORT")?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let port = port.parse().context("the port is not a number")?;
        ensure!(!host.is_empty() && port != 0, "expected HOST:PORT");
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }
}

impl fmt::Display for HostPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

impl Serialize for HostPort {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for HostPort {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse()
            .map_err(|error| de::Error::custom(format!("{text:?}: {error}")))
    }
}

/// Hub addresses with their HubIDs.
pub mod hub_addresses {
    use super::*;

    pub fn serialize<S: Serializer>(hubs: &[HubAddress], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(hubs.iter().map(HubAddress::to_full_text))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<HubAddress>, D::Error> {
        let parse = |text: String| {
            text.parse()
                .map_err(|error| de::Error::custom(format!("{text:?}: {error}")))
        };
        let texts = Vec::<String>::deserialize(deserializer)?;
        texts.into_iter().map(parse).collect()
    }
}

/// Relay addresses with their RelayIDs.
mod relay_addresses {
    use super::*;

    pub fn serialize<S: Serializer>(
        relays: &[RelayAddress],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(relays.iter().map(RelayAddress::to_string))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<RelayAddress>, D::Error> {
        let parse = |text: String| {
            text.parse()
                .map_err(|error| de::Error::custom(format!("{text:?}: {error}")))
        };
        let texts = Vec::<String>::deserialize(deserializer)?;
        texts.into_iter().map(parse).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
        name = "Test"
        game = "org.example.game"
        address = "192.0.2.7:27015"
        visibility = "private"
    "#;

    #[test]
    fn the_hub_is_off_by_default() {
        let settings: Settings = toml::from_str(MINIMAL).unwrap();
        assert!(!settings.hub.enabled);
        assert_eq!(settings.publish_to, PUBLISH_TO);
        assert_eq!(settings.listen.port(), SIGN_IN_PORT);
        assert_eq!(settings.sign_in_address().to_string(), "192.0.2.7:7443");
    }

    #[test]
    fn the_hub_of_a_private_server_is_not_announced() {
        let address = |text: &str| {
            let settings: Settings = toml::from_str(text).unwrap();
            settings.hub_address().map(|address| address.to_string())
        };
        let public = MINIMAL.replace("private", "public");
        let own = "[hub]\npublic_address = \"hub.example.org:443\"";
        assert_eq!(address(MINIMAL), None);
        assert_eq!(address(&format!("{MINIMAL}\n{own}")), None);
        assert_eq!(address(&public).as_deref(), Some("192.0.2.7:8443"));
        let with_own = address(&format!("{public}\n{own}"));
        assert_eq!(with_own.as_deref(), Some("hub.example.org:443"));
        let local = format!("{public}\n[hub]\nlisten = \"127.0.0.1:8443\"");
        assert_eq!(address(&local), None);
    }

    #[test]
    fn a_protected_server_shows_nothing_of_itself() {
        let load = |text: &str| -> Result<Settings> {
            let directory = tempfile::tempdir()?;
            let path = directory.path().join("crustd.toml");
            fs::write(&path, text)?;
            Settings::load(&path)
        };
        let relay = format!("192.0.2.9:7445#{}", "ab".repeat(32));
        let protected = MINIMAL.replace("private", "protected");
        let complete = format!("{protected}\nrelays = [\"{relay}\"]");
        let settings = load(&complete).unwrap();
        assert!(settings.sign_in_listen().ip().is_loopback());
        assert_eq!(settings.hub_address(), None);
        for (mistake, expected) in [
            (protected, "at least one relay"),
            (
                format!("{complete}\n[hub]\nenabled = true"),
                "Hub of its own",
            ),
            (
                format!("{complete}\nhubs = [\"http://127.0.0.1:8443\"]"),
                "https://",
            ),
        ] {
            let error = format!("{:#}", load(&mistake).unwrap_err());
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn mistakes_about_the_server_are_named() {
        let check = |about: &str| {
            let text = format!("{MINIMAL}\n[about]\n{about}");
            toml::from_str::<Settings>(&text).unwrap().check()
        };
        assert!(
            check("languages = [\"en\", \"pl\"]\nmode = \"Гонки\"\nsummary = \"Ночные заезды\"")
                .is_ok()
        );
        let long = format!("mode = \"{}\"", "x".repeat(25));
        for (mistake, expected) in [
            ("languages = [\"English\"]", "\"English\""),
            (long.as_str(), "25 characters"),
            ("summary = \"two\\nlines\"", "one line"),
        ] {
            let error = check(mistake).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn the_join_screen_has_texts_and_colours() {
        let read = |join: &str| {
            let text = format!("{MINIMAL}\n[join]\n{join}");
            let settings: Settings = toml::from_str(&text).unwrap();
            settings.check()?;
            settings.join.unwrap().to_screen()
        };
        let screen =
            read("title = \"Залив\"\ntexts = [\"a\", \"b\"]\naccent = \"#ff8000\"").unwrap();
        assert_eq!(screen.title.as_deref(), Some("Залив"));
        assert_eq!(screen.texts, ["a", "b"]);
        assert_eq!(screen.accent, Some(Colour([255, 128, 0])));
        assert_eq!(screen.background, None);
        for (mistake, expected) in [
            ("title = \"two\\nlines\"", "title"),
            ("texts = [\"\"]", "each text"),
            (
                "texts = [\"1\",\"2\",\"3\",\"4\",\"5\",\"6\",\"7\",\"8\",\"9\"]",
                "more than 8",
            ),
            ("accent = \"red\"", "\"red\""),
            ("background = \"#1234567\"", "#102030"),
        ] {
            let error = read(mistake).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn the_certificate_of_the_game_has_to_be_in_der() {
        let dir = tempfile::tempdir().unwrap();
        let text = format!("{MINIMAL}\n[game_certificate]\nfile = \"a.der\"\nname = \"a.b\"");
        let settings: Settings = toml::from_str(&text).unwrap();
        let settings = settings.game_certificate.unwrap();
        let read = || settings.read(dir.path());
        assert!(read().unwrap_err().to_string().contains("cannot open"));
        fs::write(dir.path().join("a.der"), "-----BEGIN CERTIFICATE-----").unwrap();
        assert!(read().unwrap_err().to_string().contains("not in PEM"));
        fs::write(dir.path().join("a.der"), [0x30, 0x82, 0, 0]).unwrap();
        assert_eq!(read().unwrap().certificate, [0x30, 0x82, 0, 0]);
    }

    #[test]
    fn a_door_needs_only_its_table() {
        let read = |door: &str| {
            let settings: Settings = toml::from_str(&format!("{MINIMAL}\n{door}")).unwrap();
            settings.check().unwrap();
            settings
                .door()
                .map(|(listen, game)| (listen.to_string(), game.to_string()))
        };
        assert_eq!(read(""), None);
        let (listen, game) = read("[door]").unwrap();
        assert_eq!(listen, "0.0.0.0:7443");
        assert!(game.starts_with("127.0.0.1:"), "{game}");
        let door = "[door]\nlisten = \"[::]:9\"\npublic_port = 10\ngame = \"192.0.2.7:11\"";
        let expected = ("[::]:9".to_owned(), "192.0.2.7:11".to_owned());
        assert_eq!(read(door), Some(expected));
    }

    #[test]
    fn a_door_has_the_port_of_the_sign_in() {
        let text = format!("{MINIMAL}\nlisten = \"192.0.2.7:7453\"\n[door]");
        let settings: Settings = toml::from_str(&text).unwrap();
        let (listen, _) = settings.door().unwrap();
        assert_eq!(listen, settings.sign_in_listen());
    }

    #[test]
    fn the_picture_is_read_from_beside_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let read = |path: &str| read_picture(path.as_ref(), dir.path(), Size::List);
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01";
        fs::write(dir.path().join("a.png"), png).unwrap();
        fs::write(dir.path().join("large.png"), vec![0; 1 << 20]).unwrap();
        fs::write(dir.path().join("a.gif"), "GIF89a").unwrap();
        assert_eq!(read("a.png").unwrap().bytes(), png);
        let absolute = dir.path().join("a.png");
        assert!(read(absolute.to_str().unwrap()).is_ok());
        for (path, expected) in [
            ("missing.png", "cannot open"),
            ("large.png", "larger than 96 KiB"),
            ("a.gif", "neither PNG nor JPEG"),
        ] {
            let error = format!("{:#}", read(path).unwrap_err());
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn a_project_is_led_by_one_server() {
        let own = SubjectId([1; 32]);
        let other = "ab".repeat(32);
        let read = |project: &str| {
            let text = format!("{MINIMAL}\n[project]\n{project}");
            let settings: Settings = toml::from_str(&text).unwrap();
            settings.check()?;
            settings.project.unwrap().membership(own, "game")
        };
        let leader = format!("name = \"Залив\"\nservers = [\"{other}\"]\nsummary = \"Море\"");
        let Membership::Leader(project) = read(&leader).unwrap() else {
            panic!("the server leads the project");
        };
        assert_eq!(project.servers, [own, SubjectId([0xab; 32])]);
        assert_eq!(project.about.summary.as_deref(), Some("Море"));
        let member = read(&format!("id = \"{other}\"")).unwrap();
        assert_eq!(member.id(own), SubjectId([0xab; 32]));

        for (mistake, expected) in [
            (String::new(), "either `name` or the `id`"),
            (format!("name = \"x\"\nid = \"{other}\""), "either"),
            (
                format!("id = \"{other}\"\nsummary = \"x\""),
                "everything else",
            ),
            (
                format!("id = \"{other}\"\npicture = \"x.png\""),
                "everything else",
            ),
            ("id = \"ab\"".into(), "64 hexadecimal"),
            ("name = \" \"".into(), "one line"),
            ("name = \"x\"\nlanguages = [\"X\"]".into(), "[project]"),
        ] {
            let error = format!("{:#}", read(&mistake).unwrap_err());
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn the_device_check_is_off_until_the_owner_turns_it_on() {
        let settings: Settings = toml::from_str(MINIMAL).unwrap();
        assert_eq!(settings.devices.check, DeviceCheckKind::Off);
        assert!(settings.check().is_ok());
        // Nothing about devices is written to a file that never mentioned them.
        assert!(!toml::to_string(&settings).unwrap().contains("devices"));

        let text = format!("{MINIMAL}\n[devices]\ncheck = \"tpm2\"\n");
        let settings: Settings = toml::from_str(&text).unwrap();
        let error = settings.check().unwrap_err().to_string();
        assert!(error.contains("needs `roots`"), "{error}");

        let text = format!("{text}roots = \"tpm-roots\"\n");
        let settings: Settings = toml::from_str(&text).unwrap();
        assert!(settings.check().is_ok());
        assert_eq!(
            settings.devices.roots.as_deref(),
            Some(Path::new("tpm-roots"))
        );
        let saved: Settings = toml::from_str(&toml::to_string(&settings).unwrap()).unwrap();
        assert_eq!(saved, settings);
    }

    #[test]
    fn the_visibility_has_to_be_chosen() {
        let text = MINIMAL.replace("visibility", "visible");
        let error = toml::from_str::<Settings>(&text).unwrap_err();
        assert!(error.to_string().contains("visibility"), "{error}");
    }

    #[test]
    fn the_name_comes_from_the_owner_or_from_the_game() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("crustd.toml");
        let nameless = MINIMAL.replace("name = \"Test\"", "");
        fs::write(&path, &nameless).unwrap();
        assert!(Settings::load(&path).is_err());

        let query = "[query]\naddress = \"127.0.0.1:7777\"\n";
        fs::write(&path, format!("{nameless}\n{query}encoding = \"cp1251\"")).unwrap();
        let settings = Settings::load(&path).unwrap();
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        let read = settings.query.unwrap();
        assert_eq!(read.address.to_string(), "127.0.0.1:7777");
        assert_eq!(read.encoding, encoding_rs::WINDOWS_1251);

        fs::write(&path, format!("{nameless}\n{query}encoding = \"klingon\"")).unwrap();
        assert!(Settings::load(&path).is_err());
    }

    #[test]
    fn saving_keeps_everything() {
        let hub = format!("https://192.0.2.1:8443#{}", "ab".repeat(32));
        let text = format!(
            "hubs = [\"{hub}\"]\n{MINIMAL}\n[hub]\nenabled = true\ncolor = 1\n[later]\nanswer = 42\n"
        );
        let settings: Settings = toml::from_str(&text).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("crustd.toml");
        settings.save(&path).unwrap();
        let loaded = Settings::load(&path).unwrap();
        assert_eq!(loaded, settings);
        assert_eq!(loaded.hubs[0].to_full_text(), hub);
        assert_eq!(loaded.unknown["later"]["answer"].as_integer(), Some(42));
        assert_eq!(loaded.unknown_names(), ["later", "hub.color"]);
    }

    #[test]
    fn addresses_are_written_as_they_are_read() {
        for text in ["192.0.2.7:1", "example.org:65535", "[2001:db8::1]:27015"] {
            assert_eq!(text.parse::<HostPort>().unwrap().to_string(), text);
        }
        for text in ["192.0.2.7", ":1", "example.org:0", "example.org:x"] {
            assert!(text.parse::<HostPort>().is_err(), "{text}");
        }
    }
}
