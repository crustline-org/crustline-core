//! Players who sign in to a node that checks devices, over TLS, from a
//! computer whose chip is the software stand-in under a made-up manufacturer.

use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use crustline_client::device::{Chip, DeviceRequired};
use crustline_client::join::{Joined, Refusal, Target, join_from};
use crustline_core::announcement::{Endpoint as Address, Kind, Purpose, Transport};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_device::software::{self, name_of, sign};
use crustline_device::{Challenge, ManufacturerRoots};
use crustline_net::identity::LocalIdentity;
use crustline_net::outgoing::AddressRange;
use crustline_node::accounts::Accounts;
use crustline_node::device::DeviceCheck;
use crustline_node::endpoint::Endpoint;
use tempfile::TempDir;
use tokio::net::TcpListener;

const NET: Network = Network(*b"nodetest");
/// After the certificates of the made-up manufacturer became valid.
const NOW: u64 = 1_800_000_000_000;

macro_rules! certificate {
    ($name:literal) => {
        include_bytes!(concat!(
            "../../crustline-device/tests/vectors/certificates/",
            $name
        ))
        .as_slice()
    };
}

struct Node {
    id: SubjectId,
    port: u16,
    endpoint: std::sync::Arc<Endpoint>,
    _dir: TempDir,
}

impl Node {
    async fn start(checks_devices: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.identity");
        let identity = LocalIdentity::create(&path, NET, &Entropy::new([9; 32]), NOW).unwrap();
        let endpoint = Endpoint::new(&identity, Accounts::in_memory().unwrap(), || NOW).unwrap();
        if checks_devices {
            let roots = ManufacturerRoots::from_der([certificate!("root.der")]).unwrap();
            endpoint.check_devices(DeviceCheck::new(roots, [7; 32]));
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(endpoint.clone().serve(listener, std::future::pending()));
        Self {
            id: identity.id(),
            port,
            endpoint,
            _dir: dir,
        }
    }

    async fn join(&self, player: u8, chip: Option<&dyn Chip>) -> Result<Joined> {
        let target = Target {
            network: NET,
            server: self.id,
            identity: &[],
        };
        let address = Address {
            kind: Kind::Direct,
            purpose: Purpose::Node,
            transport: Transport::Tcp,
            host: "127.0.0.1".into(),
            port: self.port,
            priority: 0,
        };
        let allowed: [AddressRange; 1] = ["127.0.0.0/8".parse().unwrap()];
        let secret = Entropy::new([player; 32]);
        join_from(&target, &[address], &allowed, &secret, NOW, None, chip).await
    }
}

/// A computer of the player, as the sign-in sees it.
struct Computer {
    chip: software::Chip,
    certificate: &'static [u8],
    /// How often the chip was asked to unwrap a secret.
    activations: AtomicUsize,
}

impl Computer {
    /// With a chip that the made-up manufacturer has certified.
    fn certified() -> Self {
        Self {
            chip: software::Chip::with_endorsement_key_der(certificate!("ek.key.der")).unwrap(),
            certificate: certificate!("ek.der"),
            activations: AtomicUsize::new(0),
        }
    }

    /// With a software chip that signed its own certificate.
    fn with_software_chip() -> Self {
        Self {
            chip: software::Chip::new(),
            certificate: certificate!("software.der"),
            activations: AtomicUsize::new(0),
        }
    }
}

impl Chip for Computer {
    fn certificates(&self) -> Result<Vec<Vec<u8>>> {
        Ok(vec![
            self.certificate.to_vec(),
            certificate!("intermediate.der").to_vec(),
        ])
    }

    fn attestation_key(&self) -> Result<Vec<u8>> {
        Ok(self.chip.attestation_public())
    }

    fn activate(&self, id_object: &[u8], encrypted_secret: &[u8]) -> Result<Vec<u8>> {
        self.activations.fetch_add(1, Ordering::Relaxed);
        let challenge = Challenge {
            id_object: id_object.to_vec(),
            encrypted_secret: encrypted_secret.to_vec(),
        };
        let name = name_of(&self.chip.attestation_public());
        let secret = self.chip.activate(&name, &challenge);
        secret.ok_or_else(|| anyhow::anyhow!("the chip refused the challenge"))
    }

    fn login_key(&self) -> Result<Vec<u8>> {
        Ok(self.chip.login_public())
    }

    fn certify_login_key(&self, nonce: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
        Ok(self.chip.certify(&self.chip.login_public(), nonce))
    }

    fn sign(&self, message: &[u8]) -> Result<Vec<u8>> {
        Ok(sign(&self.chip.login, message))
    }
}

#[tokio::test]
async fn a_computer_enrolls_once_and_its_players_sign_in() {
    let node = Node::start(true).await;
    let computer = Computer::certified();
    let first = node.join(1, Some(&computer)).await.unwrap();
    assert!(first.is_new);
    assert_eq!(computer.activations.load(Ordering::Relaxed), 1);
    // Neither the same player nor another one of the computer enrolls again.
    assert!(!node.join(1, Some(&computer)).await.unwrap().is_new);
    assert!(node.join(2, Some(&computer)).await.unwrap().is_new);
    assert_eq!(computer.activations.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_player_without_a_chip_learns_why_the_server_is_closed() {
    let node = Node::start(true).await;
    let error = node.join(1, None).await.unwrap_err();
    assert!(error.is::<DeviceRequired>(), "{error:#}");
    // The refused player left no trace on the server.
    let players = node
        .endpoint
        .with_accounts(|accounts| accounts.totals(NOW).unwrap().players);
    assert_eq!(players, 0);
}

#[tokio::test]
async fn a_software_chip_is_told_that_its_manufacturer_is_not_trusted() {
    let node = Node::start(true).await;
    let computer = Computer::with_software_chip();
    let error = node.join(1, Some(&computer)).await.unwrap_err();
    let Some(Refusal(reason)) = error.downcast_ref() else {
        panic!("{error:#}");
    };
    assert_eq!(
        reason,
        "the chip is not certified by a manufacturer this server trusts"
    );
    assert_eq!(computer.activations.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_banned_player_does_not_come_back_with_a_new_key() {
    let node = Node::start(true).await;
    let computer = Computer::certified();
    let banned = node.join(1, Some(&computer)).await.unwrap();
    assert!(
        node.endpoint
            .ban(&banned.player, "cheat", None, NOW)
            .unwrap()
    );

    for player in [1, 2] {
        let error = node.join(player, Some(&computer)).await.unwrap_err();
        let Some(Refusal(reason)) = error.downcast_ref() else {
            panic!("{error:#}");
        };
        assert_eq!(reason, "you are banned from this server: cheat");
    }
}

#[tokio::test]
async fn a_server_that_does_not_check_is_not_shown_the_chip() {
    let node = Node::start(false).await;
    let computer = Computer::certified();
    assert!(node.join(1, Some(&computer)).await.unwrap().is_new);
    assert!(node.join(2, None).await.unwrap().is_new);
    assert_eq!(computer.activations.load(Ordering::Relaxed), 0);
}

#[test]
fn the_owner_keeps_the_certificates_of_manufacturers_in_a_directory() {
    use crustline_device::verify_endorsement_certificate;
    use crustline_node::device::read_roots;

    let dir = tempfile::tempdir().unwrap();
    assert!(read_roots(dir.path()).is_err());
    std::fs::write(dir.path().join("Test-Root.CRT"), certificate!("root.der")).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "not a certificate").unwrap();
    let chip = certificate!("ek.der");
    let passes = |roots| verify_endorsement_certificate(&roots, chip, &[], NOW / 1000).is_ok();
    // The computer does not send the certificate between its chip and the
    // root, and the node does not know it either.
    assert!(!passes(read_roots(dir.path()).unwrap()));

    let between = dir.path().join("between");
    std::fs::create_dir(&between).unwrap();
    std::fs::write(
        between.join("intermediate.der"),
        certificate!("intermediate.der"),
    )
    .unwrap();
    assert!(passes(read_roots(dir.path()).unwrap()));

    std::fs::write(dir.path().join("text.cer"), "-----BEGIN CERTIFICATE-----").unwrap();
    assert!(read_roots(dir.path()).is_err());
}
