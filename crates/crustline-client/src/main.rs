use std::ffi::OsString;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use crustline_client::catalog::{Catalog, Server, merge};
use crustline_client::gather::{Outcome, Question, gather};
use crustline_client::hub::HubClient;
use crustline_client::join::{Joined, Target, join};
use crustline_client::launch;
use crustline_client::play::{self, Ticket};
use crustline_client::profile::{Profile, SavedServer};
use crustline_core::announcement::{Endpoint, Purpose, Transport};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_net::hub::HubAddress;
use crustline_net::outgoing::AddressRange;
use crustline_net::{random, system_clock};

/// After this time, the Hubs that have not finished are no longer waited for.
const PATIENCE: Duration = Duration::from_secs(4);

/// Experimental Crustline client.
#[derive(Parser)]
struct Options {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the servers that the Hubs know.
    Servers {
        #[command(flatten)]
        hubs: Hubs,
        /// Show only servers of this game.
        #[arg(long)]
        game: Option<String>,
    },
    /// Create a player and show the recovery phrase once.
    CreatePlayer {
        #[command(flatten)]
        player: PlayerFile,
        #[arg(long, value_parser = parse_network)]
        network: Network,
    },
    /// Sign in to a server. Uses the saved address first and asks the Hubs
    /// only if the server is not there.
    Join {
        #[command(flatten)]
        visit: Visit,
        /// What to be called in the game.
        #[arg(long)]
        nickname: Option<String>,
    },
    /// Sign in to a server and start San Andreas Multiplayer there. The game
    /// gets a one-time token in place of the nickname, never the secret.
    Play {
        #[command(flatten)]
        visit: Visit,
        /// Without it, the nickname from the settings of SA-MP is used.
        #[arg(long)]
        nickname: Option<String>,
        /// The directory with gta_sa.exe, if SA-MP does not know it.
        #[arg(long, value_name = "DIRECTORY")]
        game_directory: Option<PathBuf>,
        /// Only print the address and the token, for another launcher.
        #[arg(long)]
        no_start: bool,
    },
    /// Sign in to a server and start a game that contains the Crustline
    /// library. The game never gets the secret of the player.
    Launch {
        #[command(flatten)]
        visit: Visit,
        /// What to be called in the game.
        #[arg(long)]
        nickname: Option<String>,
        /// File that comes with the game and says which servers it fits.
        #[arg(long, value_name = "FILE")]
        setup: Option<PathBuf>,
        /// Start even if it is not known whether the game fits the server.
        #[arg(long)]
        accept_unknown: bool,
        /// The game and its options.
        #[arg(last = true, required = true)]
        command: Vec<OsString>,
    },
    /// Find one server by its ServerID.
    Find {
        #[command(flatten)]
        hubs: Hubs,
        #[arg(value_parser = parse_id)]
        server: SubjectId,
    },
}

#[derive(Args)]
struct Hubs {
    /// Hub to ask, such as https://192.0.2.1:8443#HUBID. Repeat it for
    /// several Hubs. Without the HubID, whoever answers is accepted.
    #[arg(long = "hub", value_name = "ADDRESS", required = true)]
    addresses: Vec<HubAddress>,
    /// Network identifier, 16 hexadecimal digits.
    #[arg(long, value_parser = parse_network)]
    network: Network,
}

/// What is needed to sign in to a server.
#[derive(Args)]
struct Visit {
    #[command(flatten)]
    player: PlayerFile,
    #[arg(long = "hub", value_name = "ADDRESS")]
    hubs: Vec<HubAddress>,
    /// Local network in which the server may be, such as 192.168.1.0/24.
    /// Other addresses that are not public are refused.
    #[arg(long = "allow-network", value_name = "NETWORK")]
    allowed: Vec<AddressRange>,
    #[arg(value_parser = parse_id)]
    server: SubjectId,
}

#[derive(Args)]
struct PlayerFile {
    /// File with the secret of the player and the saved servers.
    #[arg(long = "player", default_value = "player.profile")]
    path: PathBuf,
}

fn parse_network(text: &str) -> Result<Network, hex::FromHexError> {
    let mut network = [0; 8];
    hex::decode_to_slice(text, &mut network)?;
    Ok(Network(network))
}

fn parse_id(text: &str) -> Result<SubjectId, hex::FromHexError> {
    let mut id = [0; 32];
    hex::decode_to_slice(text, &mut id)?;
    Ok(SubjectId(id))
}

#[tokio::main]
async fn main() -> Result<ExitCode> {
    let options = Options::parse();
    let (hubs, question) = match options.command {
        Command::Servers { hubs, game } => (hubs, Question::Servers(game)),
        Command::Find { hubs, server } => (hubs, Question::Server(server)),
        Command::CreatePlayer { player, network } => {
            create_player(&player.path, network)?;
            return Ok(ExitCode::SUCCESS);
        }
        Command::Join { visit, nickname } => {
            let (joined, _) = join_server(visit, nickname.as_deref()).await?;
            if let Some(token) = &joined.token {
                println!("  token for the game, valid once: {}", token.text);
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::Launch {
            visit,
            nickname,
            setup,
            accept_unknown,
            command,
        } => {
            let setup = setup.as_deref().map(launch::read_setup).transpose()?;
            let nickname = nickname.as_deref();
            let (path, id) = (visit.player.path.clone(), visit.server);
            let allowed = visit.allowed.clone();
            let (joined, _) = join_server(visit, nickname).await?;
            let profile = Profile::open(&path)?;
            let saved = profile.server(id).and_then(SavedServer::announcement);
            let game = saved.context("the server is not saved")?.game;
            let setup = setup.unwrap_or_default();
            launch::check(&game, &joined.compat, &setup, accept_unknown)?;
            let helper = launch::helper(&profile, id, &allowed, nickname).await?;
            let is_success = launch::run(helper, &command).await?;
            return Ok(if is_success {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
        }
        Command::Play {
            visit,
            nickname,
            game_directory,
            no_start,
        } => {
            let nickname = nickname
                .or_else(play::usual_nickname)
                .context("name the player with --nickname")?;
            play::check_nickname(&nickname)?;
            let ticket = get_ticket(visit, &nickname).await?;
            if no_start {
                println!("address   {}\nnickname  {}", ticket.address, ticket.token);
            } else {
                play::start(&ticket, game_directory.as_deref())?;
            }
            return Ok(ExitCode::SUCCESS);
        }
    };
    let (catalog, _) = ask(&hubs, &question).await?;
    for server in &catalog.servers {
        println!("{}", describe(server, hubs.addresses.len()));
    }
    if catalog.servers.is_empty() {
        eprintln!("no servers found");
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}

fn create_player(path: &Path, network: Network) -> Result<()> {
    let secret = Entropy::new(random()?);
    let phrase = secret.to_phrase();
    Profile::create(path, network, secret)?;
    println!("Recovery phrase:\n\n{}\n", *phrase);
    println!(
        "Whoever has it can sign in as this player. The file {} contains",
        path.display()
    );
    println!("the same secret without a password, so keep both private.");
    Ok(())
}

async fn get_ticket(visit: Visit, nickname: &str) -> Result<Ticket> {
    let allowed = visit.allowed.clone();
    let (joined, endpoints) = join_server(visit, Some(nickname)).await?;
    let token = joined
        .token
        .context("this server is too old for signing in to the game")?
        .text;
    let address = play::game_address(&endpoints, &allowed).await?;
    Ok(Ticket { address, token })
}

/// Also returns the addresses that the server announced.
async fn join_server(visit: Visit, nickname: Option<&str>) -> Result<(Joined, Vec<Endpoint>)> {
    let Visit {
        player,
        hubs: addresses,
        allowed,
        server: id,
    } = visit;
    let mut profile = Profile::open(&player.path)?;
    let network = profile.network();
    let saved = profile.server(id).cloned();
    if let Some(saved) = &saved {
        let target = Target {
            network,
            server: id,
            identity: &saved.identity,
        };
        let start = Instant::now();
        let endpoints = saved.endpoints();
        match join(
            &target,
            &endpoints,
            &allowed,
            profile.secret(),
            system_clock(),
            nickname,
        )
        .await
        {
            Ok(joined) => {
                report(&joined, start);
                let server = SavedServer {
                    identity: joined.identity.clone(),
                    announcement: saved.announcement.clone(),
                };
                profile.remember(id, server)?;
                return Ok((joined, endpoints));
            }
            Err(error) => eprintln!("not at the saved address: {error:#}"),
        }
    }
    ensure!(
        !addresses.is_empty(),
        "no saved address works; name a Hub with --hub"
    );
    let start = Instant::now();
    let hubs = Hubs { addresses, network };
    let (catalog, mut identity) = ask(&hubs, &Question::Server(id)).await?;
    let server = catalog
        .servers
        .iter()
        .max_by_key(|server| server.ts)
        .context("no Hub knows this server")?;
    identity.extend(saved.into_iter().flat_map(|saved| saved.identity));
    let target = Target {
        network,
        server: id,
        identity: &identity,
    };
    let endpoints = &server.announcement.endpoints;
    let joined = join(
        &target,
        endpoints,
        &allowed,
        profile.secret(),
        system_clock(),
        nickname,
    )
    .await?;
    report(&joined, start);
    let saved = SavedServer {
        identity: joined.identity.clone(),
        announcement: server.record.wire().to_vec(),
    };
    let endpoints = endpoints.clone();
    profile.remember(id, saved)?;
    Ok((joined, endpoints))
}

fn report(joined: &Joined, start: Instant) {
    let greeting = if joined.is_new {
        "Welcome"
    } else {
        "Welcome back"
    };
    println!(
        "{greeting}, player {} (signed in within {} ms)",
        short(&joined.player),
        start.elapsed().as_millis()
    );
    for player in &joined.present {
        println!("  in the room: {}", short(player));
    }
}

fn short(player: &[u8; 32]) -> String {
    hex::encode(&player[..8])
}

/// Asks all Hubs at once. One that fails does not affect the others. Also
/// returns the identity records, which are not verified.
async fn ask(hubs: &Hubs, question: &Question) -> Result<(Catalog, Vec<Vec<u8>>)> {
    let clients = hubs
        .addresses
        .iter()
        .map(|address| HubClient::new(address.clone(), hubs.network))
        .collect();
    let mut answers = Vec::new();
    let mut failures = 0;
    for (address, answer) in hubs
        .addresses
        .iter()
        .zip(gather(clients, question, PATIENCE).await)
    {
        match answer.outcome {
            Outcome::Complete => {}
            Outcome::Failed(error) => {
                failures += 1;
                eprintln!("{address}: {error:#}");
            }
            Outcome::Unfinished => eprintln!("{address}: too slow, some servers may be missing"),
        }
        answers.push(answer.entries);
    }
    ensure!(
        failures < answers.len() || answers.iter().any(|entries| !entries.is_empty()),
        "no Hub could be read"
    );
    let mut catalog = merge(hubs.network, &answers, system_clock());
    for (hub, code) in &catalog.refused {
        eprintln!("{}: refused an announcement: {code}", hubs.addresses[*hub]);
    }
    if let Question::Server(id) = question {
        // A Hub may answer with other servers than the one asked for.
        catalog.servers.retain(|server| server.id == *id);
    }
    let identity = answers.into_iter().flatten();
    Ok((catalog, identity.flat_map(|entry| entry.identity).collect()))
}

fn describe(server: &Server, asked: usize) -> String {
    let info = &server.announcement;
    let mut text = format!(
        "{}\n  id       {}\n  game     {}\n  players  {}/{}\n  hubs     {} of {asked}\n",
        printable(&info.name),
        hex::encode(server.id.0),
        printable(&info.game),
        info.players,
        info.max_players,
        server.hubs.len(),
    );
    for endpoint in &info.endpoints {
        let _ = writeln!(text, "  {}", describe_endpoint(endpoint));
    }
    text
}

fn describe_endpoint(endpoint: &Endpoint) -> String {
    let purpose = match endpoint.purpose {
        Purpose::Node => "node",
        Purpose::Game => "game",
    };
    let transport = match endpoint.transport {
        Transport::Udp => "udp",
        Transport::Tcp => "tcp",
        Transport::Quic => "quic",
    };
    let host = printable(&endpoint.host);
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    format!("{purpose:<8} {transport}://{host}:{}", endpoint.port)
}

/// Servers choose these texts, so characters that could control the terminal
/// or reorder the line are replaced.
fn printable(text: &str) -> String {
    let is_harmful = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    text.chars()
        .map(|c| if is_harmful(c) { '\u{fffd}' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harmful_characters_are_not_printed() {
        assert_eq!(
            printable("a\u{1b}[2Jb\u{202e}c\n"),
            "a\u{fffd}[2Jb\u{fffd}c\u{fffd}"
        );
        assert_eq!(printable("Сервер №1 🎮"), "Сервер №1 🎮");
    }
}
