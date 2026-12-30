//! One neighbour: another Hub that this one reads again and again.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use crust_mirror::Mirror;
use crustline_core::record::{Network, SubjectId};
use crustline_net::failure::LastFailure;
use crustline_net::hub::HubConnector;
use tokio::sync::watch;
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::MissedTickBehavior;

use crate::client::HttpPeer;
use crate::http::Hub;
use crate::store::Scope;
use crate::sync::{pull, pull_approved, pull_pictures};

/// The records with which this Hub introduces itself. Empty if it does not
/// announce itself.
pub(crate) type Introduction = Arc<Vec<Vec<u8>>>;

/// What every neighbour needs.
#[derive(Clone)]
pub(crate) struct Context {
    pub hub: Arc<Hub>,
    pub mirror: Arc<Mirror>,
    pub network: Network,
    /// The games that this Hub stores.
    pub scope: Scope,
    /// Between two synchronizations.
    pub interval: Duration,
    pub introduction: watch::Receiver<Introduction>,
}

/// Ends its tasks when dropped.
pub(crate) struct Neighbour {
    pub peer: Arc<HttpPeer>,
    reader: AbortHandle,
    _tasks: JoinSet<()>,
}

impl Neighbour {
    /// `patience` is how many failures in a row end the synchronization.
    /// Without it, there is no end.
    pub fn start(
        context: &Context,
        connect: impl Fn() -> HubConnector,
        patience: Option<u32>,
    ) -> Self {
        let mut tasks = JoinSet::new();
        let (mirror, interval, updates) = (context.mirror.clone(), context.interval, connect());
        tasks.spawn(async move { mirror.follow(&updates, interval).await });
        let peer = Arc::new(HttpPeer::with_connector(connect(), &context.scope));
        let reader = tasks.spawn(read_regularly(context.clone(), peer.clone(), patience));
        Self {
            peer,
            reader,
            _tasks: tasks,
        }
    }

    /// Identifies the neighbour in the database.
    pub fn name(&self) -> String {
        self.peer.address().to_string()
    }

    pub fn id(&self) -> Option<SubjectId> {
        self.peer.id()
    }

    /// Whether there have been too many failures.
    pub fn is_lost(&self) -> bool {
        self.reader.is_finished()
    }
}

async fn read_regularly(context: Context, peer: Arc<HttpPeer>, patience: Option<u32>) {
    let mut interval = tokio::time::interval(context.interval);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut is_same_network = false;
    let mut failures = 0;
    let mut last_failure = LastFailure::default();
    let mut told = Introduction::default();
    loop {
        interval.tick().await;
        match read(&context, &peer, &mut is_same_network).await {
            Ok(()) => {
                failures = 0;
                if last_failure.end() {
                    println!("synchronizing with {} again", peer.address());
                }
            }
            Err(error) => {
                let failure = format!("{error:#}");
                if last_failure.is_news(&failure) {
                    eprintln!("cannot synchronize with {}: {failure}", peer.address());
                }
                failures += 1;
                if patience.is_some_and(|patience| failures >= patience) {
                    return;
                }
                continue;
            }
        }
        // The neighbour only learns of this Hub if somebody tells it.
        let introduction = context.introduction.borrow().clone();
        if !Arc::ptr_eq(&introduction, &told) && !introduction.is_empty() {
            match peer.publish(introduction.to_vec()).await {
                Ok(()) => told = introduction,
                Err(error) => {
                    eprintln!("cannot introduce this Hub to {}: {error:#}", peer.address());
                }
            }
        }
    }
}

async fn read(context: &Context, peer: &HttpPeer, is_same_network: &mut bool) -> Result<()> {
    if !*is_same_network {
        ensure!(
            peer.network().await? == context.network,
            "it belongs to another network"
        );
        *is_same_network = true;
    }
    let address = peer.address().to_string();
    pull(&context.hub, &address, peer).await?;
    pull_approved(&context.hub, peer).await?;
    pull_pictures(&context.hub, peer).await?;
    if let Some(id) = peer.id() {
        let remember = context
            .hub
            .with_store(move |store, now| store.remember_hub(id, &address, true, now));
        remember.await?;
    }
    Ok(())
}
