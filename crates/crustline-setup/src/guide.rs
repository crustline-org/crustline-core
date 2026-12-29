//! The page in the browser of the owner, which shows how the installation goes
//! and asks what only the owner can decide.
//!
//! The command has the code of the page. The page can answer only the questions
//! below, so it cannot make this program do anything else.

use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use crustline_node::remote::{self, Reply};
use serde::{Deserialize, Serialize};

use crate::node::block_on;

/// How long a question waits. Everything works without the last answer.
const PATIENCE: Duration = Duration::from_secs(60 * 60);
/// Between two tries to reach the panel.
const PAUSE: Duration = Duration::from_secs(3);

/// The page has a text for each.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Searching,
    /// Waits until the owner has started the game server.
    NoGame,
    /// Asks which game servers to connect.
    Choose,
    Installing,
    /// Asks when to restart the game servers.
    Restart,
    Restarting,
    /// The owner has to restart them.
    RestartYourself,
    Done,
    Failed,
}

/// A game server on this machine, as the page shows it.
#[derive(Clone, Serialize)]
pub struct Found {
    pub name: String,
    pub directory: String,
    pub port: u16,
    pub max_players: u64,
    /// Makes whoever has the page its owner in the panel.
    pub link: Option<String>,
}

#[derive(Serialize)]
struct Message<'a> {
    code: &'a str,
    /// Tells apart the machines on which the command runs.
    run: &'a str,
    step: Step,
    servers: &'a [Found],
    /// Every question has another number.
    question: Option<u64>,
    /// When the game servers restart, in milliseconds since 1970.
    restart_at: Option<i64>,
    error: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Restart {
    Now,
    /// In milliseconds since 1970.
    At(i64),
    Never,
}

pub struct Guide {
    panel: String,
    code: String,
    run: String,
    questions: u64,
    pub servers: Vec<Found>,
    pub restart_at: Option<i64>,
}

impl Guide {
    /// Fails if the page does not exist, before anything is changed.
    pub fn new(panel: String, code: &str) -> Result<Self> {
        // The same machine may run the command again.
        let time = jiff::Timestamp::now().as_microsecond();
        let mut guide = Self {
            panel,
            code: code.trim().to_ascii_uppercase(),
            run: format!("{time:x}-{:x}", std::process::id()),
            questions: 0,
            servers: Vec::new(),
            restart_at: None,
        };
        let Reply { is_known, .. } = guide.send(Step::Searching, None, None)?;
        ensure!(
            is_known,
            "the code {} has expired. Open the page again and copy the command from there",
            guide.code
        );
        Ok(guide)
    }

    fn send(&mut self, step: Step, question: Option<u64>, error: Option<&str>) -> Result<Reply> {
        block_on(remote::report(
            &self.panel,
            &Message {
                code: &self.code,
                run: &self.run,
                step,
                servers: &self.servers,
                question,
                restart_at: self.restart_at,
                error,
            },
        ))
    }

    /// The installation goes on if the page cannot be told.
    pub fn tell(&mut self, step: Step) {
        let _ = self.send(step, None, None);
    }

    pub fn fail(&mut self, error: &anyhow::Error) {
        let _ = self.send(Step::Failed, None, Some(&format!("{error:#}")));
    }

    /// `None` if nobody answers or the answer makes no sense.
    fn ask<T: for<'a> Deserialize<'a>>(&mut self, step: Step) -> Option<T> {
        self.questions += 1;
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            match self.send(step, Some(self.questions), None) {
                Ok(Reply {
                    answer: Some(answer),
                    ..
                }) => return serde_json::from_value(answer).ok(),
                Ok(Reply { is_known: true, .. }) => {}
                Ok(_) => return None,
                Err(_) => sleep(PAUSE),
            }
        }
        None
    }

    /// Which of the servers to connect.
    pub fn choose(&mut self) -> Option<Vec<usize>> {
        let mut chosen: Vec<usize> = self.ask(Step::Choose)?;
        chosen.retain(|number| *number < self.servers.len());
        chosen.sort_unstable();
        chosen.dedup();
        Some(chosen).filter(|chosen| !chosen.is_empty())
    }

    pub fn restart(&mut self) -> Restart {
        self.ask(Step::Restart).unwrap_or(Restart::Never)
    }
}

impl Found {
    pub fn new(name: String, directory: &Path, port: u16, max_players: u64) -> Self {
        Self {
            name,
            directory: directory.display().to_string(),
            port,
            max_players,
            link: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_can_say_only_when_to_restart() {
        let read = |text| serde_json::from_str::<Restart>(text);
        assert_eq!(read(r#""now""#).unwrap(), Restart::Now);
        assert_eq!(read(r#"{"at":5}"#).unwrap(), Restart::At(5));
        assert!(read(r#"{"run":"rm"}"#).is_err());
    }
}
