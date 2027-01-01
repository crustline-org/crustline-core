//! The list of servers that the owner of a launcher has approved, for those who carry
//! it. The signature and the version are what counts, so it can lie anywhere.
//!
//! `crust-release approve` makes it, and its README describes what is in it.

use std::collections::BTreeSet;
use std::str::FromStr;

use anyhow::{Context, Result, ensure};
use crustline_core::record::Network;
use p256::ecdsa::signature::Verifier as _;
use p256::ecdsa::{Signature, VerifyingKey};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Comes before the text that is signed, so that a signature for something else,
/// such as a release, never counts here.
pub const PURPOSE: &[u8] = b"opentrack approved servers v1\n";
/// Programs read no longer answers of a Hub. Room for several hundred servers.
pub const MAX_FILE: usize = 256 * 1024;

/// Of somebody who may sign the list: a P-256 key as SEC1, in hexadecimal digits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key(VerifyingKey);

impl FromStr for Key {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let bytes = hex::decode(text).context("the key is not hexadecimal")?;
        let key = VerifyingKey::from_sec1_bytes(&bytes);
        Ok(Self(key.context("this is not a P-256 key")?))
    }
}

/// A list whose signature has been checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approved {
    pub version: u64,
    file: Vec<u8>,
    text: String,
}

#[derive(Deserialize)]
struct File {
    signed: String,
    signature: String,
}

#[derive(Deserialize)]
struct Head {
    network: String,
    version: u64,
}

impl Approved {
    pub fn read(file: &[u8], keys: &[Key], network: Network) -> Result<Self> {
        ensure!(file.len() <= MAX_FILE, "the list is too large");
        let File { signed, signature } =
            serde_json::from_slice(file).context("this is not a signed list")?;
        let signature = hex::decode(signature).context("the signature is malformed")?;
        let signature = Signature::from_der(&signature).context("the signature is malformed")?;
        let message = [PURPOSE, signed.as_bytes()].concat();
        let mut keys = keys.iter();
        ensure!(
            keys.any(|key| key.0.verify(&message, &signature).is_ok()),
            "nobody who may do so has signed the list"
        );
        let head: Head = serde_json::from_str(&signed)?;
        ensure!(
            head.network == hex::encode(network.0),
            "the list is for another network"
        );
        // Databases do not count further.
        ensure!(
            i64::try_from(head.version).is_ok(),
            "the version is too high"
        );
        Ok(Self {
            version: head.version,
            file: file.into(),
            text: signed,
        })
    }

    /// As it was signed, for others.
    pub fn file(&self) -> &[u8] {
        &self.file
    }

    pub fn content<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_str(&self.text).context("the list has something unexpected")
    }

    /// The pictures that players may see. What this version does not know is left out.
    pub fn pictures(&self) -> BTreeSet<[u8; 32]> {
        let list: Value = serde_json::from_str(&self.text).unwrap_or_default();
        let servers = list["servers"].as_array().into_iter().flatten();
        let cards = servers.filter_map(|server| server["cards"].as_array());
        let pictures = cards.flatten().flat_map(|card| {
            [
                &card["picture"],
                &card["screen"]["picture"],
                &card["project"]["picture"],
            ]
        });
        let hashes = pictures.filter_map(|picture| {
            let mut hash = [0; 32];
            hex::decode_to_slice(picture.as_str()?, &mut hash).ok()?;
            Some(hash)
        });
        hashes.collect()
    }
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::SigningKey;
    use p256::ecdsa::signature::Signer as _;

    use super::*;

    const NETWORK: Network = Network([1; 8]);

    fn sign(seed: u8, purpose: &[u8], text: &str) -> (Vec<u8>, Key) {
        let key = SigningKey::from_slice(&[seed; 32]).unwrap();
        let signature: Signature = key.sign(&[purpose, text.as_bytes()].concat());
        let signature = hex::encode(signature.to_der());
        let file = serde_json::json!({ "signed": text, "signature": signature });
        (file.to_string().into(), Key(*key.verifying_key()))
    }

    #[test]
    fn only_a_list_of_the_owner_for_this_network_counts() {
        let text = r#"{"network":"0101010101010101","version":7,"servers":[]}"#;
        let (file, key) = sign(1, PURPOSE, text);
        let (_, other) = sign(2, PURPOSE, text);
        let keys = [other.clone(), key.clone()];
        let list = Approved::read(&file, &keys, NETWORK).unwrap();
        assert_eq!((list.version, list.file()), (7, &file[..]));

        assert!(Approved::read(&file, &[other], NETWORK).is_err());
        assert!(Approved::read(&file, &keys, Network([2; 8])).is_err());
        let changed = String::from_utf8(file).unwrap().replace(":7", ":8");
        assert!(Approved::read(changed.as_bytes(), &keys, NETWORK).is_err());
        let (release, _) = sign(1, b"", text);
        assert!(Approved::read(&release, &keys, NETWORK).is_err());
    }

    #[test]
    fn all_pictures_are_found_and_unknown_fields_do_no_harm() {
        let hash = |byte: u8| hex::encode([byte; 32]);
        let text = serde_json::json!({
            "network": "0101010101010101", "version": 1, "rejected": [hash(9)],
            "servers": [
                { "id": hash(8), "name": "Old" },
                { "id": hash(8), "name": "New", "cards": [
                    { "game": "a", "picture": hash(1), "screen": { "picture": hash(2) } },
                    { "game": "b", "project": { "picture": hash(3) }, "picture": 5, "new": {} },
                    "unknown",
                ] },
            ],
        });
        let (file, key) = sign(1, PURPOSE, &text.to_string());
        let list = Approved::read(&file, &[key], NETWORK).unwrap();
        let pictures: Vec<_> = list.pictures().into_iter().collect();
        assert_eq!(pictures, [[1; 32], [2; 32], [3; 32]]);
    }
}
