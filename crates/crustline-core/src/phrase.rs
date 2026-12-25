//! The recovery phrase of CRUST-2, section 1.

use bip39::{Language, Mnemonic};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

const WORDS: usize = 24;

/// The secret behind an identity. Erased from memory when dropped.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Entropy([u8; 32]);

/// The text is not a valid recovery phrase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidPhrase;

impl std::fmt::Display for InvalidPhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not a valid recovery phrase of 24 words")
    }
}

impl std::error::Error for InvalidPhrase {}

impl Entropy {
    /// Takes 32 bytes from a cryptographically secure random generator.
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn from_phrase(phrase: &str) -> Result<Self, InvalidPhrase> {
        let words: Vec<_> = phrase.split_ascii_whitespace().collect();
        if words.len() != WORDS {
            return Err(InvalidPhrase);
        }
        let mut normalized = Zeroizing::new(words.join(" "));
        normalized.make_ascii_lowercase();
        let mnemonic = Mnemonic::parse_in_normalized(Language::English, &normalized)
            .map_err(|_| InvalidPhrase)?;
        let bytes = Zeroizing::new(mnemonic.to_entropy());
        let entropy = bytes.as_slice().try_into().map_err(|_| InvalidPhrase)?;
        Ok(Self(entropy))
    }

    pub fn to_phrase(&self) -> Zeroizing<String> {
        let mnemonic = Mnemonic::from_entropy_in(Language::English, &self.0)
            .expect("32 bytes is a permitted length");
        Zeroizing::new(mnemonic.to_string())
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}
