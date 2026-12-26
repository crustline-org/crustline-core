//! The service for the device check and the player's secret, and the commands
//! that put it in, take it out, and show the player their words.

use std::process::ExitCode;

const USAGE: &str = "\
The Crustline service on the computer of a player.

It keeps the secret of the player away from launchers, games and other
programs, and signs in for them. It also proves to a server that this computer
has a hardware TPM chip, which Windows lets only the system do.

Commands, all for an administrator:
  install     Put the service in and start it, or replace it with this version
  uninstall   Stop the service and take it out. Players stay on the computer
  serve       Do the work of the service in this window, until it is closed

  player      Open the window for the 24 words: make a player, show the words
              of the one that is there, enter words, or remove the player

Options of player:
  --network ID     The network, 16 hexadecimal digits
  --person ID      Whose player it is, if not yours: what `whoami /user` prints
  --language CODE  The language of the window: en or ru
  --install        Put the service in first
  --move           A launcher offers the player that it has held itself
";

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    #[cfg(windows)]
    if let ["player", options @ ..] = arguments.as_slice() {
        return player(options);
    }
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn run(arguments: &[&str]) -> anyhow::Result<()> {
    use crustline_chip::windows::{keeper, service};

    match arguments {
        ["install"] => {
            service::install()?;
            println!("The service is installed and runs.");
        }
        ["uninstall"] => {
            service::uninstall()?;
            println!("The service is removed. The players are still on this computer.");
        }
        ["serve"] => service::in_foreground(std::future::pending(), &keeper::directory()?)?,
        // What Windows starts.
        ["service"] => service::run()?,
        _ => print!("{USAGE}"),
    }
    Ok(())
}

#[cfg(not(windows))]
fn run(_: &[&str]) -> anyhow::Result<()> {
    print!("{USAGE}");
    anyhow::bail!("this program is for Windows only")
}

/// The window for the 24 words. Whoever opens it from a launcher does not see
/// the console, so an error gets a window too.
#[cfg(windows)]
fn player(options: &[&str]) -> ExitCode {
    use crustline_chip::windows::window;

    match window_options(options).and_then(window::run) {
        Ok(closed) => closed.code().into(),
        Err(error) => {
            eprintln!("error: {error:#}");
            window::fail(&error);
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn window_options(options: &[&str]) -> anyhow::Result<crustline_chip::windows::window::Options> {
    use anyhow::{Context, bail};
    use crustline_core::record::Network;

    let (mut network, mut person, mut language) = (None, None, None);
    let (mut install, mut is_move) = (false, false);
    let mut options = options.iter();
    while let Some(option) = options.next() {
        let mut value = || {
            let value = options.next();
            value.with_context(|| format!("{option} needs a value"))
        };
        match *option {
            "--network" => {
                let mut id = [0; 8];
                hex::decode_to_slice(value()?, &mut id)
                    .ok()
                    .context("a network has 16 hexadecimal digits")?;
                network = Some(Network(id));
            }
            "--person" => person = Some(value()?.to_string()),
            "--language" => language = Some(value()?.to_string()),
            "--install" => install = true,
            "--move" => is_move = true,
            _ => bail!("unknown option {option}"),
        }
    }
    Ok(crustline_chip::windows::window::Options {
        network: network.context("name the network with --network")?,
        person,
        language,
        install,
        is_move,
    })
}
