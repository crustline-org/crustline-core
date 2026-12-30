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
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceErrorControl, ServiceExitCode,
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
/// The task that looks for updates, installs them, and watches how they do.
const TASK: &str = "Crustline update";
const PATIENCE: Duration = Duration::from_secs(30);
/// `ERROR_SERVICE_DOES_NOT_EXIST`
const DOES_NOT_EXIST: i32 = 1060;

pub const DEFAULT_ROOT: &str = r"C:\Program Files\Crustline";
pub fn log_hint(_: &Home) -> String {
    r"data\crustd.log in the installation directory".into()
}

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
    // What is outside `writable` runs with all rights when it is updated. In a
    // directory such as C:\Crustline, other users could otherwise replace it.
    let root = home.path().to_str().context("the directory is not text")?;
    call(
        "icacls",
        &[
            root,
            "/inheritance:r",
            "/grant:r",
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
            "*S-1-5-32-545:(OI)(CI)RX",
        ],
    )?;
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

pub fn start(_: &Home) -> Result<()> {
    let access = ServiceAccess::START | ServiceAccess::QUERY_STATUS;
    let service = open(access)?.context("the service is not installed")?;
    if service.query_status()?.current_state == ServiceState::Stopped {
        service.start::<OsString>(&[])?;
    }
    wait_for(&service, ServiceState::Running)
}

pub fn stop(_: &Home) -> Result<()> {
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

pub fn state(_: &Home) -> Result<State> {
    let Some(service) = open(ServiceAccess::QUERY_STATUS)? else {
        return Ok(State::NotInstalled);
    };
    let status = service.query_status()?;
    Ok(match status.current_state {
        ServiceState::Running => State::Running,
        // After a failure of the program itself, Windows starts it again.
        ServiceState::Stopped if is_failure(&status.exit_code) => State::Changing,
        ServiceState::Stopped => State::Stopped,
        _ => State::Changing,
    })
}

fn is_failure(code: &ServiceExitCode) -> bool {
    /// `ERROR_SERVICE_NEVER_STARTED`
    const NEVER_STARTED: u32 = 1077;
    !matches!(code, ServiceExitCode::Win32(0 | NEVER_STARTED))
}

/// Starts looking for updates, now and from then on.
pub fn register_updates(home: &Home) -> Result<()> {
    let escape = |text: String| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    // The settings that differ from the defaults: it also runs on battery, after
    // a missed start, and for as long as a trial takes.
    let task = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Installs updates of the Crustline node as its owner has chosen.</Description>
  </RegistrationInfo>
  <Triggers>
    <BootTrigger><Delay>PT1M</Delay></BootTrigger>
    <TimeTrigger>
      <Repetition><Interval>PT30M</Interval></Repetition>
      <StartBoundary>2026-01-01T00:00:00</StartBoundary>
      <RandomDelay>PT5M</RandomDelay>
    </TimeTrigger>
  </Triggers>
  <Principals>
    <Principal id="System">
      <UserId>S-1-5-18</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <ExecutionTimeLimit>PT2H</ExecutionTimeLimit>
  </Settings>
  <Actions Context="System">
    <Exec>
      <Command>{program}</Command>
      <Arguments>--root "{root}" update --scheduled</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        program = escape(program_in(home).display().to_string()),
        root = escape(home.path().display().to_string()),
    );
    let file = home.path().join("state/update-task.xml");
    let mut content = vec![0xff, 0xfe];
    content.extend(task.encode_utf16().flat_map(u16::to_le_bytes));
    fs::write(&file, content)?;
    let path = file.to_str().context("the directory is not text")?;
    call("schtasks", &["/create", "/tn", TASK, "/xml", path, "/f"])?;
    fs::remove_file(file)?;
    start_update(home)
}

/// Looks for updates now, or goes on with one that is not finished.
pub fn start_update(_: &Home) -> Result<()> {
    call("schtasks", &["/run", "/tn", TASK]).map(drop)
}

/// Interrupts an update. It goes on with the next start.
pub fn stop_update(_: &Home) -> Result<()> {
    // Fails if there is none.
    let _ = call("schtasks", &["/end", "/tn", TASK]);
    Ok(())
}

/// Removes the service, but no files of the installation.
pub fn unregister(home: &Home) -> Result<()> {
    stop_update(home)?;
    let _ = call("schtasks", &["/delete", "/tn", TASK, "/f"]);
    stop(home)?;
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
pub fn open_ports(_: &Home, tcp: &[u16], udp: Option<u16>) -> Result<Option<String>> {
    // Both rules have the same name, so this removes both.
    let _ = remove_firewall_rule();
    allow("protocol=TCP", tcp)?;
    if let Some(port) = udp {
        allow("protocol=UDP", &[port])?;
    }
    Ok(None)
}

/// The same as [`open_ports`], which opens them here.
pub fn open_ports_now(home: &Home, tcp: &[u16], udp: Option<u16>) -> Result<bool> {
    open_ports(home, tcp, udp).map(|_| true)
}

fn allow(protocol: &str, ports: &[u16]) -> Result<()> {
    let ports: Vec<_> = ports.iter().map(u16::to_string).collect();
    let ports = format!("localport={}", ports.join(","));
    let options = [RULE, "dir=in", "action=allow", protocol, &ports];
    let rule = ["advfirewall", "firewall", "add", "rule"];
    call("netsh", &[&rule[..], &options[..]].concat()).map(drop)
}

fn remove_firewall_rule() -> Result<()> {
    let rule = ["advfirewall", "firewall", "delete", "rule", RULE];
    call("netsh", &rule).map(drop)
}
