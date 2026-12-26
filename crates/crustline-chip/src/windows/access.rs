//! Who may use what belongs to the service.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS;
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

use super::wide;

/// Who may use a pipe or a directory, in the form that Windows takes.
pub struct Access(*mut c_void);

impl Access {
    /// `description` is in the security descriptor definition language.
    pub fn new(description: &str) -> Result<Self> {
        let text = wide(description);
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: the text has an end, and the pointers are to values that
        // live during the call.
        let converted = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                std::ptr::null_mut(),
            )
        };
        ensure!(converted != 0, "cannot describe who has access");
        // It is needed as long as the service runs, so it is never freed.
        Ok(Self(descriptor))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }

    pub fn pipe(&self, name: &str, first: bool) -> Result<NamedPipeServer> {
        let mut attributes = self.attributes();
        let mut options = ServerOptions::new();
        // Nobody else may have made a pipe of this name before.
        options
            .first_pipe_instance(first)
            .reject_remote_clients(true);
        // SAFETY: the attributes are complete and live during the call, and
        // the descriptor in them is never freed.
        unsafe { options.create_with_security_attributes_raw(name, (&raw mut attributes).cast()) }
            .context("cannot make the pipe; does the service run already?")
    }

    /// Makes the directory unless it is there. Its parent has to be one where
    /// only administrators can make directories.
    pub fn directory(&self, path: &Path) -> Result<()> {
        let attributes = self.attributes();
        let name = wide(
            path.to_str()
                .context("the name of the directory is not text")?,
        );
        // SAFETY: the name has an end, the attributes are complete, and both
        // live during the call.
        if unsafe { CreateDirectoryW(name.as_ptr(), &raw const attributes) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        ensure!(
            error.raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32) && path.is_dir(),
            "cannot make {}: {error}",
            path.display()
        );
        Ok(())
    }
}
