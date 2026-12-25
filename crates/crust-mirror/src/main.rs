use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use crust_mirror::offer;
use crustline_core::record::Network;
use crustline_net::hub::{HubAddress, HubConnector};

/// Offers a repository of signed updates to Hubs.
///
/// Any Hub that carries this repository accepts it from anyone, because it
/// checks the signatures itself. Hubs that already have it are not changed.
#[derive(Parser)]
#[command(version)]
struct Options {
    /// Directory with `metadata` and `targets`, as published by crust-release
    #[arg(long, value_name = "DIRECTORY")]
    repo: PathBuf,
    /// Address of a Hub, such as https://192.0.2.1:8443#HUBID. Can be repeated
    #[arg(long = "hub", value_name = "ADDRESS", required = true)]
    hubs: Vec<HubAddress>,
    /// Network of the Hubs, 16 hexadecimal digits
    #[arg(long, value_parser = parse_network)]
    network: Network,
}

fn parse_network(text: &str) -> Result<Network, hex::FromHexError> {
    let mut network = [0; 8];
    hex::decode_to_slice(text, &mut network)?;
    Ok(Network(network))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let options = Options::parse();
    let mut result = ExitCode::SUCCESS;
    for hub in options.hubs {
        let connector = HubConnector::new(hub.clone(), options.network);
        match offer(&options.repo, &connector).await {
            Ok(offered) => println!("{hub} is up to date, {} files sent", offered.files_sent),
            Err(error) => {
                eprintln!("{hub}: {error:#}");
                result = ExitCode::FAILURE;
            }
        }
    }
    result
}
