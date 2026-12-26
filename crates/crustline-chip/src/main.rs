//! The service for the device check, and the commands that put it in and
//! take it out.

use std::process::ExitCode;

const USAGE: &str = "\
The Crustline service for the device check.

Windows lets only the system prove to a server that a computer has a hardware
TPM chip. This service does that for Crustline games, and nothing else.

Commands, the first two for an administrator:
  install     Put the service in and start it, or replace it with this version
  uninstall   Stop the service and take it out
  serve       Do the work of the service in this window, until it is closed
";

fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_default();
    match run(&command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn run(command: &str) -> anyhow::Result<()> {
    use crustline_chip::windows::service;

    match command {
        "install" => {
            service::install()?;
            println!("The service is installed and runs.");
        }
        "uninstall" => {
            service::uninstall()?;
            println!("The service is removed.");
        }
        "serve" => service::in_foreground(std::future::pending())?,
        // What Windows starts.
        "service" => service::run()?,
        _ => print!("{USAGE}"),
    }
    Ok(())
}

#[cfg(not(windows))]
fn run(_: &str) -> anyhow::Result<()> {
    print!("{USAGE}");
    anyhow::bail!("this program is for Windows only")
}
