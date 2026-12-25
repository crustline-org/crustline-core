use std::collections::HashSet;
use std::net::SocketAddr;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use crustline_core::record::SubjectId;
use crustline_net::outgoing::AddressRange;
use crustline_relay::relay::{Admission, Options, Relay};

/// Experimental Crustline relay: forwards players to game servers whose
/// address nobody should know.
///
/// The operator of a relay sees the addresses of its servers and of their
/// players.
#[derive(Parser)]
#[command(version)]
struct Arguments {
    /// Where nodes open their tunnels (UDP). Players connect to the same IP
    /// address. On a machine with several, name one of them.
    #[arg(long, default_value = "0.0.0.0:7445")]
    listen: SocketAddr,
    /// Public ports for the servers (TCP and UDP). Each server needs two.
    #[arg(long, value_name = "FIRST-LAST", default_value = "7000-7999", value_parser = parse_ports)]
    ports: RangeInclusive<u16>,
    /// ServerID of a server that may use the relay. Can be repeated.
    #[arg(long = "server", value_name = "SERVERID", value_parser = parse_server)]
    servers: Vec<SubjectId>,
    /// Let every server use the relay, up to 100 at the same time.
    #[arg(long, conflicts_with = "servers")]
    everybody: bool,
    /// File with the secret key of the relay. It is created at the first start.
    #[arg(long, default_value = "relay.key")]
    key: PathBuf,
    /// File with the ports that each server has had.
    #[arg(long, default_value = "relay-ports.json")]
    port_book: PathBuf,
    /// Allow Hubs in this local network, such as 192.168.1.0/24. Can be
    /// repeated.
    #[arg(long = "allow-network", value_name = "NETWORK")]
    allowed_networks: Vec<AddressRange>,
}

fn parse_ports(text: &str) -> Result<RangeInclusive<u16>> {
    let (first, last) = text.split_once('-').context("expected FIRST-LAST")?;
    let (first, last) = (first.parse()?, last.parse()?);
    ensure!(first > 0 && first < last, "at least two ports are needed");
    Ok(first..=last)
}

fn parse_server(text: &str) -> Result<SubjectId> {
    let mut id = [0; 32];
    hex::decode_to_slice(text, &mut id).context("expected 64 hexadecimal digits")?;
    Ok(SubjectId(id))
}

#[tokio::main]
async fn main() -> Result<()> {
    let arguments = Arguments::parse();
    ensure!(
        arguments.everybody || !arguments.servers.is_empty(),
        "name the servers that may use the relay with --server, or allow all with --everybody"
    );
    let relay = Relay::bind(Options {
        listen: arguments.listen,
        key: arguments.key,
        ports: arguments.ports.clone(),
        port_book: arguments.port_book,
        admission: if arguments.everybody {
            Admission::Everybody
        } else {
            Admission::Servers(HashSet::from_iter(arguments.servers))
        },
        allowed_networks: arguments.allowed_networks,
    })?;
    let address = relay.local_addr()?;
    let id = hex::encode(relay.id());
    let (first, last) = (arguments.ports.start(), arguments.ports.end());
    println!("RelayID: {id}");
    if address.ip().is_unspecified() {
        println!(
            "For the node: <address of this machine>:{}#{id}",
            address.port()
        );
    } else {
        println!("For the node: {address}#{id}");
    }
    println!(
        "The firewall has to let in UDP {}, and TCP and UDP {first} to {last}",
        address.port()
    );
    if let Some(size) = relay.small_buffer() {
        println!(
            "This system gives a socket only {} kB of memory, so packets can get lost when many\n\
             arrive at once. The README says how to change it.",
            size / 1024
        );
    }
    relay.run(shutdown_requested()).await;
    Ok(())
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
