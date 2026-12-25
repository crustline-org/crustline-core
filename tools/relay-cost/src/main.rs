//! Measures what a relay costs: the same players reach the same game directly
//! and through a relay, which run as separate processes.

mod game;
mod link;
mod players;
mod processes;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use crustline_relay::address::RelayAddress;

use crate::link::Quality;
use crate::players::{Load, download, play};
use crate::processes::{Path, Setup};

#[derive(Parser)]
#[command(subcommand_negates_reqs = true)]
struct Options {
    /// The program crustline-relay.
    #[arg(required = true)]
    relay: Option<PathBuf>,
    /// Seconds for each line of the result.
    #[arg(long, default_value_t = 8)]
    seconds: u64,
    #[command(subcommand)]
    part: Option<Part>,
}

/// One of the processes. The tool starts them by itself.
#[derive(Subcommand)]
enum Part {
    /// Answers packets, and sends data over TCP.
    Game,
    /// Keeps a tunnel, as a node does.
    Node {
        relay: RelayAddress,
        game: SocketAddr,
        directory: PathBuf,
    },
    /// Passes packets on like a long line.
    Link {
        target: SocketAddr,
        #[command(flatten)]
        quality: Quality,
    },
}

const GAMES: [(&str, Load); 4] = [
    ("100 players", Load::new(100, 50, 100, 500)),
    ("500 players", Load::new(500, 50, 100, 500)),
    ("1000 players", Load::new(1000, 50, 100, 500)),
    ("100 players, large packets", Load::new(100, 50, 100, 1400)),
];

const LINES: [(&str, Quality); 3] = [
    ("20 ms, no loss", Quality::new(10, 0.0)),
    ("20 ms, 1% loss", Quality::new(10, 1.0)),
    ("80 ms, 3% loss", Quality::new(40, 3.0)),
];

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    match options.part {
        Some(Part::Game) => return game::run().await,
        Some(Part::Node {
            relay,
            game,
            directory,
        }) => return processes::run_node(relay, game, directory).await,
        Some(Part::Link { target, quality }) => return link::run(target, quality).await,
        None => {}
    }
    let relay = options.relay.unwrap_or_default();
    let relay = std::path::absolute(&relay)?;
    ensure!(relay.exists(), "{} does not exist", relay.display());
    let time = Duration::from_secs(options.seconds);

    println!("Within one machine\n");
    print_head();
    let setup = Setup::start(&relay, None).await?;
    for (name, load) in GAMES {
        for path in [Path::Direct, Path::Relay] {
            measure(name, path, &setup, load, time).await?;
        }
    }
    println!("\nTCP, one connection\n");
    println!("| Path | Mbit/s |\n|---|---:|");
    for path in [Path::Direct, Path::Relay] {
        let (bytes, elapsed) = download(setup.address(path), time / 2).await?;
        println!("| {path} | {:.0} |", megabits(bytes, elapsed));
    }
    drop(setup);

    println!("\nOver a long line, 100 players\n");
    print_head();
    let load = GAMES[0].1;
    for (name, quality) in LINES {
        let setup = Setup::start(&relay, Some(quality)).await?;
        for path in [Path::Direct, Path::Relay] {
            measure(name, path, &setup, load, time).await?;
        }
        if quality.loss > 0.0 {
            continue;
        }
        let address = setup.address(Path::Relay);
        let loading = tokio::spawn(download(address, time + Duration::from_secs(1)));
        tokio::time::sleep(Duration::from_secs(1)).await;
        let name = format!("{name}, during a download");
        measure(&name, Path::Relay, &setup, load, time).await?;
        let (bytes, elapsed) = loading.await??;
        println!("\nThe download: {:.0} Mbit/s\n", megabits(bytes, elapsed));
        print_head();
    }
    Ok(())
}

fn print_head() {
    println!(
        "| Load | Path | Packets/s, both ways | Lost | Median, ms | 99%, ms | 99.9%, ms | \
         Relay CPU | Node CPU |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|---:|---:|");
}

async fn measure(name: &str, path: Path, setup: &Setup, load: Load, time: Duration) -> Result<()> {
    let address = setup.address(path);
    // The first packets make the ways that the others take.
    play(address, load, Duration::from_secs(1)).await?;
    let (cpu, start) = (setup.cpu()?, Instant::now());
    let result = play(address, load, time).await?;
    let elapsed = start.elapsed().as_secs_f64();
    let used = setup.cpu()?;
    let share = |index: usize| match path {
        Path::Direct => "".into(),
        Path::Relay => format!("{:.0}%", 100.0 * (used[index] - cpu[index]) / elapsed),
    };
    println!(
        "| {name} | {path} | {:.0} | {:.2}% | {:.2} | {:.2} | {:.2} | {} | {} |",
        2.0 * result.sent as f64 / time.as_secs_f64(),
        100.0 * (1.0 - result.times.len() as f64 / result.sent as f64),
        result.quantile(0.5),
        result.quantile(0.99),
        result.quantile(0.999),
        share(0),
        share(1),
    );
    Ok(())
}

fn megabits(bytes: u64, elapsed: Duration) -> f64 {
    bytes as f64 * 8.0 / 1e6 / elapsed.as_secs_f64()
}
