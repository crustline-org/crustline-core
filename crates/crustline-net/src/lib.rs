//! What all Crustline programs that talk over the network have in common.
//!
//! - [`identity`] keeps the working key of this machine.
//! - [`tls`] opens encrypted connections. Certificates are self-signed and
//!   carry no trust.
//! - [`server`] serves HTTP over such connections.
//! - [`hello`] proves who is at the other end of a connection to a Hub.
//! - [`hub`] sends requests to a Hub that has proven its identity.
//! - [`door`] seals the packets of a game on their way through the node.
//! - [`datagrams`] sends and receives them.
//! - [`loopback`] is for servers that only this machine can reach.
//! - [`candidate`] decides which Hubs named by strangers may be tried.
//! - [`failure`] keeps a failure that repeats from filling the log.
//! - [`files`] asks the system for room for many connections.
//! - [`reach`] is what a Hub says about the public addresses of a server.
//! - [`outgoing`] refuses addresses that a stranger must not choose.

pub mod candidate;
pub mod datagrams;
pub mod door;
pub mod failure;
pub mod files;
pub mod hello;
pub mod hub;
pub mod identity;
pub mod loopback;
pub mod outgoing;
pub mod private_file;
mod progress;
pub mod reach;
mod senders;
pub mod server;
pub mod tls;

use std::time::{SystemTime, UNIX_EPOCH};

/// The time of this machine in Unix milliseconds.
pub fn system_clock() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// Unpredictable bytes for keys and one-time values.
pub fn random<const N: usize>() -> anyhow::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("no random numbers: {error}"))?;
    Ok(bytes)
}
