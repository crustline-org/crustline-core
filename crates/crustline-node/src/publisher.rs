//! Announces the server to several Hubs, independently of each other.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use crustline_client::hub::HubClient;
use crustline_core::announcement::Announcement;
use crustline_core::record::Record;
use crustline_net::identity::LocalIdentity;
use crustline_net::system_clock;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::hub_state::HubBoard;
use crate::status::{Reports, Status};

/// How the node announces a server.
pub struct Schedule {
    /// Between two announcements. Much shorter than their lifetime.
    pub renewal: Duration,
    /// The least time between two announcements. Every change reaches all Hubs,
    /// so a busy server must not announce each player who comes or goes.
    pub spacing: Duration,
    /// Before the next attempt with a Hub that could not be reached.
    pub retry: Duration,
    /// For the withdrawal when the node stops.
    pub farewell: Duration,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            renewal: Duration::from_secs(5 * 60),
            spacing: Duration::from_secs(60),
            retry: Duration::from_secs(15),
            farewell: Duration::from_secs(5),
        }
    }
}

type Batch = Arc<Vec<Record>>;

/// Announces the server until `stop` completes, then withdraws it from the
/// catalogs. The name and the players come from `reports`. While there is no
/// report, the server is not in the catalogs.
/// `board` shows how each Hub, in the same order, has answered.
pub async fn run(
    identity: &mut LocalIdentity,
    announcement: &Announcement,
    mut reports: Reports,
    hubs: Vec<HubClient>,
    board: &Arc<HubBoard>,
    schedule: Schedule,
    stop: impl Future<Output = ()>,
) -> Result<()> {
    // The node may have stopped without a farewell and got another game.
    let old_game = identity.last_game().map(String::from);
    let mut old_game = old_game.filter(|game| *game != announcement.game);
    let (sender, receiver) = watch::channel(Batch::default());
    let mut tasks = JoinSet::new();
    for (index, hub) in hubs.into_iter().enumerate() {
        let board = board.clone();
        tasks.spawn(serve_hub(
            hub,
            receiver.clone(),
            schedule.retry,
            (board, index),
        ));
    }
    drop(receiver);
    // What the Hubs were told last, and when.
    let mut told: Option<Status> = None;
    let mut told_at: Option<Instant> = None;
    tokio::pin!(stop);
    loop {
        let status = reports.borrow_and_update().clone();
        let pause = if status == told {
            schedule.renewal
        } else {
            schedule.spacing
        };
        let is_needed = status.is_some() || told.is_some();
        let due = told_at.map_or_else(Instant::now, |time| time + pause);
        tokio::select! {
            () = &mut stop => break,
            () = changed(&mut reports) => continue,
            () = tokio::time::sleep_until(due), if is_needed => {}
        }
        let is_first = told_at.is_none();
        match sign(identity, announcement, status.as_ref(), &mut old_game) {
            Ok(records) => {
                drop(sender.send(batch(identity, records)));
                told = status;
            }
            // Such as a clock that is wrong, which the owner should see at once.
            Err(error) if is_first => return Err(error),
            Err(error) => eprintln!("cannot renew the announcement: {error:#}"),
        }
        told_at = Some(Instant::now());
    }
    if told_at.is_some() {
        let farewell = identity.withdraw(&announcement.game, system_clock())?;
        sender.send(batch(identity, vec![farewell]))?;
    }
    // Each task ends after it has delivered the last batch.
    drop(sender);
    let farewell = async { while tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(schedule.farewell, farewell)
        .await
        .is_err()
    {
        eprintln!("a Hub was not told that the server stops; it will notice within 15 minutes");
    }
    Ok(())
}

/// Waits for a new report, forever if there will be none.
async fn changed(reports: &mut Reports) {
    if reports.changed().await.is_err() {
        std::future::pending().await
    }
}

/// Signs what the Hubs should know now.
fn sign(
    identity: &mut LocalIdentity,
    announcement: &Announcement,
    status: Option<&Status>,
    old_game: &mut Option<String>,
) -> Result<Vec<Record>> {
    let mut records = Vec::new();
    if let Some(game) = old_game.as_ref() {
        records.push(identity.withdraw(game, system_clock())?);
    }
    records.push(match status {
        Some(status) => {
            let announcement = Announcement {
                name: status.name.clone(),
                players: status.players,
                max_players: status.max_players,
                ..announcement.clone()
            };
            identity.announce(&announcement, system_clock())?
        }
        None => identity.withdraw(&announcement.game, system_clock())?,
    });
    *old_game = None;
    Ok(records)
}

/// Adds what a Hub needs to verify the records.
fn batch(identity: &LocalIdentity, records: Vec<Record>) -> Batch {
    let proof = identity.records().into_iter().cloned();
    Arc::new(proof.chain(records).collect())
}

/// Delivers each new batch, and repeats one that failed until there is a
/// newer one.
async fn serve_hub(
    hub: HubClient,
    mut batches: watch::Receiver<Batch>,
    retry: Duration,
    (board, index): (Arc<HubBoard>, usize),
) {
    let mut was_delivered = false;
    loop {
        let batch = batches.borrow_and_update().clone();
        if batch.is_empty() {
            // The game has not answered yet.
            if batches.changed().await.is_err() {
                return;
            }
            continue;
        }
        let result = deliver(&hub, &batch).await;
        let is_delivered = result.is_ok();
        match &result {
            Ok(()) => board.accepted(index, listed_until(&batch), system_clock()),
            Err(error) => board.failed(index, format!("{error:#}"), system_clock()),
        }
        match result {
            Ok(()) if !was_delivered => println!("{}: announced", hub.address()),
            Ok(()) => {}
            Err(error) => eprintln!("{}: {error:#}", hub.address()),
        }
        was_delivered = is_delivered;
        if is_delivered {
            if batches.changed().await.is_err() {
                return;
            }
        } else {
            tokio::select! {
                () = tokio::time::sleep(retry) => {}
                result = batches.changed() => if result.is_err() {
                    // The last batch gets as many attempts as time permits.
                    tokio::time::sleep(retry.min(Duration::from_secs(1))).await;
                },
            }
        }
    }
}

/// When the announcement in a batch ends. A withdrawal is always the last
/// record.
fn listed_until(batch: &[Record]) -> Option<u64> {
    let last = batch.last().filter(|record| !record.is_deletion())?;
    Some(last.expires())
}

async fn deliver(hub: &HubClient, batch: &[Record]) -> Result<()> {
    let results = hub.publish(&batch.iter().collect::<Vec<_>>()).await?;
    let refused = results
        .iter()
        .find(|code| !matches!(code.as_str(), "accepted" | "duplicate"));
    ensure!(
        refused.is_none(),
        "the Hub refused a record: {}",
        refused.map_or("", String::as_str).escape_debug()
    );
    Ok(())
}
