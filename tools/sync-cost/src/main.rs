//! Check K-6 of the roadmap: what it costs to synchronize 10,000 servers, and
//! whether Hubs need to compare announcements regularly.
//!
//! Starts real Hubs as separate processes. They read each other through
//! proxies that count bytes. They speak HTTP without TLS, so that the numbers
//! do not depend on it. Only `network`, for Hubs on two machines, uses TLS. See the README for the use and the results.

use std::path::Path;

use anyhow::{Result, bail};
use crustline_core::record::Network;

mod cost;
mod hub;
mod methods;
mod network;
mod observation;
mod proxy;
mod server;

const NETWORK: Network = Network(*b"sync-k6\0");
const USAGE: &str = "usage: crustline-sync-cost <path of crustline-hub> \
    [methods | network <address to listen on> <address of the other Hub>] [--quick]";

#[tokio::main]
async fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        [program] => cost::run(Path::new(program)).await,
        [program, "methods"] => methods::run(Path::new(program), &methods::REAL).await,
        [program, "methods", "--quick"] => methods::run(Path::new(program), &methods::QUICK).await,
        [program, "network", listen, there] => {
            network::run(Path::new(program), listen, there, &network::REAL).await
        }
        [program, "network", listen, there, "--quick"] => {
            network::run(Path::new(program), listen, there, &network::QUICK).await
        }
        _ => bail!(USAGE),
    }
}
