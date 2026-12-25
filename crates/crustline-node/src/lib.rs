//! The Crustline node, which runs beside a game server.
//!
//! - [`endpoint`] signs players in.
//! - [`publisher`] announces the server to several Hubs.
//! - [`settings`] is the file that the owner edits.
//! - [`home`] says where an installed node keeps its files.

pub mod accounts;
pub mod endpoint;
pub mod home;
pub mod publisher;
pub mod settings;
