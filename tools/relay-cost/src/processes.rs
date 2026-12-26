//! Starts the processes and connects them.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use anyhow::{Context, Result};
use crustline_core::record::Network;
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::system_clock;
use crustline_relay::address::RelayAddress;
use crustline_relay::tunnel::{Credentials, Ports, State, Targets, keep};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::watch;

use crate::link::Quality;

#[derive(Clone, Copy)]
pub enum Path {
    Direct,
    Relay,
}

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Direct => "Direct",
            Self::Relay => "Relay",
        })
    }
}

/// A game that can be reached directly and through a relay. If there is a long
/// line, it is on both ways: before the game, and between the relay and the
/// node.
pub struct Setup {
    direct: SocketAddr,
    relayed: SocketAddr,
    relay: Process,
    node: Process,
    _others: Vec<Process>,
    _directory: TempDir,
}

struct Process {
    child: Child,
    output: Lines<BufReader<ChildStdout>>,
}

impl Process {
    fn start(command: &mut Command) -> Result<Self> {
        let mut child = command.stdout(Stdio::piped()).kill_on_drop(true).spawn()?;
        let output = child.stdout.take().context("no output")?;
        Ok(Self {
            child,
            output: BufReader::new(output).lines(),
        })
    }

    async fn line(&mut self) -> Result<String> {
        let line = self.output.next_line().await?;
        line.context("a process has ended early")
    }

    /// Seconds of processor time so far.
    fn cpu(&self) -> Result<f64> {
        let id = self.child.id().context("a process has ended early")?;
        let stat = std::fs::read_to_string(format!("/proc/{id}/stat"))?;
        // The name of the program before that may contain spaces.
        let (_, fields) = stat.rsplit_once(')').context("unexpected format")?;
        let mut ticks = fields.split_whitespace().skip(11).map(str::parse::<f64>);
        let mut next = || ticks.next().context("unexpected format");
        // Linux counts hundredths of a second here.
        Ok((next()?? + next()??) / 100.0)
    }
}

impl Setup {
    pub async fn start(relay: &PathBuf, quality: Option<Quality>) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let this = std::env::current_exe()?;
        let mut others = Vec::new();
        let mut game = Process::start(Command::new(&this).arg("game"))?;
        let game_address: SocketAddr = game.line().await?.parse()?;
        others.push(game);
        let mut direct = game_address;

        let mut relay = Process::start(
            Command::new(relay)
                .current_dir(directory.path())
                .args(["--listen", "127.0.0.1:0", "--ports", "24900-24909"])
                .arg("--everybody"),
        )?;
        let mut address: RelayAddress = loop {
            if let Some(address) = relay.line().await?.strip_prefix("For the node: ") {
                break address.parse()?;
            }
        };
        if let Some(quality) = quality {
            let to_relay = format!("{}:{}", address.host, address.port).parse()?;
            for (target, result) in [(game_address, &mut direct), (to_relay, &mut { to_relay })] {
                let mut command = Command::new(&this);
                command.args(["link", &target.to_string()]);
                command.args([quality.delay.to_string(), quality.loss.to_string()]);
                let mut link = Process::start(&mut command)?;
                *result = link.line().await?.parse()?;
                if target == to_relay {
                    address.port = result.port();
                }
                others.push(link);
            }
        }
        let mut node = Process::start(
            Command::new(&this)
                .args(["node", &address.to_string(), &game_address.to_string()])
                .arg(directory.path()),
        )?;
        let relayed = node.line().await?.parse()?;
        Ok(Self {
            direct,
            relayed,
            relay,
            node,
            _others: others,
            _directory: directory,
        })
    }

    pub fn address(&self, path: Path) -> SocketAddr {
        match path {
            Path::Direct => self.direct,
            Path::Relay => self.relayed,
        }
    }

    /// Processor time of the relay and of the node.
    pub fn cpu(&self) -> Result<[f64; 2]> {
        Ok([self.relay.cpu()?, self.node.cpu()?])
    }
}

pub async fn run_node(relay: RelayAddress, game: SocketAddr, directory: PathBuf) -> Result<()> {
    let path = directory.join("server.identity");
    let network = Network(*b"relaycst");
    let identity = LocalIdentity::create(&path, network, &new_entropy()?, system_clock())?;
    let targets = Targets {
        sign_in: game,
        game,
    };
    let wish = Ports {
        sign_in: 7443,
        game: game.port(),
    };
    let (sender, mut states) = watch::channel(State::Opening);
    let host = relay.host.clone();
    tokio::spawn(keep(
        relay,
        Arc::new(Credentials::new(&identity)),
        targets,
        wish,
        sender,
    ));
    loop {
        match &*states.borrow_and_update() {
            State::Open(link) => println!("{host}:{}", link.ports().game),
            State::Failed(reason) => eprintln!("{reason}"),
            State::Opening => {}
        }
        states.changed().await?;
    }
}
