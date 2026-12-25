use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use crustline_core::record::Network;
use crustline_hub::client::HttpPeer;
use crustline_hub::http::{Hub, router};
use crustline_hub::store::Store;
use crustline_hub::sync::pull;
use tokio::net::TcpListener;
use tokio::time::MissedTickBehavior;

const PURGE_INTERVAL: Duration = Duration::from_secs(60);

/// Experimental Crustline Hub.
///
/// Speaks HTTP without TLS and has no limits per sender, so do not expose it
/// to the internet.
#[derive(Parser)]
struct Options {
    /// Database file. Must be on a local disk.
    #[arg(long, default_value = "hub.db")]
    database: PathBuf,
    /// Address to listen on.
    #[arg(long, default_value = "127.0.0.1:8080")]
    listen: SocketAddr,
    /// Network identifier, 16 hexadecimal digits.
    #[arg(long, value_parser = parse_network)]
    network: Network,
    /// Hub to synchronize with, such as http://192.0.2.1:8080. Can be repeated.
    #[arg(long = "peer", value_name = "URL")]
    peers: Vec<String>,
    /// Seconds between two synchronizations with the same Hub.
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..))]
    sync_interval: u64,
}

fn parse_network(text: &str) -> Result<Network, hex::FromHexError> {
    let mut network = [0; 8];
    hex::decode_to_slice(text, &mut network)?;
    Ok(Network(network))
}

fn system_clock() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    let store = Store::open(&options.database, options.network)?;
    let hub = Arc::new(Hub::new(store, system_clock));
    let listener = TcpListener::bind(options.listen)
        .await
        .with_context(|| format!("cannot listen on {}", options.listen))?;
    println!("listening on http://{}", listener.local_addr()?);

    tokio::spawn(purge_regularly(hub.clone()));
    let interval = Duration::from_secs(options.sync_interval);
    for address in options.peers {
        let peer = HttpPeer::new(&address)?;
        tokio::spawn(pull_regularly(
            hub.clone(),
            address,
            peer,
            options.network,
            interval,
        ));
    }
    axum::serve(listener, router(hub.clone()))
        .with_graceful_shutdown(shutdown_requested())
        .await?;
    hub.close().await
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

async fn shutdown_requested() {
    let interrupt = async {
        tokio::signal::ctrl_c()
            .await
            .expect("the interrupt handler can be installed");
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        signal(SignalKind::terminate())
            .expect("the termination handler can be installed")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
}
