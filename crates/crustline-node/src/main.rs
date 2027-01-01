use std::io::{IsTerminal, stdin, stdout};
use std::net::SocketAddr;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use crust_updater::RepoId;
use crustline_client::finder::Finder;
use crustline_client::hub::HubClient;
use crustline_client::hub_list::HubList;
use crustline_core::announcement::{self, Announcement, Kind, Purpose, Transport};
use crustline_core::phrase::Entropy;
use crustline_core::picture::{Picture, PictureHash, Size};
use crustline_core::record::Network;
use crustline_hub::service;
use crustline_net::hub::HubAddress;
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::outgoing::AddressRange;
use crustline_net::system_clock;
use crustline_node::accounts::Accounts;
use crustline_node::adapters::{self, Adapters, Right};
use crustline_node::device::{DeviceCheck, read_roots};
use crustline_node::door::Door;
use crustline_node::endpoint::Endpoint;
use crustline_node::home::Home;
use crustline_node::hub_state::HubBoard;
use crustline_node::local_api::LocalApi;
use crustline_node::panel::Panel;
use crustline_node::panel::access::{self, Access};
use crustline_node::panel::config::Config;
use crustline_node::panel::report::Server;
use crustline_node::protected::{Protected, find_game};
use crustline_node::publisher::{Destinations, Details, HubSearch, Schedule, run};
use crustline_node::query::{Query, Timing};
use crustline_node::remote::Remote;
use crustline_node::settings::{
    AboutSettings, DeviceCheckKind, DeviceSettings, DoorSettings, HostPort, HubSettings,
    LocalApiSettings, Membership, PUBLISH_TO, PanelSettings, QuerySettings, Settings, Visibility,
    parse_encoding, read_picture, sign_in_listen,
};
use crustline_node::status::{self, Reports, Status};
use crustline_relay::address::RelayAddress;
use crustline_relay::tunnel::Targets;
use encoding_rs::Encoding;
use tokio::net::TcpListener;
use tokio::sync::{Notify, oneshot, watch};

/// For requests to the panel and the local API that are still open when the
/// node stops.
const FAREWELL: Duration = Duration::from_secs(2);

/// Experimental Crustline node.
#[derive(Parser)]
#[command(version = crustline_node::VERSION)]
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
    Panel {
        /// Directory of an installed node.
        #[arg(long, value_name = "DIRECTORY")]
        home: Option<PathBuf>,
        /// To the panel on another machine that the settings name
        #[arg(long)]
        remote: bool,
    },
    /// Let a game server or a program beside it use the local API.
    Adapter {
        /// Directory of an installed node.
        #[arg(long, value_name = "DIRECTORY", global = true)]
        home: Option<PathBuf>,
        #[command(subcommand)]
        change: AdapterCommand,
    },
    /// Announce the server until the program is stopped.
    Run(Box<RunOptions>),
}

#[derive(Subcommand)]
enum AdapterCommand {
    /// Add an adapter and print its token once. A running node accepts it
    /// within a second.
    Add {
        /// Name to recognize it by, such as open-mp.
        name: String,
        /// What it may do. The right to ban has to be named, because it is
        /// not among the usual ones.
        #[arg(
            long,
            value_enum,
            value_delimiter = ',',
            default_value = "status,auth,events"
        )]
        allow: Vec<Right>,
    },
    /// List the adapters.
    List,
    /// Remove an adapter. Its token stops working within a second.
    Remove { name: String },
}

#[derive(Args)]
struct NetworkOption {
    /// Network identifier, 16 hexadecimal digits.
    #[arg(long, value_parser = parse_network)]
    network: Network,
}

#[derive(Args)]
struct RunOptions {
    /// Directory of an installed node. Everything else is read from there.
    #[arg(long, value_name = "DIRECTORY", conflicts_with = "ManualOptions")]
    home: Option<PathBuf>,
    #[command(flatten)]
    manual: Option<ManualOptions>,
    /// Where to serve the owner panel. Only addresses of this machine are
    /// possible. By default the settings decide, or the port is random.
    #[arg(long, value_parser = parse_loopback)]
    panel: Option<SocketAddr>,
    /// Run without the owner panel.
    #[arg(long, conflicts_with = "panel")]
    no_panel: bool,
    /// Stop when the standard input is closed. For the program that started
    /// this one, where it cannot send a signal.
    #[arg(long)]
    stop_with_input: bool,
}

/// For a node without an installation.
#[derive(Args)]
struct ManualOptions {
    /// Hub to publish to, such as https://192.0.2.1:8443#HUBID. Can be
    /// repeated. Without the HubID, whoever answers is accepted.
    #[arg(long = "hub", value_name = "ADDRESS", required = true)]
    hubs: Vec<HubAddress>,
    /// How many Hubs should show the server. If fewer are named, the node finds
    /// the others by itself. With 0 it uses only those that are named.
    #[arg(long, value_name = "NUMBER", default_value_t = PUBLISH_TO)]
    publish_to: usize,
    /// File with the Hubs that have answered before.
    #[arg(long, value_name = "FILE", default_value = "hubs.txt")]
    hub_list: PathBuf,
    /// Local network in which found Hubs may be, such as 192.168.1.0/24. Other
    /// addresses that are not public are refused, except those of --hub.
    #[arg(long = "allow-network", value_name = "NETWORK")]
    allowed: Vec<AddressRange>,
    /// Name of the server, for people. By default the name that the game gives.
    #[arg(long, required_unless_present_any = ["query", "home"])]
    name: Option<String>,
    /// Identifier of the game, such as org.example.game.
    #[arg(long)]
    game: String,
    /// Public address of the game server, such as 192.0.2.7:27015 (UDP). With
    /// --relay, where this machine reaches it, such as 127.0.0.1:27015.
    #[arg(long, value_name = "HOST:PORT")]
    address: HostPort,
    /// Hide the address of the server behind this relay. Can be repeated. The
    /// node then uses only the Hubs that are named with --hub.
    #[arg(
        long = "relay",
        value_name = "HOST:PORT#RELAYID",
        conflicts_with = "sign_in_address"
    )]
    relays: Vec<RelayAddress>,
    /// Let players who have signed in enter the game through the node. This is
    /// where it listens for them, such as 0.0.0.0:7443 (UDP). The game server
    /// needs no change.
    #[arg(long, value_name = "ADDRESS", conflicts_with = "relays")]
    door: Option<SocketAddr>,
    /// Where the door leads, if it is not 127.0.0.1 with the port of --address.
    #[arg(long, value_name = "HOST:PORT", requires = "door")]
    door_to: Option<HostPort>,
    /// Most players at the same time. Comes from the game with --query.
    #[arg(long, default_value_t = 0, conflicts_with = "query")]
    max_players: u64,
    /// A language of the server, such as en. Can be repeated, the main one
    /// first.
    #[arg(long = "language", value_name = "CODE")]
    languages: Vec<String>,
    /// How it is played, in a word or two, such as Roleplay.
    #[arg(long)]
    mode: Option<String>,
    /// What awaits the player, in one line of up to 45 characters.
    #[arg(long, value_name = "TEXT")]
    summary: Option<String>,
    /// A picture for lists of servers: PNG or JPEG, up to 96 KiB and 640 pixels
    /// on each side.
    #[arg(long, value_name = "FILE")]
    picture: Option<PathBuf>,
    /// Where an SA-MP or open.mp server on this machine or network answers, such
    /// as 127.0.0.1:7777 (UDP). The node asks it for the name and the players.
    #[arg(long, value_name = "HOST:PORT")]
    query: Option<HostPort>,
    /// Encoding of the name from the game, if it is not UTF-8. For example
    /// windows-1251 for Cyrillic letters.
    #[arg(long, value_name = "NAME", default_value = "windows-1252", value_parser = parse_encoding)]
    query_encoding: &'static Encoding,
    /// Where to listen for players who sign in (TCP).
    #[arg(long, default_value_t = sign_in_listen())]
    listen: SocketAddr,
    /// Public address for the sign-in. By default the host of the game server
    /// with the port of --listen.
    #[arg(long, value_name = "HOST:PORT")]
    sign_in_address: Option<HostPort>,
    /// Where the game server reaches the node after `crustd adapter add`. Only
    /// addresses of this machine are possible.
    #[arg(long, default_value_t = LocalApiSettings::default().listen, value_parser = parse_loopback)]
    local_api: SocketAddr,
    /// Database of the players who have signed in.
    #[arg(long, default_value = "accounts.db")]
    accounts: PathBuf,
}

fn parse_network(text: &str) -> Result<Network, hex::FromHexError> {
    let mut network = [0; 8];
    hex::decode_to_slice(text, &mut network)?;
    Ok(Network(network))
}

fn parse_loopback(text: &str) -> Result<SocketAddr> {
    let address: SocketAddr = text.parse()?;
    ensure!(
        address.ip().is_loopback(),
        "only addresses of this machine are possible; from elsewhere, use an SSH tunnel"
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
        Command::Panel { home, remote } => {
            let identity = home.map_or(options.identity, |home| Home::new(home).server_identity());
            let file = access::file_beside(&identity);
            if remote {
                println!("{}", access::request_remote_link(&file).await?);
                return Ok(());
            }
            let link = access::request_link(&file).await?;
            println!("{link}\n");
            println!("Open it in a browser on this machine. It works once, within 5 minutes.");
            Ok(())
        }
        Command::Adapter { home, change } => {
            let file = home.map_or_else(
                || adapters::file_beside(&options.identity),
                |home| Home::new(home).adapters(),
            );
            change_adapters(&file, change)
        }
        Command::Run(run_options) => run_node(options.identity, *run_options).await,
    }
}

fn change_adapters(file: &Path, change: AdapterCommand) -> Result<()> {
    let mut adapters = Adapters::load(file)?;
    match change {
        AdapterCommand::Add { name, allow } => {
            let token = adapters.add(&name, allow)?;
            adapters.save(file)?;
            println!("{token}");
            eprintln!("Give this token to {name}. It is not shown again.");
        }
        AdapterCommand::List => {
            for (name, adapter) in adapters.iter() {
                let rights: Vec<_> = adapter.rights.iter().map(|right| right.name()).collect();
                println!("{name}  {}", rights.join(","));
            }
        }
        AdapterCommand::Remove { name } => {
            ensure!(adapters.remove(&name), "there is no adapter {name:?}");
            adapters.save(file)?;
        }
    }
    Ok(())
}

async fn run_node(identity: PathBuf, options: RunOptions) -> Result<()> {
    let (stopping, stopped) = watch::channel(());
    let stops_with_input = options.stop_with_input;
    tokio::spawn(async move {
        if stops_with_input {
            tokio::select! {
                () = shutdown_requested() => {}
                () = input_closed() => {}
            }
        } else {
            shutdown_requested().await;
        }
        drop(stopping);
    });
    let home = options.home.map(Home::new);
    let mut node = match (&home, options.manual) {
        (Some(home), None) => Node::installed(home)?,
        (None, Some(manual)) => Node::manual(identity, manual),
        _ => bail!("either --home or the options of a server are needed"),
    };
    // Outlives a restart, so that the owner stays signed in at the same address.
    let access = Arc::new(Access::new()?);
    let mut panel_address = options.panel;
    loop {
        let panel = &mut node.settings.panel;
        panel.enabled &= !options.no_panel;
        panel.listen = panel_address.unwrap_or(panel.listen);
        match node.run(access.clone(), stopped.clone()).await? {
            Ending::Stopped => return Ok(()),
            Ending::NewSettings { panel } => {
                println!("starting again with new settings");
                panel_address = panel.or(panel_address);
            }
        }
        let home = home
            .as_ref()
            .context("only an installed node has settings")?;
        node = Node::installed(home)?;
    }
}

enum Ending {
    Stopped,
    /// The owner has changed the settings in the panel at this address.
    NewSettings {
        panel: Option<SocketAddr>,
    },
}

/// What `crustd run` runs.
struct Node {
    identity: PathBuf,
    accounts: PathBuf,
    adapters: PathBuf,
    hub_list: PathBuf,
    /// Networks that are not public, but may have Hubs.
    allowed: Vec<AddressRange>,
    settings: Settings,
    /// The directory of an installed node.
    home: Option<Home>,
    hub: Option<service::Options>,
    /// The public address of that Hub, if it has one.
    own_hub: Option<HubAddress>,
}

impl Node {
    fn manual(identity: PathBuf, options: ManualOptions) -> Self {
        Self {
            adapters: adapters::file_beside(&identity),
            identity,
            accounts: options.accounts,
            hub_list: options.hub_list,
            allowed: options.allowed,
            settings: Settings {
                name: options.name,
                game: options.game,
                address: options.address,
                max_players: options.max_players,
                query: options.query.map(|address| QuerySettings {
                    address,
                    encoding: options.query_encoding,
                    unknown: toml::Table::new(),
                }),
                visibility: if options.relays.is_empty() {
                    Visibility::Public
                } else {
                    Visibility::Protected
                },
                relays: options.relays,
                hubs: options.hubs,
                publish_to: options.publish_to,
                listen: options.listen,
                sign_in_address: options.sign_in_address,
                about: AboutSettings {
                    languages: options.languages,
                    mode: options.mode,
                    summary: options.summary,
                    picture: options.picture,
                    unknown: toml::Table::new(),
                },
                join: None,
                game_certificate: None,
                door: options.door.map(|listen| DoorSettings {
                    listen: Some(listen),
                    game: options.door_to,
                    ..DoorSettings::default()
                }),
                project: None,
                hub: HubSettings::default(),
                panel: PanelSettings::default(),
                update: None,
                remote_panel: None,
                local_api: LocalApiSettings {
                    listen: options.local_api,
                    unknown: toml::Table::new(),
                },
                devices: DeviceSettings::default(),
                unknown: toml::Table::new(),
            },
            home: None,
            hub: None,
            own_hub: None,
        }
    }

    fn installed(home: &Home) -> Result<Self> {
        let mut settings = Settings::load(&home.settings())?;
        for name in settings.unknown_names() {
            eprintln!("the setting {name:?} is not known to this version and has no effect");
        }
        let hub = settings.hub.enabled.then(|| hub_options(home, &settings));
        let hub = hub.transpose()?;
        let mut own_hub = None;
        if let Some(hub) = &hub {
            let id = LocalIdentity::open(&hub.identity)?.id();
            let local = HubAddress::from_parts("127.0.0.1", hub.listen.port())?;
            settings.hubs.push(local.with_id(id));
            let public = settings.hub_address();
            let public = public.map(|at| HubAddress::from_parts(&at.host, at.port));
            own_hub = public.transpose()?.map(|public| public.with_id(id));
        }
        Ok(Self {
            identity: home.server_identity(),
            accounts: home.accounts(),
            adapters: home.adapters(),
            hub_list: home.hub_list(),
            allowed: Vec::new(),
            home: Some(home.clone()),
            hub,
            own_hub,
            settings,
        })
    }

    async fn run(self, access: Arc<Access>, stopped: watch::Receiver<()>) -> Result<Ending> {
        // Ends this run, either for good or to start again.
        let changed = Arc::new(Notify::new());
        let (ending, ended) = watch::channel(());
        let is_restart = tokio::spawn({
            let changed = changed.clone();
            async move {
                let is_restart = tokio::select! {
                    () = closed(stopped) => false,
                    () = changed.notified() => true,
                };
                drop(ending);
                is_restart
            }
        });
        let stopped = ended;
        let mut identity = LocalIdentity::open(&self.identity)?;
        let mut settings = self.settings;
        let accounts = Accounts::open(&self.accounts)?;
        let endpoint = Endpoint::new(&identity, accounts, system_clock)?;
        settings.check()?;
        if let (DeviceCheckKind::Tpm2, Some(roots)) =
            (settings.devices.check, &settings.devices.roots)
        {
            let roots = read_roots(roots)?;
            let fresh = crustline_net::random()?;
            let salt = endpoint.with_accounts(|accounts| accounts.device_salt(fresh))?;
            endpoint.check_devices(DeviceCheck::new(roots, salt));
            println!("only computers with a hardware TPM 2.0 chip may sign in");
        }
        let listen = settings.sign_in_listen();
        let listener = TcpListener::bind(listen)
            .await
            .with_context(|| format!("cannot listen on {listen}"))?;
        // Port 0 means any free port.
        settings.listen = listener.local_addr()?;
        println!("ServerID: {}", hex::encode(identity.id().0));
        let door = match settings.door() {
            Some((listen, game)) => {
                let now = system_clock();
                let (start, admitted) = endpoint.with_accounts(|it| it.start_door(now))?;
                let game = find_game(&game.host, game.port).await?;
                let public = settings.door.as_ref().and_then(|door| door.public_port);
                let public = public.map(NonZeroU16::get);
                let door = Arc::new(Door::open(listen, public, game, start, admitted)?);
                println!("door to the game: UDP {}, leads to {game}", door.port());
                endpoint.open_door(&door);
                let endpoint = endpoint.clone();
                let ended = move |sessions: Vec<_>| {
                    let endpoint = endpoint.clone();
                    tokio::task::spawn_blocking(move || {
                        let end = endpoint.with_accounts(|it| it.end_sessions(&sessions));
                        end.unwrap_or_else(|error| eprintln!("cannot end a visit: {error:#}"));
                    });
                };
                Some(tokio::spawn(door.run(ended, closed(stopped.clone()))))
            }
            None => None,
        };
        let players = endpoint.clone().serve(listener, closed(stopped.clone()));
        let players = tokio::spawn(players);
        // Runs longer than the rest, so that it hears the farewell of the server.
        let (stopping_hub, hub_stopped) = watch::channel(());
        let hub = match self.hub {
            Some(options) => service::start(options, closed(hub_stopped))
                .await
                .inspect_err(|error| eprintln!("the Hub cannot start: {error:#}"))
                .ok(),
            None => None,
        };

        let hubs = match settings.visibility {
            Visibility::Public | Visibility::Protected => std::mem::take(&mut settings.hubs),
            Visibility::Private => Vec::new(),
        };
        let network = identity.network();
        let mut protected = match settings.visibility {
            Visibility::Protected => {
                let HostPort { host, port } = &settings.address;
                let targets = Targets {
                    sign_in: settings.listen,
                    game: find_game(host, *port).await?,
                };
                Some(Protected::start(&settings.relays, &identity, targets))
            }
            Visibility::Public | Visibility::Private => None,
        };
        let mut chosen = Vec::new();
        for hub in hubs {
            chosen.push(match &mut protected {
                Some(protected) => protected.hub(hub, network).await?,
                None => HubClient::new(hub, network),
            });
        }
        let board = Arc::new(HubBoard::default());
        endpoint.show_hubs({
            let (board, allowed) = (board.clone(), self.allowed.clone());
            move || board.for_players(self.own_hub.as_ref(), &allowed, system_clock())
        });
        let membership = settings.project.as_ref();
        let membership =
            membership.map(|project| project.membership(identity.id(), &settings.game));
        let mut membership = membership.transpose()?;
        let mut announcement = Announcement {
            project: membership.as_ref().map(|project| project.id(identity.id())),
            ..announcement(&settings)
        };
        let directory = self.home.as_ref().map(Home::settings);
        let directory = directory.as_deref().and_then(Path::parent);
        let directory = directory.unwrap_or(Path::new(""));
        if let Some(game) = settings.game_certificate.clone() {
            // Without it, no player could come in, so the owner sees it now.
            game.read(directory)?;
            let directory = directory.to_owned();
            endpoint.show_game_certificate(move || {
                let read = game.read(&directory);
                read.inspect_err(|error| eprintln!("players cannot come in: {error:#}"))
                    .ok()
            });
        }
        let mut pictures = Vec::new();
        announcement.about.picture = {
            let path = settings.about.picture.as_deref();
            add_picture(&mut pictures, path, directory, Size::List)
        };
        if let (Some(Membership::Leader(project)), Some(about)) =
            (&mut membership, &settings.project)
        {
            let path = about.about.picture.as_deref();
            project.about.picture = add_picture(&mut pictures, path, directory, Size::List);
        }
        let mut join_screen = None;
        if let Some(join) = &settings.join {
            let mut screen = join.to_screen()?;
            let path = join.picture.as_deref();
            screen.picture = add_picture(&mut pictures, path, directory, Size::Screen);
            join_screen = Some(screen);
        }
        announcement.has_join_screen = join_screen.is_some();
        let details = Details {
            project: match membership {
                Some(Membership::Leader(project)) => Some(project),
                _ => None,
            },
            join_screen,
        };
        let list = HubList::open(&self.hub_list)?;
        let destinations = Destinations {
            chosen,
            // A search would show the address of this machine to strangers.
            search: (settings.publish_to > 0 && protected.is_none()).then(|| HubSearch {
                finder: Finder::new(network, self.allowed, list),
                wanted: settings.publish_to,
            }),
            pictures: pictures.into(),
            board: board.clone(),
        };
        let (told, told_by_game) = watch::channel(None);
        let reports = status::prefer(told_by_game, reports(&settings), settings.name.clone());
        let relays = protected.as_ref().map(Protected::relays);
        let local_api = LocalApi {
            endpoint: endpoint.clone(),
            game: settings.game.clone(),
            adapters: adapters::follow(self.adapters),
            told,
        };
        let (listen, stop) = (settings.local_api.listen, closed(stopped.clone()));
        let mut local_api = tokio::spawn(async move {
            // Players can still sign in without it.
            if let Err(error) = local_api.run(listen, stop).await {
                eprintln!("the local API is not available: {error:#}");
            }
        });
        let (stopping_panel, panel_stopped) = watch::channel(());
        let mut panel_address = None;
        let remote = match &settings.remote_panel {
            Some(remote) => Some(Arc::new(Remote::new(&remote.address, &identity)?)),
            None => None,
        };
        let owner_panel = {
            let server = Server {
                id: identity.id(),
                announcement: announcement.clone(),
                visibility: settings.visibility,
                query: settings.query.as_ref().map(|query| query.address.clone()),
                reports: reports.clone(),
                relays,
            };
            let mut panel = Panel::new(server, board.clone(), endpoint, access, system_clock);
            if let Some(home) = self.home {
                panel = panel.with_config(Config { home, changed });
            }
            if let Some(remote) = &remote {
                panel = panel.with_remote(remote.clone());
            }
            Arc::new(panel)
        };
        let remote = remote.map(|remote| {
            let (panel, stop) = (owner_panel.clone(), closed(stopped.clone()));
            tokio::spawn(async move { remote.run(panel, stop).await })
        });
        let panel = if settings.panel.enabled {
            let panel = owner_panel;
            match listen_for_panel(&panel, settings.panel.listen).await {
                Ok(listener) => {
                    panel_address = Some(listener.local_addr()?);
                    let file = access::file_beside(&self.identity);
                    let stop = closed(panel_stopped);
                    Some(tokio::spawn(async move {
                        panel.serve(listener, &file, stop).await
                    }))
                }
                // The server stays online without its panel.
                Err(error) => {
                    eprintln!("the owner panel is not available: {error:#}");
                    None
                }
            }
        } else {
            None
        };
        let result = match settings.visibility {
            Visibility::Public | Visibility::Protected => {
                let reports = match &mut protected {
                    Some(protected) => protected.reports(reports),
                    None => reports,
                };
                let (schedule, stop) = (Schedule::default(), closed(stopped));
                run(
                    &mut identity,
                    &announcement,
                    &details,
                    reports,
                    destinations,
                    schedule,
                    stop,
                )
                .await
            }
            Visibility::Private => {
                println!("private: no Hub is told about this server");
                closed(stopped).await;
                Ok(())
            }
        };
        // Not earlier, because the farewell goes through the relays.
        drop(protected);
        drop(stopping_panel);
        if let Some(mut panel) = panel {
            // A request that does not end must not keep the node.
            if tokio::time::timeout(FAREWELL, &mut panel).await.is_err() {
                panel.abort();
                let _ = panel.await; // Removes the access file.
            }
        }
        if tokio::time::timeout(FAREWELL, &mut local_api)
            .await
            .is_err()
        {
            local_api.abort();
        }
        if let Some(remote) = remote {
            // Ends by itself, soon after the rest was told to stop.
            remote.await?;
        }
        // Players may finish what they have begun.
        players.await?;
        if let Some(door) = door {
            door.await?;
        }
        drop(stopping_hub);
        if let Some(hub) = hub {
            hub.await??;
        }
        result?;
        Ok(if is_restart.await? {
            Ending::NewSettings {
                panel: panel_address,
            }
        } else {
            Ending::Stopped
        })
    }
}

async fn listen_for_panel(panel: &Panel, address: SocketAddr) -> Result<TcpListener> {
    ensure!(
        address.ip().is_loopback(),
        "{address} is not an address within this machine"
    );
    let listener = TcpListener::bind(address)
        .await
        .with_context(|| format!("cannot listen on {address}"))?;
    if stdout().is_terminal() {
        println!("Owner panel: {}", panel.link(listener.local_addr()?)?);
    } else {
        // The link does not belong in a log.
        println!("Owner panel: run `crustd panel` to get a link");
    }
    Ok(listener)
}

/// Asks the game if possible. Otherwise the settings are all there is.
fn reports(settings: &Settings) -> Reports {
    let name = settings.name.clone();
    let Some(QuerySettings {
        address, encoding, ..
    }) = settings.query.clone()
    else {
        return status::fixed(Status {
            name: name.unwrap_or_default(),
            players: 0,
            max_players: settings.max_players,
            ..Status::default()
        });
    };
    let query = Query {
        host: address.host,
        port: address.port,
        name,
        encoding,
        timing: Timing::default(),
    };
    let (sender, reports) = watch::channel(None);
    tokio::spawn(async move { query.run(sender).await });
    reports
}

/// What does not change while the node runs. The name and the players are only
/// the first guess, because the reports replace them.
fn announcement(settings: &Settings) -> Announcement {
    let direct = |purpose, transport, HostPort { host, port }| announcement::Endpoint {
        kind: Kind::Direct,
        purpose,
        transport,
        host,
        port,
        priority: 0,
    };
    let endpoints = match settings.visibility {
        // They come with the reports, as soon as a relay has given them.
        Visibility::Protected => Vec::new(),
        Visibility::Public | Visibility::Private => vec![
            direct(Purpose::Node, Transport::Tcp, settings.sign_in_address()),
            direct(Purpose::Game, Transport::Udp, settings.address.clone()),
        ],
    };
    Announcement {
        name: settings.name.clone().unwrap_or_default(),
        game: settings.game.clone(),
        endpoints,
        players: 0,
        max_players: settings.max_players,
        queue: 0,
        compat: None,
        about: settings.about.to_about(),
        project: None,
        has_join_screen: false,
    }
}

/// Reads the picture for the Hubs and returns its hash for the record. The
/// server goes online without a picture that cannot be used.
fn add_picture(
    pictures: &mut Vec<Picture>,
    path: Option<&Path>,
    directory: &Path,
    size: Size,
) -> Option<PictureHash> {
    let picture = read_picture(path?, directory, size);
    let picture = picture.inspect_err(|error| eprintln!("a picture is not shown: {error:#}"));
    let picture = picture.ok()?;
    let hash = picture.hash();
    pictures.push(picture);
    Some(hash)
}

/// How many other Hubs the Hub of an installed node reads.
const HUB_NEIGHBOURS: usize = 4;

/// The Hub of an installed node. It synchronizes with the Hubs that the server
/// is published to, finds more unless the server is private, and carries the updates that the owner trusts.
fn hub_options(home: &Home, settings: &Settings) -> Result<service::Options> {
    let root = home.trusted_root();
    let mirrors = if root.exists() {
        let id = RepoId::of(&std::fs::read(&root)?);
        vec![(root, id)]
    } else {
        Vec::new()
    };
    let public_address = settings.hub_address().map(|address| {
        HubAddress::from_parts(&address.host, address.port)
            .with_context(|| format!("the Hub cannot be announced at {address}"))
    });
    Ok(service::Options {
        identity: home.hub_identity(),
        database: home.hub_database(),
        listen: settings.hub.listen,
        plain_http: false,
        peers: settings.hubs.clone(),
        // Connecting to strangers would show them the address of the machine.
        neighbours: match settings.visibility {
            Visibility::Public => HUB_NEIGHBOURS,
            Visibility::Private | Visibility::Protected => 0,
        },
        public_address: public_address.transpose()?,
        allowed_networks: Vec::new(),
        games: settings.hub.games.clone(),
        sync_interval: Duration::from_secs(60),
        mirrors,
        approved_keys: Vec::new(),
        outside: Vec::new(),
        mirror_data: home.hub_mirror(),
    })
}

/// Completes when the sender is gone.
async fn closed(mut stopped: watch::Receiver<()>) {
    while stopped.changed().await.is_ok() {}
}

/// Completes when nobody can write to the standard input any more.
async fn input_closed() {
    let (sender, receiver) = oneshot::channel::<()>();
    // Not a task: a blocked read would keep the runtime from ending.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut stdin(), &mut std::io::sink());
        drop(sender);
    });
    drop(receiver.await);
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
