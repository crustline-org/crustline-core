//! The service in the list of Windows: put in, taken out, and run.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use tokio::sync::mpsc;
use windows_service::service::{
    Service, ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl,
    ServiceExitCode, ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

use super::{keeper, pipe};

pub const NAME: &str = "CrustlineDeviceCheck";
const TITLE: &str = "Crustline device check and player";
const PURPOSE: &str = "Keeps the secret of your Crustline player away from other programs, and \
                       lets games show a server that this computer has a hardware TPM chip.";
/// Only administrators can change what is here, and the service runs as the
/// system: nobody else may be able to replace its program.
const DIRECTORY: &str = "Crustline device check";
const PROGRAM: &str = "crustline-chip.exe";
const PATIENCE: Duration = Duration::from_secs(30);
/// `ERROR_SERVICE_DOES_NOT_EXIST`
const DOES_NOT_EXIST: i32 = 1060;

/// Puts the service in and starts it, or replaces the one that is there.
/// Needs the rights of an administrator.
pub fn install() -> Result<()> {
    let manager = manager(ServiceManagerAccess::CREATE_SERVICE)?;
    let access = ServiceAccess::CHANGE_CONFIG
        | ServiceAccess::START
        | ServiceAccess::STOP
        | ServiceAccess::QUERY_STATUS;
    let installed = open(&manager, access)?;
    if let Some(service) = &installed {
        stop(service)?;
    }
    let program = copy_program()?;
    let info = ServiceInfo {
        name: NAME.into(),
        display_name: TITLE.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: program,
        launch_arguments: vec!["service".into()],
        dependencies: Vec::new(),
        // The system: Windows lets nobody below an administrator use the
        // endorsement key of the chip.
        account_name: None,
        account_password: None,
    };
    let service = match installed {
        Some(service) => {
            service.change_config(&info)?;
            service
        }
        None => manager
            .create_service(&info, access)
            .context("cannot put the service in")?,
    };
    service.set_description(PURPOSE)?;
    service
        .start::<&OsStr>(&[])
        .context("cannot start the service")?;
    Ok(())
}

/// Stops the service and takes it out, with its program. The secrets of the
/// players stay. Needs the rights of an administrator.
pub fn uninstall() -> Result<()> {
    let manager = manager(ServiceManagerAccess::empty())?;
    let access = ServiceAccess::DELETE | ServiceAccess::STOP | ServiceAccess::QUERY_STATUS;
    if let Some(service) = open(&manager, access)? {
        stop(&service)?;
        service.delete().context("cannot take the service out")?;
    }
    let directory = directory()?;
    match std::fs::remove_dir_all(&directory) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("cannot remove {}", directory.display()))
        }
        _ => Ok(()),
    }
}

fn manager(access: ServiceManagerAccess) -> Result<ServiceManager> {
    let access = ServiceManagerAccess::CONNECT | access;
    ServiceManager::local_computer(None::<&OsStr>, access)
        .context("this needs administrator rights; choose \"Run as administrator\"")
}

/// `None` if the service is not there.
fn open(manager: &ServiceManager, access: ServiceAccess) -> Result<Option<Service>> {
    match manager.open_service(NAME, access) {
        Ok(service) => Ok(Some(service)),
        Err(windows_service::Error::Winapi(error))
            if error.raw_os_error() == Some(DOES_NOT_EXIST) =>
        {
            Ok(None)
        }
        Err(error) => {
            Err(error).context("this needs administrator rights; choose \"Run as administrator\"")
        }
    }
}

fn stop(service: &Service) -> Result<()> {
    let end = Instant::now() + PATIENCE;
    loop {
        match service.query_status()?.current_state {
            ServiceState::Stopped => return Ok(()),
            ServiceState::StopPending => {}
            // It may refuse while it still starts; the next round asks again.
            _ => drop(service.stop()),
        }
        ensure!(Instant::now() < end, "the service does not stop");
        sleep(Duration::from_millis(200));
    }
}

fn directory() -> Result<PathBuf> {
    let Some(programs) = std::env::var_os("ProgramFiles") else {
        bail!("Windows does not say where programs are installed");
    };
    Ok(Path::new(&programs).join(DIRECTORY))
}

/// Where the program of the service is, if it is installed.
pub fn program() -> Result<Option<PathBuf>> {
    let program = directory()?.join(PROGRAM);
    Ok(program.is_file().then_some(program))
}

/// Puts this program where the service runs it from.
fn copy_program() -> Result<PathBuf> {
    let directory = directory()?;
    let target = directory.join(PROGRAM);
    let this = std::env::current_exe().context("cannot find this program")?;
    if this != target {
        std::fs::create_dir_all(&directory)
            .and_then(|()| std::fs::copy(&this, &target))
            .with_context(|| format!("cannot write {}", target.display()))?;
    }
    Ok(target)
}

define_windows_service!(service_entry, service_main);

/// Runs as the service. Only Windows can start this.
pub fn run() -> Result<()> {
    service_dispatcher::start(NAME, service_entry)
        .context("only Windows can start this command, as a service")
}

fn service_main(_: Vec<OsString>) {
    // Nobody sees the output of a service. Windows notes that it has failed.
    let failed = serve().is_err();
    std::process::exit(failed.into());
}

fn serve() -> Result<()> {
    let (stop, mut stopped) = mpsc::unbounded_channel();
    let handle = service_control_handler::register(NAME, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = stop.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    let status = |state, accepted| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accepted,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::ZERO,
        process_id: None,
    };
    let accepted = ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN;
    handle.set_service_status(status(ServiceState::Running, accepted))?;
    let served = keeper::directory().and_then(|players| {
        let stop = async move {
            stopped.recv().await;
        };
        in_foreground(stop, &players)
    });
    handle.set_service_status(status(ServiceState::Stopped, ServiceControlAccept::empty()))?;
    served
}

/// Answers the programs of this computer until `stop` ends, in this process.
/// `players` is the directory for the secrets of the players. Needs the rights
/// of an administrator.
pub fn in_foreground(stop: impl Future<Output = ()>, players: &Path) -> Result<()> {
    block_on(async {
        tokio::select! {
            served = pipe::serve(stop) => served,
            served = keeper::serve(players) => served,
        }
    })
}

/// As [`in_foreground`], for the device check alone. Needs no special rights.
pub fn device_check_in_foreground(stop: impl Future<Output = ()>) -> Result<()> {
    block_on(pipe::serve(stop))
}

fn block_on(work: impl Future<Output = Result<()>>) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(work)
}
