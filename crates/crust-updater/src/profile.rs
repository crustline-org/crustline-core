//! Rules of the Crustline update profile that TUF itself does not impose.

use std::collections::BTreeSet;

use crate::error::SourceStatus;
use crate::tuf::{PublicKey, RoleKeys};

/// Channels in order of preference when two offer the same version.
pub(crate) const CHANNELS: [&str; 2] = ["stable-priority", "stable"];

const SCHEMES: [&str; 2] = ["ecdsa-sha2-nistp256", "ed25519"];

/// Whether a channel may carry mandatory and critical releases.
pub(crate) fn is_priority(channel: &str) -> bool {
    channel.ends_with("-priority")
}

/// Refuses keys that would weaken a threshold.
///
/// TUF counts key identifiers, and one key may appear under several of them. Its
/// holder could then meet a threshold alone.
pub(crate) fn check_keys(roles: &[RoleKeys]) -> Result<(), SourceStatus> {
    for RoleKeys { role, keys, .. } in roles {
        if let Some(key) = keys
            .iter()
            .find(|key| !SCHEMES.contains(&key.scheme.as_str()))
        {
            return Err(SourceStatus::Rejected(format!(
                "{role} uses a key of the unsupported type {:?}",
                key.scheme
            )));
        }
        let distinct: BTreeSet<String> = keys.iter().map(normalized).collect();
        if distinct.len() != keys.len() {
            return Err(SourceStatus::Rejected(format!(
                "{role} lists the same key more than once"
            )));
        }
    }
    Ok(())
}

/// Removes differences in notation: letter case in hex, line breaks in PEM.
fn normalized(key: &PublicKey) -> String {
    let compact: String = key.public.split_whitespace().collect();
    if key.scheme == "ed25519" {
        compact.to_ascii_lowercase()
    } else {
        compact
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(scheme: &str, keys: &[&str]) -> [RoleKeys; 1] {
        let key = |public: &&str| PublicKey {
            scheme: scheme.to_owned(),
            public: (*public).to_owned(),
        };
        [RoleKeys {
            role: "stable".to_owned(),
            threshold: 2,
            keys: keys.iter().map(key).collect(),
        }]
    }

    #[test]
    fn accepts_different_keys() {
        assert!(check_keys(&role("ed25519", &["aa", "bb"])).is_ok());
    }

    #[test]
    fn finds_a_repeated_key_written_differently() {
        assert!(check_keys(&role("ed25519", &["aa", "AA"])).is_err());
        let pem = ["-BEGIN-\nab\ncd\n-END-", "-BEGIN-\nabcd\n-END-\n"];
        assert!(check_keys(&role("ecdsa-sha2-nistp256", &pem)).is_err());
    }

    #[test]
    fn refuses_other_algorithms() {
        assert!(check_keys(&role("rsassa-pss-sha256", &["a", "b"])).is_err());
    }
}
