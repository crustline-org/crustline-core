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

/// How the node announces a server.
pub struct Schedule {
    /// Between two announcements. Much shorter than their lifetime.
    pub renewal: Duration,
    /// Before the next attempt with a Hub that could not be reached.
    pub retry: Duration,
    /// For the withdrawal when the node stops.
    pub farewell: Duration,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            renewal: Duration::from_secs(5 * 60),
            retry: Duration::from_secs(15),
            farewell: Duration::from_secs(5),
        }
    }
}

type Batch = Arc<Vec<Record>>;

/// Announces the server until `stop` completes, then withdraws it from the
/// catalogs.
pub async fn run(
    identity: &mut LocalIdentity,
    announcement: &Announcement,
    hubs: Vec<HubClient>,
    schedule: Schedule,
    stop: impl Future<Output = ()>,
) -> Result<()> {
    let first = sign(identity, Some(announcement))?;
    let (sender, receiver) = watch::channel(first);
    let mut tasks = JoinSet::new();
    for hub in hubs {
        tasks.spawn(serve_hub(hub, receiver.clone(), schedule.retry));
    }
    drop(receiver);
    let mut renewal = tokio::time::interval(schedule.renewal);
    renewal.tick().await; // The first tick is immediate.
    tokio::pin!(stop);
    loop {
        tokio::select! {
            () = &mut stop => break,
            _ = renewal.tick() => match sign(identity, Some(announcement)) {
                Ok(batch) => drop(sender.send(batch)),
                Err(error) => eprintln!("cannot renew the announcement: {error:#}"),
            },
        }
    }
    sender.send(sign(identity, None)?)?;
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

fn sign(identity: &mut LocalIdentity, announcement: Option<&Announcement>) -> Result<Batch> {
    let record = identity.announce(announcement, system_clock())?;
    let mut batch: Vec<_> = identity.records().map(Record::clone).into();
    batch.push(record);
    Ok(Arc::new(batch))
}

/// Delivers each new batch, and repeats one that failed until there is a
/// newer one.
async fn serve_hub(hub: HubClient, mut batches: watch::Receiver<Batch>, retry: Duration) {
    let mut was_delivered = false;
    loop {
        let batch = batches.borrow_and_update().clone();
        let result = deliver(&hub, &batch).await;
        let is_delivered = result.is_ok();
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
