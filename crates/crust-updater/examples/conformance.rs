//! Lets the official TUF conformance tests drive the updater's TUF client.
//!
//! It uses the same `Client`, `Source` and download code as the updater, not the
//! library underneath. See the README for how to run the tests.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use crust_updater::tuf::{Client, Target};
use crust_updater::{Source, fetch_verified};
use jiff::Timestamp;
use sha2::{Digest, Sha256};
use url::Url;

type Error = Box<dyn std::error::Error>;

#[derive(Parser)]
struct Arguments {
    #[arg(long)]
    metadata_dir: PathBuf,
    #[arg(long)]
    metadata_url: Option<Url>,
    #[arg(long = "target-name")]
    target_names: Vec<String>,
    #[arg(long)]
    target_base_url: Option<Url>,
    #[arg(long)]
    target_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Init { trusted_root: PathBuf },
    Refresh,
    Download,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run(Arguments::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(arguments: Arguments) -> Result<(), Error> {
    if let Command::Init { trusted_root } = arguments.command {
        // The protocol asks for a plain copy: a bad root must fail on refresh.
        std::fs::create_dir_all(&arguments.metadata_dir)?;
        std::fs::copy(trusted_root, arguments.metadata_dir.join("root.json"))?;
        return Ok(());
    }

    let metadata_url = arguments.metadata_url.ok_or("--metadata-url is missing")?;
    let targets_url = arguments.target_base_url.as_ref().unwrap_or(&metadata_url);
    let source = Source::with_urls(&metadata_url, targets_url)?;
    let mut client = Client::open(&arguments.metadata_dir, source.clone(), None)?;
    client.refresh(Timestamp::now()).await?;

    if matches!(arguments.command, Command::Download) {
        let directory = arguments.target_dir.ok_or("--target-dir is missing")?;
        for name in &arguments.target_names {
            let target = client.target(name, Timestamp::now()).await?;
            let target = target.ok_or_else(|| format!("{name} is not offered"))?;
            download(&source, &target, &directory).await?;
        }
    }
    Ok(())
}

async fn download(source: &Source, target: &Target, directory: &Path) -> Result<(), Error> {
    let path = directory.join(hex::encode(&target.path));
    let cached =
        std::fs::read(&path).is_ok_and(|content| Sha256::digest(content)[..] == target.sha256);
    if !cached {
        let mut content = Vec::new();
        fetch_verified(source, target, &mut content).await?;
        std::fs::write(path, content)?;
    }
    Ok(())
}
