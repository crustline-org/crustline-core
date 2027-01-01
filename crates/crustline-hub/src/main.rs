use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use crust_updater::RepoId;
use crustline_approved::Key;
use crustline_core::record::Network;
use crustline_hub::outside::Source;
use crustline_hub::service;
use crustline_hub::store::PictureDesk;
use crustline_net::hub::HubAddress;
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::outgoing::AddressRange;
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
    /// See and block the pictures that this Hub shows. Works while it runs.
    Pictures {
        /// Database file of the Hub.
        #[arg(long, default_value = DATABASE_FILE)]
        database: PathBuf,
        #[command(subcommand)]
        action: PictureAction,
    },
}

#[derive(Subcommand)]
enum PictureAction {
    /// Show the stored pictures with their servers, and what is blocked.
    List,
    /// Never show a picture again, or any picture of a server. Other Hubs
    /// decide for themselves.
    Block {
        /// SHA-256 of the picture, or the ServerID.
        #[arg(value_parser = parse_id)]
        id: Id,
    },
    /// Take back a block.
    Allow {
        /// SHA-256 of the picture, or the ServerID.
        #[arg(value_parser = parse_id)]
        id: Id,
    },
}

/// Of a picture or of a server.
#[derive(Clone, Copy)]
struct Id([u8; 32]);

const IDENTITY_FILE: &str = "hub.identity";
const DATABASE_FILE: &str = "hub.db";

#[derive(Args)]
struct RunOptions {
    /// File with the working key of the Hub, made by `init`. It also decides
    /// the network.
    #[arg(long, default_value = IDENTITY_FILE)]
    identity: PathBuf,
    /// Database file. Must be on a local disk.
    #[arg(long, default_value = DATABASE_FILE)]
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
    /// Find other Hubs until this many are synchronized with, including those
    /// named with --peer. With 0, only those are used.
    #[arg(long, value_name = "NUMBER", default_value_t = 4)]
    neighbours: usize,
    /// Where others reach this Hub, such as 192.0.2.1:8443. The address is
    /// announced to everybody, which cannot be undone. Without it, other Hubs do
    /// not find this one.
    #[arg(long, value_name = "HOST:PORT", value_parser = parse_public_address)]
    public_address: Option<HubAddress>,
    /// Allow Hubs that are found to be in this local network, such as
    /// 192.168.1.0/24, and check whether servers in it can be reached. Can be
    /// repeated.
    #[arg(long = "allow-network", value_name = "NETWORK")]
    allowed_networks: Vec<AddressRange>,
    /// Store only servers of this game, such as org.example.game. Can be
    /// repeated. By default, servers of all games are stored.
    #[arg(long = "game", value_name = "GAME")]
    games: Vec<String>,
    /// Carry the list of servers that the owner of a launcher has approved, with its
    /// pictures, if this key has signed it: P-256 as SEC1, in hexadecimal digits. Can be
    /// repeated.
    #[arg(long = "approved-key", value_name = "KEY")]
    approved_keys: Vec<Key>,
    /// Offer the servers that the official list of a multiplayer names, for launchers
    /// that show servers without a node, such as
    /// app.fastermp=https://sixm-servers.vercel.app/api/servers. Can be repeated.
    #[arg(long = "outside", value_name = "GAME=ADDRESS")]
    outside: Vec<Source>,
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

fn parse_public_address(text: &str) -> Result<HubAddress> {
    let (host, port) = text.rsplit_once(':').context("expected HOST:PORT")?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    HubAddress::from_parts(host, port.parse().context("the port is not a number")?)
}

fn parse_network(text: &str) -> Result<Network, hex::FromHexError> {
    let mut network = [0; 8];
    hex::decode_to_slice(text, &mut network)?;
    Ok(Network(network))
}

fn parse_id(text: &str) -> Result<Id, hex::FromHexError> {
    let mut id = [0; 32];
    hex::decode_to_slice(text, &mut id)?;
    Ok(Id(id))
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    match options.command {
        Some(Command::Init { identity, network }) => init(&identity, network),
        Some(Command::Pictures { database, action }) => pictures(&database, action),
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

fn pictures(database: &Path, action: PictureAction) -> Result<()> {
    let desk = PictureDesk::open(database)?;
    match action {
        PictureAction::List => {
            for picture in desk.list()? {
                println!("{}  {} bytes", hex::encode(picture.hash.0), picture.size);
                for server in picture.servers {
                    println!("  server {}", hex::encode(server.0));
                }
            }
            for id in desk.blocked()? {
                println!("blocked {}", hex::encode(id));
            }
        }
        PictureAction::Block { id } => {
            desk.block(id.0)?;
            println!("Blocked. This Hub no longer shows it.");
        }
        PictureAction::Allow { id } => {
            ensure!(desk.allow(id.0)?, "it was not blocked");
            println!("Allowed again. The Hub gets the picture back by itself.");
        }
    }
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
        neighbours: options.neighbours,
        public_address: options.public_address,
        allowed_networks: options.allowed_networks,
        games: options.games,
        approved_keys: options.approved_keys,
        outside: options.outside,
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
