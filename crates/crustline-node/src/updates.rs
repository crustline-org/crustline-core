//! When an update may be installed, and what the owner sees of it.
//!
//! The updates themselves are installed by `crustline-setup`, which runs with
//! more rights than the node. It follows the owner's [`UpdateSettings`] and
//! leaves a [`Report`] that the node can read.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use crust_updater::{Release, ReleaseKind};
use jiff::civil::Time;
use jiff::{Timestamp, ToSpan, ZonedDateTime};
use semver::Version;
use serde::{Deserialize, Serialize};

/// The `[update]` table of the settings. Without it, the owner has not agreed to
/// anything, and nothing is installed without them.
///
/// ```toml
/// [update]
/// mode = "auto-delayed"
/// delay_days = 3
/// window = "02:00-05:00"
/// with_players = "never"
/// mandatory = "window"
/// critical = "auto"
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateSettings {
    #[serde(default)]
    pub mode: Mode,
    /// How long a regular release has to be known before it is installed.
    #[serde(default = "default_delay")]
    pub delay_days: u32,
    /// The hours for updates, in local time.
    #[serde(default, with = "as_text")]
    pub window: Window,
    #[serde(default, with = "as_text")]
    pub with_players: WithPlayers,
    /// There is no default for these two, because such releases do not wait.
    pub mandatory: Urgent,
    pub critical: Urgent,
    /// What this version does not know, see [`crate::settings::Settings`].
    #[serde(flatten)]
    pub unknown: toml::Table,
}

fn default_delay() -> u32 {
    3
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Nothing is installed without the owner.
    Manual,
    /// Regular releases are installed after a delay, urgent ones as chosen.
    #[default]
    AutoDelayed,
    /// Only urgent releases are installed.
    AutoSecurity,
    /// Nobody is asked for updates.
    Off,
}

/// What to do with a mandatory or critical release.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Urgent {
    /// Install it as soon as it is found.
    Auto,
    /// Install it in the window.
    Window,
    /// Only tell the owner.
    Notify,
}

/// A part of the day, such as `02:00-05:00`. It can go past midnight. The same
/// time twice means the whole day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    start: Time,
    end: Time,
}

impl Window {
    fn contains(&self, time: Time) -> bool {
        if self.start < self.end {
            (self.start..self.end).contains(&time)
        } else {
            time >= self.start || time < self.end
        }
    }
}

impl Default for Window {
    fn default() -> Self {
        Self {
            start: Time::constant(2, 0, 0, 0),
            end: Time::constant(5, 0, 0, 0),
        }
    }
}

impl FromStr for Window {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let time = |text| Time::strptime("%H:%M", text).ok();
        let window = text.split_once('-').and_then(|(start, end)| {
            Some(Self {
                start: time(start)?,
                end: time(end)?,
            })
        });
        window.context("expected two times, such as 02:00-05:00")
    }
}

impl fmt::Display for Window {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (start, end) = (self.start, self.end);
        write!(f, "{}-{}", start.strftime("%H:%M"), end.strftime("%H:%M"))
    }
}

/// Whether to update while players are on the server. The node cannot sign
/// anybody in for some seconds. The game itself goes on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WithPlayers {
    #[default]
    Never,
    /// While there are fewer than this.
    Below(u64),
    Allowed,
}

impl WithPlayers {
    /// An unknown number counts as too many.
    fn allows(self, players: impl FnOnce() -> Option<u64>) -> bool {
        match self {
            Self::Never => players() == Some(0),
            Self::Below(limit) => players().is_some_and(|players| players < limit),
            Self::Allowed => true,
        }
    }
}

impl FromStr for WithPlayers {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        match text {
            "never" => Ok(Self::Never),
            "allowed" => Ok(Self::Allowed),
            _ => {
                let limit = text.strip_prefix("below:").and_then(|n| n.parse().ok());
                let limit = limit.context("expected never, below:NUMBER or allowed")?;
                ensure!(limit > 0, "no server has fewer than 0 players");
                Ok(Self::Below(limit))
            }
        }
    }
}

impl fmt::Display for WithPlayers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Never => f.write_str("never"),
            Self::Below(limit) => write!(f, "below:{limit}"),
            Self::Allowed => f.write_str("allowed"),
        }
    }
}

mod as_text {
    use std::fmt::Display;
    use std::str::FromStr;

    use serde::{Deserialize, Deserializer, Serializer, de};

    pub fn serialize<T: Display, S: Serializer>(
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub fn deserialize<'de, T, D>(deserializer: D) -> Result<T, D::Error>
    where
        T: FromStr<Err: Display>,
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        text.parse()
            .map_err(|error| de::Error::custom(format!("{text:?}: {error}")))
    }
}

/// Why a release is not installed yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "for", rename_all = "kebab-case")]
pub enum Wait {
    /// The owner wants to install it.
    Owner,
    /// It is not known for long enough.
    Delay { until: Timestamp },
    Window {
        #[serde(with = "as_text")]
        hours: Window,
    },
    /// Players are on the server, or their number is not known.
    Players,
    /// The owner has stopped the node.
    Stopped,
}

impl fmt::Display for Wait {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Owner => f.write_str("install it with `crustline-setup update`"),
            Self::Delay { until } => write!(f, "it is installed after {until:.0}"),
            Self::Window { hours } => write!(f, "it is installed during {hours}"),
            Self::Stopped => f.write_str("it is installed when the node runs again"),
            Self::Players => f.write_str(
                "it is installed when no more players are there than you allow. If the node\n\
                 cannot see their number, install it with `crustline-setup update`",
            ),
        }
    }
}

impl UpdateSettings {
    /// Whether a release may be installed now, without asking the owner.
    pub fn decide(
        &self,
        kind: &ReleaseKind,
        first_seen: Timestamp,
        now: &ZonedDateTime,
        players: impl FnOnce() -> Option<u64>,
    ) -> Result<(), Wait> {
        let urgent = match kind {
            ReleaseKind::Regular => None,
            ReleaseKind::Mandatory { .. } => Some(self.mandatory),
            ReleaseKind::Critical => Some(self.critical),
        };
        let waits_for_window = match (self.mode, urgent) {
            (Mode::Manual | Mode::Off, _)
            | (_, Some(Urgent::Notify))
            | (Mode::AutoSecurity, None) => return Err(Wait::Owner),
            (Mode::AutoDelayed | Mode::AutoSecurity, Some(urgent)) => urgent == Urgent::Window,
            (Mode::AutoDelayed, None) => {
                let delay = (i64::from(self.delay_days) * 24).hours();
                // A delay beyond the end of the calendar never ends.
                let until = first_seen.checked_add(delay).unwrap_or(Timestamp::MAX);
                if now.timestamp() < until {
                    return Err(Wait::Delay { until });
                }
                true
            }
        };
        if waits_for_window && !self.window.contains(now.time()) {
            return Err(Wait::Window { hours: self.window });
        }
        if !self.with_players.allows(players) {
            return Err(Wait::Players);
        }
        Ok(())
    }
}

/// What the owner should know about updates. `crustline-setup` writes it after
/// each look, and only it can.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    /// When the sources were last asked with success.
    pub checked: Option<Timestamp>,
    /// Why the last look has failed.
    pub problem: Option<String>,
    /// A newer version than the installed one.
    pub available: Option<Available>,
    /// The last change of the version.
    pub last: Option<Change>,
    /// Whether the own Hub did not work before the last change either, so that it
    /// says nothing about the new version.
    pub hub_was_down: bool,
    /// When each version was first offered.
    pub first_seen: BTreeMap<Version, Timestamp>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Available {
    pub version: Version,
    pub kind: Kind,
    pub wait: Option<Wait>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Regular,
    Mandatory,
    Critical,
}

impl From<&ReleaseKind> for Kind {
    fn from(kind: &ReleaseKind) -> Self {
        match kind {
            ReleaseKind::Regular => Self::Regular,
            ReleaseKind::Mandatory { .. } => Self::Mandatory,
            ReleaseKind::Critical => Self::Critical,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub at: Timestamp,
    pub from: Version,
    pub to: Version,
    /// Why the node went back to `from`. `None` if `to` works.
    pub failure: Option<String>,
}

impl Report {
    /// An unreadable report counts as none: it only informs.
    pub fn load(path: &Path) -> Self {
        let content = std::fs::read(path).ok();
        content
            .and_then(|content| serde_json::from_slice(&content).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crust_updater::files::write_atomically(path, &serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }

    /// Chooses the newest of the candidates that may be installed now. If there
    /// is none, says what the newest one waits for.
    pub fn choose(
        &mut self,
        candidates: &[&Release],
        settings: Option<&UpdateSettings>,
        now: &ZonedDateTime,
        players: impl Fn() -> Option<u64>,
    ) -> Option<Version> {
        let is_offered = |version: &Version| candidates.iter().any(|r| r.version == *version);
        self.first_seen.retain(|version, _| is_offered(version));
        self.available = None;
        for release in candidates {
            let version = &release.version;
            let seen = self.first_seen.entry(version.clone());
            let seen = *seen.or_insert(now.timestamp());
            let decision = match settings {
                Some(settings) => settings.decide(&release.kind, seen, now, &players),
                None => Err(Wait::Owner),
            };
            let is_chosen = decision.is_ok();
            if is_chosen || self.available.is_none() {
                self.available = Some(Available {
                    version: version.clone(),
                    kind: Kind::from(&release.kind),
                    wait: decision.err(),
                });
            }
            if is_chosen {
                return Some(version.clone());
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use crust_updater::tuf::Target;

    use super::*;

    const CHOICE: &str = "mandatory = \"window\"\ncritical = \"auto\"\n";

    fn settings(text: &str) -> UpdateSettings {
        toml::from_str(&format!("{CHOICE}{text}")).unwrap()
    }

    fn at(text: &str) -> ZonedDateTime {
        text.parse::<Timestamp>()
            .unwrap()
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
    }

    fn mandatory() -> ReleaseKind {
        ReleaseKind::Mandatory {
            min_supported_version: Version::new(1, 0, 0),
            enforce_after: Timestamp::UNIX_EPOCH,
        }
    }

    /// Decides on a release that was first seen on 1 January at noon.
    fn decide(text: &str, kind: &ReleaseKind, now: &str, players: Option<u64>) -> Result<(), Wait> {
        let seen = "2027-01-01T12:00:00Z".parse().unwrap();
        settings(text).decide(kind, seen, &at(now), || players)
    }

    const NOON: &str = "2027-01-02T12:00:00Z";
    const NIGHT: &str = "2027-01-02T03:00:00Z";
    const LATER_NIGHT: &str = "2027-01-05T03:00:00Z";
    const LATER_NOON: &str = "2027-01-05T12:00:00Z";

    #[test]
    fn urgent_releases_need_a_choice_of_the_owner() {
        for line in CHOICE.lines() {
            assert!(toml::from_str::<UpdateSettings>(line).is_err(), "{line}");
        }
        let settings = settings("");
        assert_eq!(settings.mode, Mode::AutoDelayed);
        assert_eq!(settings.delay_days, 3);
        assert_eq!(settings.window.to_string(), "02:00-05:00");
        assert_eq!(settings.with_players, WithPlayers::Never);
        let text = toml::to_string(&settings).unwrap();
        assert_eq!(toml::from_str::<UpdateSettings>(&text).unwrap(), settings);
    }

    #[test]
    fn a_regular_release_waits_for_its_delay_and_the_window() {
        let regular = |now| decide("", &ReleaseKind::Regular, now, Some(0));
        let until = "2027-01-04T12:00:00Z".parse().unwrap();
        assert_eq!(regular(NIGHT), Err(Wait::Delay { until }));
        let hours = Window::default();
        assert_eq!(regular(LATER_NOON), Err(Wait::Window { hours }));
        assert_eq!(regular(LATER_NIGHT), Ok(()));
    }

    #[test]
    fn urgent_releases_follow_their_own_choice() {
        let critical = |text, now| decide(text, &ReleaseKind::Critical, now, Some(0));
        assert_eq!(critical("", NOON), Ok(()));
        assert_eq!(critical("mode = \"auto-security\"", NOON), Ok(()));
        let hours = Window::default();
        let mandatory = |now| decide("", &mandatory(), now, Some(0));
        assert_eq!(mandatory(NOON), Err(Wait::Window { hours }));
        assert_eq!(mandatory(NIGHT), Ok(()));
    }

    #[test]
    fn the_owner_can_keep_every_decision() {
        for mode in ["manual", "off"] {
            let text = format!("mode = \"{mode}\"");
            for kind in [ReleaseKind::Regular, ReleaseKind::Critical, mandatory()] {
                let decision = decide(&text, &kind, LATER_NIGHT, Some(0));
                assert_eq!(decision, Err(Wait::Owner), "{mode} {kind:?}");
            }
        }
        let text = "mode = \"auto-security\"";
        let decision = decide(text, &ReleaseKind::Regular, LATER_NIGHT, Some(0));
        assert_eq!(decision, Err(Wait::Owner));
        let notify: UpdateSettings =
            toml::from_str("mandatory = \"notify\"\ncritical = \"notify\"").unwrap();
        let seen = Timestamp::UNIX_EPOCH;
        let decision = notify.decide(&ReleaseKind::Critical, seen, &at(NIGHT), || Some(0));
        assert_eq!(decision, Err(Wait::Owner));
    }

    #[test]
    fn players_put_off_even_an_urgent_release() {
        let critical = |text: &str, players| {
            let text = format!("with_players = \"{text}\"");
            decide(&text, &ReleaseKind::Critical, NOON, players).is_ok()
        };
        assert!(critical("never", Some(0)));
        assert!(!critical("never", Some(1)));
        assert!(!critical("never", None));
        assert!(critical("below:5", Some(4)));
        assert!(!critical("below:5", Some(5)));
        assert!(!critical("below:5", None));
        assert!(critical("allowed", None));
    }

    #[test]
    fn a_window_can_go_past_midnight() {
        let contains = |window: &str, time: &str| {
            let time = Time::strptime("%H:%M", time).unwrap();
            window.parse::<Window>().unwrap().contains(time)
        };
        assert!(contains("23:00-04:00", "23:30"));
        assert!(contains("23:00-04:00", "03:59"));
        assert!(!contains("23:00-04:00", "04:00"));
        assert!(contains("00:00-00:00", "12:00"));
        for text in ["", "02:00", "2-5", "02:00-25:00"] {
            assert!(text.parse::<Window>().is_err(), "{text}");
        }
        for text in ["", "always", "below:", "below:0", "below:-1"] {
            assert!(text.parse::<WithPlayers>().is_err(), "{text}");
        }
    }

    fn release(version: &str, kind: ReleaseKind) -> Release {
        Release {
            version: version.parse().unwrap(),
            channel: "stable".into(),
            kind,
            target: Target {
                path: String::new(),
                stored_path: String::new(),
                length: 0,
                sha256: [0; 32],
            },
        }
    }

    #[test]
    fn the_newest_release_that_may_be_installed_is_chosen() {
        let settings = settings("");
        let releases = [
            release("1.2.0", ReleaseKind::Regular),
            release("1.1.1", ReleaseKind::Critical),
            release("1.1.0", ReleaseKind::Regular),
        ];
        let [newest, critical, oldest] = &releases;
        let mut report = Report::default();
        let mut choose = |releases: &[&Release], now| {
            report.choose(releases, Some(&settings), &at(now), || Some(0))
        };
        assert_eq!(choose(&[oldest], NIGHT), None);
        // A newer release does not make the older one wait again.
        assert_eq!(
            choose(&[newest, oldest], LATER_NIGHT),
            Some(oldest.version.clone())
        );
        let chosen = choose(&[newest, critical, oldest], LATER_NOON);
        assert_eq!(chosen, Some(critical.version.clone()));
        assert_eq!(
            choose(&[newest], "2027-01-08T04:00:00Z"),
            Some(newest.version.clone())
        );

        assert_eq!(
            report.choose(&[critical], None, &at(NIGHT), || Some(0)),
            None
        );
        assert_eq!(report.available.as_ref().unwrap().wait, Some(Wait::Owner));
        assert_eq!(report.first_seen.len(), 1);

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("updates.json");
        assert_eq!(Report::load(&path), Report::default());
        report.save(&path).unwrap();
        assert_eq!(Report::load(&path), report);
    }
}
