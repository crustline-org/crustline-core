//! The Crustline node, which runs beside a game server.
//!
//! - [`endpoint`] signs players in.
//! - [`publisher`] announces the server to several Hubs.
//! - [`panel`] shows the owner how the server is doing.
//! - [`settings`] is the file that the owner edits.
//! - [`home`] says where an installed node keeps its files.
//! - [`query`] asks the game for its name and players.
//! - [`status`] is what the game says about itself.
//! - [`updates`] says when an update may be installed.

pub mod accounts;
pub mod endpoint;
pub mod home;
pub mod hub_state;
pub mod panel;
pub mod publisher;
pub mod query;
pub mod settings;
pub mod status;
pub mod updates;
