use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use crust_mirror::offer;
use url::Url;

/// Offers a repository of signed updates to Hubs.
///
/// Any Hub that carries this repository accepts it from anyone, because it
/// checks the signatures itself. Hubs that already have it are not changed.
#[derive(Parser)]
#[command(version)]
struct Options {
    /// Directory with `metadata` and `targets`, as published by crust-release
    #[arg(long, value_name = "DIRECTORY")]
    repo: PathBuf,
    /// Address of a Hub, such as http://192.0.2.1:8080. Can be repeated
    #[arg(long = "hub", value_name = "URL", required = true)]
    hubs: Vec<Url>,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let options = Options::parse();
    let mut result = ExitCode::SUCCESS;
    for hub in &options.hubs {
        match offer(&options.repo, hub).await {
            Ok(offered) => println!("{hub} is up to date, {} files sent", offered.files_sent),
            Err(error) => {
                eprintln!("{hub}: {error:#}");
                result = ExitCode::FAILURE;
            }
        }
    }
    result
}
