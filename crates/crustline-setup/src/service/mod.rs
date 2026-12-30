//! The node as a service of the operating system.
//!
//! Every system offers the same functions. The service runs [`crate::launch`]
//! under an account of its own that has no rights beyond the directories it
//! writes to.

#[cfg(unix)]
mod firewall;
#[cfg(unix)]
mod linux;
#[cfg(unix)]
pub use linux::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

use std::process::Command;

use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    /// On purpose, or because it was never started.
    Stopped,
    /// Starting, stopping, or waiting to be started again after a failure.
    Changing,
    NotInstalled,
}

/// Runs a program of the system and returns its output.
fn call(program: &str, arguments: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .with_context(|| format!("cannot run {program}"))?;
    ensure!(
        output.status.success(),
        "{program} {} has failed: {}{}",
        arguments.join(" "),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr).trim_end()
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
