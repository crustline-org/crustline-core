use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;
use crustline_approved::Key;
use crustline_client::hub::HubClient;
use crustline_core::record::Network;
use crustline_desk::book::Book;
use crustline_desk::github::GitHub;
use crustline_desk::look::Look;
use crustline_desk::page::Desk;
use crustline_desk::publish::{self, Place, Publisher};
use crustline_desk::release::Releases;
use crustline_desk::storage::Storage;
use crustline_net::hub::HubAddress;
use crustline_net::outgoing::AddressRange;
use crustline_node::panel::access;
use reqwest::Url;
use tokio::net::TcpListener;
use tokio::sync::Mutex;

/// How often the desk looks whether the releases need a new timestamp.
const RENEWAL: Duration = Duration::from_secs(60 * 60);

/// Shows what servers say about themselves, and signs the list of those that a
/// launcher shows.
#[derive(Parser)]
struct Options {
    /// Directory for the decisions.
    #[arg(long, default_value = "desk")]
    data: PathBuf,
    /// Hub to ask, such as https://192.0.2.1:8443#HUBID. Can be repeated.
    #[arg(long = "hub", value_name = "ADDRESS", required = true)]
    hubs: Vec<HubAddress>,
    /// Network identifier, 16 hexadecimal digits.
    #[arg(long, value_parser = parse_network)]
    network: Network,
    /// Whose signature launchers accept: P-256 as SEC1, in hexadecimal digits. Can be
    /// repeated. Without it, the desk only collects decisions.
    #[arg(long = "approved-key", value_name = "KEY")]
    owners: Vec<Key>,
    /// A signed list to begin with, if neither the desk nor any place has a newer one.
    #[arg(long, value_name = "FILE")]
    first: Option<PathBuf>,
    /// A storage zone of Bunny for the list and its pictures, such as
    /// https://storage.bunnycdn.com/zone/. The Hubs get them, too.
    #[arg(long, value_name = "URL", requires = "storage_password")]
    storage: Option<Url>,
    /// A file with the password of the storage zone.
    #[arg(long, value_name = "FILE")]
    storage_password: Option<PathBuf>,
    /// Address of a folder in which players find the pictures, such as that of a CDN
    /// that takes them from the storage. Can be repeated.
    #[arg(long, value_name = "URL")]
    pictures: Vec<String>,
    /// The key that signs the list, as `crust-release` names it.
    #[arg(long, default_value = "tpm:servers")]
    key: String,
    /// The program that signs.
    #[arg(
        long,
        value_name = "PROGRAM",
        default_value = "crust-release",
        overrides_with = "signer"
    )]
    signer: PathBuf,
    /// The directory in which `crust-release` works, with `keys` and `repo`.
    /// Without it, the desk releases nothing.
    #[arg(long, value_name = "DIRECTORY")]
    releases: Option<PathBuf>,
    /// The key of this computer that signs releases.
    #[arg(long, value_name = "KEY", default_value = "tpm:laptop")]
    release_key: String,
    /// The key that signs how fresh the releases are, without asking.
    #[arg(long, value_name = "KEY", default_value = "tpm:online")]
    online_key: String,
    /// Where to look for the other keys of releases, instead of on all drives.
    /// Can be repeated.
    #[arg(long = "drive", value_name = "DIRECTORY")]
    drives: Vec<PathBuf>,
    /// The repository whose builds are released.
    #[arg(
        long,
        value_name = "OWNER/NAME",
        default_value = "crustline-org/crustline-core"
    )]
    source: String,
    #[arg(long, hide = true, default_value = "https://api.github.com")]
    github_api: String,
    /// Only renew the timestamp of the releases if that is due, and bring it to
    /// the Hubs. For a daily task.
    #[arg(long, requires = "releases")]
    renew: bool,
    /// Port of the page on this machine. By default, a free one.
    #[arg(long, default_value_t = 0)]
    port: u16,
    /// Only print the link.
    #[arg(long)]
    no_browser: bool,
    /// Allow Hubs in this local network. Can be repeated.
    #[arg(long = "allow-network", value_name = "NETWORK")]
    allowed_networks: Vec<AddressRange>,
}

fn parse_network(text: &str) -> Result<Network, hex::FromHexError> {
    let mut network = [0; 8];
    hex::decode_to_slice(text, &mut network)?;
    Ok(Network(network))
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    let releases = match options.releases {
        Some(directory) => Some(Releases {
            directory,
            signer: options.signer.clone(),
            laptop_key: options.release_key,
            online_key: options.online_key,
            drives: options.drives,
            github: GitHub::new(options.github_api, options.source)?,
            hubs: options.hubs.clone(),
            network: options.network,
            seen: Mutex::default(),
        }),
        None => None,
    };
    if options.renew {
        let releases = releases.context("there are no releases")?;
        releases.renew(false).await?;
        // Also if it was not due, because a Hub may have been away.
        return releases.send().await;
    }
    let book = Book::open(&options.data)?;
    let mut places = Vec::new();
    if let Some(folder) = options.storage {
        let password = options.storage_password.unwrap_or_default();
        // The Hubs are enough, so the desk opens without it.
        let storage = fs::read_to_string(&password)
            .with_context(|| format!("cannot read {}", password.display()))
            .and_then(|password| Storage::new(folder, &password));
        let storage = storage.map_err(|error| format!("{error:#}"));
        places.push(("Bunny".to_owned(), Place::Storage(storage)));
    }
    places.extend(options.hubs.iter().map(|hub| {
        let client = HubClient::new(hub.clone(), options.network);
        (format!("{}:{}", hub.host(), hub.port()), Place::Hub(client))
    }));
    let first = options.first.map(fs::read).transpose();
    let first = first.context("cannot read the list to begin with")?;
    let publisher = (!options.owners.is_empty()).then(|| {
        Publisher::new(publish::Options {
            signer: options.signer,
            key: options.key,
            owners: options.owners,
            network: options.network,
            pictures: options.pictures,
            directory: options.data.clone(),
            places,
            first,
        })
    });
    let publisher = publisher.transpose()?;
    let look = Look::new(options.network, options.hubs, options.allowed_networks);
    let desk = Arc::new(Desk::new(look, book, publisher, releases)?);
    let listener = TcpListener::bind(("127.0.0.1", options.port)).await?;
    let link = access::link(listener.local_addr()?, &desk.new_code()?);
    println!("{link}\n\nThe link works once. Press Ctrl+C to close the desk.");
    if !options.no_browser {
        open(&link);
    }
    tokio::spawn({
        let desk = desk.clone();
        async move { desk.refresh().await }
    });
    tokio::spawn({
        let desk = desk.clone();
        async move {
            loop {
                if let Err(error) = desk.renew_releases().await {
                    eprintln!("The releases were not renewed: {error:#}");
                }
                tokio::time::sleep(RENEWAL).await;
            }
        }
    });
    axum::serve(listener, desk.router())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

/// The link is on the screen as well, so it is no harm if this fails.
fn open(link: &str) {
    let (program, arguments): (_, &[&str]) = if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    let mut browser = std::process::Command::new(program);
    let _ = browser.args(arguments).arg(link).spawn();
}
