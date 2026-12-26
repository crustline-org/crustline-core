//! Starts the Windows game on Linux with Wine.
//!
//! Wine keeps the settings of Windows programs in a folder, the prefix. If the
//! game is in one, that prefix is used. Otherwise Wine decides, which means
//! `WINEPREFIX` or `~/.wine`.

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::process::{Command, Output, Stdio};

use anyhow::{Context, bail};

use super::*;

const SETTINGS: &str = r"HKCU\Software\SAMP";
const LAUNCHER_KEY: &str = r"HKCU\Software\Classes\omp\shell\open\command";

struct Wine {
    program: OsString,
    prefix: Option<PathBuf>,
}

pub fn start(ticket: &Ticket, directory: Option<&Path>) -> Result<()> {
    // Lutris and others bring a Wine of their own.
    let program = std::env::var_os("WINE").filter(|program| !program.is_empty());
    let wine = Wine {
        program: program.unwrap_or_else(|| "wine".into()),
        prefix: directory.and_then(prefix_of),
    };
    wine.start(ticket, directory)
}

impl Wine {
    fn start(&self, ticket: &Ticket, directory: Option<&Path>) -> Result<()> {
        let directory = match directory {
            Some(directory) => directory.to_owned(),
            None => self.game_directory()?,
        };
        ensure!(
            find(&directory, GAME).is_some(),
            "there is no {GAME} in {}",
            directory.display()
        );
        // SA-MP comes first here, because the open.mp launcher needs a browser
        // component that Wine does not have by itself.
        if let Some(program) = find(&directory, "samp.exe") {
            return with_nickname(self, &ticket.token, || {
                let mut command = self.command();
                command.arg(&program).arg(ticket.address.to_string());
                command.current_dir(&directory);
                command.spawn().with_context(|| self.failure())
            });
        }
        let launcher = self.value(LAUNCHER_KEY, None)?;
        let launcher = launcher.context("neither SA-MP nor the open.mp launcher is installed")?;
        let mut command = self.command();
        command.arg(program_of(&launcher));
        command.args(launcher_arguments(ticket, &self.path("-w", &directory)?));
        let status = command.status().with_context(|| self.failure())?;
        ensure!(status.success(), "the open.mp launcher reports a failure");
        Ok(())
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        // Without it, Wine reports much that is no problem.
        command.env("WINEDEBUG", "-all").stdin(Stdio::null());
        if let Some(prefix) = &self.prefix {
            command.env("WINEPREFIX", prefix);
        }
        command
    }

    fn failure(&self) -> String {
        format!("cannot start {}", self.program.display())
    }

    fn output(&self, arguments: &[&str]) -> Result<Output> {
        let output = self.command().args(arguments).output();
        output.map_err(|error| match error.kind() {
            ErrorKind::NotFound => anyhow::anyhow!("Wine is not installed"),
            _ => anyhow::Error::from(error).context(self.failure()),
        })
    }

    fn game_directory(&self) -> Result<PathBuf> {
        let game = self
            .value(SETTINGS, Some("gta_sa_exe"))?
            .context("SA-MP does not know where the game is; choose its folder")?;
        let game = PathBuf::from(self.path("-u", Path::new(&game))?);
        Ok(game.parent().context("the game has no folder")?.into())
    }

    /// Converts a path, `-w` for Windows and `-u` for this system.
    fn path(&self, kind: &str, path: &Path) -> Result<String> {
        let path = path.to_str().context("unusual letters in the path")?;
        let output = self.output(&["winepath", kind, path])?;
        ensure!(
            output.status.success(),
            "Wine does not know the path {path}"
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    }

    /// A text in the registry. Without a name, the default one of the key.
    fn value(&self, key: &str, name: Option<&str>) -> Result<Option<String>> {
        let name = name.map_or(vec!["/ve"], |name| vec!["/v", name]);
        let output = self.output(&[&["reg", "query", key][..], &name].concat())?;
        // It fails if there is no such value.
        if !output.status.success() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut values = text.lines().filter_map(|line| line.split_once("REG_SZ"));
        Ok(values.next().map(|(_, value)| value.trim().to_owned()))
    }

    fn change(&self, arguments: &[&str]) -> Result<()> {
        let output = self.output(&[&["reg"], arguments].concat())?;
        if !output.status.success() {
            bail!("Wine cannot change the settings of SA-MP");
        }
        Ok(())
    }
}

impl Nickname for Wine {
    fn get(&self) -> Option<String> {
        self.value(SETTINGS, Some(NICKNAME)).ok().flatten()
    }

    fn set(&self, name: &str) -> Result<()> {
        self.change(&["add", SETTINGS, "/v", NICKNAME, "/d", name, "/f"])
    }

    fn delete(&self) -> Result<()> {
        self.change(&["delete", SETTINGS, "/v", NICKNAME, "/f"])
    }
}

/// The folder that contains the disk `drive_c` with the game.
fn prefix_of(directory: &Path) -> Option<PathBuf> {
    let mut outer = directory.ancestors();
    let disk = outer.find(|path| path.file_name().is_some_and(|name| name == "drive_c"))?;
    disk.parent().map(Into::into)
}

/// Windows does not care about capital letters in the names of files.
fn find(directory: &Path, name: &str) -> Option<PathBuf> {
    let files = fs::read_dir(directory).ok()?.filter_map(Result::ok);
    let mut files = files.filter(|file| file.file_name().eq_ignore_ascii_case(name));
    files.next().map(|file| file.path())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// Keeps the nickname in a file and notes what the game would see.
    const FAKE_WINE: &str = r#"#!/bin/sh
        name="$WINEPREFIX/name"
        case "$1 $2" in
        "reg query") [ -f "$name" ] && printf '\r\n%s\r\n    PlayerName    REG_SZ    %s\r\n' "$3" "$(cat "$name")";;
        "reg add") printf %s "$7" > "$name";;
        "reg delete") rm "$name";;
        *) echo "$1 $2 $(cat "$name")" > "$WINEPREFIX/seen";;
        esac
    "#;

    #[test]
    fn the_game_sees_the_token_and_the_nickname_comes_back() {
        let prefix = tempfile::tempdir().unwrap();
        let game = prefix.path().join("drive_c/Games/GTA San Andreas");
        fs::create_dir_all(&game).unwrap();
        assert_eq!(prefix_of(&game).as_deref(), Some(prefix.path()));
        let program = prefix.path().join("wine");
        fs::write(&program, FAKE_WINE).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let wine = Wine {
            program: program.into(),
            prefix: prefix_of(&game),
        };
        let ticket = Ticket {
            address: "192.0.2.7:7777".parse().unwrap(),
            token: "ABCDEFGHIJKLMNOPQ234".into(),
        };
        let error = wine.start(&ticket, Some(&game)).unwrap_err();
        assert!(error.to_string().contains("there is no gta_sa.exe"));

        fs::write(game.join("GTA_SA.EXE"), "").unwrap();
        let samp = game.join("samp.exe");
        fs::write(&samp, "").unwrap();
        for usual in [None, Some("Alice")] {
            if let Some(usual) = usual {
                wine.set(usual).unwrap();
            }
            wine.start(&ticket, Some(&game)).unwrap();
            let seen = fs::read_to_string(prefix.path().join("seen")).unwrap();
            let expected = format!("{} {} {}\n", samp.display(), ticket.address, ticket.token);
            assert_eq!(seen, expected);
            assert_eq!(wine.get().as_deref(), usual);
        }
    }

    #[test]
    fn a_missing_wine_is_named() {
        let wine = Wine {
            program: "/nowhere/wine".into(),
            prefix: None,
        };
        let error = wine.output(&["reg"]).unwrap_err();
        assert_eq!(error.to_string(), "Wine is not installed");
    }
}
