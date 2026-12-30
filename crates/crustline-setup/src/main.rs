//! Installs a Crustline node as a service and looks after it.

mod automatic;
mod distribution;
mod guide;
mod launch;
mod node;
mod owner;
mod prompt;
mod restart;
mod service;
mod updates;

use std::io::{IsTerminal, stdin, stdout};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use crust_updater::RepoId;
use crustline_node::home::Home;
use semver::Version;

use automatic::Automatic;
use node::Installation;
use owner::Answers;
use prompt::Prompt;

/// Installs a Crustline node and looks after it.
///
/// Without a command, it installs the node and asks what it needs to know.
#[derive(Parser)]
#[command(version)]
struct Options {
    /// Directory of the installation. Without it, the one that this program
    /// belongs to
    #[arg(long, env = "CRUSTLINE_ROOT")]
    root: Option<PathBuf>,
    /// Run this node instead of an installed version, for container images
    #[arg(long, env = "CRUSTLINE_PROGRAM", hide = true)]
    program: Option<PathBuf>,
    /// Directory with a distribution to use instead of the built-in one
    #[arg(long, value_name = "DIRECTORY")]
    distribution: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Install the node, or repair an installation
    Install(Box<InstallOptions>),
    /// Make the settings and the identity in a container
    Configure(Box<Answers>),
    /// Show the state of the node and which Hubs list the server
    Status,
    /// Show a one-time link to the panel of the server
    Panel {
        /// The one on this machine, although the settings name another one
        #[arg(long)]
        local: bool,
    },
    /// Install the newest version
    Update {
        /// Only show whether there is one
        #[arg(long, conflicts_with = "version")]
        check: bool,
        /// Install this version instead of the newest
        #[arg(long)]
        version: Option<Version>,
        /// Of a protected server: let the Hubs see the address of this machine
        #[arg(long)]
        reveal_address: bool,
        /// Go back to the version before the present one
        #[arg(long, conflicts_with_all = ["check", "version"])]
        previous: bool,
        /// Do what the settings allow. The system calls this regularly
        #[arg(long, hide = true, conflicts_with_all = ["check", "version", "previous"])]
        scheduled: bool,
    },
    /// Turn a Hub inside the node on or off. It is off by default
    Hub {
        state: Switch,
        /// Write the recovery phrase of the Hub to this file
        #[arg(long, value_name = "FILE")]
        phrase_to: Option<PathBuf>,
    },
    /// Download the verified container image of the newest version
    Image {
        /// Identifier of the repository, from an independent source
        #[arg(long)]
        repo_id: RepoId,
        #[arg(long, value_name = "FILE")]
        output: PathBuf,
    },
    /// Remove the node, but keep its identity, settings and data
    Uninstall {
        /// Delete them too. Without the recovery phrase, the server is lost
        #[arg(long)]
        delete_data: bool,
    },
    /// Open the ports of the node in the firewall of this machine
    OpenPorts,
    /// Add or remove the rules of the firewall. A service calls this
    #[cfg(unix)]
    #[command(hide = true)]
    Firewall { state: Switch },
    /// Run the node. The service calls this
    #[command(hide = true)]
    Run,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Switch {
    On,
    Off,
}

#[derive(Args, Default)]
struct InstallOptions {
    /// Identifier of the repository, from an independent source. Otherwise you
    /// are asked to compare it
    #[arg(long)]
    repo_id: Option<RepoId>,
    /// Install this version instead of the newest
    #[arg(long)]
    version: Option<Version>,
    #[command(flatten)]
    automatic: Automatic,
    #[command(flatten)]
    answers: Answers,
}

fn main() -> ExitCode {
    let options = Options::parse();
    // The window of a program that was double-clicked closes with it.
    let has_own_window = cfg!(windows) && options.command.is_none() && stdin().is_terminal();
    let result = run(options);
    if let Err(error) = &result {
        eprintln!("\nerror: {error:#}");
    }
    if has_own_window {
        println!("\nPress Enter to close this window.");
        let _ = stdin().read_line(&mut String::new());
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn run(options: Options) -> Result<()> {
    let node = Installation {
        home: Home::new(options.root.unwrap_or_else(launch::own_root)),
        fixed: options.program,
    };
    let distribution = options.distribution.as_deref();
    let (mut input, mut output) = (stdin().lock(), stdout());
    let is_terminal = input.is_terminal();
    let mut prompt = Prompt::new(&mut input, &mut output);
    let prompt = is_terminal.then_some(&mut prompt);
    let command = options
        .command
        .unwrap_or_else(|| Command::Install(Box::default()));
    match command {
        Command::Install(install) => node.install(
            distribution,
            install.repo_id,
            install.version.as_ref(),
            &install.automatic,
            &install.answers,
            prompt,
        ),
        Command::Configure(answers) => node.configure(distribution, &answers, prompt),
        Command::Status => node.status(),
        Command::Panel { local } => {
            launch::show_panel_link(&node.home, node.fixed.as_deref(), local)
        }
        Command::Update {
            check: true,
            reveal_address,
            ..
        } => node.check(reveal_address),
        Command::Update { previous: true, .. } => node.go_back(),
        Command::Update {
            scheduled: true, ..
        } => node.update_as_agreed(),
        Command::Update {
            version,
            reveal_address,
            ..
        } => node.update(version.as_ref(), reveal_address),
        Command::Hub { state, phrase_to } => {
            let enable = matches!(state, Switch::On);
            node.hub(enable, phrase_to.as_deref(), prompt)
        }
        Command::Image { repo_id, output } => node.image(distribution, repo_id, &output),
        Command::Uninstall { delete_data } => node.uninstall(delete_data),
        Command::OpenPorts => node.open_ports(),
        #[cfg(unix)]
        Command::Firewall { state } => node.change_firewall(matches!(state, Switch::On)),
        Command::Run => launch::run(&node.home, node.fixed.as_deref()),
    }
}
