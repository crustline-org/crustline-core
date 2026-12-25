use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use crust_updater::{Address, Error, Installed, RepoId, Report, Updater};
use crustline_core::record::Network;
use crustline_net::hub::HubAddress;
use jiff::Timestamp;
use semver::Version;
use url::Url;

/// Finds, verifies and installs signed Crustline releases.
#[derive(Parser)]
#[command(version)]
struct Arguments {
    /// Installation directory
    #[arg(long)]
    root: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Prepare the directory and choose the repository to trust
    Init {
        /// First root metadata of the repository, `1.root.json`
        #[arg(long)]
        trusted_root: PathBuf,

        /// Its identifier, obtained independently of the file
        #[arg(long)]
        repo_id: RepoId,
    },
    /// Show what the sources offer
    Check {
        #[command(flatten)]
        sources: Sources,
    },
    /// Download, verify and activate a release
    Install {
        #[command(flatten)]
        sources: Sources,

        /// Version to install instead of the newest one
        #[arg(long = "version")]
        wanted: Option<Version>,
    },
    /// Show the trusted repository and the installed version
    Status,
}

/// Where to look for updates. Hubs are asked first
#[derive(Args)]
struct Sources {
    /// Address of a Hub, such as https://192.0.2.1:8443#HUBID, repeatable
    #[arg(
        long = "hub",
        value_name = "ADDRESS",
        requires = "network",
        required_unless_present = "servers"
    )]
    hubs: Vec<HubAddress>,

    /// Address of a file server with the updates, repeatable
    #[arg(long = "source", value_name = "URL")]
    servers: Vec<Url>,

    /// Network of the Hubs, 16 hexadecimal digits
    #[arg(long, value_parser = parse_network)]
    network: Option<Network>,
}

impl Sources {
    fn addresses(self) -> Vec<Address> {
        let network = self.network;
        let hubs = self.hubs.into_iter();
        let hubs = hubs.filter_map(|hub| Some(Address::Hub(hub, network?)));
        hubs.chain(self.servers.into_iter().map(Address::from))
            .collect()
    }
}

fn parse_network(text: &str) -> Result<Network, hex::FromHexError> {
    let mut network = [0; 8];
    hex::decode_to_slice(text, &mut network)?;
    Ok(Network(network))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run(Arguments::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(arguments: Arguments) -> Result<(), Error> {
    let root = arguments.root;
    match arguments.command {
        Command::Init {
            trusted_root,
            repo_id,
        } => {
            Updater::init(&root, &fs_err::read(trusted_root)?, &repo_id)?;
            println!("Trusting repository {repo_id}");
        }
        Command::Check { sources } => {
            let updater = Updater::open(&root, sources.addresses())?;
            print_report(&updater.check(Timestamp::now()).await?);
        }
        Command::Install { sources, wanted } => {
            let updater = Updater::open(&root, sources.addresses())?;
            let report = updater.check(Timestamp::now()).await?;
            print_omissions(&report);
            match updater.install(&report, wanted.as_ref()).await? {
                Installed::New(version) => println!("Installed {version}"),
                Installed::AlreadyCurrent(version) => println!("{version} is already installed"),
            }
        }
        Command::Status => {
            let updater = Updater::open(&root, Vec::new())?;
            println!("Repository {}", updater.repo_id()?);
            match updater.installed()? {
                Some(version) => println!("Installed {version}"),
                None => println!("Nothing installed"),
            }
        }
    }
    Ok(())
}

/// Says what was left out, since a newer release may be among it.
fn print_omissions(report: &Report) {
    for (channel, reason) in &report.rejected_channels {
        println!("channel {channel} refused: {reason}");
    }
    for (path, reason) in &report.unusable_releases {
        println!("release {path} not usable: {reason}");
    }
}

fn print_report(report: &Report) {
    for (address, status) in &report.sources {
        println!("source {address} {status}");
    }
    print_omissions(report);
    for release in &report.releases {
        println!(
            "release {} ({:?}, {} bytes) from {}",
            release.version, release.kind, release.target.length, release.channel
        );
    }
    if report.releases.is_empty() {
        println!("No release is offered for this platform");
    }
}
