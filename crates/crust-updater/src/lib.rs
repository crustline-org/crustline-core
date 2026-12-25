//! Finds, verifies and installs signed Crustline releases.
//!
//! Trust comes only from signatures in the update metadata. A source, whether a
//! Hub or a plain file server, can withhold a release or serve an old one, but
//! it cannot change one. The updater therefore asks every configured source and
//! uses the freshest metadata that verifies.
//!
//! [`trial`] replaces a running version, watches the new one and goes back if it
//! does not work. When to do that is decided by the caller.
//!
//! This is proof-of-concept code. It does not migrate data: every version has to
//! work with the data of the next one.

mod address;
#[cfg(test)]
mod crash;
mod error;
pub mod files;
mod install;
mod profile;
mod release;
mod source;
pub mod trial;
pub mod tuf;
mod updater;

pub use address::Address;
pub use error::{Error, SourceStatus};
pub use install::{Installed, active_program, fetch_verified, is_insecure};
pub use profile::check_keys;
pub use release::{Release, ReleaseKind};
pub use source::{FetchError, Source};
pub use updater::{RepoId, Report, Updater};
