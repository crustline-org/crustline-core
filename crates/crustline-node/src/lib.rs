//! The Crustline node, which runs beside a game server.
//!
//! - [`endpoint`] signs players in.
//! - [`device`] checks that a player's computer has a hardware chip.
//! - [`door`] lets them into a game server that knows nothing of Crustline.
//! - [`publisher`] announces the server to several Hubs.
//! - [`local_api`] is for the game server and its adapters.
//! - [`panel`] shows the owner how the server is doing.
//! - [`protected`] keeps the address of the server secret.
//! - [`remote`] connects it to a panel on another machine.
//! - [`settings`] is the file that the owner edits.
//! - [`home`] says where an installed node keeps its files.
//! - [`query`] asks the game for its name and players.
//! - [`status`] is what the game says about itself.
//! - [`updates`] says when an update may be installed.

pub mod accounts;
pub mod adapters;
pub mod device;
pub mod door;
pub mod endpoint;
pub mod events;
pub mod home;
pub mod hub_state;
pub mod local_api;
mod newest;
pub mod panel;
pub mod protected;
pub mod publisher;
pub mod query;
pub mod remote;
pub mod settings;
pub mod status;
pub mod tokens;
pub mod updates;

/// The version of the release. The source has none of its own, so
/// `packaging/build.py --version` puts it in.
pub const VERSION: &str = match option_env!("CRUSTLINE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
