use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use crust_updater::RepoId;
use crustline_core::record::Network;
use crustline_hub::service;
use crustline_net::hub::HubAddress;
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::system_clock;

/// Experimental Crustline Hub.
///
/// The message formats will change.
#[derive(Parser)]
#[command(args_conflicts_with_subcommands = true)]
struct Options {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    run: RunOptions,
}

#[derive(Subcommand)]
enum Command {
    /// Create the identity of the Hub and show its recovery phrase once.
    Init {
        /// File for the working key of the Hub.
        #[arg(long, default_value = IDENTITY_FILE)]
        identity: PathBuf,
        /// Network identifier, 16 hexadecimal digits.
        #[arg(long, value_parser = parse_network)]
        network: Network,
    },
}

const IDENTITY_FILE: &str = "hub.identity";

#[derive(Args)]
struct RunOptions {
    /// File with the working key of the Hub, made by `init`. It also decides
    /// the network.
    #[arg(long, default_value = IDENTITY_FILE)]
    identity: PathBuf,
    /// Database file. Must be on a local disk.
    #[arg(long, default_value = "hub.db")]
    database: PathBuf,
    /// Address to listen on.
    #[arg(long, default_value = "127.0.0.1:8443")]
    listen: SocketAddr,
    /// Serve without encryption, for another server on this machine that
    /// handles TLS. Needs a loopback address in --listen.
    #[arg(long)]
    plain_http: bool,
    /// Hub to synchronize with, such as https://192.0.2.1:8443#HUBID. Can be
    /// repeated. Without the HubID, whoever answers is accepted.
    #[arg(long = "peer", value_name = "ADDRESS")]
    peers: Vec<HubAddress>,
    /// Store only servers of this game, such as org.example.game. Can be
    /// repeated. By default, servers of all games are stored.
    #[arg(long = "game", value_name = "GAME")]
    games: Vec<String>,
    /// Seconds between two synchronizations with the same Hub.
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..))]
    sync_interval: u64,
    /// Carry the signed updates of a repository, given by a file with its first
    /// root and its RepoID. Can be repeated. The Hubs named with --peer are asked
    /// for new releases, and anyone may offer them.
    #[arg(long = "mirror", value_name = "ROOT_FILE=REPO_ID", value_parser = parse_mirror)]
    mirrors: Vec<(PathBuf, RepoId)>,
    /// Directory for the updates that this Hub carries.
    #[arg(long, default_value = "mirror")]
    mirror_data: PathBuf,
}

fn parse_mirror(text: &str) -> Result<(PathBuf, RepoId)> {
    let (root, id) = text
        .rsplit_once('=')
        .context("expected ROOT_FILE=REPO_ID")?;
    Ok((root.into(), id.parse().context("invalid RepoID")?))
}

fn parse_network(text: &str) -> Result<Network, hex::FromHexError> {
    let mut network = [0; 8];
    hex::decode_to_slice(text, &mut network)?;
    Ok(Network(network))
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    match options.command {
        Some(Command::Init { identity, network }) => init(&identity, network),
        None => run(options.run).await,
    }
}

fn init(path: &Path, network: Network) -> Result<()> {
    let entropy = new_entropy()?;
    let identity = LocalIdentity::create(path, network, &entropy, system_clock())?;
    println!("HubID: {}\n", hex::encode(identity.id().0));
    println!("Recovery phrase:\n\n{}\n", *entropy.to_phrase());
    println!("Write it down and keep it secret. It is not stored anywhere, and whoever has");
    println!("it can pretend to be this Hub.");
    Ok(())
}

async fn run(options: RunOptions) -> Result<()> {
    ensure!(
        options.identity.exists(),
        "the Hub needs an identity; create one with `crustline-hub init`"
    );
    let options = service::Options {
        identity: options.identity,
        database: options.database,
        listen: options.listen,
        plain_http: options.plain_http,
        peers: options.peers,
        games: options.games,
        sync_interval: Duration::from_secs(options.sync_interval),
        mirrors: options.mirrors,
        mirror_data: options.mirror_data,
    };
    service::start(options, shutdown_requested()).await?.await?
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
