//! Signs a player in to a server that they have chosen, at its saved address or
//! through the Hubs.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use crustline_core::announcement::Endpoint;
use crustline_core::record::SubjectId;
use crustline_net::system_clock;

use crate::device::{self, Chip};
use crate::gather::Question;
use crate::hubs::Hubs;
use crate::join::{Joined, Refusal, Target, join_from};
use crate::profile::{Profile, SavedServer};

pub struct Visited {
    pub joined: Joined,
    /// The addresses that the server announced.
    pub endpoints: Vec<Endpoint>,
    /// How long the successful way took.
    pub took: Duration,
}

/// Uses the saved address first and asks the Hubs only if the server is not
/// there. Saves the server afterwards.
pub async fn visit(
    profile: &mut Profile,
    hubs: &mut Hubs,
    id: SubjectId,
    nickname: Option<&str>,
) -> Result<Visited> {
    let network = profile.network();
    ensure!(
        hubs.network() == network,
        "the player belongs to another network"
    );
    let saved = profile.server(id).cloned();
    if let Some(saved) = &saved {
        let endpoints = saved.endpoints();
        match sign_in(profile, hubs, id, &saved.identity, endpoints, nickname).await {
            Ok(visited) => {
                let server = SavedServer {
                    identity: visited.joined.identity.clone(),
                    announcement: saved.announcement.clone(),
                };
                profile.remember(id, server)?;
                return Ok(visited);
            }
            // Asking the Hubs for another address would not change its mind.
            Err(error) if error.is::<Refusal>() => return Err(error),
            Err(error) => hubs.note(&format!("not at the saved address: {error:#}")),
        }
    }
    let start = Instant::now();
    let found = hubs.ask(&Question::Server(id)).await?;
    let mut identity = found.identity;
    let servers = found.catalog.servers.iter();
    let server = servers
        .max_by_key(|server| server.ts)
        .context("no Hub knows this server")?;
    identity.extend(saved.into_iter().flat_map(|saved| saved.identity));
    let endpoints = server.announcement.endpoints.clone();
    let mut visited = sign_in(profile, hubs, id, &identity, endpoints, nickname).await?;
    visited.took = start.elapsed();
    let server = SavedServer {
        identity: visited.joined.identity.clone(),
        announcement: server.record.wire().to_vec(),
    };
    profile.remember(id, server)?;
    Ok(visited)
}

async fn sign_in(
    profile: &Profile,
    hubs: &Hubs,
    server: SubjectId,
    identity: &[Vec<u8>],
    endpoints: Vec<Endpoint>,
    nickname: Option<&str>,
) -> Result<Visited> {
    let start = Instant::now();
    let target = Target {
        network: profile.network(),
        server,
        identity,
    };
    let chip = device::this_computer();
    let joined = join_from(
        &target,
        &endpoints,
        hubs.allowed(),
        profile.player()?.as_ref(),
        system_clock(),
        nickname,
        chip.as_ref().map(|chip| chip as &dyn Chip),
    )
    .await?;
    Ok(Visited {
        joined,
        endpoints,
        took: start.elapsed(),
    })
}
