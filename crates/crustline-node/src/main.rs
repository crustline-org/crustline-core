use std::io::{IsTerminal, stdin, stdout};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use crustline_client::hub::HubClient;
use crustline_core::announcement::{self, Announcement, Purpose, Transport};
use crustline_core::phrase::Entropy;
use crustline_core::record::Network;
use crustline_net::hub::HubAddress;
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::system_clock;
use crustline_node::accounts::Accounts;
use crustline_node::endpoint::Endpoint;
use crustline_node::hub_state::HubBoard;
use crustline_node::panel::Panel;
use crustline_node::panel::access;
use crustline_node::panel::report::Server;
use crustline_node::publisher::{Schedule, run};
use crustline_node::query::{Query, Timing};
use crustline_node::status::{self, Reports, Status};
use encoding_rs::Encoding;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};

/// Experimental Crustline node.
#[derive(Parser)]
struct Options {
    /// File with the working key of the server.
    #[arg(long, default_value = "server.identity")]
    identity: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a new server identity and show its recovery phrase once.
    Init(NetworkOption),
    /// Give this machine an existing identity. Reads the recovery phrase from
    /// the standard input.
    Restore(NetworkOption),
    /// Show the ServerID.
    Id,
    /// Print a one-time link to the owner panel of the running node.
    Panel,
    /// Announce the server until the program is stopped.
    Run(Box<RunOptions>),
}

#[derive(Args)]
struct NetworkOption {
    /// Network identifier, 16 hexadecimal digits.
    #[arg(long, value_parser = parse_network)]
    network: Network,
}

#[derive(Args)]
struct RunOptions {
    /// Hub to publish to, such as https://192.0.2.1:8443#HUBID. Can be
    /// repeated. Without the HubID, whoever answers is accepted.
    #[arg(long = "hub", value_name = "ADDRESS", required = true)]
    hubs: Vec<HubAddress>,
    /// Name of the server, for people. By default the name that the game gives.
    #[arg(long, required_unless_present = "query")]
    name: Option<String>,
    /// Identifier of the game, such as org.example.game.
    #[arg(long)]
    game: String,
    /// Public address of the game server, such as 192.0.2.7:27015 (UDP).
    #[arg(long, value_name = "HOST:PORT", value_parser = parse_address)]
    address: (String, u16),
    /// Most players at the same time. Comes from the game with --query.
    #[arg(long, default_value_t = 0, conflicts_with = "query")]
    max_players: u64,
    /// Where an SA-MP or open.mp server on this machine or network answers, such
    /// as 127.0.0.1:7777 (UDP). The node asks it for the name and the players.
    #[arg(long, value_name = "HOST:PORT", value_parser = parse_address)]
    query: Option<(String, u16)>,
    /// Encoding of the name from the game, if it is not UTF-8. For example
    /// windows-1251 for Cyrillic letters.
    #[arg(long, value_name = "NAME", default_value = "windows-1252", value_parser = parse_encoding)]
    query_encoding: &'static Encoding,
    /// Where to listen for players who sign in (TCP).
    #[arg(long, default_value = "0.0.0.0:7443")]
    listen: SocketAddr,
    /// Public address for the sign-in. By default the host of the game server
    /// with the port of --listen.
    #[arg(long, value_name = "HOST:PORT", value_parser = parse_address)]
    sign_in_address: Option<(String, u16)>,
    /// Database of the players who have signed in.
    #[arg(long, default_value = "accounts.db")]
    accounts: PathBuf,
    /// Where to serve the owner panel. Only addresses of this machine are
    /// possible. By default the port is random.
    #[arg(long, default_value = "127.0.0.1:0", value_parser = parse_loopback)]
    panel: SocketAddr,
    /// Run without the owner panel.
    #[arg(long, conflicts_with = "panel")]
    no_panel: bool,
}

fn parse_network(text: &str) -> Result<Network, hex::FromHexError> {
    let mut network = [0; 8];
    hex::decode_to_slice(text, &mut network)?;
    Ok(Network(network))
}

fn parse_address(text: &str) -> Result<(String, u16)> {
    let (host, port) = text.rsplit_once(':').context("expected HOST:PORT")?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = port.parse().context("the port is not a number")?;
    ensure!(!host.is_empty() && port != 0, "expected HOST:PORT");
    Ok((host.to_owned(), port))
}

fn parse_encoding(text: &str) -> Result<&'static Encoding> {
    Encoding::for_label(text.as_bytes()).context("unknown encoding")
}

/// Asks the game if possible. Otherwise the options are all there is.
fn reports(options: &RunOptions) -> Reports {
    let name = options.name.clone();
    let Some((host, port)) = options.query.clone() else {
        return status::fixed(Status {
            name: name.unwrap_or_default(),
            players: 0,
            max_players: options.max_players,
        });
    };
    let query = Query {
        host,
        port,
        name,
        encoding: options.query_encoding,
        timing: Timing::default(),
    };
    let (sender, reports) = watch::channel(None);
    tokio::spawn(async move { query.run(sender).await });
    reports
}

fn parse_loopback(text: &str) -> Result<SocketAddr> {
    let address: SocketAddr = text.parse()?;
    ensure!(
        address.ip().is_loopback(),
        "the panel is available only within this machine; from elsewhere, use an SSH tunnel"
    );
    Ok(address)
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    match options.command {
        Command::Init(NetworkOption { network }) => {
            let entropy = new_entropy()?;
            let identity =
                LocalIdentity::create(&options.identity, network, &entropy, system_clock())?;
            println!("ServerID: {}\n", hex::encode(identity.id().0));
            println!("Recovery phrase:\n\n{}\n", *entropy.to_phrase());
            println!("Write it down and keep it secret. It is not stored anywhere, and without");
            println!("it the server cannot be moved to another machine. Whoever has it owns the");
            println!("server.");
            if !stdout().is_terminal() {
                eprintln!("warning: the recovery phrase was not written to a terminal");
            }
            Ok(())
        }
        Command::Restore(NetworkOption { network }) => {
            if stdin().is_terminal() {
                eprintln!("Enter the recovery phrase of 24 words on one line:");
            }
            let mut phrase = String::new();
            stdin().read_line(&mut phrase)?;
            let entropy = Entropy::from_phrase(&phrase)?;
            let identity =
                LocalIdentity::create(&options.identity, network, &entropy, system_clock())?;
            println!("ServerID: {}", hex::encode(identity.id().0));
            Ok(())
        }
        Command::Id => {
            let identity = LocalIdentity::open(&options.identity)?;
            println!("{}", hex::encode(identity.id().0));
            Ok(())
        }
        Command::Panel => {
            let link = access::request_link(&access::file_beside(&options.identity)).await?;
            println!("{link}\n");
            println!("Open it in a browser on this machine. It works once, within 5 minutes.");
            Ok(())
        }
        Command::Run(run_options) => {
            let run_options = *run_options;
            let reports = reports(&run_options);
            let mut identity = LocalIdentity::open(&options.identity)?;
            let hubs = run_options.hubs.into_iter();
            let hubs = hubs.map(|hub| HubClient::new(hub, identity.network()));
            let hubs: Vec<_> = hubs.collect();
            let addresses = hubs.iter().map(|hub| hub.address().to_string());
            let board = Arc::new(HubBoard::new(addresses));
            let accounts = Accounts::open(&run_options.accounts)?;
            let endpoint = Endpoint::new(&identity, accounts, system_clock)?;
            let listener = TcpListener::bind(run_options.listen)
                .await
                .with_context(|| format!("cannot listen on {}", run_options.listen))?;
            let listen_port = listener.local_addr()?.port();
            let (stopping, stopped) = oneshot::channel::<()>();
            let players = tokio::spawn(
                endpoint
                    .clone()
                    .serve(listener, async { drop(stopped.await) }),
            );
            let (host, port) = run_options.address;
            let sign_in = run_options.sign_in_address;
            let (node_host, node_port) = sign_in.unwrap_or((host.clone(), listen_port));
            let announcement = Announcement {
                // The reports replace the name and the players.
                name: run_options.name.unwrap_or_default(),
                game: run_options.game,
                endpoints: vec![
                    announcement::Endpoint {
                        purpose: Purpose::Node,
                        transport: Transport::Tcp,
                        host: node_host,
                        port: node_port,
                        priority: 0,
                    },
                    announcement::Endpoint {
                        purpose: Purpose::Game,
                        transport: Transport::Udp,
                        host,
                        port,
                        priority: 0,
                    },
                ],
                players: 0,
                max_players: run_options.max_players,
            };
            println!("ServerID: {}", hex::encode(identity.id().0));
            let panel = if run_options.no_panel {
                None
            } else {
                let server = Server {
                    id: identity.id(),
                    announcement: announcement.clone(),
                };
                let panel = Panel::new(server, board.clone(), endpoint, system_clock)?;
                let file = access::file_beside(&options.identity);
                Some(tokio::spawn(serve_panel(panel, run_options.panel, file)))
            };
            let result = run(
                &mut identity,
                &announcement,
                reports,
                hubs,
                &board,
                Schedule::default(),
                shutdown_requested(),
            )
            .await;
            if let Some(panel) = panel {
                panel.abort();
                let _ = panel.await; // Removes the access file.
            }
            // Players may finish what they have begun.
            drop(stopping);
            players.await?;
            result
        }
    }
}

/// The server stays online if its panel cannot be served.
async fn serve_panel(panel: Arc<Panel>, address: SocketAddr, file: PathBuf) {
    let serve = async {
        let listener = TcpListener::bind(address)
            .await
            .with_context(|| format!("cannot listen on {address}"))?;
        if stdout().is_terminal() {
            println!("Owner panel: {}", panel.link(listener.local_addr()?)?);
        } else {
            // The link does not belong in a log.
            println!("Owner panel: run `crustd panel` to get a link");
        }
        panel.serve(listener, &file).await
    };
    if let Err(error) = serve.await {
        eprintln!("the owner panel is not available: {error:#}");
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
