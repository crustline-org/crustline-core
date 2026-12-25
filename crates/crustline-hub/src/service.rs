//! The Hub as one task: synchronization, updates and requests of clients.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use crust_mirror::Mirror;
use crust_updater::RepoId;
use crustline_core::record::Network;
use crustline_net::hub::{HubAddress, HubConnector};
use crustline_net::identity::LocalIdentity;
use crustline_net::server::{Limits, serve};
use crustline_net::tls::Certificate;
use crustline_net::{hello, system_clock};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use crate::client::HttpPeer;
use crate::http::{Hub, router};
use crate::store::{Scope, Store};
use crate::sync::pull;

const PURGE_INTERVAL: Duration = Duration::from_secs(60);

pub struct Options {
    /// File with the working key of the Hub. It also decides the network.
    pub identity: PathBuf,
    /// Database file. Must be on a local disk.
    pub database: PathBuf,
    pub listen: SocketAddr,
    /// Serve without encryption, for another server on this machine that
    /// handles TLS. Needs a loopback address in `listen`.
    pub plain_http: bool,
    /// Hubs to synchronize with.
    pub peers: Vec<HubAddress>,
    /// Store only servers of these games. Empty for all games.
    pub games: Vec<String>,
    /// Between two synchronizations with the same Hub.
    pub sync_interval: Duration,
    /// Repositories whose updates the Hub carries: files with the first root,
    /// and the RepoIDs.
    pub mirrors: Vec<(PathBuf, RepoId)>,
    /// Directory for these updates.
    pub mirror_data: PathBuf,
}

/// Starts a Hub that serves until `stop` completes. The identity must exist.
/// Connections are accepted as soon as this returns.
pub async fn start(
    options: Options,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<JoinHandle<Result<()>>> {
    let identity = LocalIdentity::open(&options.identity)?;
    ensure!(
        !options.plain_http || options.listen.ip().is_loopback(),
        "serving without encryption is allowed only on a loopback address"
    );
    let network = identity.network();
    let mut store = Store::open(&options.database, network)?;
    store.set_scope(Scope::new(options.games))?;
    let hub = Arc::new(Hub::new(store, system_clock));
    let mut mirror = Mirror::new(&options.mirror_data);
    for (root, id) in &options.mirrors {
        let root =
            std::fs::read(root).with_context(|| format!("cannot read {}", root.display()))?;
        mirror.declare(&root, id).await?;
    }
    let mirror = Arc::new(mirror);
    let listener = TcpListener::bind(options.listen)
        .await
        .with_context(|| format!("cannot listen on {}", options.listen))?;
    let address = listener.local_addr()?;

    tokio::spawn(purge_regularly(hub.clone()));
    let interval = options.sync_interval;
    for address in options.peers {
        let name = address.to_string();
        let (follower, hub_address) = (mirror.clone(), HubConnector::new(address.clone(), network));
        tokio::spawn(async move { follower.follow(&hub_address, interval).await });
        let peer = HttpPeer::new(address, network);
        tokio::spawn(pull_regularly(hub.clone(), name, peer, network, interval));
    }
    let app = router(hub.clone()).merge(crust_mirror::router(mirror));
    if options.plain_http {
        println!("listening on http://{address}");
        return Ok(tokio::spawn(async move {
            let server = axum::serve(listener, app);
            server.with_graceful_shutdown(stop).await?;
            hub.close().await
        }));
    }
    println!(
        "listening on https://{address}#{}",
        hex::encode(identity.id().0)
    );
    let certificate = Certificate::generate()?;
    let app = app.merge(hello::router(&identity, certificate.channel()));
    Ok(tokio::spawn(async move {
        serve(listener, certificate, app, Limits::default(), stop).await;
        hub.close().await
    }))
}

async fn purge_regularly(hub: Arc<Hub>) {
    let mut interval = tokio::time::interval(PURGE_INTERVAL);
    loop {
        interval.tick().await;
        if let Err(error) = hub.with_store(|store, now| store.purge(now)).await {
            eprintln!("cannot delete old records: {error:#}");
        }
    }
}

async fn pull_regularly(
    hub: Arc<Hub>,
    address: String,
    peer: HttpPeer,
    network: Network,
    interval: Duration,
) {
    let mut interval = tokio::time::interval(interval);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut is_same_network = false;
    loop {
        interval.tick().await;
        let result = async {
            if !is_same_network {
                ensure!(
                    peer.network().await? == network,
                    "it belongs to another network"
                );
                is_same_network = true;
            }
            pull(&hub, &address, &peer).await
        };
        if let Err(error) = result.await {
            eprintln!("cannot synchronize with {address}: {error:#}");
        }
    }
}
