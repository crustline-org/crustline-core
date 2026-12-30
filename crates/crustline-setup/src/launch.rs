//! Starts the installed version of the node.
//!
//! The service runs this small program instead of the node itself, so that an
//! update only has to change which version is active.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use crustline_node::home::Home;
use crustline_node::settings::Settings;

use crate::service;

/// Where the installation keeps this program.
pub fn program_in(home: &Home) -> PathBuf {
    let name = format!("crustline-setup{}", std::env::consts::EXE_SUFFIX);
    home.path().join("boot").join(name)
}

/// A machine can have several nodes, each with a copy of this program. An
/// installer that was just downloaded belongs to none yet.
pub fn own_root() -> PathBuf {
    let program = std::env::current_exe().and_then(std::fs::canonicalize);
    let root = program.ok().and_then(|program| {
        let root = program.parent()?.parent()?;
        (program_in(&Home::new(root)) == program).then(|| root.to_owned())
    });
    root.filter(|root| root.join("trust").exists())
        .unwrap_or_else(|| service::DEFAULT_ROOT.into())
}

fn program(home: &Home, fixed: Option<&Path>) -> Result<PathBuf> {
    if let Some(program) = fixed {
        return Ok(program.to_owned());
    }
    let active = crust_updater::active_program(home.path())?;
    Ok(active.context("no version of the node is installed")?.1)
}

/// Lets the running node get a link from the panel on another machine.
pub fn remote_link(home: &Home, fixed: Option<&Path>) -> Result<String> {
    let mut command = Command::new(program(home, fixed)?);
    let output = command
        .args(["panel", "--remote", "--home"])
        .arg(home.path())
        .output()?;
    let error = String::from_utf8_lossy(&output.stderr);
    ensure!(output.status.success(), "{}", error.trim());
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

/// Lets the running node make a link to its panel, and shows it.
pub fn show_panel_link(home: &Home, fixed: Option<&Path>, is_local: bool) -> Result<()> {
    let settings = Settings::load(&home.settings())?;
    if settings.remote_panel.is_some() && !is_local {
        let link = remote_link(home, fixed);
        let link = link.context("there is no link to the panel now; try again in a minute")?;
        println!("Open the panel, the link works once:\n  {link}");
        return Ok(());
    }
    let mut command = Command::new(program(home, fixed)?);
    let status = command
        .args(["panel", "--home"])
        .arg(home.path())
        .status()?;
    ensure!(
        status.success(),
        "there is no link to the panel; is the node running?"
    );
    Ok(())
}

fn node(home: &Home, fixed: Option<&Path>) -> Result<Command> {
    ensure!(
        home.settings().exists(),
        "there are no settings in {} yet; run `crustline-setup {}` first",
        home.path().display(),
        if fixed.is_some() {
            "configure"
        } else {
            "install"
        }
    );
    let mut command = Command::new(program(home, fixed)?);
    command.args(["run", "--home"]).arg(home.path());
    Ok(command)
}

/// Turns this process into the node.
#[cfg(unix)]
pub fn run(home: &Home, fixed: Option<&Path>) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let mut node = node(home, fixed)?;
    Err(node.exec()).with_context(|| format!("cannot run {}", node.get_program().display()))
}

#[cfg(windows)]
pub use as_service::run;

/// Windows expects the program of a service to answer it, so this one stays
/// and runs the node beside it.
///
/// It also starts the node again after a failure. Windows could do that, but it
/// keeps its plan to restart a service even if somebody stops it meanwhile. The
/// old version would then come back in the middle of an update.
#[cfg(windows)]
mod as_service {
    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::io::Write;
    use std::process::{Child, ExitStatus, Stdio};
    use std::sync::OnceLock;
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use fs_err as fs;
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    use super::*;
    use crate::service::NAME;

    /// The node says goodbye to the Hubs before it stops.
    const PATIENCE: Duration = Duration::from_secs(15);
    /// Between a failure of the node and its next start.
    const PAUSE: Duration = Duration::from_secs(5);
    const MAX_LOG_BYTES: u64 = 10 * 1024 * 1024;

    static NODE: OnceLock<(Home, Option<PathBuf>)> = OnceLock::new();

    define_windows_service!(service_entry, service_main);

    pub fn run(home: &Home, fixed: Option<&Path>) -> Result<()> {
        NODE.get_or_init(|| (home.clone(), fixed.map(Path::to_owned)));
        service_dispatcher::start(NAME, service_entry)
            .context("only Windows can start this command, as a service")
    }

    fn service_main(_: Vec<OsString>) {
        let (home, fixed) = NODE.get().expect("set before the dispatcher starts");
        if let Err(error) = serve(home, fixed.as_deref()) {
            // Nobody sees the output of a service.
            let text = format!("the service has failed: {error:#}\n");
            let _ = fs::write(home.path().join("data/service-error.txt"), text);
        }
    }

    /// Runs the node until the service is stopped.
    fn keep_running(home: &Home, fixed: Option<&Path>, stopped: &Receiver<()>) -> Result<()> {
        loop {
            let failure = match start(home, fixed) {
                Ok(node) => match watch(node, stopped)? {
                    Some(status) => format!("the node has ended: {status}"),
                    None => return Ok(()),
                },
                Err(error) => format!("{error:#}"),
            };
            let pause = PAUSE.as_secs();
            // It is no reason to stop if the log cannot be written.
            let _ = open_log(home).and_then(|mut log| {
                writeln!(log, "{failure}; starting it again in {pause} seconds")?;
                Ok(())
            });
            if stopped.recv_timeout(PAUSE) != Err(RecvTimeoutError::Timeout) {
                return Ok(());
            }
        }
    }

    /// Returns how the node has ended, or `None` if it was asked to.
    fn watch(mut node: Child, stopped: &Receiver<()>) -> Result<Option<ExitStatus>> {
        while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(Duration::from_millis(500))
        {
            if let Some(status) = node.try_wait()? {
                return Ok(Some(status));
            }
        }
        finish(node)?;
        Ok(None)
    }

    fn serve(home: &Home, fixed: Option<&Path>) -> Result<()> {
        let (stop, stopped) = mpsc::channel();
        let status = service_control_handler::register(NAME, move |event| match event {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                let _ = stop.send(());
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        })?;
        let report = |state, exit_code| {
            let controls = match state {
                ServiceState::Running => {
                    ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
                }
                _ => ServiceControlAccept::empty(),
            };
            status.set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: state,
                controls_accepted: controls,
                exit_code,
                checkpoint: 0,
                wait_hint: PATIENCE,
                process_id: None,
            })
        };
        let success = ServiceExitCode::Win32(0);
        report(ServiceState::Running, success)?;
        let result = keep_running(home, fixed, &stopped);
        let _ = report(ServiceState::StopPending, success);
        // A failure makes Windows start the service again.
        let exit_code = match result {
            Ok(()) => success,
            Err(_) => ServiceExitCode::ServiceSpecific(1),
        };
        report(ServiceState::Stopped, exit_code)?;
        result
    }

    fn start(home: &Home, fixed: Option<&Path>) -> Result<Child> {
        let log = open_log(home)?;
        let child = node(home, fixed)?
            .arg("--stop-with-input")
            .stdin(Stdio::piped())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn();
        child.context("cannot run the node")
    }

    /// Closing its input asks the node to stop.
    fn finish(mut node: Child) -> Result<()> {
        drop(node.stdin.take());
        let start = Instant::now();
        while node.try_wait()?.is_none() {
            if start.elapsed() > PATIENCE {
                node.kill()?;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Keeps the previous log when the current one is large.
    fn open_log(home: &Home) -> Result<File> {
        let path = home.path().join("data/crustd.log");
        if fs::metadata(&path).is_ok_and(|log| log.len() > MAX_LOG_BYTES) {
            fs::rename(&path, path.with_extension("old.log"))?;
        }
        Ok(OpenOptions::new().create(true).append(true).open(path)?)
    }
}
