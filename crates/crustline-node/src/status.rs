//! What the game says about itself, whichever way the node learns it.

use std::time::Duration;

use crustline_core::announcement::Endpoint;
use crustline_core::compat::Descriptor;
use tokio::sync::watch;
use tokio::time::Instant;

/// How long a status from the local API is good for. The game has to repeat it
/// before that, so that the node notices when the game stops.
pub const LIFETIME: Duration = Duration::from_secs(60);

/// The part of an announcement that changes while the game runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub name: String,
    pub players: u64,
    pub max_players: u64,
    /// Players who wait for a free place. Only the local API tells it.
    pub queue: u64,
    pub compat: Option<Descriptor>,
    /// The game has told it over the local API.
    pub is_told: bool,
    /// Where players connect now, if that can change. See [`crate::protected`].
    pub endpoints: Vec<Endpoint>,
}

/// The latest status. `None` while the game does not answer.
pub type Reports = watch::Receiver<Option<Status>>;

/// For a game that the node cannot ask.
pub fn fixed(status: Status) -> Reports {
    watch::channel(Some(status)).1
}

/// What the game has told over the local API.
#[derive(Clone, Debug)]
pub struct Told {
    /// If the game gives none, the name from elsewhere stays.
    pub name: Option<String>,
    pub players: u64,
    pub max_players: u64,
    pub queue: u64,
    pub compat: Option<Descriptor>,
    pub at: Instant,
}

/// Prefers what the game tells by itself. When it stops doing so, the other
/// source counts again. If that one is [`fixed`], the game has stopped.
///
/// If the game gives no name, `name` is the one until the other source has another.
/// Without any, there is no status yet, so that no list shows a server without a name.
pub fn prefer(
    mut told: watch::Receiver<Option<Told>>,
    mut other: Reports,
    mut name: Option<String>,
) -> Reports {
    let (sender, reports) = watch::channel(other.borrow().clone());
    tokio::spawn(async move {
        loop {
            let latest = told.borrow_and_update().clone();
            let known = other.borrow_and_update().clone();
            if let Some(known) = &known {
                name = Some(known.name.clone());
            }
            let fresh = latest.as_ref().filter(|told| told.at.elapsed() < LIFETIME);
            let status = match fresh {
                Some(told) => told
                    .name
                    .clone()
                    .or_else(|| name.clone())
                    .map(|name| Status {
                        name,
                        players: told.players,
                        max_players: told.max_players,
                        queue: told.queue,
                        compat: told.compat.clone(),
                        is_told: true,
                        endpoints: Vec::new(),
                    }),
                None if latest.is_some() && other.has_changed().is_err() => None,
                None => known,
            };
            sender.send_if_modified(|old| {
                let is_changed = *old != status;
                *old = status;
                is_changed
            });
            let end = fresh.map(|told| told.at + LIFETIME);
            tokio::select! {
                () = changed(&mut told) => {}
                () = changed(&mut other) => {}
                () = until(end) => {}
                () = sender.closed() => return,
            }
        }
    });
    reports
}

/// Waits for a new value, forever if there will be none.
pub(crate) async fn changed<T>(values: &mut watch::Receiver<T>) {
    if values.changed().await.is_err() {
        std::future::pending().await
    }
}

async fn until(end: Option<Instant>) {
    match end {
        Some(end) => tokio::time::sleep_until(end).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(name: &str, players: u64, is_told: bool) -> Option<Status> {
        Some(Status {
            name: name.into(),
            players,
            max_players: 10,
            is_told,
            ..Status::default()
        })
    }

    fn told(name: Option<&str>, players: u64) -> Option<Told> {
        Some(Told {
            name: name.map(Into::into),
            players,
            max_players: 10,
            queue: 0,
            compat: None,
            at: Instant::now(),
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_game_that_stops_telling_has_stopped() {
        let (game, told_by_game) = watch::channel(None);
        let mut reports = prefer(
            told_by_game,
            fixed(status("Owner", 0, false).unwrap()),
            None,
        );
        assert_eq!(*reports.borrow(), status("Owner", 0, false));
        game.send_replace(told(None, 3));
        reports.changed().await.unwrap();
        assert_eq!(*reports.borrow_and_update(), status("Owner", 3, true));
        reports.changed().await.unwrap();
        assert_eq!(*reports.borrow_and_update(), None);
        game.send_replace(told(Some("Game"), 4));
        reports.changed().await.unwrap();
        assert_eq!(*reports.borrow(), status("Game", 4, true));
    }

    #[tokio::test(start_paused = true)]
    async fn the_query_takes_over_when_the_game_is_silent() {
        let (game, told_by_game) = watch::channel(told(None, 3));
        let (_query, asked) = watch::channel(status("Query", 1, false));
        let mut reports = prefer(told_by_game, asked, None);
        reports.changed().await.unwrap();
        assert_eq!(*reports.borrow_and_update(), status("Query", 3, true));
        reports.changed().await.unwrap();
        assert_eq!(*reports.borrow(), status("Query", 1, false));
        drop(game);
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_waits_for_its_name_and_keeps_it() {
        let (_game, told_by_game) = watch::channel(told(None, 3));
        let (query, asked) = watch::channel(None);
        let mut reports = prefer(told_by_game, asked, None);
        tokio::task::yield_now().await;
        assert_eq!(*reports.borrow_and_update(), None);
        query.send_replace(status("Query", 1, false));
        reports.changed().await.unwrap();
        assert_eq!(*reports.borrow_and_update(), status("Query", 3, true));
        // The game does not answer for a moment, but still tells.
        query.send_replace(None);
        tokio::task::yield_now().await;
        assert_eq!(*reports.borrow(), status("Query", 3, true));
    }

    #[tokio::test(start_paused = true)]
    async fn the_name_of_the_owner_counts_before_the_first_answer() {
        let (_game, told_by_game) = watch::channel(told(None, 3));
        let (_query, asked) = watch::channel(None);
        let mut reports = prefer(told_by_game, asked, Some("Owner".into()));
        reports.changed().await.unwrap();
        assert_eq!(*reports.borrow(), status("Owner", 3, true));
    }
}
