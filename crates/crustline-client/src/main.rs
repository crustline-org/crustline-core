use std::fmt::Write;
use std::process::ExitCode;

use anyhow::{Result, ensure};
use clap::{Args, Parser, Subcommand};
use crustline_client::catalog::{Catalog, Server, merge};
use crustline_client::hub::{Entry, HubClient};
use crustline_client::system_clock;
use crustline_core::announcement::{Endpoint, Purpose, Transport};
use crustline_core::record::{Network, SubjectId};
use tokio::task::JoinSet;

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
    /// Hub to ask, such as http://192.0.2.1:8080. Repeat it for several Hubs.
    #[arg(long = "hub", value_name = "URL", required = true)]
    addresses: Vec<String>,
    /// Network identifier, 16 hexadecimal digits.
    #[arg(long, value_parser = parse_network)]
    network: Network,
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
    };
    let mut catalog = ask(&hubs, &question).await?;
    if let Question::Server(id) = question {
        // A Hub may answer with other servers than the one asked for.
        catalog.servers.retain(|server| server.id == id);
    }
    for server in &catalog.servers {
        println!("{}", describe(server, hubs.addresses.len()));
    }
    if catalog.servers.is_empty() {
        eprintln!("no servers found");
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}

#[derive(Clone)]
enum Question {
    Servers(Option<String>),
    Server(SubjectId),
}

/// Asks all Hubs at once. One that fails does not affect the others.
async fn ask(hubs: &Hubs, question: &Question) -> Result<Catalog> {
    let mut tasks = JoinSet::new();
    for (index, address) in hubs.addresses.iter().enumerate() {
        let (hub, question) = (HubClient::new(address)?, question.clone());
        tasks.spawn(async move {
            let answer = match question {
                Question::Servers(game) => hub.servers(game.as_deref()).await,
                Question::Server(id) => hub.server(id).await.map(|entry| vec![entry]),
            };
            (index, answer)
        });
    }
    let mut answers: Vec<Vec<Entry>> = vec![Vec::new(); hubs.addresses.len()];
    let mut failures = 0;
    while let Some(result) = tasks.join_next().await {
        let (index, answer) = result?;
        match answer {
            Ok(entries) => answers[index] = entries,
            Err(error) => {
                failures += 1;
                eprintln!("{}: {error:#}", hubs.addresses[index]);
            }
        }
    }
    ensure!(failures < answers.len(), "no Hub could be read");
    let catalog = merge(hubs.network, &answers, system_clock());
    for (hub, code) in &catalog.refused {
        eprintln!("{}: refused an announcement: {code}", hubs.addresses[*hub]);
    }
    Ok(catalog)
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
