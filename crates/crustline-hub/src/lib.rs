//! A Crustline Hub: accepts signed records, stores them and serves them.
//!
//! A Hub is an untrusted cache. Clients verify every record themselves.

pub mod http;
pub mod store;
pub mod sync;
