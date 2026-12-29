//! A systemd service.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use crustline_node::home::Home;
use fs_err as fs;

use super::{State, call};
use crate::launch::program_in;

const NAME: &str = "crustline";
/// The account that the node runs under.
const USER: &str = "crustline";
const UNIT: &str = "/etc/systemd/system/crustline.service";
/// Looks for updates, installs them, and watches how they do.
const UPDATE: &str = "crustline-update.service";
const UPDATE_UNIT: &str = "/etc/systemd/system/crustline-update.service";
const TIMER: &str = "crustline-update.timer";
const TIMER_UNIT: &str = "/etc/systemd/system/crustline-update.timer";
const COMMAND: &str = "/usr/local/bin/crustline-setup";

pub const DEFAULT_ROOT: &str = "/opt/crustline";
pub const LOG_HINT: &str = "journalctl -u crustline";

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
    if call("id", &["-u", USER]).is_err() {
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
                USER,
            ],
        )?;
    }
    fs::write(UNIT, unit(home))?;
    call("systemctl", &["daemon-reload"])?;
    call("systemctl", &["enable", NAME])?;
    if Path::new(COMMAND).symlink_metadata().is_ok() {
        fs::remove_file(COMMAND)?;
    } else {
        fs::create_dir_all("/usr/local/bin")?;
    }
    fs::os::unix::fs::symlink(program_in(home), COMMAND)?;
    Ok(())
}

fn unit(home: &Home) -> String {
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
         User={USER}\n\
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
    fs::write(UPDATE_UNIT, unit)?;
    fs::write(
        TIMER_UNIT,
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
    call("systemctl", &["enable", "--now", TIMER]).map(drop)
}

/// Looks for updates now, or goes on with one that is not finished.
pub fn start_update() -> Result<()> {
    call("systemctl", &["start", "--no-block", UPDATE]).map(drop)
}

/// Interrupts an update. It goes on with the next start.
pub fn stop_update() -> Result<()> {
    if Path::new(UPDATE_UNIT).exists() {
        call("systemctl", &["stop", UPDATE])?;
    }
    Ok(())
}

fn unregister_updates() -> Result<()> {
    if Path::new(TIMER_UNIT).exists() {
        call("systemctl", &["disable", "--now", TIMER])?;
        fs::remove_file(TIMER_UNIT)?;
    }
    stop_update()?;
    if Path::new(UPDATE_UNIT).exists() {
        fs::remove_file(UPDATE_UNIT)?;
    }
    Ok(())
}

/// Gives the service its directories and nobody else access to them.
pub fn secure(home: &Home) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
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
        call("chown", &["-hR", &format!("{USER}:{USER}"), directory])?;
    }
    Ok(())
}

pub fn start() -> Result<()> {
    call("systemctl", &["start", NAME]).map(drop)
}

pub fn stop() -> Result<()> {
    call("systemctl", &["stop", NAME]).map(drop)
}

pub fn state() -> Result<State> {
    if !Path::new(UNIT).exists() {
        return Ok(State::NotInstalled);
    }
    let state = call(
        "systemctl",
        &["show", "--property=ActiveState", "--value", NAME],
    )?;
    Ok(match state.trim() {
        "active" => State::Running,
        "inactive" | "failed" => State::Stopped,
        _ => State::Changing,
    })
}

/// Removes the service, but no files of the installation.
pub fn unregister(_: &Home) -> Result<()> {
    unregister_updates()?;
    if state()? != State::NotInstalled {
        call("systemctl", &["disable", "--now", NAME])?;
        fs::remove_file(UNIT)?;
        call("systemctl", &["daemon-reload"])?;
    }
    if Path::new(COMMAND).symlink_metadata().is_ok() {
        fs::remove_file(COMMAND)?;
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
pub fn open_ports(tcp: &[u16], udp: Option<u16>) -> Result<Option<String>> {
    let commands = firewall(tcp, udp).into_iter();
    let commands: Vec<_> = commands
        .map(|command| format!("sudo {}", command.join(" ")))
        .collect();
    Ok(Some(commands.join(" && ")).filter(|text| !text.is_empty()))
}

/// Opens the ports in the firewall of this machine. Returns whether it has one.
pub fn open_ports_now(tcp: &[u16], udp: Option<u16>) -> Result<bool> {
    let commands = firewall(tcp, udp);
    for command in &commands {
        let arguments: Vec<_> = command.iter().map(String::as_str).collect();
        call(arguments[0], &arguments[1..])?;
    }
    Ok(!commands.is_empty())
}

fn firewall(tcp: &[u16], udp: Option<u16>) -> Vec<Vec<String>> {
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
