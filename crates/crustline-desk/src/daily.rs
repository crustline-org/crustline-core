//! A task of Windows that starts the desk once a day to renew the timestamp of
//! the releases. It needs no administrator, and no PIN is asked for.

use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use tokio::process::Command;

use crate::publish::run;

const NAME: &str = "OpenTrack desk, daily renewal";

/// Everything that varies comes in variables, so nothing has to be quoted.
/// A computer that is off or runs on its battery must not end the renewals.
const ARRANGE: &str = "$ErrorActionPreference = 'Stop'
$action = New-ScheduledTaskAction -Execute $env:DESK_PROGRAM -Argument $env:DESK_ARGUMENTS -WorkingDirectory $env:DESK_DIRECTORY
$trigger = New-ScheduledTaskTrigger -Daily -At '12:00'
$settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -RunOnlyIfNetworkAvailable
Register-ScheduledTask -Force -TaskName $env:DESK_TASK -Action $action -Trigger $trigger -Settings $settings | Out-Null";

const STOP: &str = "$ErrorActionPreference = 'Stop'
Unregister-ScheduledTask -Confirm:$false -TaskName $env:DESK_TASK";

pub fn is_possible() -> bool {
    cfg!(windows)
}

pub async fn is_arranged() -> bool {
    let mut query = Command::new("schtasks");
    query.args(["/Query", "/TN", NAME]);
    is_possible() && run(query).await.is_ok()
}

/// Starts this program every day with the options that it has now.
pub async fn arrange(signer: &Path) -> Result<()> {
    let mut arguments: Vec<String> = env::args().skip(1).collect();
    // The task does not have the PATH of the terminal. The last one counts.
    arguments.extend(["--signer".into(), full_path(signer)?.display().to_string()]);
    arguments.push("--renew".into());
    let arguments: Vec<_> = arguments.iter().map(|text| quoted(text)).collect();
    let mut command = powershell(ARRANGE);
    command.env("DESK_PROGRAM", env::current_exe()?);
    command.env("DESK_ARGUMENTS", arguments.join(" "));
    command.env("DESK_DIRECTORY", env::current_dir()?);
    run(command).await?;
    Ok(())
}

pub async fn stop() -> Result<()> {
    run(powershell(STOP)).await?;
    Ok(())
}

fn powershell(script: &str) -> Command {
    let mut command = Command::new("powershell");
    command.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    command.env("DESK_TASK", NAME);
    command
}

fn full_path(program: &Path) -> Result<PathBuf> {
    if program.components().count() > 1 {
        return Ok(std::path::absolute(program)?);
    }
    let path = env::var_os("PATH").unwrap_or_default();
    let mut places = env::split_paths(&path).map(|place| place.join(program));
    let found = places.find_map(|place| {
        let program = place.with_extension(env::consts::EXE_EXTENSION);
        program.is_file().then_some(program)
    });
    found.with_context(|| format!("cannot find {}", program.display()))
}

/// As Windows programs read their arguments.
fn quoted(text: &str) -> String {
    let mut result = String::from("\"");
    let mut slashes = 0;
    for c in text.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                result.extend(std::iter::repeat_n('\\', slashes + 1));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        result.push(c);
    }
    result.extend(std::iter::repeat_n('\\', slashes));
    result.push('"');
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_survive() {
        assert_eq!(quoted("--hub"), r#""--hub""#);
        assert_eq!(quoted(r"C:\a b\"), r#""C:\a b\\""#);
        assert_eq!(quoted(r#"a\"b"#), r#""a\\\"b""#);
    }

    /// On the computers of GitHub this is a real task of Windows.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_task_comes_and_goes() {
        arrange(Path::new("git")).await.unwrap();
        assert!(is_arranged().await);
        stop().await.unwrap();
        assert!(!is_arranged().await);
    }
}
