//! The Crustline node, which runs beside a game server.
//!
//! - [`endpoint`] signs players in.
//! - [`publisher`] announces the server to several Hubs.
//! - [`panel`] shows the owner how the server is doing.

pub mod accounts;
pub mod endpoint;
pub mod hub_state;
pub mod panel;
pub mod publisher;
