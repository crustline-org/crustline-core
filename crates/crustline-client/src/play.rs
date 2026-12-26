//! Starts San Andreas Multiplayer for a player who has signed in.
//!
//! The game gets a one-time token in place of the nickname, and the server
//! exchanges it for the player. The game itself is not changed, and the secret
//! of the player stays in this program.

use std::net::{SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use crustline_core::announcement::{Endpoint, Purpose, Transport};
use crustline_net::outgoing::{AddressRange, resolve};

#[cfg(target_os = "linux")]
mod wine;

/// Letters and digits of a token, as in the names that the game accepts.
const TOKEN_LENGTH: usize = 20;

const NICKNAME: &str = "PlayerName";
const GAME: &str = "gta_sa.exe";
/// SA-MP starts the game and ends. If it stays, it has read the nickname.
const PATIENCE: Duration = Duration::from_secs(20);

/// What the game has to be told to join the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub address: SocketAddrV4,
    pub token: String,
}

/// Finds the address of the game among those that a server announced. The game
/// knows only IPv4. The server chose the address, so apart from public ones
/// only those in `allowed` are accepted.
pub async fn game_address(
    endpoints: &[Endpoint],
    allowed: &[AddressRange],
) -> Result<SocketAddrV4> {
    let mut endpoints: Vec<_> = endpoints
        .iter()
        .filter(|endpoint| {
            endpoint.purpose == Purpose::Game && endpoint.transport == Transport::Udp
        })
        .collect();
    endpoints.sort_by_key(|endpoint| endpoint.priority);
    let mut last = None;
    for Endpoint { host, port, .. } in endpoints {
        match resolve(host, *port, allowed).await {
            Ok(addresses) => {
                for address in addresses {
                    if let SocketAddr::V4(address) = address {
                        return Ok(address);
                    }
                }
            }
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("the server announced no IPv4 address of a game")))
}

/// Starts the game with the open.mp launcher or, without it, with SA-MP.
/// `directory` is the one with `gta_sa.exe`, if SA-MP does not know it.
pub fn start(ticket: &Ticket, directory: Option<&Path>) -> Result<()> {
    #[cfg(windows)]
    return windows::start(ticket, directory);
    #[cfg(target_os = "linux")]
    return wine::start(ticket, directory);
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (ticket, directory);
        anyhow::bail!("the game can be started only on Windows and Linux; see --no-start")
    }
}

/// The nickname that the player uses in SA-MP. Not known on Linux, because
/// asking Wine can take long.
pub fn usual_nickname() -> Option<String> {
    #[cfg(windows)]
    return windows::usual_nickname();
    #[cfg(not(windows))]
    None
}

/// The folder of the game that SA-MP uses. Not known on Linux, as above.
pub fn usual_directory() -> Option<PathBuf> {
    #[cfg(windows)]
    return windows::game_directory().ok();
    #[cfg(not(windows))]
    None
}

/// Refuses nicknames that no server accepts. Which signs are possible beside
/// letters and digits depends on the server.
pub fn check_nickname(name: &str) -> Result<()> {
    ensure!(
        (3..=24).contains(&name.len()) && name.bytes().all(|c| c.is_ascii_graphic()),
        "a nickname has 3 to 24 Latin letters, digits or signs such as _ and no spaces"
    );
    ensure!(!is_token(name), "this nickname looks like a token");
    Ok(())
}

/// A token can be left in place of the nickname if this program was killed.
fn is_token(name: &str) -> bool {
    name.len() == TOKEN_LENGTH && name.bytes().all(|c| matches!(c, b'A'..=b'Z' | b'2'..=b'7'))
}

/// The program in the command that Windows runs for a link of the launcher,
/// such as `C:\Games\omp-launcher.exe "%1"`.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn program_of(command: &str) -> PathBuf {
    let program = command.trim().trim_end_matches("\"%1\"").trim();
    program.trim_matches('"').into()
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn launcher_arguments(ticket: &Ticket, directory: &str) -> [String; 8] {
    let Ticket { address, token } = ticket;
    [
        "--host".into(),
        address.ip().to_string(),
        "--port".into(),
        address.port().to_string(),
        "--name".into(),
        token.clone(),
        "--gamepath".into(),
        directory.into(),
    ]
}

/// Where SA-MP keeps the nickname.
#[cfg(any(windows, target_os = "linux"))]
trait Nickname {
    fn get(&self) -> Option<String>;
    fn set(&self, name: &str) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

/// SA-MP takes the nickname only from its settings, so it is replaced there
/// until the game has started.
#[cfg(any(windows, target_os = "linux"))]
fn with_nickname(
    settings: &impl Nickname,
    nickname: &str,
    start: impl FnOnce() -> Result<Child>,
) -> Result<()> {
    let usual = settings.get();
    settings.set(nickname)?;
    let started = start().map(|mut child| {
        let begin = Instant::now();
        while matches!(child.try_wait(), Ok(None)) && begin.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    match usual {
        Some(usual) => settings.set(&usual)?,
        None => settings.delete()?,
    }
    started
}

#[cfg(windows)]
mod windows {
    use std::process::Command;

    use anyhow::Context;
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};

    use super::*;

    const SETTINGS: &str = r"Software\SAMP";

    fn settings() -> std::io::Result<RegKey> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(SETTINGS, KEY_READ | KEY_SET_VALUE)
    }

    pub fn usual_nickname() -> Option<String> {
        let name: String = settings().ok()?.get_value(NICKNAME).ok()?;
        (!name.is_empty() && !is_token(&name)).then_some(name)
    }

    pub fn start(ticket: &Ticket, directory: Option<&Path>) -> Result<()> {
        let directory = match directory {
            Some(directory) => directory.to_owned(),
            None => game_directory()?,
        };
        ensure!(
            directory.join(GAME).exists(),
            "there is no {GAME} in {}",
            directory.display()
        );
        if let Some(launcher) = launcher() {
            let path = directory.to_str().context("unusual letters in the path")?;
            let mut command = Command::new(&launcher);
            command.args(launcher_arguments(ticket, path));
            let status = command
                .status()
                .with_context(|| format!("cannot start {}", launcher.display()))?;
            ensure!(status.success(), "the open.mp launcher reports a failure");
            return Ok(());
        }
        let program = directory.join("samp.exe");
        ensure!(
            program.exists(),
            "neither the open.mp launcher nor SA-MP is installed"
        );
        let settings = settings().context("SA-MP has no settings yet; start it once")?;
        with_nickname(&settings, &ticket.token, || {
            Command::new(&program)
                .arg(ticket.address.to_string())
                .current_dir(&directory)
                .spawn()
                .with_context(|| format!("cannot start {}", program.display()))
        })
    }

    pub fn game_directory() -> Result<PathBuf> {
        let game: Option<String> = settings()
            .and_then(|settings| settings.get_value("gta_sa_exe"))
            .ok();
        let game = game.map(PathBuf::from);
        let directory = game.as_deref().and_then(Path::parent);
        Ok(directory
            .context("SA-MP does not know where the game is; use --game-directory")?
            .into())
    }

    /// The open.mp launcher registers itself for links such as omp://.
    fn launcher() -> Option<PathBuf> {
        let key = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(r"Software\Classes\omp\shell\open\command")
            .ok()?;
        let command: String = key.get_value("").ok()?;
        Some(program_of(&command)).filter(|program| program.is_file())
    }

    impl Nickname for RegKey {
        fn get(&self) -> Option<String> {
            self.get_value(NICKNAME).ok()
        }

        fn set(&self, name: &str) -> Result<()> {
            Ok(self.set_value(NICKNAME, &name)?)
        }

        fn delete(&self) -> Result<()> {
            Ok(self.delete_value(NICKNAME)?)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_usual_nickname_comes_back() {
            let user = RegKey::predef(HKEY_CURRENT_USER);
            let path = format!(r"Software\CrustlineTest{}", std::process::id());
            let (key, _) = user.create_subkey(&path).unwrap();
            let seen = || key.get_value::<String, _>(NICKNAME);
            for usual in [None, Some("Alice")] {
                if let Some(usual) = usual {
                    key.set_value(NICKNAME, &usual).unwrap();
                }
                with_nickname(&key, "TOKEN", || {
                    assert_eq!(seen().unwrap(), "TOKEN");
                    Ok(Command::new("cmd").args(["/C", "exit"]).spawn()?)
                })
                .unwrap();
                assert_eq!(seen().ok().as_deref(), usual);
            }
            assert!(with_nickname(&key, "TOKEN", || anyhow::bail!("no game")).is_err());
            assert_eq!(seen().unwrap(), "Alice");
            user.delete_subkey_all(&path).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use crustline_core::announcement::Kind;

    use super::*;

    fn endpoint(purpose: Purpose, transport: Transport, host: &str, priority: u8) -> Endpoint {
        Endpoint {
            kind: Kind::Direct,
            purpose,
            transport,
            host: host.into(),
            port: 7777,
            priority: priority.into(),
        }
    }

    #[tokio::test]
    async fn the_game_is_at_the_preferred_ipv4_address() {
        let endpoints = [
            endpoint(Purpose::Node, Transport::Tcp, "8.8.8.1", 0),
            endpoint(Purpose::Game, Transport::Tcp, "8.8.8.2", 0),
            endpoint(Purpose::Game, Transport::Udp, "2a00::1", 0),
            endpoint(Purpose::Game, Transport::Udp, "8.8.8.4", 2),
            endpoint(Purpose::Game, Transport::Udp, "8.8.8.3", 1),
        ];
        let address = game_address(&endpoints, &[]).await.unwrap();
        assert_eq!(address, "8.8.8.3:7777".parse().unwrap());
        assert!(game_address(&endpoints[..3], &[]).await.is_err());
    }

    #[tokio::test]
    async fn a_local_game_has_to_be_allowed() {
        let endpoints = [endpoint(Purpose::Game, Transport::Udp, "192.168.1.5", 0)];
        assert!(game_address(&endpoints, &[]).await.is_err());
        let allowed = ["192.168.1.0/24".parse().unwrap()];
        assert!(game_address(&endpoints, &allowed).await.is_ok());
    }

    #[test]
    fn the_launcher_is_found_in_its_command() {
        let program = Path::new(r"C:\Program Files\open.mp\omp-launcher.exe");
        for command in [
            r#"C:\Program Files\open.mp\omp-launcher.exe "%1""#,
            r#""C:\Program Files\open.mp\omp-launcher.exe" "%1""#,
        ] {
            assert_eq!(program_of(command), program);
        }
    }

    #[test]
    fn a_nickname_is_not_mistaken_for_a_token() {
        assert!(is_token("ABCDEFGHIJKLMNOPQ234"));
        for name in ["Alice", "abcdefghijklmnopq234", "ABCDEFGHIJKLMNOPQ23_", ""] {
            assert!(!is_token(name), "{name}");
        }
    }

    #[test]
    fn impossible_nicknames_are_refused() {
        for name in ["Al", "Alice Cooper", "Алиса", "ABCDEFGHIJKLMNOPQ234"] {
            assert!(check_nickname(name).is_err(), "{name}");
        }
        assert!(check_nickname("[TAG]Alice_Cooper").is_ok());
    }

    #[test]
    fn the_launcher_gets_the_token_as_the_name() {
        let ticket = Ticket {
            address: "192.0.2.7:7777".parse().unwrap(),
            token: "ABCDEFGHIJKLMNOPQ234".into(),
        };
        let arguments = launcher_arguments(&ticket, r"C:\Games\GTA").join(" ");
        let expected =
            r"--host 192.0.2.7 --port 7777 --name ABCDEFGHIJKLMNOPQ234 --gamepath C:\Games\GTA";
        assert_eq!(arguments, expected);
    }
}
