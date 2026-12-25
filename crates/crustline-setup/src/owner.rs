//! What only the owner can decide: the settings and the identity of the server.

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use clap::{Args, ValueEnum};
use crustline_core::phrase::Entropy;
use crustline_core::record::Network;
use crustline_net::hub::HubAddress;
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::outgoing::is_public;
use crustline_net::{random, system_clock};
use crustline_node::query::{Query, Timing};
use crustline_node::settings::{
    HostPort, HubSettings, LocalApiSettings, PUBLISH_TO, PanelSettings, QuerySettings, Settings,
    Visibility, parse_encoding, sign_in_listen,
};
use crustline_node::updates::{Mode, UpdateSettings, Urgent, Window, WithPlayers};
use crustline_relay::address::RelayAddress;
use encoding_rs::Encoding;
use fs_err as fs;

use crate::distribution::Distribution;
use crate::node::block_on;
use crate::prompt::Prompt;

/// The usual encodings of game servers that do not use UTF-8.
const LATIN: &Encoding = encoding_rs::WINDOWS_1252;
const CYRILLIC: &Encoding = encoding_rs::WINDOWS_1251;

/// Answers given in advance. What is missing is asked on a terminal.
#[derive(Args, Clone, Debug, Default)]
pub struct Answers {
    /// Name of the server, for people. Not needed if the game can be asked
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
    /// Where the game answers the SA-MP query protocol, such as 127.0.0.1:7777.
    /// The name and the players then come from there
    #[arg(long, value_name = "HOST:PORT", conflicts_with = "max_players")]
    pub query: Option<HostPort>,
    /// Encoding of the name from the game if it is not UTF-8, for example
    /// windows-1251 for Cyrillic letters
    #[arg(long, value_name = "NAME", value_parser = parse_encoding)]
    pub query_encoding: Option<&'static Encoding>,
    /// Whether the server is listed. Without a terminal, the default is private
    #[arg(long)]
    pub visibility: Option<VisibilityOption>,
    /// Relay that hides the address of the server, such as
    /// relay.example.org:7445#RELAYID. Repeatable. Then --address is where this
    /// machine reaches the game, such as 127.0.0.1:27015
    #[arg(long = "relay", value_name = "ADDRESS", conflicts_with = "visibility")]
    pub relays: Vec<RelayAddress>,
    /// Hub to publish to, repeatable. By default the ones of the distribution
    #[arg(long = "hub", value_name = "ADDRESS")]
    pub hubs: Vec<HubAddress>,
    /// Where to listen for players who sign in (TCP)
    #[arg(long, value_name = "ADDRESS")]
    pub listen: Option<SocketAddr>,
    /// Which updates are installed without you. By default regular releases
    /// after 3 days, and urgent ones as the next two options say
    #[arg(long, value_name = "MODE")]
    pub updates: Option<Mode>,
    /// When to install a mandatory release. Needed without a terminal
    #[arg(long, value_name = "WHEN")]
    pub mandatory_policy: Option<Urgent>,
    /// When to install a critical release. Needed without a terminal
    #[arg(long, value_name = "WHEN")]
    pub critical_policy: Option<Urgent>,
    /// Whether to update while players are there: never, below:NUMBER or
    /// allowed. If the node cannot see the players, never means not at all
    #[arg(long, value_name = "RULE")]
    pub update_with_players: Option<WithPlayers>,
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
    let game = match (&answers.game, &mut prompt) {
        (Some(game), _) => game.clone(),
        (None, Some(prompt)) => choose_game(distribution, prompt)?,
        (None, None) => return missing("--game"),
    };
    let known = distribution.games.iter().find(|known| known.id == game);
    let port = known.map(|known| known.port);
    let address = match (&answers.address, &mut prompt) {
        (Some(address), _) => address.clone(),
        (None, Some(prompt)) => choose_address(port, prompt)?,
        (None, None) => return missing("--address"),
    };
    let can_be_asked = known.is_some_and(|known| known.query) && answers.name.is_none();
    let query = if can_be_asked || answers.query.is_some() {
        Some(choose_query(answers, address.port, prompt.as_deref_mut())?)
    } else {
        None
    };
    let name = match (&answers.name, &mut prompt) {
        (Some(name), _) => Some(name.clone()),
        (None, _) if query.is_some() => None,
        (None, Some(prompt)) => Some(prompt.ask("Name of your server", None)?),
        (None, None) => return missing("--name"),
    };
    let max_players = match (answers.max_players, &mut prompt) {
        // The game says how many there are.
        _ if query.is_some() => 0,
        (Some(number), _) => number,
        (None, Some(prompt)) => prompt.ask("How many players fit on it", None)?,
        (None, None) => return missing("--max-players"),
    };
    let visibility = match (answers.visibility, &mut prompt) {
        (Some(VisibilityOption::Public), _) => Visibility::Public,
        (Some(VisibilityOption::Private), _) => Visibility::Private,
        (None, _) if !answers.relays.is_empty() => Visibility::Protected,
        (None, Some(prompt)) => choose_visibility(prompt)?,
        // Nobody has agreed to publish the address.
        (None, None) => Visibility::Private,
    };
    let relays = match visibility {
        Visibility::Protected => answers.relays.clone(),
        Visibility::Public | Visibility::Private => Vec::new(),
    };
    let hubs = if answers.hubs.is_empty() {
        distribution.hubs.clone()
    } else {
        answers.hubs.clone()
    };
    Ok(Settings {
        name,
        query,
        game,
        address,
        max_players,
        visibility,
        hubs,
        relays,
        publish_to: PUBLISH_TO,
        listen: answers.listen.unwrap_or_else(sign_in_listen),
        sign_in_address: None,
        hub: HubSettings::default(),
        panel: PanelSettings::default(),
        update: None,
        local_api: LocalApiSettings::default(),
        unknown: toml::Table::new(),
    })
}

fn missing<T>(option: &str) -> Result<T> {
    anyhow::bail!("{option} is needed, because there is no terminal to ask on")
}

fn choose_game(distribution: &Distribution, prompt: &mut Prompt) -> Result<String> {
    const QUESTION: &str = "Identifier of the game, such as org.example.game";
    if distribution.games.is_empty() {
        return prompt.ask(QUESTION, None);
    }
    prompt.say("\nWhich game does it run?")?;
    let names = distribution.games.iter().map(|game| game.name.clone());
    let options: Vec<_> = names.chain(["Another game".into()]).collect();
    let choice = prompt.choose("Number", &options)?;
    match distribution.games.get(choice) {
        Some(game) => Ok(game.id.clone()),
        None => prompt.ask(QUESTION, None),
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

/// Finds out how to ask the game, by asking it.
fn choose_query(
    answers: &Answers,
    port: u16,
    prompt: Option<&mut Prompt>,
) -> Result<QuerySettings> {
    let local = || HostPort {
        host: Ipv4Addr::LOCALHOST.to_string(),
        port,
    };
    let mut address = answers.query.clone().unwrap_or_else(local);
    let Some(prompt) = prompt else {
        let encoding = answers.query_encoding.unwrap_or(LATIN);
        return Ok(query_settings(address, encoding));
    };
    prompt.say("\nThe name and the number of players come from your game server.")?;
    loop {
        if let Ok(latin) = ask_name(&address, LATIN)
            && let Ok(cyrillic) = ask_name(&address, CYRILLIC)
        {
            let encoding = match answers.query_encoding {
                Some(encoding) => encoding,
                None if latin == cyrillic => {
                    prompt.say(&format!("It answers: {latin}"))?;
                    LATIN
                }
                None => {
                    prompt.say("It answers. Which of these is its name?")?;
                    [LATIN, CYRILLIC][prompt.choose("Number", &[latin, cyrillic])?]
                }
            };
            return Ok(query_settings(address, encoding));
        }
        prompt.say(&format!(
            "It does not answer at {address}. Is it running, and does it allow queries?"
        ))?;
        let options = [
            "Try again",
            "It is at another address",
            "Go on, I will start it later",
        ];
        match prompt.choose("Number", &options.map(String::from))? {
            0 => {}
            1 => address = prompt.ask("Address of the game for this machine, HOST:PORT", None)?,
            _ => break,
        }
    }
    let encoding = match answers.query_encoding {
        Some(encoding) => encoding,
        None => {
            prompt.say("Which letters does the name of the server have?")?;
            let options = ["Latin", "Cyrillic"].map(String::from);
            [LATIN, CYRILLIC][prompt.choose("Number", &options)?]
        }
    };
    Ok(query_settings(address, encoding))
}

fn query_settings(address: HostPort, encoding: &'static Encoding) -> QuerySettings {
    QuerySettings {
        address,
        encoding,
        unknown: toml::Table::new(),
    }
}

/// Asks when updates are installed. `sees_players` is whether the game tells
/// the node how many there are.
pub fn choose_updates(
    answers: &Answers,
    sees_players: bool,
    mut prompt: Option<&mut Prompt>,
) -> Result<UpdateSettings> {
    let window = Window::default();
    let mode = match (answers.updates, &mut prompt) {
        (Some(mode), _) => mode,
        (None, Some(prompt)) => {
            prompt.say("\nWhen should new versions be installed?")?;
            let options = [
                format!(
                    "By themselves: 3 days after they appear, during {window}, and while nobody\n     \
                     plays."
                ),
                "Only when I say so. You are asked about urgent ones next.".into(),
            ];
            match prompt.choose("Number", &options)? {
                0 => Mode::AutoDelayed,
                _ => Mode::AutoSecurity,
            }
        }
        (None, None) => Mode::AutoDelayed,
    };
    let mut choose = |answer: Option<Urgent>, option: &str, question: &str| {
        let Some(prompt) = &mut prompt else {
            return answer.map_or_else(|| missing(option), Ok);
        };
        if let Some(answer) = answer {
            return Ok(answer);
        }
        prompt.say(question)?;
        let options = [
            "Install it at once.".into(),
            format!("Install it during {window}."),
            "Only tell me. I install it myself.".into(),
        ];
        let choices = [Urgent::Auto, Urgent::Window, Urgent::Notify];
        Ok(choices[prompt.choose("Number", &options)?])
    };
    let critical = choose(
        answers.critical_policy,
        "--critical-policy",
        "\nA critical release closes a security hole. It needs more signatures than others.\n\
         What should happen when there is one?",
    )?;
    let mandatory = choose(
        answers.mandatory_policy,
        "--mandatory-policy",
        "\nA mandatory release is needed to stay compatible with other servers and Hubs. Your\n\
         node goes on without it, but may stop understanding them later. What should happen\n\
         when there is one?",
    )?;
    let is_automatic = mode == Mode::AutoDelayed
        || (mode == Mode::AutoSecurity && [critical, mandatory] != [Urgent::Notify; 2]);
    let with_players = match (answers.update_with_players, prompt) {
        (Some(rule), _) => rule,
        (None, Some(prompt)) if is_automatic && !sees_players => {
            prompt.say(
                "\nThe node cannot see whether somebody plays on your server. An update interrupts\n\
                 only new sign-ins, for some seconds. The game goes on.",
            )?;
            let options = [
                "Update without knowing whether somebody plays.",
                "Never update by itself. I install all updates myself.",
            ];
            match prompt.choose("Number", &options.map(String::from))? {
                0 => WithPlayers::Allowed,
                _ => WithPlayers::Never,
            }
        }
        _ => WithPlayers::default(),
    };
    Ok(UpdateSettings {
        mode,
        delay_days: 3,
        window,
        with_players,
        mandatory,
        critical,
        unknown: toml::Table::new(),
    })
}

/// The name of the game server, read in one of the possible encodings.
fn ask_name(address: &HostPort, encoding: &'static Encoding) -> Result<String> {
    let query = Query {
        host: address.host.clone(),
        port: address.port,
        name: None,
        encoding,
        timing: Timing::default(),
    };
    Ok(block_on(query.ask())?.name)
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
    if let Some(update) = &settings.update
        && settings.query.is_none()
        && update.with_players != WithPlayers::Allowed
        && matches!(update.mode, Mode::AutoDelayed | Mode::AutoSecurity)
    {
        warnings.push(
            "The node cannot see whether somebody plays, so no update is installed by itself.\n\
             To allow it, set with_players = \"allowed\" in the [update] settings."
                .into(),
        );
    }
    if settings.visibility == Visibility::Protected {
        let is_open = |address: IpAddr| address.is_unspecified() || is_public(address);
        if settings.address.host.parse().is_ok_and(is_open) {
            warnings.push(format!(
                "Let the game listen only on 127.0.0.1 and set address = \"127.0.0.1:{}\".\n\
                 As long as others reach it at {}, they can find out where the server is.",
                settings.address.port, settings.address
            ));
        }
        if settings.hubs.is_empty() {
            warnings.push("No Hub is set, so the server is not listed anywhere.".into());
        }
    }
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
            [[games]]
            id = "org.example.asked"
            name = "Asked Game"
            port = 7777
            query = true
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
        let (settings, _) = ask("1\n198.51.100.7\n\nMy server\n50\n1\n");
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
        let input = "3\norg.example.other\n\
                     198.51.100.7:7777\nplay.example.org\n0\n7777\nName\nmany\n9\n2\n";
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
        assert!(ask("1\n").0.is_err());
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

    fn ask_updates(input: &str, sees_players: bool) -> (UpdateSettings, String) {
        let (mut input, mut output) = (input.as_bytes(), Vec::new());
        let mut prompt = Prompt::new(&mut input, &mut output);
        let settings = choose_updates(&Answers::default(), sees_players, Some(&mut prompt));
        (settings.unwrap(), String::from_utf8(output).unwrap())
    }

    #[test]
    fn the_owner_chooses_when_to_update() {
        let (settings, output) = ask_updates("1\n1\n2\n", true);
        assert_eq!(settings.mode, Mode::AutoDelayed);
        assert_eq!(settings.critical, Urgent::Auto);
        assert_eq!(settings.mandatory, Urgent::Window);
        assert_eq!(settings.with_players, WithPlayers::Never);
        assert!(!output.contains("cannot see"), "{output}");

        let (settings, _) = ask_updates("2\n2\n3\n1\n", false);
        assert_eq!(settings.mode, Mode::AutoSecurity);
        assert_eq!(settings.with_players, WithPlayers::Allowed);
        // There is nothing left to ask about.
        let (settings, _) = ask_updates("2\n3\n3\n", false);
        assert_eq!(settings.with_players, WithPlayers::Never);
    }

    #[test]
    fn without_a_terminal_urgent_updates_need_an_answer() {
        let mut answers = Answers {
            critical_policy: Some(Urgent::Auto),
            ..Answers::default()
        };
        let error = choose_updates(&answers, true, None).unwrap_err();
        assert!(error.to_string().contains("--mandatory-policy"), "{error}");
        answers.mandatory_policy = Some(Urgent::Notify);
        let settings = choose_updates(&answers, true, None).unwrap();
        assert_eq!(settings.mode, Mode::AutoDelayed);
        assert_eq!(settings.mandatory, Urgent::Notify);
    }

    /// A game that answers with this name. Returns its port.
    fn start_game(name: &'static [u8]) -> u16 {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut question = [0; 11];
            while let Ok((_, sender)) = socket.recv_from(&mut question) {
                let mut answer = question.to_vec();
                answer.extend([0, 3, 0, 50, 0]);
                answer.extend((name.len() as u32).to_le_bytes());
                answer.extend(name);
                socket.send_to(&answer, sender).unwrap();
            }
        });
        port
    }

    #[test]
    fn a_game_that_answers_needs_no_name() {
        let port = start_game(b"My server");
        let (settings, output) = ask(&format!("2\n198.51.100.7\n{port}\n1\n"));
        let settings = settings.unwrap();
        assert_eq!(settings.name, None);
        assert_eq!(settings.address.port, port);
        let query = settings.query.unwrap();
        assert_eq!(query.address.to_string(), format!("127.0.0.1:{port}"));
        assert!(output.contains("It answers: My server"), "{output}");
    }

    #[test]
    fn the_owner_recognizes_the_encoding() {
        let port = start_game(b"\xcc\xee\xf1\xea\xe2\xe0");
        let (settings, output) = ask(&format!("2\n198.51.100.7\n{port}\n2\n1\n"));
        assert!(output.contains("2. Москва"), "{output}");
        assert_eq!(settings.unwrap().query.unwrap().encoding, CYRILLIC);
    }

    #[test]
    fn a_game_can_be_silent_or_elsewhere() {
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let silent_port = silent.local_addr().unwrap().port();
        let port = start_game(b"Elsewhere");
        let start = format!("2\n198.51.100.7\n{silent_port}\n");
        let (settings, _) = ask(&format!("{start}2\n127.0.0.1:{port}\n1\n"));
        assert_eq!(settings.unwrap().query.unwrap().address.port, port);
        let (settings, _) = ask(&format!("{start}3\n2\n1\n"));
        let query = settings.unwrap().query.unwrap();
        assert_eq!(
            (query.address.port, query.encoding),
            (silent_port, CYRILLIC)
        );
    }

    #[test]
    fn without_a_terminal_the_game_is_expected_on_this_machine() {
        let answers = Answers {
            game: Some("org.example.asked".into()),
            address: Some("198.51.100.7:7778".parse().unwrap()),
            ..Answers::default()
        };
        let settings = choose_settings(&answers, &distribution(), None).unwrap();
        assert_eq!(
            settings.query.unwrap().address.to_string(),
            "127.0.0.1:7778"
        );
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
