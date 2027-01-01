//! A Crustline Hub: accepts signed records, stores them and serves them.
//!
//! A Hub is an untrusted cache. Clients verify every record themselves.

mod announcer;
pub mod client;
mod discovery;
pub mod http;
mod neighbour;
pub mod outside;
pub mod reach;
pub mod service;
pub mod store;
pub mod sync;
pub mod wire;
