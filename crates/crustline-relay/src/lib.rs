//! A relay forwards players to game servers whose address nobody should know.
//!
//! The node beside the game server opens an encrypted tunnel to the relay. The
//! relay gives it two public ports, and whatever arrives there goes through the
//! tunnel. Players see only the address of the relay.
//!
//! - [`relay`] is the side with the public ports.
//! - [`tunnel`] is the side of the node.
//! - [`address`] tells a node where a relay is and how to recognize it.
//!
//! The protocol is provisional. The README describes it.

pub mod address;
mod carry;
pub mod flows;
mod ports;
mod quic;
pub mod relay;
mod session;
pub mod tunnel;
mod wire;

pub use quic::udp_socket;

use std::sync::{Mutex, MutexGuard};

/// Every change under these locks is a single step, so a panic elsewhere
/// leaves nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}
