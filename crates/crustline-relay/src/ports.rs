//! The public ports of each server. They stay the same after a restart,
//! because players save them.

use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::ops::RangeInclusive;
use std::path::PathBuf;

use anyhow::{Context, Result};
use crustline_core::record::SubjectId;
use crustline_net::private_file;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

use crate::quic::udp_socket;
use crate::wire::Ports;

/// Remembers which ports belong to which server.
pub struct PortBook {
    ip: IpAddr,
    range: RangeInclusive<u16>,
    file: PathBuf,
    /// By ServerID in hexadecimal digits.
    owners: BTreeMap<String, Owner>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Owner {
    sign_in: u16,
    game: u16,
    /// When the server came last, in Unix milliseconds.
    seen: u64,
}

/// Open ports of one server.
pub struct Doors {
    pub sign_in: TcpListener,
    pub game_tcp: TcpListener,
    pub game_udp: UdpSocket,
    pub ports: Ports,
}

impl PortBook {
    pub fn open(ip: IpAddr, range: RangeInclusive<u16>, file: PathBuf) -> Result<Self> {
        let owners = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is damaged", file.display()))?,
            Err(error) if error.kind() == ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", file.display()));
            }
        };
        Ok(Self {
            ip,
            range,
            file,
            owners,
        })
    }

    /// Opens the ports that the server had before, or else those that it wants,
    /// or else any that are free. `present` are the servers whose ports are in
    /// use.
    pub async fn give(
        &mut self,
        server: SubjectId,
        wish: Ports,
        present: &HashSet<SubjectId>,
        now: u64,
    ) -> Result<Doors> {
        let name = hex::encode(server.0);
        loop {
            if let Some(doors) = self.try_give(&name, wish).await {
                let Ports { sign_in, game } = doors.ports;
                let owner = Owner {
                    sign_in,
                    game,
                    seen: now,
                };
                self.owners.insert(name, owner);
                private_file::write(&self.file, &serde_json::to_vec_pretty(&self.owners)?)?;
                return Ok(doors);
            }
            // Of those that are gone, the one that has been away for the longest
            // time loses its ports.
            let present: HashSet<_> = present.iter().map(|id| hex::encode(id.0)).collect();
            let absent = self.owners.iter().filter(|(id, _)| !present.contains(*id));
            let oldest = absent.min_by_key(|(_, owner)| owner.seen);
            let oldest = oldest.map(|(id, _)| id.clone());
            self.owners
                .remove(&oldest.context("the relay has no free ports")?);
        }
    }

    async fn try_give(&self, name: &str, wish: Ports) -> Option<Doors> {
        let own = self.owners.get(name);
        let others = self.owners.iter().filter(|(id, _)| *id != name);
        let taken: HashSet<u16> = others
            .flat_map(|(_, owner)| [owner.sign_in, owner.game])
            .collect();
        let candidates = |own: Option<u16>, wish: u16| {
            let first = own.into_iter().chain([wish]);
            let first = first.filter(|port| self.range.contains(port));
            let taken = &taken;
            let candidates = first.chain(self.range.clone());
            candidates.filter(move |port| !taken.contains(port))
        };
        let mut game = None;
        for port in candidates(own.map(|own| own.game), wish.game) {
            let address = SocketAddr::new(self.ip, port);
            if let Ok(udp) = udp_socket(address)
                && let Ok(tcp) = TcpListener::bind(address).await
            {
                game = Some((udp, tcp, port));
                break;
            }
        }
        let (game_udp, game_tcp, game) = game?;
        for port in candidates(own.map(|own| own.sign_in), wish.sign_in) {
            if port == game {
                continue;
            }
            if let Ok(listener) = TcpListener::bind(SocketAddr::new(self.ip, port)).await {
                return Some(Doors {
                    sign_in: listener,
                    game_tcp,
                    game_udp,
                    ports: Ports {
                        sign_in: port,
                        game,
                    },
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const RANGE: RangeInclusive<u16> = 23_700..=23_704;

    fn server(number: u8) -> SubjectId {
        SubjectId([number; 32])
    }

    fn book(directory: &Path) -> PortBook {
        let file = directory.join("ports.json");
        PortBook::open("127.0.0.1".parse().unwrap(), RANGE, file).unwrap()
    }

    #[tokio::test]
    async fn ports_stay_with_their_server() {
        let directory = tempfile::tempdir().unwrap();
        let wish = Ports {
            sign_in: 7443,
            game: 23_702,
        };
        let mut first = book(directory.path());
        let nobody = HashSet::new();
        let doors = first.give(server(1), wish, &nobody, 1).await.unwrap();
        let of_first = doors.ports;
        assert_eq!(of_first.game, 23_702);
        assert_eq!(of_first.sign_in, 23_700);
        let doors_of_second = first.give(server(2), wish, &nobody, 2).await.unwrap();
        let of_second = doors_of_second.ports;
        assert_eq!((of_second.game, of_second.sign_in), (23_701, 23_703));
        drop((doors, doors_of_second));

        // Another order after a restart.
        let mut second = book(directory.path());
        for (id, ports) in [(2, of_second), (1, of_first)] {
            let doors = second.give(server(id), wish, &nobody, 3).await.unwrap();
            assert_eq!(doors.ports, ports);
        }

        // The last free port is not enough for a third server.
        let everybody = HashSet::from([server(1), server(2)]);
        assert!(second.give(server(3), wish, &everybody, 4).await.is_err());
        let first_only = HashSet::from([server(1)]);
        let third = second.give(server(3), wish, &first_only, 4).await.unwrap();
        assert_eq!(third.ports.game, 23_701);
    }
}
