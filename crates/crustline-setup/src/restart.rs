//! Restarts a game server that systemd runs, now or at a time that the owner
//! has chosen.

use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use jiff::Timestamp;

/// A server with a mistake in its settings stops soon after its start.
const TRIAL: Duration = Duration::from_secs(4);
/// More than a week ahead is a mistake.
const LONGEST: Duration = Duration::from_secs(8 * 24 * 60 * 60);

/// The service that runs a process, if restarting it restarts nothing else.
pub fn service_of(process: &Path) -> Option<String> {
    let groups = std::fs::read_to_string(process.join("cgroup")).ok()?;
    let service = service_in(&groups)?;
    let main = systemctl(&["show", "--property=MainPID", "--value", &service]).ok()?;
    let is_main = process.file_name()?.to_str()? == main.trim();
    is_main.then_some(service)
}

fn service_in(groups: &str) -> Option<String> {
    let path = groups.lines().find_map(|line| {
        let is_systemd = line.starts_with("0::") || line.contains(":name=systemd:");
        is_systemd.then(|| line.rsplit(':').next())?
    })?;
    let service = path.strip_prefix("/system.slice/")?.rsplit('/').next()?;
    // It becomes an argument of programs that run as the administrator.
    let is_simple = |c: char| c.is_ascii_alphanumeric() || "@._:-".contains(c);
    let is_service = service.ends_with(".service") && !service.starts_with('-');
    (is_service && service.chars().all(is_simple)).then(|| service.to_owned())
}

fn systemctl(arguments: &[&str]) -> Result<String> {
    run("systemctl", arguments)
}

fn run(program: &str, arguments: &[&str]) -> Result<String> {
    let output = Command::new(program).args(arguments).output();
    let output = output.with_context(|| format!("cannot run {program}"))?;
    let error = String::from_utf8_lossy(&output.stderr);
    ensure!(output.status.success(), "{program}: {}", error.trim());
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn now(services: &[String]) -> Result<()> {
    for service in services {
        systemctl(&["restart", service])?;
    }
    sleep(TRIAL);
    for service in services {
        systemctl(&["is-active", service])
            .with_context(|| format!("{service} does not run after the restart"))?;
    }
    Ok(())
}

/// The system does it, so nothing of this program has to keep running. After a
/// restart of the machine it is not needed any more.
pub fn at(services: &[String], time: i64) -> Result<()> {
    let time = Timestamp::from_millisecond(time)?;
    let wait = Duration::try_from(time.duration_since(Timestamp::now())).unwrap_or_default();
    ensure!(!wait.is_zero(), "this time is over");
    ensure!(wait < LONGEST, "this time is more than a week away");
    let calendar = format!("--on-calendar={}", time.strftime("%Y-%m-%d %H:%M:%S UTC"));
    for service in services {
        let name = format!("crustline-restart-{}", service.replace(['@', ':'], "-"));
        // An earlier choice for the same server.
        let _ = systemctl(&["stop", &name.replace(".service", ".timer")]);
        let unit = format!("--unit={name}");
        let accuracy = "--timer-property=AccuracySec=1s";
        run(
            "systemd-run",
            &[&unit, &calendar, accuracy, "systemctl", "restart", service],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_service_of_the_system_is_restarted() {
        let one = "0::/system.slice/system-sixm\\x2dserver.slice/sixm-server@main.service\n";
        assert_eq!(service_in(one).unwrap(), "sixm-server@main.service");
        let old = "3:cpu:/x\n1:name=systemd:/system.slice/game.service\n";
        assert_eq!(service_in(old).unwrap(), "game.service");
        for other in [
            "0::/user.slice/user-1000.slice/session-3.scope",
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/game.service",
            "0::/system.slice/docker-0123.scope",
            "0::/system.slice/a b.service",
            "0::/",
            "",
        ] {
            assert_eq!(service_in(other), None, "{other}");
        }
    }

    #[test]
    fn a_time_that_is_over_is_refused() {
        assert!(at(&[], 0).is_err());
        assert!(at(&[], i64::MAX / 2).is_err());
    }
}
