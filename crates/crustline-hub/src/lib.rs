//! A Crustline Hub: accepts signed records, stores them and serves them.
//!
//! A Hub is an untrusted cache. Clients verify every record themselves.

pub mod client;
pub mod http;
pub mod service;
pub mod store;
pub mod sync;
pub mod wire;
