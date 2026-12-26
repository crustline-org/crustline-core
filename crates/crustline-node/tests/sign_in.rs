//! Players who sign in to a node over TLS (experiment E3 of the roadmap).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crustline_chip::keeper::{Caller, Keeper, Vault};
use crustline_client::join::{Impostor, Joined, NodeConnection, Target, join};
use crustline_core::Code;
use crustline_core::announcement::{Endpoint as Address, Kind, Purpose, Transport};
use crustline_core::join::{GameCertificate, player_key};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_net::hub::HubAddress;
use crustline_net::identity::LocalIdentity;
use crustline_net::outgoing::AddressRange;
use crustline_net::tls::{Certificate, connect};
use crustline_node::accounts::Accounts;
use crustline_node::endpoint::Endpoint;
use tempfile::TempDir;
use tokio::net::TcpListener;

const NET: Network = Network(*b"nodetest");
const NOW: u64 = 1_800_000_000_000;

struct Node {
    id: SubjectId,
    identity: Vec<Vec<u8>>,
    port: u16,
    clock: Arc<AtomicU64>,
    endpoint: Arc<Endpoint>,
    _dir: TempDir,
}

impl Node {
    async fn start(phrase: u8, created: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.identity");
        let entropy = Entropy::new([phrase; 32]);
        let identity = LocalIdentity::create(&path, NET, &entropy, created).unwrap();
        let clock = Arc::new(AtomicU64::new(NOW));
        let reading = clock.clone();
        let accounts = Accounts::in_memory().unwrap();
        let endpoint =
            Endpoint::new(&identity, accounts, move || reading.load(Ordering::Relaxed)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(endpoint.clone().serve(listener, std::future::pending()));
        Self {
            id: identity.id(),
            identity: identity.records().map(|record| record.wire().into()).into(),
            port,
            clock,
            endpoint,
            _dir: dir,
        }
    }

    fn target(&self) -> Target<'_> {
        Target {
            network: NET,
            server: self.id,
            identity: &[],
        }
    }
}

fn address(port: u16, priority: u64) -> Address {
    Address {
        kind: Kind::Direct,
        purpose: Purpose::Node,
        transport: Transport::Tcp,
        host: "127.0.0.1".into(),
        port,
        priority,
    }
}

fn this_machine() -> [AddressRange; 1] {
    ["127.0.0.0/8".parse().unwrap()]
}

async fn join_at(port: u16, target: &Target<'_>, player: u8) -> anyhow::Result<Joined> {
    let secret = Entropy::new([player; 32]);
    join(
        target,
        &[address(port, 0)],
        &this_machine(),
        &secret,
        NOW,
        None,
    )
    .await
}

fn impostor(result: anyhow::Result<Joined>) -> Impostor {
    *result.unwrap_err().downcast_ref().unwrap()
}

#[tokio::test]
async fn players_learn_which_hubs_the_server_uses() {
    let node = Node::start(1, NOW).await;
    let joined = join_at(node.port, &node.target(), 1).await.unwrap();
    assert_eq!(joined.hubs, []);
    let hub = format!("https://hub.example:8443#{}", "ab".repeat(32));
    let hub: HubAddress = hub.parse().unwrap();
    let source = hub.clone();
    node.endpoint.show_hubs(move || vec![source.clone()]);
    let joined = join_at(node.port, &node.target(), 1).await.unwrap();
    assert_eq!(joined.hubs, [hub]);
}

#[tokio::test]
async fn players_get_the_certificate_of_the_game() {
    let node = Node::start(1, NOW).await;
    let joined = join_at(node.port, &node.target(), 1).await.unwrap();
    assert_eq!(joined.game_certificate, None);
    let certificate = GameCertificate {
        certificate: [&[0x30, 0x82][..], &[7; 1000]].concat(),
        name: "my-server".into(),
    };
    let source = certificate.clone();
    node.endpoint
        .show_game_certificate(move || Some(source.clone()));
    let joined = join_at(node.port, &node.target(), 1).await.unwrap();
    assert_eq!(joined.game_certificate, Some(certificate));
    // The connection is good for the next question.
    assert!(joined.token.is_some());
}

#[tokio::test]
async fn players_sign_in_and_are_recognized() {
    let node = Node::start(1, NOW).await;
    let first = join_at(node.port, &node.target(), 1).await.unwrap();
    assert!(first.is_new);
    assert_eq!(first.present, [first.player]);
    assert_eq!(first.identity, node.identity);
    let second = join_at(node.port, &node.target(), 2).await.unwrap();
    assert_eq!(second.present, [first.player, second.player]);
    let again = join_at(node.port, &node.target(), 1).await.unwrap();
    assert!(!again.is_new);
    assert_eq!(again.player, first.player);
    assert_eq!(again.present, [second.player, first.player]);
}

#[tokio::test]
async fn an_intercepted_sign_in_cannot_be_repeated() {
    let node = Node::start(1, NOW).await;
    let key = player_key(&Entropy::new([1; 32]), node.id);
    let player = key.verifying_key().to_bytes();
    let mut connection = NodeConnection::open(("127.0.0.1", node.port))
        .await
        .unwrap();
    let started = connection.begin(&node.target(), NOW).await.unwrap();
    let signature = started.attempt.sign_as_player(&key);
    let nonce = started.attempt.server_nonce;
    let result = connection.finish(&nonce, &player, &signature, None).await;
    assert!(result.is_ok());

    let mut other = NodeConnection::open(("127.0.0.1", node.port))
        .await
        .unwrap();
    let new_attempt = other.begin(&node.target(), NOW).await.unwrap().attempt;
    for nonce in [nonce, new_attempt.server_nonce] {
        let error = other
            .finish(&nonce, &player, &signature, None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("refused"), "{error:#}");
    }
}

#[tokio::test]
async fn an_attempt_ends_after_a_wrong_answer_or_too_much_time() {
    let node = Node::start(1, NOW).await;
    let key = player_key(&Entropy::new([1; 32]), node.id);
    let player = key.verifying_key().to_bytes();
    let mut connection = NodeConnection::open(("127.0.0.1", node.port))
        .await
        .unwrap();

    let attempt = connection.begin(&node.target(), NOW).await.unwrap().attempt;
    let signature = attempt.sign_as_player(&key);
    let nonce = attempt.server_nonce;
    let wrong = connection.finish(&nonce, &player, &[0; 64], None).await;
    assert!(wrong.is_err());
    let late = connection.finish(&nonce, &player, &signature, None).await;
    assert!(late.is_err());

    let attempt = connection.begin(&node.target(), NOW).await.unwrap().attempt;
    node.clock.store(attempt.expires, Ordering::Relaxed);
    let signature = attempt.sign_as_player(&key);
    let nonce = attempt.server_nonce;
    assert!(
        connection
            .finish(&nonce, &player, &signature, None)
            .await
            .is_err()
    );
}

/// Check K-4: an intermediary has to use its own certificate, and the proof
/// of the real server does not fit it.
#[tokio::test]
async fn an_intermediary_is_noticed() {
    let node = Node::start(1, NOW).await;
    let certificate = Certificate::generate().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let node_port = node.port;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut victim = certificate.accept(stream).await.unwrap();
        let (mut server, _) = connect(("127.0.0.1", node_port)).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut victim, &mut server).await;
    });
    let result = join_at(port, &node.target(), 1).await;
    assert_eq!(impostor(result), Impostor::Proof);
}

#[tokio::test]
async fn another_server_at_the_address_is_noticed() {
    let (node, other) = (Node::start(1, NOW).await, Node::start(2, NOW).await);
    let result = join_at(other.port, &node.target(), 1).await;
    assert_eq!(impostor(result), Impostor::Identity(Code::BadChain));
}

/// Somebody who stole a working key keeps it after the owner replaced it.
#[tokio::test]
async fn a_replaced_key_is_refused_by_a_player_who_knows_the_new_one() {
    let old = Node::start(1, NOW - 3_600_000).await;
    let new = Node::start(1, NOW).await;
    assert_eq!(old.id, new.id);
    let mut target = new.target();
    target.identity = &new.identity;
    assert!(join_at(new.port, &target, 1).await.is_ok());
    let result = join_at(old.port, &target, 1).await;
    assert_eq!(impostor(result), Impostor::Identity(Code::Stale));
}

#[tokio::test]
async fn a_player_moves_on_to_the_next_address() {
    let node = Node::start(1, NOW).await;
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_port = closed.local_addr().unwrap().port();
    drop(closed);
    let addresses = [address(node.port, 2), address(closed_port, 1)];
    let secret = Entropy::new([1; 32]);
    assert!(
        join(
            &node.target(),
            &addresses,
            &this_machine(),
            &secret,
            NOW,
            None
        )
        .await
        .is_ok()
    );
    assert!(
        join(
            &node.target(),
            &addresses[1..],
            &this_machine(),
            &secret,
            NOW,
            None,
        )
        .await
        .is_err()
    );
    assert!(
        join(&node.target(), &[], &this_machine(), &secret, NOW, None)
            .await
            .is_err()
    );
}

/// Otherwise a server could make its players send requests into their own
/// networks.
#[tokio::test]
async fn a_server_cannot_send_players_to_local_addresses() {
    let node = Node::start(1, NOW).await;
    let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = local.local_addr().unwrap().port();
    let secret = Entropy::new([1; 32]);
    let other_network = ["192.168.1.0/24".parse().unwrap()];
    for allowed in [&[][..], &other_network] {
        for host in ["127.0.0.1", "::ffff:127.0.0.1", "localhost"] {
            let host = host.into();
            let addresses = [Address {
                host,
                ..address(port, 0)
            }];
            let result = join(&node.target(), &addresses, allowed, &secret, NOW, None).await;
            assert!(result.is_err());
        }
    }
    let visitor = tokio::time::timeout(Duration::from_millis(200), local.accept()).await;
    assert!(visitor.is_err(), "somebody has connected");
}

/// The program that signs in never has the secret, and the server cannot tell
/// the difference.
#[tokio::test]
async fn the_keeper_signs_in_as_the_same_player() {
    let node = Node::start(1, NOW).await;
    let before = join_at(node.port, &node.target(), 1).await.unwrap();

    let directory = tempfile::tempdir().unwrap();
    let ask = |is_administrator| {
        let vault = Vault::new(directory.path().into());
        let caller = Caller {
            person: "S-1-5-21-1".into(),
            is_administrator,
        };
        Keeper::new(
            NET,
            Box::new(move |request| Ok(vault.answer(&caller, request, NOW))),
        )
    };
    ask(true).restore(None, &Entropy::new([1; 32])).unwrap();
    let launcher = ask(false);
    for identity in [&[], node.identity.as_slice()] {
        let target = Target {
            identity,
            ..node.target()
        };
        let addresses = [address(node.port, 0)];
        let allowed = this_machine();
        let joined = join(&target, &addresses, &allowed, &launcher, NOW, None);
        let joined = joined.await.unwrap();
        assert!(!joined.is_new);
        assert_eq!(joined.player, before.player);
    }
}
