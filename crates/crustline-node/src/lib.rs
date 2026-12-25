//! The Crustline node, which runs beside a game server.
//!
//! - [`identity`] keeps the working key of the server.
//! - [`endpoint`] signs players in.
//! - [`publisher`] announces the server to several Hubs.

pub mod accounts;
pub mod endpoint;
pub mod identity;
pub mod publisher;

fn random() -> anyhow::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("no random numbers: {error}"))?;
    Ok(bytes)
}
