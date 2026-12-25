//! Players who sign in to a node over TLS (experiment E3 of the roadmap).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crustline_client::join::{Impostor, Joined, NodeConnection, Target, connect, join};
use crustline_core::Code;
use crustline_core::announcement::{Endpoint as Address, Purpose, Transport};
use crustline_core::join::player_key;
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_node::accounts::Accounts;
use crustline_node::endpoint::Endpoint;
use crustline_node::identity::ServerIdentity;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

const NET: Network = Network(*b"nodetest");
const NOW: u64 = 1_800_000_000_000;

struct Node {
    id: SubjectId,
    identity: Vec<Vec<u8>>,
    port: u16,
    clock: Arc<AtomicU64>,
    _dir: TempDir,
}

impl Node {
    async fn start(phrase: u8, created: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.identity");
        let entropy = Entropy::new([phrase; 32]);
        let identity = ServerIdentity::create(&path, NET, &entropy, created).unwrap();
        let clock = Arc::new(AtomicU64::new(NOW));
        let reading = clock.clone();
        let accounts = Accounts::in_memory().unwrap();
        let endpoint =
            Endpoint::new(&identity, accounts, move || reading.load(Ordering::Relaxed)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(endpoint.serve(listener));
        Self {
            id: identity.id(),
            identity: identity.records().map(|record| record.wire().into()).into(),
            port,
            clock,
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
        purpose: Purpose::Node,
        transport: Transport::Tcp,
        host: "127.0.0.1".into(),
        port,
        priority,
    }
}

async fn join_at(port: u16, target: &Target<'_>, player: u8) -> anyhow::Result<Joined> {
    let secret = Entropy::new([player; 32]);
    join(target, &[address(port, 0)], &secret, NOW).await
}

fn impostor(result: anyhow::Result<Joined>) -> Impostor {
    *result.unwrap_err().downcast_ref().unwrap()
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
    let mut connection = NodeConnection::open("127.0.0.1", node.port).await.unwrap();
    let started = connection.begin(&node.target(), NOW).await.unwrap();
    let signature = started.attempt.sign_as_player(&key);
    let nonce = started.attempt.server_nonce;
    let result = connection.finish(&nonce, &player, &signature).await;
    assert!(result.is_ok());

    let mut other = NodeConnection::open("127.0.0.1", node.port).await.unwrap();
    let new_attempt = other.begin(&node.target(), NOW).await.unwrap().attempt;
    for nonce in [nonce, new_attempt.server_nonce] {
        let error = other.finish(&nonce, &player, &signature).await.unwrap_err();
        assert!(error.to_string().contains("refused"), "{error:#}");
    }
}

#[tokio::test]
async fn an_attempt_ends_after_a_wrong_answer_or_too_much_time() {
    let node = Node::start(1, NOW).await;
    let key = player_key(&Entropy::new([1; 32]), node.id);
    let player = key.verifying_key().to_bytes();
    let mut connection = NodeConnection::open("127.0.0.1", node.port).await.unwrap();

    let attempt = connection.begin(&node.target(), NOW).await.unwrap().attempt;
    let signature = attempt.sign_as_player(&key);
    let nonce = attempt.server_nonce;
    let wrong = connection.finish(&nonce, &player, &[0; 64]).await;
    assert!(wrong.is_err());
    let late = connection.finish(&nonce, &player, &signature).await;
    assert!(late.is_err());

    let attempt = connection.begin(&node.target(), NOW).await.unwrap().attempt;
    node.clock.store(attempt.expires, Ordering::Relaxed);
    let signature = attempt.sign_as_player(&key);
    let nonce = attempt.server_nonce;
    assert!(
        connection
            .finish(&nonce, &player, &signature)
            .await
            .is_err()
    );
}

/// Check K-4: an intermediary has to use its own certificate, and the proof
/// of the real server does not fit it.
#[tokio::test]
async fn an_intermediary_is_noticed() {
    let node = Node::start(1, NOW).await;
    let key = rcgen::KeyPair::generate().unwrap();
    let certificate = rcgen::CertificateParams::default()
        .self_signed(&key)
        .unwrap();
    let private = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.der().clone()], private)
        .unwrap();
    tls.alpn_protocols = vec![b"h2".to_vec()];
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let node_port = node.port;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut victim = TlsAcceptor::from(Arc::new(tls))
            .accept(stream)
            .await
            .unwrap();
        let mut server = connect("127.0.0.1", node_port).await.unwrap();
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
    assert!(join(&node.target(), &addresses, &secret, NOW).await.is_ok());
    assert!(
        join(&node.target(), &addresses[1..], &secret, NOW)
            .await
            .is_err()
    );
    assert!(join(&node.target(), &[], &secret, NOW).await.is_err());
}
