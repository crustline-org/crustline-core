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

  player show     Show the 24 words of the player
  player restore  Enter 24 words, to bring a player to this computer
  player forget   Remove the player from this computer

Options for the player commands:
  --network ID    The network, 16 hexadecimal digits
  --person ID     Whose player it is, if not yours: what `whoami /user` prints
";

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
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
        ["player", command, options @ ..] => player::run(command, options)?,
        _ => print!("{USAGE}"),
    }
    Ok(())
}

#[cfg(not(windows))]
fn run(_: &[&str]) -> anyhow::Result<()> {
    print!("{USAGE}");
    anyhow::bail!("this program is for Windows only")
}

/// The window for the words. It runs as an administrator, so that Windows
/// keeps ordinary programs from reading it and typing into it.
#[cfg(windows)]
mod player {
    use std::io::stdin;

    use anyhow::{Context, Result, bail, ensure};
    use crustline_chip::keeper::Keeper;
    use crustline_core::phrase::Entropy;
    use crustline_core::record::Network;
    use zeroize::Zeroizing;

    pub fn run(command: &str, options: &[&str]) -> Result<()> {
        let (mut network, mut person) = (None, None);
        for option in options.chunks(2) {
            match option {
                ["--network", id] => network = Some(parse(id)?),
                ["--person", id] => person = Some(*id),
                _ => bail!("unknown option {}", option[0]),
            }
        }
        let network = network.context("name the network with --network")?;
        let keeper = Keeper::of_this_computer(network)?;
        match command {
            "show" => {
                let words = keeper.secret(person)?.to_phrase();
                println!("The 24 words of the player:\n\n{}\n", *words);
                println!("Whoever has them is this player on every server. Write them on paper.");
                println!("No launcher, game or server ever needs them.");
            }
            "restore" => {
                println!("Enter the 24 words on one line:");
                let words = line()?;
                keeper.restore(person, &Entropy::from_phrase(&words)?)?;
                println!("The player is on this computer now.");
            }
            "forget" => {
                println!("Only the 24 words can bring the player back.");
                println!("Type \"forget\" to remove the player from this computer:");
                ensure!(line()?.trim() == "forget", "nothing was removed");
                keeper.forget(person)?;
                println!("The player is removed.");
            }
            _ => bail!("unknown command: player {command}"),
        }
        Ok(())
    }

    fn line() -> Result<Zeroizing<String>> {
        let mut line = Zeroizing::new(String::with_capacity(512));
        stdin().read_line(&mut line)?;
        Ok(line)
    }

    fn parse(id: &str) -> Result<Network> {
        let mut network = [0; 8];
        hex::decode_to_slice(id, &mut network)
            .ok()
            .context("a network has 16 hexadecimal digits")?;
        Ok(Network(network))
    }
}
