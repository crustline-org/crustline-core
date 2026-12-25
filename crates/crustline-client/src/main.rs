mod hubs;

use std::ffi::OsString;
use std::fmt::Write;
use std::io::{IsTerminal, stdin};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use crustline_client::catalog::Server;
use crustline_client::gather::Question;
use crustline_client::join::{Joined, Target, join};
use crustline_client::launch;
use crustline_client::play::{self, Ticket};
use crustline_client::profile::{Profile, SavedServer};
use crustline_core::announcement::{Endpoint, Purpose, Transport};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_net::{random, system_clock};

use crate::hubs::{HubOptions, Hubs};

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
        network: NetworkOption,
        #[command(flatten)]
        hubs: HubOptions,
        /// Show only servers of this game.
        #[arg(long)]
        game: Option<String>,
    },
    /// Create a player and show the recovery phrase once.
    CreatePlayer {
        #[command(flatten)]
        player: PlayerFile,
        #[command(flatten)]
        network: NetworkOption,
    },
    /// Bring a player to this computer. Reads the recovery phrase from the
    /// standard input. Servers recognize the player.
    RestorePlayer {
        #[command(flatten)]
        player: PlayerFile,
        #[command(flatten)]
        network: NetworkOption,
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
        network: NetworkOption,
        #[command(flatten)]
        hubs: HubOptions,
        #[arg(value_parser = parse_id)]
        server: SubjectId,
    },
}

#[derive(Args)]
struct NetworkOption {
    /// Network identifier, 16 hexadecimal digits.
    #[arg(long = "network", value_parser = parse_network)]
    id: Network,
}

/// What is needed to sign in to a server.
#[derive(Args)]
struct Visit {
    #[command(flatten)]
    player: PlayerFile,
    #[command(flatten)]
    hubs: HubOptions,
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
    let (network, hubs, question) = match options.command {
        Command::Servers {
            network,
            hubs,
            game,
        } => (network.id, hubs, Question::Servers(game)),
        Command::Find {
            network,
            hubs,
            server,
        } => (network.id, hubs, Question::Server(server)),
        Command::CreatePlayer { player, network } => {
            create_player(&player.path, network.id)?;
            return Ok(ExitCode::SUCCESS);
        }
        Command::RestorePlayer { player, network } => {
            restore_player(&player.path, network.id)?;
            return Ok(ExitCode::SUCCESS);
        }
        Command::Join { visit, nickname } => {
            let visited = join_server(visit, nickname.as_deref()).await?;
            if let Some(token) = &visited.joined.token {
                println!("  token for the game, valid once: {}", token.text);
            }
            visited.remember_hubs().await;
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
            let allowed = visit.hubs.allowed.clone();
            let visited = join_server(visit, nickname).await?;
            let profile = Profile::open(&path)?;
            let saved = profile.server(id).and_then(SavedServer::announcement);
            let game = saved.context("the server is not saved")?.game;
            let setup = setup.unwrap_or_default();
            launch::check(&game, &visited.joined.compat, &setup, accept_unknown)?;
            let helper = launch::helper(&profile, id, &allowed, nickname).await?;
            // The player does not have to wait for the Hubs.
            let game = launch::run(helper, &command);
            let (is_success, ()) = tokio::join!(game, visited.remember_hubs());
            return Ok(if is_success? {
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
            let allowed = visit.hubs.allowed.clone();
            let mut visited = join_server(visit, Some(&nickname)).await?;
            let token = visited.joined.token.take();
            let ticket = Ticket {
                address: play::game_address(&visited.endpoints, &allowed).await?,
                token: token
                    .context("this server is too old for signing in to the game")?
                    .text,
            };
            if no_start {
                println!("address   {}\nnickname  {}", ticket.address, ticket.token);
            } else {
                play::start(&ticket, game_directory.as_deref())?;
            }
            visited.remember_hubs().await;
            return Ok(ExitCode::SUCCESS);
        }
    };
    let mut hubs = Hubs::new(hubs, network)?;
    let found = hubs.ask(network, &question).await?;
    for server in &found.catalog.servers {
        println!("{}", describe(server, found.asked));
    }
    hubs.remember(Vec::new()).await;
    if found.catalog.servers.is_empty() {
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
    println!("On another computer, `crustline restore-player` asks for the phrase.");
    Ok(())
}

fn restore_player(path: &Path, network: Network) -> Result<()> {
    // Profile::create checks this too, but only after the phrase was typed.
    ensure!(
        !path.exists(),
        "{} already contains a player",
        path.display()
    );
    if stdin().is_terminal() {
        eprintln!("Enter the recovery phrase of 24 words on one line:");
    }
    let mut phrase = String::new();
    stdin().read_line(&mut phrase)?;
    Profile::create(path, network, Entropy::from_phrase(&phrase)?)?;
    println!(
        "The player is restored. The file {} contains the secret",
        path.display()
    );
    println!("without a password, so keep it private. Join your servers by their ServerID");
    println!("once more, because the phrase does not contain the list of them.");
    Ok(())
}

struct Visited {
    joined: Joined,
    /// The addresses that the server announced.
    endpoints: Vec<Endpoint>,
    hubs: Hubs,
}

impl Visited {
    /// The server may use Hubs that the player does not know yet.
    async fn remember_hubs(self) {
        self.hubs.remember(self.joined.hubs).await;
    }
}

async fn join_server(visit: Visit, nickname: Option<&str>) -> Result<Visited> {
    let Visit {
        player,
        hubs,
        server: id,
    } = visit;
    let mut profile = Profile::open(&player.path)?;
    let network = profile.network();
    let allowed = hubs.allowed.clone();
    let mut hubs = Hubs::new(hubs, network)?;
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
                return Ok(Visited {
                    joined,
                    endpoints,
                    hubs,
                });
            }
            Err(error) => eprintln!("not at the saved address: {error:#}"),
        }
    }
    let start = Instant::now();
    let found = hubs.ask(network, &Question::Server(id)).await?;
    let mut identity = found.identity;
    let server = found
        .catalog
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
    Ok(Visited {
        joined,
        endpoints,
        hubs,
    })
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
