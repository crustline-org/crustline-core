//! Reads Hubs and verifies what they say.
//!
//! A Hub is an untrusted cache: nothing it returns is used before the
//! signatures and the identity of the server have been checked.

pub mod catalog;
pub mod hub;
pub mod join;
pub mod private_file;
pub mod profile;

use std::time::{SystemTime, UNIX_EPOCH};

/// The time of this machine in Unix milliseconds.
pub fn system_clock() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |elapsed| elapsed.as_millis() as u64)
}
