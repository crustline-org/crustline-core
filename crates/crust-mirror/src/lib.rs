//! Lets a Hub carry signed updates.
//!
//! A mirror holds no keys. It keeps the newest metadata that verifies against a
//! root chosen by its operator, and the files which that metadata lists. It
//! learns about them in two ways, which are treated alike: anyone may offer a
//! repository, and the mirror may read other sources itself.
//!
//! ```text
//! <data>/<RepoID>/public/metadata   served as they are, so an updater can use
//! <data>/<RepoID>/public/targets    the mirror like any static file server
//! <data>/<RepoID>/incoming          files that are not verified yet
//! ```

mod http;
mod layout;
mod offer;
mod repository;

pub use http::{Mirror, router};
pub use offer::{Offered, offer};
