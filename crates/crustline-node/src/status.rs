//! What the game says about itself, whichever way the node learns it.

use tokio::sync::watch;

/// The part of an announcement that changes while the game runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub name: String,
    pub players: u64,
    pub max_players: u64,
}

/// The latest status. `None` while the game does not answer.
pub type Reports = watch::Receiver<Option<Status>>;

/// For a game that the node cannot ask.
pub fn fixed(status: Status) -> Reports {
    watch::channel(Some(status)).1
}
