//! Decides which servers a launcher shows.
//!
//! - [`content`] is what players see of a server, and what is approved.
//! - [`book`] keeps the decisions.
//! - [`look`] asks the Hubs what the servers say now.
//! - [`page`] shows both side by side, only within this machine.
//! - [`publish`] hands the result to the program that signs it, and brings it to all
//!   places in which players look.
//! - [`storage`] is one of them.
//!
//! It also releases new versions of the node.
//!
//! - [`github`] knows what was built.
//! - [`release`] has it signed and brings it to the Hubs.
//! - [`daily`] keeps it from expiring.

pub mod book;
pub mod content;
pub mod daily;
pub mod github;
pub mod look;
pub mod page;
pub mod publish;
pub mod release;
pub mod storage;
