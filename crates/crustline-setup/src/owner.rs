//! What only the owner can decide: the settings and the identity of the server.

use std::io::Write;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use crustline_core::phrase::Entropy;
use crustline_core::record::Network;
use crustline_net::hub::HubAddress;
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::outgoing::is_public;
use crustline_net::{random, system_clock};
use crustline_node::settings::{
    HostPort, HubSettings, PanelSettings, Settings, Visibility, sign_in_listen,
};
use fs_err as fs;

use crate::distribution::Distribution;
use crate::prompt::Prompt;

/// Answers given in advance. What is missing is asked on a terminal.
#[derive(Args, Clone, Debug, Default)]
pub struct Answers {
    /// Name of the server, for people
    #[arg(long)]
    pub name: Option<String>,
    /// Identifier of the game, such as org.example.game
    #[arg(long)]
    pub game: Option<String>,
    /// Public address of the game server, such as 192.0.2.7:27015
    #[arg(long, value_name = "HOST:PORT")]
    pub address: Option<HostPort>,
    /// How many players fit on the server
    #[arg(long)]
    pub max_players: Option<u64>,
    /// Whether the server is listed. Without a terminal, the default is private
    #[arg(long)]
    pub visibility: Option<VisibilityOption>,
    /// Hub to publish to, repeatable. By default the ones of the distribution
    #[arg(long = "hub", value_name = "ADDRESS")]
    pub hubs: Vec<HubAddress>,
    /// Where to listen for players who sign in (TCP)
    #[arg(long, value_name = "ADDRESS")]
    pub listen: Option<SocketAddr>,
    /// Take over the server whose recovery phrase is in this file
    #[arg(long, value_name = "FILE", conflicts_with = "phrase_to")]
    pub phrase_from: Option<PathBuf>,
    /// Write the recovery phrase of the new server to this file. Needed without
    /// a terminal
    #[arg(long, value_name = "FILE")]
    pub phrase_to: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum VisibilityOption {
    Public,
    Private,
}

/// Makes the settings of a new server.
pub fn choose_settings(
    answers: &Answers,
    distribution: &Distribution,
    mut prompt: Option<&mut Prompt>,
) -> Result<Settings> {
    let name = match (&answers.name, &mut prompt) {
        (Some(name), _) => name.clone(),
        (None, Some(prompt)) => prompt.ask("Name of your server", None)?,
        (None, None) => return missing("--name"),
    };
    let (game, port) = match (&answers.game, &mut prompt) {
        (Some(game), _) => (game.clone(), usual_port(distribution, game)),
        (None, Some(prompt)) => choose_game(distribution, prompt)?,
        (None, None) => return missing("--game"),
    };
    let address = match (&answers.address, &mut prompt) {
        (Some(address), _) => address.clone(),
        (None, Some(prompt)) => choose_address(port, prompt)?,
        (None, None) => return missing("--address"),
    };
    let max_players = match (answers.max_players, &mut prompt) {
        (Some(number), _) => number,
        (None, Some(prompt)) => prompt.ask("How many players fit on it", None)?,
        (None, None) => return missing("--max-players"),
    };
    let visibility = match (answers.visibility, &mut prompt) {
        (Some(VisibilityOption::Public), _) => Visibility::Public,
        (Some(VisibilityOption::Private), _) => Visibility::Private,
        (None, Some(prompt)) => choose_visibility(prompt)?,
        // Nobody has agreed to publish the address.
        (None, None) => Visibility::Private,
    };
    let hubs = if answers.hubs.is_empty() {
        distribution.hubs.clone()
    } else {
        answers.hubs.clone()
    };
    Ok(Settings {
        name: Some(name),
        query: None,
        game,
        address,
        max_players,
        visibility,
        hubs,
        listen: answers.listen.unwrap_or_else(sign_in_listen),
        sign_in_address: None,
        hub: HubSettings::default(),
        panel: PanelSettings::default(),
        unknown: toml::Table::new(),
    })
}

fn missing<T>(option: &str) -> Result<T> {
    anyhow::bail!("{option} is needed, because there is no terminal to ask on")
}

fn usual_port(distribution: &Distribution, id: &str) -> Option<u16> {
    let game = distribution.games.iter().find(|game| game.id == id);
    game.map(|game| game.port)
}

fn choose_game(distribution: &Distribution, prompt: &mut Prompt) -> Result<(String, Option<u16>)> {
    const QUESTION: &str = "Identifier of the game, such as org.example.game";
    if distribution.games.is_empty() {
        return Ok((prompt.ask(QUESTION, None)?, None));
    }
    prompt.say("\nWhich game does it run?")?;
    let names = distribution.games.iter().map(|game| game.name.clone());
    let options: Vec<_> = names.chain(["Another game".into()]).collect();
    let choice = prompt.choose("Number", &options)?;
    match distribution.games.get(choice) {
        Some(game) => Ok((game.id.clone(), Some(game.port))),
        None => Ok((prompt.ask(QUESTION, None)?, None)),
    }
}

fn choose_address(port: Option<u16>, prompt: &mut Prompt) -> Result<HostPort> {
    let own = own_address();
    let public = own.filter(|address| is_public(*address));
    prompt.say("\nPlayers connect directly to your server, so they need its public address.")?;
    if let (None, Some(own)) = (public, own) {
        prompt.say(&format!(
            "This machine has only the local address {own}. Enter the address that your router\n\
             or hosting provider shows, and forward the ports of the game and of the node."
        ))?;
    }
    let default = public.map(|address| address.to_string());
    let host = prompt.ask_with("Public address or domain", default.as_deref(), |answer| {
        // The port comes separately, and would be easy to enter twice.
        let is_address = answer.parse::<IpAddr>().is_ok();
        if answer.contains([' ', '/']) || (answer.contains(':') && !is_address) {
            return Err("Please enter only an address, such as 192.0.2.7.".into());
        }
        Ok(answer.to_owned())
    })?;
    let default = port.map(|port| port.to_string());
    let port = prompt.ask_with("Port of the game server", default.as_deref(), |answer| {
        let port = answer.parse().ok().filter(|port| *port != 0);
        port.ok_or("Please enter a number from 1 to 65535.".into())
    })?;
    Ok(HostPort { host, port })
}

/// The address of this machine for connections to the internet. Nothing is
/// sent.
fn own_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    // An address for documentation, which only selects the network interface.
    socket.connect("192.0.2.1:9").ok()?;
    Some(socket.local_addr().ok()?.ip())
}

fn choose_visibility(prompt: &mut Prompt) -> Result<Visibility> {
    prompt.say("\nWho may know about your server?")?;
    let options = [
        "Public: it is listed for everybody. Its address becomes known, and this cannot be\n     \
         undone later.",
        "Private: nobody is told. Players cannot be invited yet, so for now this is only\n     \
         for preparing a server.",
    ];
    match prompt.choose("Number", &options.map(String::from))? {
        0 => Ok(Visibility::Public),
        _ => Ok(Visibility::Private),
    }
}

/// Says what will keep players from connecting.
pub fn warnings(settings: &Settings) -> Vec<String> {
    let mut warnings = Vec::new();
    if settings.visibility == Visibility::Public {
        if let Ok(address) = settings.address.host.parse()
            && !is_public(address)
        {
            warnings.push(format!(
                "{address} is not a public address, so programs of players will not use it."
            ));
        }
        if settings.hubs.is_empty() {
            warnings.push("No Hub is set, so the server is not listed anywhere.".into());
        }
    }
    warnings
}

/// Creates the identity of the server, or restores it from its phrase.
pub fn choose_identity(
    path: &Path,
    network: Network,
    answers: &Answers,
    mut prompt: Option<&mut Prompt>,
) -> Result<LocalIdentity> {
    if let Some(file) = &answers.phrase_from {
        let phrase = fs::read_to_string(file)?;
        let entropy = Entropy::from_phrase(phrase.trim())?;
        return LocalIdentity::create(path, network, &entropy, system_clock());
    }
    if answers.phrase_to.is_none()
        && let Some(prompt) = &mut prompt
    {
        prompt.say(
            "\nYour server has an identity that you own. It can move with you to another machine.",
        )?;
        let options = [
            "This is a new server",
            "Move an existing server here with its recovery phrase",
        ];
        if prompt.choose("Number", &options.map(String::from))? == 1 {
            let entropy = prompt.ask_with("Recovery phrase, 24 words", None, |answer| {
                Entropy::from_phrase(answer).map_err(|error| error.to_string())
            })?;
            return LocalIdentity::create(path, network, &entropy, system_clock());
        }
    }
    create_identity(path, network, answers.phrase_to.as_deref(), prompt)
}

/// Creates an identity after the owner has the phrase for certain.
pub fn create_identity(
    path: &Path,
    network: Network,
    phrase_to: Option<&Path>,
    prompt: Option<&mut Prompt>,
) -> Result<LocalIdentity> {
    ensure!(!path.exists(), "{} already exists", path.display());
    let entropy = new_entropy()?;
    let phrase = entropy.to_phrase();
    match (phrase_to, prompt) {
        (Some(file), _) => write_phrase(file, &phrase)?,
        (None, Some(prompt)) => show_phrase(&phrase, prompt)?,
        (None, None) => return missing("--phrase-to"),
    }
    LocalIdentity::create(path, network, &entropy, system_clock())
}

fn show_phrase(phrase: &str, prompt: &mut Prompt) -> Result<()> {
    let words: Vec<_> = phrase.split(' ').collect();
    prompt.say("\nRecovery phrase:\n")?;
    for (row, chunk) in words.chunks(4).enumerate() {
        let numbered = chunk.iter().enumerate();
        let line: String = numbered
            .map(|(column, word)| format!("{:4}. {word:<10}", row * 4 + column + 1))
            .collect();
        prompt.say(line.trim_end())?;
    }
    prompt.say(
        "\nWrite it down on paper and keep it secret. It is shown only now and stored nowhere.\n\
         Without it, the server cannot move to another machine. Whoever has it owns the server.\n",
    )?;
    let [number] = random::<1>()?;
    let index = usize::from(number) % words.len();
    let question = format!("To make sure that you have it, enter word {}", index + 1);
    prompt.ask_with(&question, None, |answer| {
        if answer.eq_ignore_ascii_case(words[index]) {
            Ok(())
        } else {
            Err("This is another word. Please look at your notes.".into())
        }
    })
}

/// Never replaces a file: it could hold the phrase of another server.
fn write_phrase(path: &Path, phrase: &str) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use fs_err::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .context("cannot write the recovery phrase")?;
    writeln!(file, "{phrase}")?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distribution() -> Distribution {
        let text = format!(
            r#"
            name = "Test"
            network = "0011223344556677"
            repo_id = "{}"
            hubs = ["https://192.0.2.1:8443"]
            [[games]]
            id = "org.example.game"
            name = "Example Game"
            port = 27015
            "#,
            "00".repeat(32)
        );
        toml::from_str(&text).unwrap()
    }

    fn ask(input: &str) -> (Result<Settings>, String) {
        let (mut input, mut output) = (input.as_bytes(), Vec::new());
        let mut prompt = Prompt::new(&mut input, &mut output);
        let settings = choose_settings(&Answers::default(), &distribution(), Some(&mut prompt));
        (settings, String::from_utf8(output).unwrap())
    }

    #[test]
    fn the_questions_lead_to_settings() {
        let (settings, _) = ask("My server\n1\n198.51.100.7\n\n50\n1\n");
        let settings = settings.unwrap();
        assert_eq!(settings.name.as_deref(), Some("My server"));
        assert_eq!(settings.game, "org.example.game");
        assert_eq!(settings.address.to_string(), "198.51.100.7:27015");
        assert_eq!(settings.max_players, 50);
        assert_eq!(settings.visibility, Visibility::Public);
        assert_eq!(settings.hubs, distribution().hubs);
        assert!(!settings.hub.enabled);
    }

    #[test]
    fn another_game_and_wrong_answers() {
        let input = "Name\n2\norg.example.other\n\
                     198.51.100.7:7777\nplay.example.org\n0\n7777\nmany\n9\n2\n";
        let (settings, output) = ask(input);
        let settings = settings.unwrap();
        assert_eq!(settings.game, "org.example.other");
        assert_eq!(settings.address.to_string(), "play.example.org:7777");
        assert_eq!(settings.max_players, 9);
        assert_eq!(settings.visibility, Visibility::Private);
        assert!(output.contains("enter only an address"), "{output}");
    }

    #[test]
    fn an_input_that_ends_is_an_error() {
        assert!(ask("Name\n").0.is_err());
    }

    #[test]
    fn without_a_terminal_the_server_is_private() {
        let mut answers = Answers {
            name: Some("Name".into()),
            game: Some("org.example.game".into()),
            address: Some("198.51.100.7:27015".parse().unwrap()),
            max_players: Some(50),
            ..Answers::default()
        };
        let settings = choose_settings(&answers, &distribution(), None).unwrap();
        assert_eq!(settings.visibility, Visibility::Private);
        answers.name = None;
        let error = choose_settings(&answers, &distribution(), None).unwrap_err();
        assert!(error.to_string().contains("--name"));
    }

    #[test]
    fn a_file_with_a_phrase_is_never_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("phrase");
        let network = Network([0; 8]);
        let first = directory.path().join("first");
        let created = create_identity(&first, network, Some(&file), None).unwrap();
        let second = directory.path().join("second");
        assert!(create_identity(&second, network, Some(&file), None).is_err());
        assert!(!second.exists());

        let answers = Answers {
            phrase_from: Some(file),
            ..Answers::default()
        };
        let restored = choose_identity(&second, network, &answers, None).unwrap();
        assert_eq!(restored.id(), created.id());
    }
}
