//! Opens the window for the words from an ordinary program, such as a
//! launcher. Windows asks the player whether it may run as an administrator.

#![allow(unsafe_code)]

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use crustline_core::record::Network;
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use super::window::Closed;
use super::{person, service, wide};

/// What the window is opened for.
pub struct Request<'a> {
    pub network: Network,
    /// A code such as `ru`. English if the window does not have it.
    pub language: Option<&'a str>,
    /// A copy of `crustline-chip.exe` that puts the service in first. `None`
    /// if the service of this computer runs and is new enough.
    pub installer: Option<&'a Path>,
    /// The program offers the player that it has held itself.
    pub is_move: bool,
}

/// The player did not let the window run as an administrator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the window was not allowed to run as an administrator")
    }
}

impl std::error::Error for Declined {}

/// The window, which runs in a process of its own.
pub struct Opened(OwnedHandle);

/// Opens the window for the person who runs this program. Fails with
/// [`Declined`] if they do not allow it. Waits for their answer to Windows,
/// but not for the window.
pub fn open(request: &Request<'_>) -> Result<Opened> {
    let (program, arguments) = command(request, &person::this()?)?;
    let file: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    let directory = program.parent().map_or(OsStr::new(""), Path::as_os_str);
    let directory: Vec<u16> = directory.encode_wide().chain([0]).collect();
    let (verb, arguments) = (wide("runas"), wide(&arguments));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: arguments.as_ptr(),
        lpDirectory: directory.as_ptr(),
        // For the console, which the program has for its other commands.
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: the structure is complete, and the texts in it have an end and
    // live during the call.
    if unsafe { ShellExecuteExW(&raw mut info) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            return Err(Declined.into());
        }
        return Err(error).with_context(|| format!("cannot open {}", program.display()));
    }
    ensure!(!info.hProcess.is_null(), "Windows opened no window");
    // SAFETY: the handle was just opened for this program, which closes it.
    Ok(Opened(unsafe {
        OwnedHandle::from_raw_handle(info.hProcess)
    }))
}

fn command(request: &Request<'_>, person: &str) -> Result<(PathBuf, String)> {
    let network = hex::encode(request.network.0);
    // None of the parts can have a space or a quotation mark.
    let mut arguments = format!("player --network {network} --person {person}");
    if let Some(language) = request.language {
        let is_code = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
        ensure!(
            !language.is_empty() && language.bytes().all(is_code),
            "this is not the code of a language"
        );
        arguments += &format!(" --language {language}");
    }
    if request.is_move {
        arguments += " --move";
    }
    let program = match request.installer {
        Some(installer) => {
            arguments += " --install";
            installer.to_owned()
        }
        None => service::program()?.context("the Crustline service is not installed")?,
    };
    Ok((program, arguments))
}

impl Opened {
    /// How the window was closed, or `None` if it is still open after
    /// `patience`.
    pub fn wait(&self, patience: Duration) -> Result<Option<Closed>> {
        let patience = u32::try_from(patience.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: the handle is open as long as `self` lives.
        match unsafe { WaitForSingleObject(self.0.as_raw_handle(), patience) } {
            WAIT_OBJECT_0 => {}
            WAIT_TIMEOUT => return Ok(None),
            _ => return Err(io::Error::last_os_error()).context("cannot wait for the window"),
        }
        let mut code = 0;
        // SAFETY: as above, and the code is written to a value of this call.
        if unsafe { GetExitCodeProcess(self.0.as_raw_handle(), &raw mut code) } == 0 {
            return Err(io::Error::last_os_error()).context("cannot ask how the window ended");
        }
        match Closed::from_code(code) {
            Some(closed) => Ok(Some(closed)),
            None => bail!("the window has ended with the error {code}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_cannot_bring_other_arguments() {
        let mut request = Request {
            network: Network([1; 8]),
            language: Some("pt-BR"),
            installer: Some(Path::new("C:\\a b\\chip.exe")),
            is_move: true,
        };
        let (program, arguments) = command(&request, "S-1-5-21-1").unwrap();
        assert_eq!(program, Path::new("C:\\a b\\chip.exe"));
        assert_eq!(
            arguments,
            "player --network 0101010101010101 --person S-1-5-21-1 --language pt-BR --move --install"
        );
        for language in ["", "ru --install", "ru\""] {
            request.language = Some(language);
            assert!(command(&request, "S-1-5-21-1").is_err());
        }
    }
}
