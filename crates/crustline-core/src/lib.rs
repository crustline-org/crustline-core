//! Crustline records and identity.
//!
//! Implements [CRUST-1] (encoding, envelope, signatures) and [CRUST-2]
//! (recovery phrase, ServerID, delegations). The specification is
//! authoritative: where this code differs from it, this code is wrong.
//!
//! The crate performs no I/O and never reads a clock. Callers pass the time.
//!
//! [CRUST-1]: https://github.com/crustline-org/crustline-core/blob/main/docs/spec/crust-1-records.md
//! [CRUST-2]: https://github.com/crustline-org/crustline-core/blob/main/docs/spec/crust-2-identity.md

pub mod announcement;
pub mod cbor;
mod code;
pub mod compat;
pub mod hello;
pub mod hub_announcement;
pub mod identity;
pub mod join;
pub mod phrase;
pub mod picture;
pub mod profile;
pub mod project;
pub mod record;
pub mod remote_panel;
pub mod signature;
pub mod tunnel;
pub mod verifier;

pub use code::Code;

/// Permitted difference between the clocks of an author and a verifier, in
/// milliseconds.
pub const DELTA_MS: u64 = 300_000;
