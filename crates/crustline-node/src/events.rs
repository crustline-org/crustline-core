//! What the game has to hear of while it runs.
//!
//! The game asks for what is new since its last question. Nothing is written
//! to the disk: after a restart of the node, the game learns that it may have
//! missed something.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

use anyhow::Result;
use crustline_net::random;
use serde::Serialize;
use tokio::sync::watch;

use crate::accounts::Ban;

/// Most events that are kept for games that are slow to ask.
const MAX_KEPT: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The player has to leave the game.
    Ban(BanNotice),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BanNotice {
    pub player: String,
    pub reason: String,
    /// Unix milliseconds, or nothing if the ban does not end by itself.
    pub expires: Option<u64>,
}

impl From<&Ban> for BanNotice {
    fn from(ban: &Ban) -> Self {
        Self {
            player: hex::encode(ban.player),
            reason: ban.reason.clone(),
            expires: ban.expires,
        }
    }
}

/// What a game gets for a question.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct News {
    /// For the next question.
    pub cursor: String,
    /// Some events are gone, so the game has to look at the state itself.
    pub reset: bool,
    pub events: Vec<Event>,
}

pub struct Events {
    /// Different after each start, so that an old cursor is recognized.
    run: String,
    kept: Mutex<VecDeque<Event>>,
    /// How many events there have been.
    count: watch::Sender<u64>,
}

impl Events {
    pub fn new() -> Result<Self> {
        Ok(Self {
            run: hex::encode(random::<8>()?),
            kept: Mutex::default(),
            count: watch::Sender::new(0),
        })
    }

    pub fn add(&self, event: Event) {
        let mut kept = self.lock();
        if kept.len() >= MAX_KEPT {
            kept.pop_front();
        }
        kept.push_back(event);
        self.count.send_modify(|count| *count += 1);
    }

    /// What has happened since `cursor`. Without a cursor, only the current
    /// one is returned.
    pub fn since(&self, cursor: Option<&str>) -> News {
        let kept = self.lock();
        let count = *self.count.borrow();
        let news = |reset, events| News {
            cursor: format!("{}-{count}", self.run),
            reset,
            events,
        };
        let Some(cursor) = cursor else {
            return news(false, Vec::new());
        };
        let seen = cursor
            .strip_prefix(&self.run)
            .and_then(|rest| rest.strip_prefix('-')?.parse::<u64>().ok());
        let missing = seen.and_then(|seen| count.checked_sub(seen));
        match missing.and_then(|missing| kept.len().checked_sub(missing.try_into().ok()?)) {
            Some(start) => news(false, kept.range(start..).cloned().collect()),
            None => news(true, Vec::new()),
        }
    }

    /// Like [`Self::since`], but waits until there is something to say.
    pub async fn wait_since(&self, cursor: &str) -> News {
        let mut count = self.count.subscribe();
        loop {
            count.mark_unchanged();
            let news = self.since(Some(cursor));
            if news.reset || !news.events.is_empty() {
                return news;
            }
            if count.changed().await.is_err() {
                return news;
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<Event>> {
        self.kept.lock().unwrap_or_else(|error| error.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ban(reason: usize) -> Event {
        Event::Ban(BanNotice {
            player: String::new(),
            reason: reason.to_string(),
            expires: None,
        })
    }

    #[test]
    fn each_event_is_told_once() {
        let events = Events::new().unwrap();
        events.add(ban(0));
        let start = events.since(None);
        assert_eq!(start.events, []);
        events.add(ban(1));
        events.add(ban(2));
        let news = events.since(Some(&start.cursor));
        assert_eq!((news.reset, news.events), (false, vec![ban(1), ban(2)]));
        assert_eq!(events.since(Some(&news.cursor)).events, []);
    }

    #[test]
    fn a_game_learns_that_it_missed_something() {
        let events = Events::new().unwrap();
        let start = events.since(None).cursor;
        for number in 0..MAX_KEPT {
            events.add(ban(number));
        }
        assert_eq!(events.since(Some(&start)).events.len(), MAX_KEPT);
        events.add(ban(MAX_KEPT));
        assert!(events.since(Some(&start)).reset);

        let other_run = Events::new().unwrap();
        for cursor in [start.as_str(), "", "-", "nonsense"] {
            assert!(other_run.since(Some(cursor)).reset, "{cursor}");
        }
        let future = format!("{}-1", other_run.run);
        assert!(other_run.since(Some(&future)).reset);
    }

    #[tokio::test]
    async fn a_question_waits_for_an_event() {
        let events = Events::new().unwrap();
        let start = events.since(None).cursor;
        let (news, ()) = tokio::join!(events.wait_since(&start), async { events.add(ban(1)) });
        assert_eq!(news.events, [ban(1)]);
    }
}
