//! Reads Hubs and verifies what they say.
//!
//! A Hub is an untrusted cache: nothing it returns is used before the
//! signatures and the identity of the server have been checked.

pub mod catalog;
pub mod device;
pub mod door;
pub mod finder;
pub mod gather;
pub mod helper;
pub mod hub;
pub mod hub_list;
pub mod hubs;
pub mod join;
pub mod launch;
pub mod play;
pub mod profile;
pub mod visit;
