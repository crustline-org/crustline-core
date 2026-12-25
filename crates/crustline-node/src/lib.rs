//! The Crustline node, which runs beside a game server.
//!
//! - [`endpoint`] signs players in.
//! - [`publisher`] announces the server to several Hubs.

pub mod accounts;
pub mod endpoint;
pub mod publisher;
