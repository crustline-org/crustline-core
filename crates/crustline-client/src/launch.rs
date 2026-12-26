//! Starts a game that contains the Crustline library, for a player who has
//! signed in.

use std::ffi::OsString;
use std::path::Path;

use anyhow::{Context, Result, bail};
use crustline_core::announcement::{Announcement, Endpoint, Purpose, Transport};
use crustline_core::compat::{Descriptor, Setup, Verdict, compare};
use crustline_core::phrase::Entropy;
use crustline_core::record::SubjectId;
use crustline_net::outgoing::{AddressRange, resolve};
use tokio::process::Command;

use crate::helper::{About, Address, Helper, VARIABLE, Visit};
use crate::profile::Profile;

/// Reads the file that comes with the game and says what the player has.
pub fn read_setup(path: &Path) -> Result<Setup> {
    let text = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_slice(&text).with_context(|| format!("{} has a mistake", path.display()))
}

/// Refuses a server that does not fit the game. If that is not known, the
/// player has to accept it.
pub fn check(game: &str, server: &Descriptor, player: &Setup, accept_unknown: bool) -> Result<()> {
    let findings = compare(game, server, player);
    match findings.verdict() {
        Verdict::Compatible => Ok(()),
        Verdict::Unknown if accept_unknown => Ok(()),
        Verdict::Unknown => bail!(
            "it is not known whether this game fits the server; unknown: {}. To try it anyway, \
             add --accept-unknown",
            findings.unknown.join(", ")
        ),
        Verdict::Incompatible => bail!(
            "this game does not fit the server: {}",
            findings.incompatible.join("; ")
        ),
    }
}

/// The addresses of the game, the best first. The server chose them, so apart
/// from public ones only those in `allowed` are accepted.
async fn addresses(endpoints: &[Endpoint], allowed: &[AddressRange]) -> Result<Vec<Address>> {
    let endpoints = endpoints.iter();
    let mut endpoints: Vec<_> = endpoints
        .filter(|endpoint| endpoint.purpose == Purpose::Game)
        .collect();
    endpoints.sort_by_key(|endpoint| endpoint.priority);
    let mut found = Vec::new();
    let mut last = None;
    for endpoint in endpoints {
        let transport = match endpoint.transport {
            Transport::Udp => "udp",
            Transport::Tcp => "tcp",
            Transport::Quic => "quic",
        };
        match resolve(&endpoint.host, endpoint.port, allowed).await {
            Ok(addresses) => found.extend(addresses.iter().map(|address| Address {
                transport,
                host: address.ip().to_string(),
                port: address.port(),
            })),
            Err(error) => last = Some(error),
        }
    }
    if found.is_empty() {
        bail!(last.unwrap_or_else(|| anyhow::anyhow!("the server announced no address of a game")));
    }
    Ok(found)
}

/// Prepares to answer a game for the server, which the player has visited.
pub async fn helper(
    profile: &Profile,
    server: SubjectId,
    allowed: &[AddressRange],
    nickname: Option<&str>,
) -> Result<Helper> {
    let visit = game_visit(profile, server, allowed, nickname, None).await?;
    Ok(Helper::new(visit))
}

/// What a helper needs to answer a game for the server, which the player has
/// visited. `language` is what the player reads, if the program knows it.
pub async fn game_visit(
    profile: &Profile,
    server: SubjectId,
    allowed: &[AddressRange],
    nickname: Option<&str>,
    language: Option<&str>,
) -> Result<Visit> {
    let saved = profile.server(server).context("the server is not saved")?;
    let announcement: Announcement = saved
        .announcement()
        .context("the saved announcement cannot be read")?;
    let about = About {
        server_id: hex::encode(server.0),
        addresses: addresses(&announcement.endpoints, allowed).await?,
        game: announcement.game,
        name: announcement.name,
        nickname: nickname.map(Into::into),
        language: language.map(Into::into),
    };
    Ok(Visit {
        network: profile.network(),
        server,
        identity: saved.identity.clone(),
        endpoints: announcement.endpoints,
        allowed: allowed.into(),
        secret: Entropy::new(*profile.secret().as_bytes()),
        nickname: nickname.map(Into::into),
        about,
    })
}

/// Runs the game until it ends. Returns whether it reports success.
pub async fn run(helper: Helper, command: &[OsString]) -> Result<bool> {
    let (program, arguments) = command.split_first().context("name the game to start")?;
    let session = helper.start().await?;
    let status = Command::new(program)
        .args(arguments)
        .env(VARIABLE, session)
        .status()
        .await
        .with_context(|| format!("cannot start {}", Path::new(program).display()))?;
    Ok(status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test R9-3 of the architecture plan.
    #[test]
    fn an_unknown_result_has_to_be_accepted() {
        let (server, mut player) = (Descriptor::default(), Setup::default());
        player.game = Some("org.example.game".into());
        assert!(check("org.example.game", &server, &player, false).is_err());
        assert!(check("org.example.game", &server, &player, true).is_ok());
        assert!(check("org.example.other", &server, &player, true).is_err());
    }
}
