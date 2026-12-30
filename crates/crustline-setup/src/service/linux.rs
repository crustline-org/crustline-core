//! A systemd service.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use crustline_node::home::Home;
use fs_err as fs;

use super::{State, call, firewall};
use crate::launch::program_in;

/// The names of what belongs to one node. A machine can have several, each in a
/// directory of its own.
struct Names {
    /// Of the service and of the account that it runs under.
    node: String,
    /// Looks for updates, installs them, and watches how they do.
    update: String,
    timer: String,
    command: String,
}

const UNITS: &str = "/etc/systemd/system";
const FIRST: &str = "crustline";

impl Names {
    /// `/opt/crustline-2` is the second node. Every other directory has the first.
    fn of(home: &Home) -> Self {
        let directory = home.path().file_name().and_then(|name| name.to_str());
        let number = directory
            .and_then(|name| name.strip_prefix("crustline-"))
            .filter(|number| number.parse::<u16>().is_ok_and(|number| number > 1));
        let ending = number.map_or(String::new(), |number| format!("-{number}"));
        let node = format!("{FIRST}{ending}");
        Self {
            update: format!("{node}-update.service"),
            timer: format!("{node}-update.timer"),
            command: format!("/usr/local/bin/crustline-setup{ending}"),
            node,
        }
    }

    fn unit(&self) -> PathBuf {
        Path::new(UNITS).join(format!("{}.service", self.node))
    }

    fn update_unit(&self) -> PathBuf {
        Path::new(UNITS).join(&self.update)
    }

    fn firewall_unit(&self) -> PathBuf {
        Path::new(UNITS).join(self.firewall())
    }

    /// Opens the ports where no other program looks after the firewall.
    fn firewall(&self) -> String {
        format!("{}-firewall.service", self.node)
    }

    fn timer_unit(&self) -> PathBuf {
        Path::new(UNITS).join(&self.timer)
    }
}

pub const DEFAULT_ROOT: &str = "/opt/crustline";
/// Where the owner sees why a node does not work.
pub fn log_hint(home: &Home) -> String {
    format!("journalctl -u {}", Names::of(home).node)
}

/// Fails if a node cannot be installed here, before anything is changed.
pub fn check_system(root: &Path) -> Result<()> {
    ensure!(
        Path::new("/run/systemd/system").is_dir(),
        "this system does not run systemd; use the Docker image instead"
    );
    let is_root = call("id", &["-u"])?.trim() == "0";
    ensure!(is_root, "this needs administrator rights; use sudo");
    let text = root.to_str().context("the directory needs a simple name")?;
    // It is written into the unit file, where other characters have a meaning.
    let is_simple = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    ensure!(
        root.is_absolute() && text.chars().all(is_simple),
        "the directory must be an absolute path of letters, digits, '.', '_' and '-'"
    );
    Ok(())
}

pub fn register(home: &Home) -> Result<()> {
    let names = Names::of(home);
    if call("id", &["-u", &names.node]).is_err() {
        let shell = ["/usr/sbin/nologin", "/sbin/nologin"];
        let shell = shell.into_iter().find(|path| Path::new(path).exists());
        let shell = shell.unwrap_or("/bin/false");
        let home = home.path().to_str().context("the directory is not text")?;
        call(
            "useradd",
            &[
                "--system",
                "--user-group",
                "--no-create-home",
                "--home-dir",
                home,
                "--shell",
                shell,
                &names.node,
            ],
        )?;
    }
    fs::write(names.unit(), unit(home, &names.node))?;
    call("systemctl", &["daemon-reload"])?;
    call("systemctl", &["enable", &names.node])?;
    if Path::new(&names.command).symlink_metadata().is_ok() {
        fs::remove_file(&names.command)?;
    } else {
        fs::create_dir_all("/usr/local/bin")?;
    }
    fs::os::unix::fs::symlink(program_in(home), &names.command)?;
    Ok(())
}

fn unit(home: &Home, user: &str) -> String {
    let writable = home.writable().map(|path| path.display().to_string());
    format!(
        "[Unit]\n\
         Description=Crustline node\n\
         Wants=network-online.target\n\
         After=network-online.target\n\
         StartLimitIntervalSec=0\n\
         \n\
         [Service]\n\
         ExecStart={program} --root {root} run\n\
         User={user}\n\
         Restart=always\n\
         RestartSec=5\n\
         UMask=0077\n\
         CapabilityBoundingSet=\n\
         LockPersonality=yes\n\
         NoNewPrivileges=yes\n\
         PrivateDevices=yes\n\
         PrivateTmp=yes\n\
         ProtectControlGroups=yes\n\
         ProtectHome=yes\n\
         ProtectKernelModules=yes\n\
         ProtectKernelTunables=yes\n\
         ProtectSystem=strict\n\
         ReadWritePaths={writable}\n\
         RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX\n\
         RestrictNamespaces=yes\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        program = program_in(home).display(),
        root = home.path().display(),
        writable = writable.join(" "),
    )
}

/// Starts looking for updates, now and from then on.
pub fn register_updates(home: &Home) -> Result<()> {
    let names = Names::of(home);
    // Not a "oneshot" service, because old versions of systemd do not restart
    // those. An interrupted update has to go on even if the machine does.
    let unit = format!(
        "[Unit]\n\
         Description=Update of the Crustline node\n\
         Wants=network-online.target\n\
         After=network-online.target\n\
         \n\
         [Service]\n\
         ExecStart={program} --root {root} update --scheduled\n\
         Restart=on-abnormal\n\
         RestartSec=30\n\
         LockPersonality=yes\n\
         NoNewPrivileges=yes\n\
         PrivateDevices=yes\n\
         PrivateTmp=yes\n\
         ProtectControlGroups=yes\n\
         ProtectHome=yes\n\
         ProtectKernelModules=yes\n\
         ProtectKernelTunables=yes\n\
         ProtectSystem=strict\n\
         ReadWritePaths={root}\n\
         RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX\n\
         RestrictNamespaces=yes\n",
        program = program_in(home).display(),
        root = home.path().display(),
    );
    fs::write(names.update_unit(), unit)?;
    fs::write(
        names.timer_unit(),
        "[Unit]\n\
         Description=Regular updates of the Crustline node\n\
         \n\
         [Timer]\n\
         OnBootSec=1min\n\
         OnUnitInactiveSec=30min\n\
         RandomizedDelaySec=5min\n\
         \n\
         [Install]\n\
         WantedBy=timers.target\n",
    )?;
    call("systemctl", &["daemon-reload"])?;
    call("systemctl", &["enable", "--now", &names.timer]).map(drop)
}

/// Looks for updates now, or goes on with one that is not finished.
pub fn start_update(home: &Home) -> Result<()> {
    let names = Names::of(home);
    call("systemctl", &["start", "--no-block", &names.update]).map(drop)
}

/// Interrupts an update. It goes on with the next start.
pub fn stop_update(home: &Home) -> Result<()> {
    let names = Names::of(home);
    if names.update_unit().exists() {
        call("systemctl", &["stop", &names.update])?;
    }
    Ok(())
}

fn unregister_updates(home: &Home) -> Result<()> {
    let names = Names::of(home);
    if names.timer_unit().exists() {
        call("systemctl", &["disable", "--now", &names.timer])?;
        fs::remove_file(names.timer_unit())?;
    }
    stop_update(home)?;
    if names.update_unit().exists() {
        fs::remove_file(names.update_unit())?;
    }
    Ok(())
}

/// Gives the service its directories and nobody else access to them.
pub fn secure(home: &Home) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let user = Names::of(home).node;
    // Readable even if the shell of the administrator has a strict umask.
    for name in ["", "boot", "releases", "state", "trust"] {
        let directory = home.path().join(name);
        fs::create_dir_all(&directory)?;
        fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755))?;
    }
    for directory in home.writable() {
        fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
        let directory = directory.to_str().context("the directory is not text")?;
        // Does not follow links, which the service could have planted.
        call("chown", &["-hR", &format!("{user}:{user}"), directory])?;
    }
    Ok(())
}

pub fn start(home: &Home) -> Result<()> {
    call("systemctl", &["start", &Names::of(home).node]).map(drop)
}

pub fn stop(home: &Home) -> Result<()> {
    call("systemctl", &["stop", &Names::of(home).node]).map(drop)
}

pub fn state(home: &Home) -> Result<State> {
    let names = Names::of(home);
    if !names.unit().exists() {
        return Ok(State::NotInstalled);
    }
    let state = call(
        "systemctl",
        &["show", "--property=ActiveState", "--value", &names.node],
    )?;
    Ok(match state.trim() {
        "active" => State::Running,
        "inactive" | "failed" => State::Stopped,
        _ => State::Changing,
    })
}

/// Removes the service, but no files of the installation.
pub fn unregister(home: &Home) -> Result<()> {
    let names = Names::of(home);
    unregister_updates(home)?;
    if names.firewall_unit().exists() {
        call("systemctl", &["disable", "--now", &names.firewall()])?;
        fs::remove_file(names.firewall_unit())?;
    }
    if state(home)? != State::NotInstalled {
        call("systemctl", &["disable", "--now", &names.node])?;
        fs::remove_file(names.unit())?;
        call("systemctl", &["daemon-reload"])?;
    }
    if Path::new(&names.command).symlink_metadata().is_ok() {
        fs::remove_file(&names.command)?;
    }
    // The account stays: files that it owns may be left, and its number could
    // otherwise go to another account.
    Ok(())
}

/// Deletes the directory with this program.
pub fn remove_program(directory: &Path) -> Result<()> {
    Ok(fs::remove_dir_all(directory)?)
}

/// Says what the owner still has to do so that players can connect.
pub fn open_ports(home: &Home, tcp: &[u16], udp: Option<u16>) -> Result<Option<String>> {
    let commands = commands(tcp, udp);
    if commands.is_empty() && firewall::is_closed() {
        return Ok(Some(format!("sudo {} open-ports", Names::of(home).command)));
    }
    let commands = commands.into_iter();
    let commands: Vec<_> = commands
        .map(|command| format!("sudo {}", command.join(" ")))
        .collect();
    Ok(Some(commands.join(" && ")).filter(|text| !text.is_empty()))
}

/// Opens the ports in the firewall of this machine. Returns whether it has one.
pub fn open_ports_now(home: &Home, tcp: &[u16], udp: Option<u16>) -> Result<bool> {
    let commands = commands(tcp, udp);
    if commands.is_empty() && firewall::is_closed() {
        let names = Names::of(home);
        let program = program_in(home).display().to_string();
        let root = home.path().display().to_string();
        let unit = firewall::unit(&names.node, &program, &root)?;
        fs::write(names.firewall_unit(), unit)?;
        call("systemctl", &["daemon-reload"])?;
        call("systemctl", &["enable", &names.firewall()])?;
        call("systemctl", &["restart", &names.firewall()])?;
        return Ok(true);
    }
    for command in &commands {
        let arguments: Vec<_> = command.iter().map(String::as_str).collect();
        call(arguments[0], &arguments[1..])?;
    }
    Ok(!commands.is_empty())
}

/// Adds or removes the rules of this node. Its service for that calls this.
pub fn change_rules(home: &Home, tcp: &[u16], udp: Option<u16>) -> Result<()> {
    let mark = Names::of(home).node;
    if tcp.is_empty() && udp.is_none() {
        return firewall::close(&mark);
    }
    firewall::open(&mark, tcp, udp)
}

fn commands(tcp: &[u16], udp: Option<u16>) -> Vec<Vec<String>> {
    let ports = tcp.iter().map(|port| format!("{port}/tcp"));
    let ports = ports.chain(udp.map(|port| format!("{port}/udp")));
    let command = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
    if call("ufw", &["status"]).is_ok_and(|text| text.contains("Status: active")) {
        return ports
            .map(|port| command(&["ufw", "allow", &port]))
            .collect();
    }
    if call("firewall-cmd", &["--state"]).is_ok() {
        let mut open: Vec<_> = command(&["firewall-cmd", "--permanent"]);
        open.extend(ports.map(|port| format!("--add-port={port}")));
        return vec![open, command(&["firewall-cmd", "--reload"])];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_node_has_names_of_its_own() {
        let names = |path: &str| Names::of(&Home::new(path));
        assert_eq!(names("/opt/crustline").node, "crustline");
        // From before there could be several.
        assert_eq!(names("/srv/node").node, "crustline");
        assert_eq!(names("/opt/crustline-old").node, "crustline");
        let second = names("/opt/crustline-2");
        assert_eq!(second.node, "crustline-2");
        assert_eq!(second.timer, "crustline-2-update.timer");
        assert_eq!(second.command, "/usr/local/bin/crustline-setup-2");
    }
}
