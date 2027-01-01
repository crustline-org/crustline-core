//! The Hub as one task: synchronization, updates and requests of clients.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use crust_mirror::Mirror;
use crust_updater::RepoId;
use crustline_approved::Key;
use crustline_net::hub::{HubAddress, HubConnector};
use crustline_net::identity::LocalIdentity;
use crustline_net::outgoing::AddressRange;
use crustline_net::server::{Limits, serve};
use crustline_net::tls::Certificate;
use crustline_net::{hello, system_clock};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

use crate::announcer::Announcer;
use crate::discovery::Discovery;
use crate::http::{Hub, router};
use crate::neighbour::{Context as NeighbourContext, Introduction, Neighbour};
use crate::outside::{self, Outside, Source};
use crate::reach::{self, Checker};
use crate::store::{Scope, Store};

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
    /// Find other Hubs until there are this many neighbours, with those in
    /// `peers`. With 0, only those are used.
    pub neighbours: usize,
    /// Where others reach this Hub. It is announced to everybody. Without it,
    /// other Hubs do not find this one.
    pub public_address: Option<HubAddress>,
    /// Networks that are not public, in which found Hubs may be, and servers
    /// that ask whether they can be reached.
    pub allowed_networks: Vec<AddressRange>,
    /// Store only servers of these games. Empty for all games.
    pub games: Vec<String>,
    /// Who may sign the list of approved servers that the Hub carries. Empty for no list.
    pub approved_keys: Vec<Key>,
    /// Lists of servers without a node that the Hub reads and offers.
    pub outside: Vec<Source>,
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
    ensure!(
        !options.plain_http || options.public_address.is_none(),
        "without encryption the Hub cannot prove its identity, so it cannot be announced"
    );
    let network = identity.network();
    let scope = Scope::new(options.games.iter().cloned());
    let mut store = Store::open(&options.database, network)?;
    store.set_scope(scope.clone())?;
    store.set_approved_keys(options.approved_keys)?;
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
    let checker = Checker::new(
        hub.clone(),
        network,
        options.allowed_networks.clone(),
        options.public_address.clone(),
    );
    let mut app = router(hub.clone())
        .merge(reach::router(checker))
        .merge(crust_mirror::router(mirror.clone()));
    // Without such lists, it is like a Hub that does not know them at all.
    let outside = (!options.outside.is_empty())
        .then(|| Outside::new(options.outside))
        .transpose()?
        .map(Arc::new);
    if let Some(outside) = &outside {
        app = app.merge(outside::router(outside.clone()));
    }
    let certificate = Certificate::generate()?;
    let hello = hello::router(&identity, certificate.channel());
    let id = identity.id();

    // They end with the server.
    let mut tasks = JoinSet::new();
    tasks.spawn(purge_regularly(hub.clone()));
    if let Some(outside) = outside {
        tasks.spawn(async move { outside.run().await });
    }
    let (sender, introduction) = watch::channel(Introduction::default());
    if let Some(address) = options.public_address {
        let announcer = Announcer::new(hub.clone(), identity, address, &options.games)?;
        tasks.spawn(announcer.run(sender));
    }
    let context = NeighbourContext {
        hub: hub.clone(),
        mirror,
        network,
        scope,
        interval: options.sync_interval,
        introduction,
    };
    let configured = options.peers.into_iter().map(|address| {
        let connect = || HubConnector::new(address.clone(), network);
        Neighbour::start(&context, connect, None)
    });
    let configured = configured.collect();
    let (wanted, allowed) = (options.neighbours, options.allowed_networks);
    tasks.spawn(Discovery::new(context, id, wanted, allowed, configured).run());
    if options.plain_http {
        println!("listening on http://{address}");
        return Ok(tokio::spawn(async move {
            let server = axum::serve(listener, app);
            server.with_graceful_shutdown(stop).await?;
            tasks.shutdown().await;
            hub.close().await
        }));
    }
    println!("listening on https://{address}#{}", hex::encode(id.0));
    let app = app.merge(hello);
    Ok(tokio::spawn(async move {
        serve(listener, certificate, app, Limits::default(), stop).await;
        tasks.shutdown().await;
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
