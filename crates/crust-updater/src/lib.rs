//! Finds, verifies and installs signed Crustline releases.
//!
//! Trust comes only from signatures in the update metadata. A source, whether a
//! Hub or a plain file server, can withhold a release or serve an old one, but
//! it cannot change one. The updater therefore asks every configured source and
//! uses the freshest metadata that verifies.
//!
//! This is proof-of-concept code. It replaces the installed version on command
//! and has no update policy, data migration, installation journal or rollback.

mod address;
mod error;
pub mod files;
mod install;
mod profile;
mod release;
mod source;
pub mod tuf;
mod updater;

pub use address::Address;
pub use error::{Error, SourceStatus};
pub use install::{Installed, active_program, fetch_verified};
pub use profile::check_keys;
pub use release::{Release, ReleaseKind};
pub use source::{FetchError, Source};
pub use updater::{RepoId, Report, Updater};
