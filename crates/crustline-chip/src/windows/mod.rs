//! What only Windows can do: reach the chip, read its certificates, and run
//! the service.
//!
//! Windows offers this through C functions alone. The calls are the only
//! unsafe code of this crate. Each one says why it is sound.

pub mod certificates;
pub mod pipe;
pub mod service;
pub mod tbs;

/// A text as Windows takes it.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
