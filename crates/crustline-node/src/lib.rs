//! The Crustline node, which runs beside a game server.
//!
//! - [`identity`] keeps the working key of the server.
//! - [`publisher`] announces the server to several Hubs.

pub mod identity;
pub mod publisher;
