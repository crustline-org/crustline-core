use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Parser;
use crustline_core::record::Network;
use crustline_desk::book::Book;
use crustline_desk::look::Look;
use crustline_desk::page::Desk;
use crustline_desk::publish::Publisher;
use crustline_net::hub::HubAddress;
use crustline_net::outgoing::AddressRange;
use crustline_node::panel::access;
use tokio::net::TcpListener;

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
    /// A clone of the repository of the launcher, on its branch `main`. Without
    /// it, the desk only collects decisions.
    #[arg(long, value_name = "DIRECTORY")]
    launcher: Option<PathBuf>,
    /// The key that signs the list, as `crust-release` names it.
    #[arg(long, default_value = "tpm:servers")]
    key: String,
    /// The program that signs.
    #[arg(long, value_name = "PROGRAM", default_value = "crust-release")]
    signer: PathBuf,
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
    let book = Book::open(&options.data)?;
    let publisher = options.launcher.map(|clone| Publisher {
        clone,
        signer: options.signer,
        key: options.key,
        network: hex::encode(options.network.0),
        directory: options.data.clone(),
    });
    if let Some(publisher) = &publisher {
        let updated = publisher.update().await;
        updated.context("cannot update the clone of the launcher")?;
        publisher.published()?;
    }
    let look = Look::new(options.network, options.hubs, options.allowed_networks);
    let desk = Arc::new(Desk::new(look, book, publisher)?);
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
