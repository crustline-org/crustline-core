//! What the owner sees and decides about updates.
//!
//! The panel cannot install anything, because `crustline-setup` does it with
//! more rights than the node has. A new choice applies from its next look for
//! updates, without a restart of the node.

use anyhow::{Error, Result};
use crust_updater::trial::on_trial;
use crust_updater::{active_program, is_insecure};
use semver::Version;
use serde::{Deserialize, Serialize};

use super::config::{Config, Refusal, revision};
use super::report::{Check, Level};
use crate::home::Home;
use crate::settings::Settings;
use crate::updates::{Available, Kind, Mode, Report, UpdateSettings, Wait, WithPlayers};

/// The system looks about every half hour. After this time, something is wrong.
const STALE: i64 = 24 * 60 * 60_000;

#[derive(Serialize)]
pub struct Updates {
    /// Identifies the settings that the owner sees.
    revision: String,
    installed: Version,
    on_trial: Option<Version>,
    is_insecure: bool,
    /// Whether the updater can ask the game how many players there are.
    sees_players: bool,
    /// `None` until the owner has chosen.
    choice: Option<UpdateSettings>,
    #[serde(flatten)]
    report: Report,
}

/// What the page sends back.
#[derive(Deserialize)]
pub struct Choice {
    revision: String,
    choice: UpdateSettings,
}

impl Updates {
    /// `None` if the installer does not manage the versions, as in a container.
    pub fn load(home: &Home) -> Result<Option<Self>> {
        let Some((installed, _)) = active_program(home.path())? else {
            return Ok(None);
        };
        let settings = Settings::load(&home.settings())?;
        Ok(Some(Self {
            revision: revision(&settings)?,
            installed,
            on_trial: on_trial(home.path())?,
            is_insecure: is_insecure(home.path())?,
            sees_players: settings.query.is_some(),
            choice: settings.update,
            report: Report::load(&home.update_report()),
        }))
    }

    /// Says the most important thing first, and only that.
    fn check(&self, now: u64) -> (Level, String) {
        let now = i64::try_from(now).unwrap_or(i64::MAX);
        let is_stale = |checked: jiff::Timestamp| now - checked.as_millisecond() > STALE;
        let mode = self.choice.as_ref().map(|choice| choice.mode);
        if let Some(version) = &self.on_trial {
            let text = format!(
                "Version {version} is on trial. If it fails, the version before returns by itself."
            );
            return (Level::Notice, text);
        }
        if self.is_insecure {
            let text = "The installed version has a known security hole. Install a newer one with \
                        crustline-setup update.";
            return (Level::Problem, text.into());
        }
        if let Some(Available {
            version,
            kind,
            wait: Some(Wait::Owner),
        }) = &self.report.available
        {
            let (level, reason) = match kind {
                Kind::Critical => (Level::Problem, "closes a security hole and "),
                Kind::Mandatory => (Level::Notice, "is needed to stay compatible and "),
                Kind::Regular => (Level::Notice, ""),
            };
            return (level, format!("Version {version} {reason}waits for you."));
        }
        let Some(mode) = mode else {
            let text = "You have not chosen when updates are installed, so none is installed by \
                        itself.";
            return (Level::Notice, text.into());
        };
        if mode == Mode::Off {
            let text = "Nobody looks for updates, as you chose. You are not told about security \
                        holes that are closed.";
            return (Level::Notice, text.into());
        }
        if let Some(problem) = &self.report.problem {
            let text = format!("The last look for updates has failed: {problem}");
            return (Level::Notice, text);
        }
        if self.is_blind() {
            let text = "The node cannot see whether somebody plays, so no update is installed by \
                        itself. Allow updates while players are online to change this.";
            return (Level::Notice, text.into());
        }
        match (&self.report.checked, &self.report.available) {
            (None, _) => (
                Level::Notice,
                "Nobody has looked for updates yet. The system does it about every half hour."
                    .into(),
            ),
            (Some(checked), _) if is_stale(*checked) => (
                Level::Notice,
                "Nobody has looked for updates for more than a day. Try it yourself with \
                 crustline-setup update --check."
                    .into(),
            ),
            (_, Some(Available { version, .. })) => (
                Level::Good,
                format!("Version {version} is installed by itself, as you chose."),
            ),
            (_, None) => (Level::Good, "There is no newer version.".into()),
        }
    }

    /// Whether updates wait for a number of players that nobody can tell.
    fn is_blind(&self) -> bool {
        !self.sees_players
            && self.choice.as_ref().is_some_and(|choice| {
                choice.with_players != WithPlayers::Allowed
                    && matches!(choice.mode, Mode::AutoDelayed | Mode::AutoSecurity)
            })
    }
}

/// A line for the overview, unless the installer does not manage the versions.
pub fn check(updates: Result<Option<Updates>, Error>, now: u64) -> Option<Check> {
    let (level, text) = match updates {
        Ok(updates) => updates?.check(now),
        Err(error) => (
            Level::Problem,
            format!("The state of updates cannot be read: {error:#}"),
        ),
    };
    Some(Check {
        level,
        title: "Updates",
        text,
    })
}

impl Choice {
    pub fn save(self, config: &Config) -> Result<(), Refusal> {
        config.change(&self.revision, |settings| {
            let old = settings.update.take();
            settings.update = Some(UpdateSettings {
                unknown: old.map(|old| old.unknown).unwrap_or_default(),
                ..self.choice
            });
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2027-01-02T12:00:00Z";

    fn updates(choice: &str) -> Updates {
        let choice = format!("mandatory = \"window\"\ncritical = \"auto\"\n{choice}");
        Updates {
            revision: String::new(),
            installed: Version::new(1, 0, 0),
            on_trial: None,
            is_insecure: false,
            sees_players: true,
            choice: Some(toml::from_str(&choice).unwrap()),
            report: Report {
                checked: Some("2027-01-02T11:40:00Z".parse().unwrap()),
                ..Report::default()
            },
        }
    }

    fn available(kind: Kind, wait: Option<Wait>) -> Option<Available> {
        Some(Available {
            version: Version::new(1, 1, 0),
            kind,
            wait,
        })
    }

    fn level(updates: &Updates) -> Level {
        let now: jiff::Timestamp = NOW.parse().unwrap();
        updates.check(now.as_millisecond().try_into().unwrap()).0
    }

    #[test]
    fn a_node_that_updates_itself_needs_no_attention() {
        let mut updates = updates("");
        assert_eq!(level(&updates), Level::Good);
        updates.report.available = available(Kind::Critical, Some(Wait::Players));
        assert_eq!(level(&updates), Level::Good);
    }

    #[test]
    fn security_holes_are_a_problem() {
        let mut updates = updates("mode = \"manual\"");
        updates.report.available = available(Kind::Regular, Some(Wait::Owner));
        assert_eq!(level(&updates), Level::Notice);
        updates.report.available = available(Kind::Critical, Some(Wait::Owner));
        assert_eq!(level(&updates), Level::Problem);
        updates.report.available = None;
        updates.is_insecure = true;
        assert_eq!(level(&updates), Level::Problem);
    }

    #[test]
    fn the_owner_hears_why_nothing_is_installed() {
        assert_eq!(level(&updates("mode = \"off\"")), Level::Notice);

        let mut not_chosen = updates("");
        not_chosen.choice = None;
        assert_eq!(level(&not_chosen), Level::Notice);

        let mut stale = updates("");
        stale.report.checked = Some("2027-01-01T11:00:00Z".parse().unwrap());
        assert_eq!(level(&stale), Level::Notice);

        let mut blind = updates("");
        blind.sees_players = false;
        assert_eq!(level(&blind), Level::Notice);
        blind.choice = updates("with_players = \"allowed\"").choice;
        assert_eq!(level(&blind), Level::Good);
    }
}
