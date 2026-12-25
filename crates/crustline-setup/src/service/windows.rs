//! A service of the Windows service manager.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use crustline_node::home::Home;
use fs_err as fs;
use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceErrorControl,
    ServiceFailureActions, ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState,
    ServiceType,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

use super::{State, call};
use crate::launch::program_in;

pub const NAME: &str = "Crustline";
/// An account that Windows makes for this service alone.
const ACCOUNT: &str = r"NT SERVICE\Crustline";
const UNINSTALL_KEY: &str = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\Crustline";
const PATIENCE: Duration = Duration::from_secs(30);
/// `ERROR_SERVICE_DOES_NOT_EXIST`
const DOES_NOT_EXIST: i32 = 1060;

pub const DEFAULT_ROOT: &str = r"C:\Program Files\Crustline";
pub const LOG_HINT: &str = r"data\crustd.log in the installation directory";

/// Fails if a node cannot be installed here, before anything is changed.
pub fn check_system(root: &Path) -> Result<()> {
    ensure!(root.is_absolute(), "the directory must be an absolute path");
    manager(ServiceManagerAccess::CREATE_SERVICE)
        .context("this needs administrator rights; choose \"Run as administrator\"")?;
    Ok(())
}

fn manager(access: ServiceManagerAccess) -> Result<ServiceManager> {
    let access = ServiceManagerAccess::CONNECT | access;
    Ok(ServiceManager::local_computer(None::<&OsStr>, access)?)
}

/// `None` if the service is not installed.
fn open(access: ServiceAccess) -> Result<Option<Service>> {
    match manager(ServiceManagerAccess::empty())?.open_service(NAME, access) {
        Ok(service) => Ok(Some(service)),
        Err(windows_service::Error::Winapi(error))
            if error.raw_os_error() == Some(DOES_NOT_EXIST) =>
        {
            Ok(None)
        }
        Err(error) => Err(error).context("cannot open the service"),
    }
}

pub fn register(home: &Home) -> Result<()> {
    let info = ServiceInfo {
        name: NAME.into(),
        display_name: "Crustline node".into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: program_in(home),
        launch_arguments: vec!["--root".into(), home.path().into(), "run".into()],
        dependencies: Vec::new(),
        account_name: Some(ACCOUNT.into()),
        account_password: None,
    };
    let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::START;
    let service = match open(access)? {
        Some(service) => {
            service.change_config(&info)?;
            service
        }
        None => manager(ServiceManagerAccess::CREATE_SERVICE)?.create_service(&info, access)?,
    };
    service.set_description("Announces a game server and signs players in.")?;
    let restart = ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(5),
    };
    service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(24 * 60 * 60)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![restart]),
    })?;
    service.set_failure_actions_on_non_crash_failures(true)?;
    list_as_installed(home)
}

/// Adds the node to the list of installed programs.
fn list_as_installed(home: &Home) -> Result<()> {
    let uninstall = format!(
        "\"{}\" --root \"{}\" uninstall",
        program_in(home).display(),
        home.path().display()
    );
    for (name, value) in [
        ("DisplayName", "Crustline node"),
        ("Publisher", "Crustline"),
        ("UninstallString", &uninstall),
    ] {
        call(
            "reg",
            &["add", UNINSTALL_KEY, "/v", name, "/d", value, "/f"],
        )?;
    }
    Ok(())
}

/// Gives the service its directories and only administrators besides.
pub fn secure(home: &Home) -> Result<()> {
    for name in ["boot", "releases", "state", "trust"] {
        fs::create_dir_all(home.path().join(name))?;
    }
    for directory in home.writable() {
        let directory = directory.to_str().context("the directory is not text")?;
        // System and administrators by number, because their names are translated.
        let account = format!("{ACCOUNT}:(OI)(CI)M");
        call(
            "icacls",
            &[
                directory,
                "/inheritance:r",
                "/grant:r",
                "*S-1-5-18:(OI)(CI)F",
                "*S-1-5-32-544:(OI)(CI)F",
                &account,
            ],
        )?;
    }
    Ok(())
}

pub fn start() -> Result<()> {
    let access = ServiceAccess::START | ServiceAccess::QUERY_STATUS;
    let service = open(access)?.context("the service is not installed")?;
    if service.query_status()?.current_state == ServiceState::Stopped {
        service.start::<OsString>(&[])?;
    }
    wait_for(&service, ServiceState::Running)
}

pub fn stop() -> Result<()> {
    let access = ServiceAccess::STOP | ServiceAccess::QUERY_STATUS;
    let Some(service) = open(access)? else {
        return Ok(());
    };
    if service.query_status()?.current_state != ServiceState::Stopped {
        service.stop()?;
    }
    wait_for(&service, ServiceState::Stopped)
}

fn wait_for(service: &Service, state: ServiceState) -> Result<()> {
    let start = Instant::now();
    while service.query_status()?.current_state != state {
        ensure!(
            start.elapsed() < PATIENCE,
            "the service does not become {state:?}"
        );
        sleep(Duration::from_millis(200));
    }
    Ok(())
}

pub fn state() -> Result<State> {
    let Some(service) = open(ServiceAccess::QUERY_STATUS)? else {
        return Ok(State::NotInstalled);
    };
    Ok(match service.query_status()?.current_state {
        ServiceState::Running => State::Running,
        ServiceState::Stopped => State::Stopped,
        _ => State::Changing,
    })
}

/// Removes the service, but no files of the installation.
pub fn unregister(_: &Home) -> Result<()> {
    stop()?;
    if let Some(service) = open(ServiceAccess::DELETE)? {
        service.delete()?;
    }
    // Both are missing if an earlier attempt was interrupted.
    let _ = call("reg", &["delete", UNINSTALL_KEY, "/f"]);
    let _ = remove_firewall_rule();
    Ok(())
}

/// Deletes the directory with this program, which cannot be deleted while it
/// runs.
pub fn remove_program(directory: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let command = format!(
        "/c ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{0}\" & rmdir \"{1}\"",
        directory.display(),
        directory.parent().unwrap_or(directory).display()
    );
    Command::new("cmd")
        .raw_arg(command)
        .current_dir(std::env::temp_dir())
        .spawn()?;
    Ok(())
}

const RULE: &str = "name=Crustline node";

/// Lets players through the firewall of Windows.
pub fn open_ports(ports: &[u16]) -> Result<Option<String>> {
    let _ = remove_firewall_rule();
    let ports: Vec<_> = ports.iter().map(u16::to_string).collect();
    let ports = format!("localport={}", ports.join(","));
    let options = [RULE, "dir=in", "action=allow", "protocol=TCP", &ports];
    let rule = ["advfirewall", "firewall", "add", "rule"];
    call("netsh", &[&rule[..], &options[..]].concat())?;
    Ok(None)
}

fn remove_firewall_rule() -> Result<()> {
    let rule = ["advfirewall", "firewall", "delete", "rule", RULE];
    call("netsh", &rule).map(drop)
}
