//! The address of a relay, as an owner enters it.

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use anyhow::{Context, Result, ensure};
use crustline_net::tls::Channel;

/// `relay.example.org:7445#<RelayID>`
///
/// The RelayID is the hash of the key of the relay. It is always needed,
/// because whoever answers instead of the relay would learn the address of the
/// server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayAddress {
    /// A name or an IP address, without brackets.
    pub host: String,
    pub port: u16,
    pub id: Channel,
}

impl FromStr for RelayAddress {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let (address, id) = text
            .split_once('#')
            .context("the RelayID is missing; expected HOST:PORT#RELAYID")?;
        let (host, port) = address.rsplit_once(':').context("expected HOST:PORT")?;
        let host = match host.strip_prefix('[') {
            Some(host) => host.strip_suffix(']').context("the host is malformed")?,
            None => host,
        };
        let is_name = |host: &str| {
            let mut characters = host.chars();
            !host.is_empty()
                && characters.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        };
        ensure!(
            host.parse::<IpAddr>().is_ok() || is_name(host),
            "the host is malformed"
        );
        let port = port.parse().context("the port is not a number")?;
        ensure!(port != 0, "the port is not possible");
        let mut bytes = [0; 32];
        hex::decode_to_slice(id, &mut bytes)
            .context("the part after # must be a RelayID of 64 hexadecimal digits")?;
        Ok(Self {
            host: host.into(),
            port,
            id: bytes,
        })
    }
}

impl RelayAddress {
    /// Without the RelayID, for people.
    pub fn host_and_port(&self) -> String {
        let Self { host, port, .. } = self;
        if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        }
    }
}

impl fmt::Display for RelayAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.host_and_port(), hex::encode(self.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_written_as_they_are_read() {
        let id = "ab".repeat(32);
        for host in ["192.0.2.7", "relay.example.org", "[2001:db8::1]"] {
            let text = format!("{host}:7445#{id}");
            assert_eq!(text.parse::<RelayAddress>().unwrap().to_string(), text);
        }
        for text in [
            "192.0.2.7:7445".into(),
            format!("192.0.2.7#{id}"),
            format!("192.0.2.7:0#{id}"),
            format!("https://192.0.2.7:7445#{id}"),
            "192.0.2.7:7445#ab".into(),
        ] {
            assert!(text.parse::<RelayAddress>().is_err(), "{text}");
        }
    }
}
