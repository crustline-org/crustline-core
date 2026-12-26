//! The device check on the player's computer.
//!
//! A server may let in only computers with a hardware TPM 2.0 chip, so that
//! a ban follows the computer. `docs/device-check.md` says what the server
//! asks. This crate answers it with the chip of the computer:
//!
//! - [`Chip`] is the chip as a sign-in uses it.
//! - [`tpm`] has the commands for the chip.
//! - [`activation`] is the one step that Windows keeps from ordinary
//!   programs, and the service that does it for them.
//!
//! Only Windows is supported so far. The other parts work everywhere, and
//! are tested with a stand-in for the chip.

pub mod activation;
mod chip;
pub mod tpm;
#[cfg(windows)]
pub mod windows;

pub use chip::Chip;
