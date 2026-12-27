use std::ffi::OsString;
use std::fmt::Write;
use std::io::{IsTerminal, stdin};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use crustline_chip::keeper::{Keeper, Player as _};
use crustline_client::catalog::Server;
use crustline_client::door;
use crustline_client::gather::Question;
use crustline_client::hub_list::HubList;
use crustline_client::hubs::{HubChoice, Hubs};
use crustline_client::join::Joined;
use crustline_client::launch;
use crustline_client::play::{self, Ticket};
use crustline_client::profile::{Profile, SavedServer, Unprotected};
use crustline_client::visit::{self, Visited};
use crustline_core::announcement::{Endpoint, Purpose, Transport};
use crustline_core::phrase::Entropy;
use crustline_core::project::Project;
use crustline_core::record::{Network, SubjectId};
use crustline_net::hub::HubAddress;
use crustline_net::outgoing::AddressRange;
use crustline_net::random;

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
        /// Leave the secret to the keeper, the service of this computer. If it
        /// has a player already, that one is used.
        #[arg(long)]
        keeper: bool,
    },
    /// Leave the secret to the keeper, the service of this computer, and
    /// remove it from the file. Enter the 24 words there first.
    MovePlayer {
        #[command(flatten)]
        player: PlayerFile,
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
        /// Open the way into the game through the node of the server, and keep
        /// it open until this program is stopped. Prints the address for the
        /// game. Works only if the server has such a door.
        #[arg(long)]
        door: bool,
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
struct HubOptions {
    /// Hub to ask, such as https://192.0.2.1:8443#HUBID. Repeat it for
    /// several Hubs. Without the HubID, whoever answers is accepted. Not
    /// needed once the list has Hubs.
    #[arg(long = "hub", value_name = "ADDRESS")]
    named: Vec<HubAddress>,
    /// How many Hubs to ask. If fewer are named, others are found.
    #[arg(long, value_name = "NUMBER", default_value_t = 3)]
    ask: usize,
    /// File with the Hubs that have answered before. Another file of this kind
    /// can be used as well, one address per line.
    #[arg(long = "hub-list", value_name = "FILE", default_value = "hubs.txt")]
    list: PathBuf,
    /// Local network in which servers and Hubs may be, such as 192.168.1.0/24.
    /// Other addresses that are not public are refused, except those of --hub.
    #[arg(long = "allow-network", value_name = "NETWORK")]
    allowed: Vec<AddressRange>,
}

impl HubOptions {
    fn open(self, network: Network) -> Result<Hubs> {
        let list = HubList::open(&self.list)?;
        let choice = HubChoice {
            named: self.named,
            wanted: self.ask,
            list,
            allowed: self.allowed,
        };
        Ok(Hubs::new(choice, network, |note| eprintln!("{note}")))
    }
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
        } => (network.id, hubs, Question::Visit(server)),
        Command::CreatePlayer {
            player,
            network,
            keeper,
        } => {
            if keeper {
                create_player_in_keeper(&player.path, network.id)?;
            } else {
                create_player(&player.path, network.id)?;
            }
            return Ok(ExitCode::SUCCESS);
        }
        Command::MovePlayer { player } => {
            let mut profile = Profile::open(&player.path)?;
            let keeper = Keeper::of_this_computer(profile.network())?;
            profile.move_to(&keeper)?;
            println!("The keeper signs in from now on. The secret is no longer in the file.");
            return Ok(ExitCode::SUCCESS);
        }
        Command::RestorePlayer { player, network } => {
            restore_player(&player.path, network.id)?;
            return Ok(ExitCode::SUCCESS);
        }
        Command::Join {
            visit,
            nickname,
            door,
        } => {
            let (mut visited, mut hubs) = join_server(visit, nickname.as_deref()).await?;
            if let Some(token) = &visited.joined.token {
                println!("  token for the game, valid once: {}", token.text);
            }
            hubs.remember(visited.joined.hubs).await;
            if door {
                let door = visited.joined.door.take();
                let door = door.context("the server has no door for players")?;
                let passage = door::open(door).await?;
                println!("  address for the game: {}", passage.address());
                passage.closed().await;
                anyhow::bail!("the server has ended the visit");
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
            let allowed = visit.hubs.allowed.clone();
            let (visited, mut hubs) = join_server(visit, nickname).await?;
            let profile = Profile::open(&path)?;
            let saved = profile.server(id).and_then(SavedServer::announcement);
            let game = saved.context("the server is not saved")?.game;
            let setup = setup.unwrap_or_default();
            launch::check(&game, &visited.joined.compat, &setup, accept_unknown)?;
            let helper = launch::helper(&profile, id, &allowed, nickname).await?;
            // The player does not have to wait for the Hubs.
            let game = launch::run(helper, &command);
            let (is_success, ()) = tokio::join!(game, hubs.remember(visited.joined.hubs));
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
            let (mut visited, mut hubs) = join_server(visit, Some(&nickname)).await?;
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
            hubs.remember(visited.joined.hubs).await;
            return Ok(ExitCode::SUCCESS);
        }
    };
    let mut hubs = hubs.open(network)?;
    let found = hubs.ask(&question).await?;
    for server in &found.catalog.servers {
        println!(
            "{}",
            describe(server, found.catalog.project_of(server), found.asked)
        );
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

fn create_player_in_keeper(path: &Path, network: Network) -> Result<()> {
    ensure!(
        !path.exists(),
        "{} already contains a player",
        path.display()
    );
    let keeper = Keeper::of_this_computer(network)?;
    // The key for any server shows whether there is a player.
    let is_new = keeper.key(SubjectId([0; 32])).is_err();
    if is_new {
        keeper.create()?;
    }
    Profile::create_in_keeper(path, network, Box::new(Unprotected))?;
    if is_new {
        println!("The keeper has made a player. Write down the 24 words, which are the only");
        println!("way to another computer. In a console opened with \"Run as administrator\":");
        println!(
            "\n  crustline-chip.exe player --network {}\n",
            hex::encode(network.0)
        );
    } else {
        println!("The player whom the keeper has already is used.");
    }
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

async fn join_server(visit: Visit, nickname: Option<&str>) -> Result<(Visited, Hubs)> {
    let mut profile = Profile::open(&visit.player.path)?;
    let mut hubs = visit.hubs.open(profile.network())?;
    let visited = visit::visit(&mut profile, &mut hubs, visit.server, nickname).await?;
    report(&visited.joined, visited.took);
    Ok((visited, hubs))
}

fn report(joined: &Joined, took: Duration) {
    let greeting = if joined.is_new {
        "Welcome"
    } else {
        "Welcome back"
    };
    println!(
        "{greeting}, player {} (signed in within {} ms)",
        short(&joined.player),
        took.as_millis()
    );
    for player in &joined.present {
        println!("  in the room: {}", short(player));
    }
}

fn short(player: &[u8; 32]) -> String {
    hex::encode(&player[..8])
}

fn describe(server: &Server, project: Option<&Project>, asked: usize) -> String {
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
    if let Some(project) = project {
        let _ = writeln!(text, "  project  {}", printable(&project.name));
    }
    if info.queue > 0 {
        let _ = writeln!(text, "  queue    {}", info.queue);
    }
    let about = &info.about;
    if let Some(summary) = &about.summary {
        let _ = writeln!(text, "  about    {}", printable(summary));
    }
    if let Some(mode) = &about.mode {
        let _ = writeln!(text, "  mode     {}", printable(mode));
    }
    if !about.languages.is_empty() {
        let _ = writeln!(text, "  speaks   {}", about.languages.join(", "));
    }
    if let Some(picture) = &about.picture {
        let _ = writeln!(text, "  picture  {}", hex::encode(picture.0));
    }
    if let Some(screen) = &server.join_screen {
        let title = screen.title.as_deref().unwrap_or("without a title");
        let _ = writeln!(text, "  screen   {}", printable(title));
    }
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
