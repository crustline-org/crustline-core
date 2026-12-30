//! An installation without questions: it finds the game servers on this machine,
//! connects them and hands everything else over to a panel on another machine.
//!
//! The files of the game server belong to another account, which could have put
//! links in their place. So they are read and written as that account, never as
//! the administrator.

use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use crustline_net::outgoing::is_public;
use crustline_node::adapters::{Adapters, Right};
use crustline_node::home::Home;
use crustline_node::remote;
use crustline_node::settings::{
    CertificateSettings, DoorSettings, HostPort, RemotePanelSettings, Settings,
};
use crustline_node::updates::{UpdateSettings, WithPlayers};
use fs_err as fs;
use toml_edit::{DocumentMut, Item, Table, value};

use crate::guide::{Found, Guide, Restart, Step};
use crate::launch;
use crate::node::block_on;
use crate::owner::{Answers, VisibilityOption, own_address};
use crate::prompt::Prompt;
use crate::restart;

const GAME: &str = "app.fastermp";
const GAME_NAME: &str = "FasterMP";
const PROGRAM: &str = "sixm-server";
const PORT: u16 = 30120;
const SETTINGS: &str = "server.toml";
const CERTIFICATE: &str = "sixm-server.cert";
/// The name in every certificate of the game.
const CERTIFICATE_NAME: &str = "sixm";
/// Beside the settings of the node. Its service cannot read other directories.
const CERTIFICATE_COPY: &str = "game.cert";
const BACKUP: &str = "server.toml.before-crustline";
const ADAPTER: &str = "fastermp";
const MAX_PLAYERS: u64 = 64;
/// A small part of a game server, which it runs as a script.
const RESOURCE: [(&str, &str); 3] = [
    (
        "resource.toml",
        include_str!("../../../adapters/fastermp/crustline/resource.toml"),
    ),
    (
        "server.luau",
        include_str!("../../../adapters/fastermp/crustline/server.luau"),
    ),
    (
        "client.luau",
        include_str!("../../../adapters/fastermp/crustline/client.luau"),
    ),
];
const PHRASE: &str = "recovery-phrase.txt";
/// For the first connection to the panel.
const PATIENCE: Duration = Duration::from_secs(40);
/// Until the owner has started the game server.
const WAIT_FOR_GAME: Duration = Duration::from_secs(60 * 60);
const MAX_NODES: u16 = 50;

#[derive(Args, Default)]
pub struct Automatic {
    /// Find the game server on this machine, connect it and ask nothing. So far
    /// only for FasterMP on Linux
    #[arg(long, requires = "remote_panel")]
    pub auto: bool,
    /// Let this panel on another machine manage the server, such as
    /// https://panel.example. Whoever runs it can ban players here
    #[arg(long, value_name = "ADDRESS", requires = "auto")]
    pub remote_panel: Option<String>,
    /// Directory of the game server, if it is not running or there are several
    #[arg(long, value_name = "DIRECTORY", requires = "auto")]
    pub server: Option<PathBuf>,
    /// Code of the page in the panel that shows how the installation goes and
    /// asks the questions. Whoever has that page manages the server
    #[arg(long, value_name = "CODE", requires = "remote_panel")]
    pub code: Option<String>,
}

/// The account that owns the files of the game server.
struct Owner {
    #[cfg(unix)]
    user: u32,
    #[cfg(unix)]
    group: u32,
}

pub struct GameServer {
    directory: PathBuf,
    owner: Owner,
    settings: DocumentMut,
    panel: String,
    /// The service of the system that runs it, if there is one.
    pub service: Option<String>,
    /// Whether it has to start again to know what [`GameServer::connect`] did.
    pub needs_restart: bool,
}

/// A process of the game server.
struct Running {
    directory: PathBuf,
    service: Option<String>,
}

impl Automatic {
    fn panel(&self) -> Result<String> {
        let panel = self.remote_panel.as_deref().context("--remote-panel")?;
        remote::origin(panel).context("the address of the panel")
    }

    /// The page that the owner has open, if the command has its code.
    pub fn guide(&self) -> Result<Option<Guide>> {
        let code = self.code.as_deref();
        code.map(|code| Guide::new(self.panel()?, code)).transpose()
    }

    /// Finds the game servers to connect. Changes nothing yet.
    pub fn find(
        &self,
        prompt: Option<&mut Prompt>,
        guide: Option<&mut Guide>,
    ) -> Result<Vec<GameServer>> {
        let panel = self.panel()?;
        let mut found = match &self.server {
            Some(directory) => {
                let directory = fs::canonicalize(directory)?;
                let mut running = running().unwrap_or_default().into_iter();
                let known = running.find(|server| server.directory == directory);
                vec![known.unwrap_or(Running {
                    directory,
                    service: None,
                })]
            }
            None => running()?,
        };
        let servers = match guide {
            Some(guide) => {
                if found.is_empty() {
                    println!("No {GAME_NAME} server is running. Start it, this goes on by itself.");
                    found = wait_for_game(guide)?;
                }
                let servers = open(found, &panel)?;
                guide.servers = servers.iter().map(GameServer::found).collect();
                match servers.len() {
                    1 => servers,
                    _ => {
                        println!("Several game servers are running. Choose in the browser.");
                        let chosen = guide.choose().context("nobody chose a game server")?;
                        let servers: Vec<_> = pick(servers, &chosen);
                        guide.servers = pick(std::mem::take(&mut guide.servers), &chosen);
                        servers
                    }
                }
            }
            None => open(vec![choose(found, prompt)?], &panel)?,
        };
        for server in &servers {
            done(&format!(
                "Found {GAME_NAME} in {}, port {}",
                server.directory.display(),
                server.port()
            ));
        }
        Ok(servers)
    }
}

fn open(found: Vec<Running>, panel: &str) -> Result<Vec<GameServer>> {
    let servers = found.into_iter().map(|running| {
        let mut server = GameServer::open(running.directory, panel.into())?;
        server.service = running.service;
        Ok(server)
    });
    servers.collect()
}

fn pick<T>(list: Vec<T>, chosen: &[usize]) -> Vec<T> {
    let list = list.into_iter().enumerate();
    let list = list.filter(|(number, _)| chosen.contains(number));
    list.map(|(_, item)| item).collect()
}

fn wait_for_game(guide: &mut Guide) -> Result<Vec<Running>> {
    let start = Instant::now();
    guide.tell(Step::NoGame);
    while start.elapsed() < WAIT_FOR_GAME {
        sleep(Duration::from_secs(2));
        // Its certificate is there a moment after its first start.
        let found = running()?;
        if !found.is_empty()
            && found
                .iter()
                .all(|it| it.directory.join(CERTIFICATE).exists())
        {
            return Ok(found);
        }
        if start.elapsed().as_secs() % 60 < 2 {
            guide.tell(Step::NoGame);
        }
    }
    bail!("the game server did not start. Start it and run this again")
}

/// One step that the owner may want to know of.
pub fn done(what: &str) {
    println!("✓ {what}");
}

fn choose(mut found: Vec<Running>, prompt: Option<&mut Prompt>) -> Result<Running> {
    match (found.len(), prompt) {
        (0, _) => bail!(
            "no {GAME_NAME} server is running on this machine. Start it and run this again, or \
             name its directory with --server"
        ),
        (1, _) => {}
        (_, Some(prompt)) => {
            prompt.say("Several game servers are running. Which one do you want to connect?")?;
            let names: Vec<_> = found
                .iter()
                .map(|server| server.directory.display().to_string())
                .collect();
            return Ok(found.swap_remove(prompt.choose("Number", &names)?));
        }
        (_, None) => {
            let names: Vec<_> = found
                .iter()
                .map(|server| server.directory.display().to_string())
                .collect();
            bail!(
                "several game servers are running, so name one with --server:\n  {}",
                names.join("\n  ")
            );
        }
    }
    Ok(found.remove(0))
}

/// The game servers that run now.
fn running() -> Result<Vec<Running>> {
    ensure!(
        cfg!(target_os = "linux"),
        "this works only on Linux so far; run `crustline-setup install` without --auto"
    );
    let own_root = fs::read_link("/proc/self/root")?;
    let mut found = Vec::new();
    let mut is_in_container = false;
    for entry in fs::read_dir("/proc")? {
        let process = entry?.path();
        // Those that have just ended, and everything that is not a process.
        let Ok(program) = std::fs::read_link(process.join("exe")) else {
            continue;
        };
        let name = program.file_name().and_then(|name| name.to_str());
        if !name.is_some_and(|name| name.starts_with(PROGRAM)) {
            continue;
        }
        let is_here = std::fs::read_link(process.join("root")).is_ok_and(|root| root == own_root)
            && std::fs::read_link(process.join("ns/mnt")).ok()
                == std::fs::read_link("/proc/self/ns/mnt").ok();
        let Ok(directory) = std::fs::read_link(process.join("cwd")) else {
            continue;
        };
        // A service of the system may have a view of its own on the same files.
        if is_here || directory.join(CERTIFICATE).exists() {
            found.push(Running {
                directory,
                service: restart::service_of(&process),
            });
        } else {
            is_in_container = true;
        }
    }
    found.sort_by(|a, b| a.directory.cmp(&b.directory));
    found.dedup_by(|a, b| a.directory == b.directory);
    ensure!(
        !found.is_empty() || !is_in_container,
        "the game server runs in a container. Name the directory with its {SETTINGS} on this \
         machine with --server"
    );
    Ok(found)
}

impl Owner {
    #[cfg(unix)]
    fn run(&self, script: &str, file: &Path, input: Option<&[u8]>) -> Result<Vec<u8>> {
        use std::io::Write;
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        let mut child = Command::new("/bin/sh")
            .args(["-c", script, "sh"])
            .arg(file)
            .uid(self.user)
            .gid(self.group)
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("it is piped");
        // A script that has failed reads nothing. Its status says more.
        let _ = stdin.write_all(input.unwrap_or_default());
        drop(stdin);
        let output = child.wait_with_output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(output.stdout)
    }

    #[cfg(windows)]
    fn run(&self, _: &str, _: &Path, _: Option<&[u8]>) -> Result<Vec<u8>> {
        bail!("this works only on Linux so far")
    }

    fn read(&self, file: &Path) -> Result<Vec<u8>> {
        self.run("exec cat -- \"$1\"", file, None)
            .with_context(|| format!("cannot read {}", file.display()))
    }

    /// An existing file keeps its rights, a new one is private.
    fn write(&self, file: &Path, content: &[u8]) -> Result<()> {
        self.run("umask 077 && exec cat > \"$1\"", file, Some(content))
            .map(drop)
            .with_context(|| format!("cannot write {}", file.display()))
    }
}

impl GameServer {
    fn open(directory: PathBuf, panel: String) -> Result<Self> {
        #[cfg(unix)]
        let owner = {
            use std::os::unix::fs::MetadataExt;
            let metadata = fs::metadata(&directory)?;
            Owner {
                user: metadata.uid(),
                group: metadata.gid(),
            }
        };
        #[cfg(windows)]
        let owner = Owner {};
        let file = directory.join(SETTINGS);
        let settings = if file.exists() {
            let text = String::from_utf8(owner.read(&file)?);
            let text = text.with_context(|| format!("{} is not text", file.display()))?;
            let parsed = text.parse::<DocumentMut>();
            parsed.with_context(|| format!("{} has a mistake", file.display()))?
        } else {
            DocumentMut::new()
        };
        ensure!(
            directory.join(CERTIFICATE).exists(),
            "there is no {CERTIFICATE} in {}. The server makes it at its first start, so start it \
             once and run this again",
            directory.display()
        );
        Ok(Self {
            directory,
            owner,
            settings,
            panel,
            service: None,
            needs_restart: false,
        })
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.settings.get(key)?.as_str()
    }

    /// What the server says about itself in the list of the game.
    fn listed(&self, key: &str) -> Option<&str> {
        self.settings.get("list")?.get(key)?.as_str()
    }

    fn port(&self) -> u16 {
        let port = |address: &str| address.rsplit(':').next()?.parse().ok();
        self.text("bind").and_then(port).unwrap_or(PORT)
    }

    fn max_players(&self) -> u64 {
        let number = self.settings.get("max_players").and_then(Item::as_integer);
        let number = number.and_then(|number| u64::try_from(number).ok());
        number.filter(|number| *number > 0).unwrap_or(MAX_PLAYERS)
    }

    /// The name in the list of the game.
    fn name(&self) -> String {
        let name = self.listed("name").map(str::trim);
        let name = name.filter(|name| !name.is_empty());
        name.unwrap_or("FasterMP server").into()
    }

    fn found(&self) -> Found {
        Found::new(
            self.name(),
            &self.directory,
            self.port(),
            self.max_players(),
        )
    }

    /// The directory of its node: the one that it already has, or a free one
    /// beside `first`.
    pub fn home(&self, first: &Home) -> Result<Home> {
        let homes = (1..=MAX_NODES).map(|number| match number {
            1 => first.clone(),
            _ => Home::new(first.path().with_file_name(format!("crustline-{number}"))),
        });
        let (taken, free): (Vec<_>, Vec<_>) = homes.partition(|home| home.settings().exists());
        let node = self.convar("crustline_node").and_then(Item::as_str);
        let mut on_same_port = None;
        for home in taken {
            let settings = Settings::load(&home.settings())?;
            if settings.game != GAME {
                continue;
            }
            if node == Some(&format!("http://{}", settings.local_api.listen)) {
                return Ok(home);
            }
            if settings.address.port == self.port() {
                on_same_port = Some(home);
            }
        }
        if let Some(home) = on_same_port {
            return Ok(home);
        }
        // A second node would take the game server away from the first one, and
        // with it the identity that players and the Hubs know.
        if let Some(node) = node
            && is_answered(node)
        {
            bail!(
                "{} already uses the node at {node}, which is not in {}. Nothing was changed. \
                 Name the directory of that node in CRUSTLINE_ROOT, or remove crustline_node \
                 from {SETTINGS} to give the server a new identity",
                self.directory.display(),
                first.path().display()
            );
        }
        let home = free.into_iter().find(is_free);
        home.context("there is no free directory for the node on this machine")
    }

    /// By themselves at night. The game goes on during an update.
    pub fn updates(&self) -> Option<UpdateSettings> {
        Some(UpdateSettings {
            with_players: WithPlayers::Allowed,
            ..UpdateSettings::default()
        })
    }

    /// Fills in what the owner has not said on the command line.
    pub fn answer(&self, given: &Answers, home: &Home) -> Result<Answers> {
        let mut answers = given.clone();
        answers.game = Some(GAME.into());
        answers.name.get_or_insert_with(|| self.name());
        answers.max_players.get_or_insert(self.max_players());
        // The owner decides in the panel when the address becomes known.
        answers.visibility.get_or_insert(VisibilityOption::Private);
        if answers.address.is_none() && !home.settings().exists() {
            // Its owner may have named the address for the list of the game.
            let named = self.listed("public").and_then(|text| text.parse().ok());
            answers.address = Some(match named {
                Some(address) => address,
                None => HostPort {
                    host: self.public_address()?.to_string(),
                    port: self.port(),
                },
            });
        }
        if answers.phrase_from.is_none() && answers.phrase_to.is_none() {
            answers.phrase_to = Some(phrase_file(home));
        }
        Ok(answers)
    }

    /// Machines of some providers know only an address of the inner network.
    fn public_address(&self) -> Result<IpAddr> {
        if let Some(own) = own_address().filter(|address| is_public(*address)) {
            return Ok(own);
        }
        let seen = block_on(remote::seen_address(&self.panel));
        let seen = seen.ok().flatten().filter(|address| is_public(*address));
        seen.context(
            "the public address of this machine is not known; add it with --address HOST:PORT",
        )
    }

    /// Lets the node and the game server work together. The node must not run.
    pub fn connect(&mut self, home: &Home, settings: &mut Settings) -> Result<()> {
        let certificate = self.owner.read(&self.directory.join(CERTIFICATE))?;
        let copy = home.settings().with_file_name(CERTIFICATE_COPY);
        fs::write(copy, certificate)?;
        settings.game_certificate = Some(CertificateSettings {
            file: CERTIFICATE_COPY.into(),
            name: CERTIFICATE_NAME.into(),
            unknown: toml::Table::new(),
        });
        settings.door.get_or_insert_with(DoorSettings::default);
        settings.remote_panel = Some(RemotePanelSettings {
            address: self.panel.clone(),
            unknown: toml::Table::new(),
        });
        settings.check()?;

        let mut adapters = Adapters::load(&home.adapters())?;
        let present = self.convar("crustline_token").and_then(Item::as_str);
        let is_known = present.is_some_and(|token| adapters.find(token).is_some());
        let token = if is_known {
            None
        } else {
            adapters.remove(ADAPTER);
            let rights = [Right::Status, Right::Auth, Right::Bans];
            Some(adapters.add(ADAPTER, rights)?)
        };
        self.needs_restart = !self.directory.join("resources/crustline").exists();
        self.add_resource()?;
        let node = settings.local_api.listen.to_string();
        if self.change_settings(token.as_deref(), &node, settings.max_players)? {
            let file = self.directory.join(SETTINGS);
            if file.exists() {
                let present = self.owner.read(&file)?;
                self.owner.write(&self.backup(), &present)?;
            }
            self.owner
                .write(&file, self.settings.to_string().as_bytes())?;
            self.needs_restart = true;
        }
        // Last, so that a failure before leaves the earlier token in place.
        adapters.save(&home.adapters())?;
        settings.save(&home.settings())?;
        done("Set up the sign-in and the bans");
        Ok(())
    }

    /// A name that no earlier copy of the settings has.
    fn backup(&self) -> PathBuf {
        let others = (2..).map(|number| format!("{BACKUP}-{number}"));
        let mut names = std::iter::once(BACKUP.to_owned()).chain(others);
        let free = names.find(|name| !self.directory.join(name).exists());
        self.directory.join(free.expect("there are enough numbers"))
    }

    fn convar(&self, name: &str) -> Option<&Item> {
        self.settings.get("convars")?.get(name)
    }

    fn add_resource(&self) -> Result<()> {
        let directory = self.directory.join("resources/crustline");
        self.owner
            .run("exec mkdir -p -- \"$1\"", &directory, None)
            .with_context(|| format!("cannot create {}", directory.display()))?;
        for (name, content) in RESOURCE {
            self.owner
                .write(&directory.join(name), content.as_bytes())?;
        }
        Ok(())
    }

    /// Returns whether there was something to change.
    fn change_settings(
        &mut self,
        token: Option<&str>,
        node: &str,
        max_players: u64,
    ) -> Result<bool> {
        let before = self.settings.to_string();
        let convars = table(self.settings.as_table_mut(), "convars", false)?;
        if let Some(token) = token {
            convars.insert("crustline_token", value(token));
        }
        convars.insert("crustline_node", value(format!("http://{node}")));
        if !convars.contains_key("crustline_max_players") {
            let number = i64::try_from(max_players).unwrap_or_default();
            convars.insert("crustline_max_players", value(number));
        }
        let network = table(self.settings.as_table_mut(), "network", true)?;
        let resources = table(network, "resources", false)?;
        let mut addresses = toml_edit::Array::new();
        addresses.push(node);
        resources.insert("crustline", value(addresses));
        Ok(self.settings.to_string() != before)
    }

    /// What the owner has to know at the end.
    pub fn tell(&self, phrase: Option<&Path>) {
        if let Some(who) = self.text("who")
            && who != "everyone"
        {
            println!(
                "\nYour {SETTINGS} says who = {who:?}. If you send the card in the panel, everyone\n\
                 can see the address of this server all the same."
            );
        }
        if let Some(phrase) = phrase {
            println!(
                "\nThe key of your server, 24 words, is in\n  {}\n\
                 Write them down and delete the file.",
                phrase.display()
            );
        }
    }
}

/// Whether a program listens at this address of a node.
fn is_answered(node: &str) -> bool {
    let address = node.strip_prefix("http://").unwrap_or(node);
    let address = address.trim_end_matches('/').parse::<SocketAddr>();
    address.is_ok_and(|it| TcpStream::connect_timeout(&it, Duration::from_secs(2)).is_ok())
}

/// Whether a node can go here: nothing is there, or only what an earlier
/// installation has left. Something else may have the same name.
fn is_free(home: &Home) -> bool {
    if home.trusted_root().exists() {
        return true;
    }
    match std::fs::read_dir(home.path()) {
        Ok(mut entries) => entries.all(|entry| {
            let name = entry.map(|entry| entry.file_name());
            name.is_ok_and(|name| name.to_string_lossy().starts_with("recovery-phrase"))
        }),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Waits until the node has reached the panel. `None` if the panel is away.
pub fn wait_for_link(home: &Home) -> Option<String> {
    let start = Instant::now();
    loop {
        match launch::remote_link(home, None) {
            Ok(link) => return Some(link),
            Err(_) if start.elapsed() < PATIENCE => sleep(Duration::from_secs(1)),
            Err(_) => return None,
        }
    }
}

/// The last step without a page.
pub fn show_link(home: &Home) {
    println!("\nRestart the game server once, when it suits you. Then bans hold for everybody.");
    match wait_for_link(home) {
        Some(link) => println!("\nOpen the panel, the link works once:\n  {link}"),
        None => println!(
            "\nThe panel does not answer now. The server is ready all the same.\n\
             Get the link later with: sudo crustline-setup panel"
        ),
    }
}

/// The last step with a page.
pub fn finish(servers: &[GameServer], guide: &mut Guide) -> Result<()> {
    println!("\nGo on in the browser. Whoever has that page manages the server.");
    if !servers.iter().any(|server| server.needs_restart) {
        guide.tell(Step::Done);
        return Ok(());
    }
    let services = servers.iter().filter(|server| server.needs_restart);
    let services: Option<Vec<_>> = services.map(|server| server.service.clone()).collect();
    let choice = match &services {
        Some(_) => {
            println!("It asks when to restart the game server.");
            guide.restart()
        }
        None => Restart::Never,
    };
    let services = services.unwrap_or_default();
    match choice {
        Restart::Now => {
            guide.tell(Step::Restarting);
            restart::now(&services)?;
            done("Restarted the game server");
            guide.tell(Step::Done);
        }
        Restart::At(time) => {
            restart::at(&services, time)?;
            done("The game server restarts at the time you chose");
            guide.restart_at = Some(time);
            guide.tell(Step::Done);
        }
        Restart::Never => {
            println!("Restart the game server when it suits you. Then bans hold for everybody.");
            guide.tell(Step::RestartYourself);
        }
    }
    Ok(())
}

/// Ports that neither another program nor another node uses. The second is for
/// the game server on this machine.
pub fn free_ports(settings: &mut Settings, home: &Home) {
    let mut taken = Vec::new();
    for entry in std::fs::read_dir(home.path().parent().unwrap_or(home.path()))
        .into_iter()
        .flatten()
        .flatten()
    {
        let other = Home::new(entry.path());
        if other.path() != home.path()
            && let Ok(other) = Settings::load(&other.settings())
        {
            taken.extend([other.listen.port(), other.local_api.listen.port()]);
        }
    }
    let is_free = |address: SocketAddr| {
        !taken.contains(&address.port())
            && TcpListener::bind(address).is_ok()
            && UdpSocket::bind(address).is_ok()
    };
    for number in 0..MAX_NODES {
        let (mut outside, mut inside) = (settings.listen, settings.local_api.listen);
        outside.set_port(outside.port() + 10 * number);
        inside.set_port(inside.port() + 10 * number);
        if is_free(outside) && is_free(inside) {
            settings.listen = outside;
            settings.local_api.listen = inside;
            return;
        }
    }
}

fn phrase_names(home: &Home) -> impl Iterator<Item = PathBuf> {
    let others = (2..).map(|number| format!("recovery-phrase-{number}.txt"));
    let names = std::iter::once(PHRASE.to_owned()).chain(others);
    names.map(|name| home.path().join(name))
}

/// A name that no earlier server has used.
fn phrase_file(home: &Home) -> PathBuf {
    let mut names = phrase_names(home);
    names
        .find(|file| !file.exists())
        .expect("there are enough numbers")
}

/// The files with recovery phrases that the owner has not deleted yet.
pub fn phrases(home: &Home) -> Vec<PathBuf> {
    let there = phrase_names(home).take(10).filter(|file| file.exists());
    there.collect()
}

fn table<'a>(parent: &'a mut Table, name: &str, is_implicit: bool) -> Result<&'a mut Table> {
    let item = parent.entry(name).or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(is_implicit);
        Item::Table(table)
    });
    if let Item::Value(toml_edit::Value::InlineTable(_)) = item {
        // Written in one line, such as `convars = { a = 1 }`.
        let inline = std::mem::take(item);
        *item = Item::Table(inline.into_table().expect("it is an inline table"));
    }
    item.as_table_mut()
        .with_context(|| format!("{name:?} in {SETTINGS} is not a table"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const TEXT: &str = "\
# Our server
bind = \"0.0.0.0:31000\" # not the usual one
max_players = 40

[list]
name = \"Night City\"

[convars]
greeting = \"hi\"
";

    fn server(text: &str) -> (tempfile::TempDir, GameServer) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join(SETTINGS), text).unwrap();
        fs::write(directory.path().join(CERTIFICATE), [0x30; 300]).unwrap();
        let server = GameServer::open(directory.path().into(), "https://panel.example".into());
        (directory, server.unwrap())
    }

    fn home() -> (tempfile::TempDir, Home, Settings) {
        let directory = tempfile::tempdir().unwrap();
        let home = Home::new(directory.path());
        for directory in home.writable() {
            fs::create_dir_all(directory).unwrap();
        }
        let settings = "
            name = \"Night City\"
            game = \"app.fastermp\"
            address = \"192.0.2.7:31000\"
            max_players = 40
            visibility = \"private\"";
        fs::write(home.settings(), settings).unwrap();
        let settings = Settings::load(&home.settings()).unwrap();
        (directory, home, settings)
    }

    #[test]
    fn the_answers_come_from_the_game_server() {
        let (_directory, server) = server(TEXT);
        let (_home, home, _) = home();
        let answers = server.answer(&Answers::default(), &home).unwrap();
        assert_eq!(answers.name.as_deref(), Some("Night City"));
        assert_eq!(answers.max_players, Some(40));
        assert_eq!(server.port(), 31000);
        assert!(matches!(
            answers.visibility,
            Some(VisibilityOption::Private)
        ));
        fs::remove_file(home.settings()).unwrap();
        let named = TEXT.replace("[list]", "[list]\npublic = \"play.example.com:31001\"");
        let (_directory, listed) = self::server(&named);
        let address = listed.answer(&Answers::default(), &home).unwrap().address;
        assert_eq!(address.unwrap().to_string(), "play.example.com:31001");
        let given = Answers {
            address: "192.0.2.7:31000".parse().ok(),
            name: Some("Other".into()),
            ..Answers::default()
        };
        let answers = server.answer(&given, &home).unwrap();
        assert_eq!(answers.name.as_deref(), Some("Other"));
    }

    #[test]
    fn the_settings_of_the_game_keep_what_the_owner_wrote() {
        let (directory, mut server) = server(TEXT);
        let file = directory.path().join(SETTINGS);
        fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        let (_home, home, mut settings) = home();
        server.connect(&home, &mut settings).unwrap();

        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with(&TEXT[..TEXT.find("greeting").unwrap()]));
        assert!(text.contains("greeting = \"hi\""));
        assert!(text.contains("crustline_max_players = 40"));
        assert!(text.contains("[network.resources]\ncrustline = [\"127.0.0.1:7444\"]"));
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let backup = fs::read_to_string(directory.path().join(BACKUP)).unwrap();
        assert_eq!(backup, TEXT);
        assert!(
            directory
                .path()
                .join("resources/crustline/server.luau")
                .exists()
        );

        let token = text.split("crustline_token = \"").nth(1).unwrap();
        let token = &token[..64];
        let adapters = Adapters::load(&home.adapters()).unwrap();
        assert!(adapters.find(token).unwrap().rights.contains(&Right::Bans));
        let saved = Settings::load(&home.settings()).unwrap();
        assert_eq!(saved.remote_panel.unwrap().address, "https://panel.example");
        assert!(saved.door.is_some());

        // Once more changes nothing: the running game server knows this token.
        let mut again = GameServer::open(directory.path().into(), "https://panel.example".into());
        let again = again.as_mut().unwrap();
        again.connect(&home, &mut settings).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }

    #[test]
    fn tables_in_one_line_are_understood() {
        let (directory, mut server) = server("network = { port = 1 }\nconvars = { a = \"b\" }\n");
        let (_home, home, mut settings) = home();
        server.connect(&home, &mut settings).unwrap();
        let text = fs::read_to_string(directory.path().join(SETTINGS)).unwrap();
        let read: toml::Table = text.parse().unwrap();
        assert_eq!(read["convars"]["a"].as_str(), Some("b"));
        assert_eq!(read["network"]["port"].as_integer(), Some(1));
        assert!(read["network"]["resources"]["crustline"].is_array());
    }

    #[test]
    fn a_server_that_never_ran_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let server = GameServer::open(directory.path().into(), String::new());
        assert!(format!("{:#}", server.err().unwrap()).contains("start it once"));
    }

    #[test]
    fn a_phrase_never_replaces_another() {
        let directory = tempfile::tempdir().unwrap();
        let home = Home::new(directory.path());
        fs::write(directory.path().join(PHRASE), "").unwrap();
        let file = phrase_file(&home);
        assert_eq!(file.file_name().unwrap(), "recovery-phrase-2.txt");
        assert_eq!(phrases(&home), [directory.path().join(PHRASE)]);
    }

    #[test]
    fn every_game_server_gets_a_node_of_its_own() {
        let machine = tempfile::tempdir().unwrap();
        let first = Home::new(machine.path().join("crustline"));
        let connect = |text: &str| {
            let (directory, mut game) = server(text);
            let home = game.home(&first).unwrap();
            for directory in home.writable() {
                fs::create_dir_all(directory).unwrap();
            }
            let text = format!(
                "name = \"x\"\ngame = \"app.fastermp\"\naddress = \"192.0.2.7:{}\"\nvisibility = \"private\"",
                game.port()
            );
            let mut settings: Settings = toml::from_str(&text).unwrap();
            free_ports(&mut settings, &home);
            game.connect(&home, &mut settings).unwrap();
            assert!(game.needs_restart);
            (directory, home, settings)
        };
        let (one, home, settings) = connect(TEXT);
        let (_two, second, others) = connect("bind = \"0.0.0.0:31001\"");
        assert_eq!(home.path(), first.path());
        assert_eq!(second.path(), machine.path().join("crustline-2"));
        assert_ne!(settings.listen.port(), others.listen.port());
        assert_ne!(settings.local_api.listen, others.local_api.listen);

        // Both are found again, also after the port of the game has changed.
        let file = one.path().join(SETTINGS);
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace("31000", "31001")).unwrap();
        let again = GameServer::open(one.path().into(), String::new()).unwrap();
        assert_eq!(again.home(&first).unwrap().path(), first.path());
    }

    #[test]
    fn a_directory_of_something_else_is_left_alone() {
        let machine = tempfile::tempdir().unwrap();
        let first = Home::new(machine.path().join("crustline"));
        let second = machine.path().join("crustline-2");
        let (_directory, game) = server(TEXT);
        fs::create_dir(first.path()).unwrap();
        assert_eq!(game.home(&first).unwrap().path(), first.path());
        fs::write(first.path().join("recovery-phrase.txt"), "").unwrap();
        assert_eq!(game.home(&first).unwrap().path(), first.path());
        fs::write(first.path().join("crustline-hub"), "").unwrap();
        assert_eq!(game.home(&first).unwrap().path(), second);
        // An installation that broke off goes on where it was.
        fs::create_dir_all(first.trusted_root().parent().unwrap()).unwrap();
        fs::write(first.trusted_root(), "").unwrap();
        assert_eq!(game.home(&first).unwrap().path(), first.path());
    }

    #[test]
    fn a_node_elsewhere_keeps_its_game_server() {
        let machine = tempfile::tempdir().unwrap();
        let first = Home::new(machine.path().join("crustline"));
        let node = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = node.local_addr().unwrap();
        let text = format!("[convars]\ncrustline_node = \"http://{address}\"\n");
        let (_directory, game) = server(&text);
        let error = game.home(&first).unwrap_err().to_string();
        assert!(error.contains("CRUSTLINE_ROOT"), "{error}");
        // Once it is gone, nothing speaks against a new one.
        drop(node);
        assert_eq!(game.home(&first).unwrap().path(), first.path());
    }

    #[test]
    fn every_change_keeps_the_settings_before_it() {
        let (directory, mut server) = server(TEXT);
        let (_home, home, mut settings) = home();
        fs::write(directory.path().join(BACKUP), "older").unwrap();
        server.connect(&home, &mut settings).unwrap();
        let read = |name: &str| fs::read_to_string(directory.path().join(name)).unwrap();
        assert_eq!(read(BACKUP), "older");
        assert_eq!(read("server.toml.before-crustline-2"), TEXT);
    }
}
