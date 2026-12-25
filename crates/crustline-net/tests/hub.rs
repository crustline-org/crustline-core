//! A Hub proves its identity before anything is sent to it.

use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::body::Body;
use axum::routing::{get, post};
use crustline_core::Code;
use crustline_core::phrase::Entropy;
use crustline_core::record::Network;
use crustline_net::hello::{self, Impostor};
use crustline_net::hub::{HubAddress, HubConnector};
use crustline_net::identity::LocalIdentity;
use crustline_net::server::{Limits, SenderLimits, serve};
use crustline_net::system_clock;
use crustline_net::tls::{Certificate, connect};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::io::ReaderStream;

const NET: Network = Network(*b"net-test");

fn identity(phrase: u8, network: Network) -> LocalIdentity {
    let dir = tempfile::tempdir().unwrap();
    let entropy = Entropy::new([phrase; 32]);
    let path = dir.path().join("hub.identity");
    LocalIdentity::create(&path, network, &entropy, system_clock()).unwrap()
}

const PARTS: usize = 20;

/// Sends some parts of a file regularly, and then nothing unless it is complete.
fn slow(parts: usize) -> Body {
    let (mut sender, receiver) = tokio::io::duplex(1024);
    tokio::spawn(async move {
        for _ in 0..parts {
            tokio::time::sleep(Duration::from_millis(50)).await;
            sender.write_all(&[1; 4096]).await?;
        }
        if parts < PARTS {
            std::future::pending::<()>().await;
        }
        sender.shutdown().await
    });
    Body::from_stream(ReaderStream::new(receiver))
}

struct TestHub {
    port: u16,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl TestHub {
    /// With port 0, the system chooses one.
    async fn start(identity: &LocalIdentity, port: u16, lifetime: Duration) -> Self {
        Self::with_limits(identity, port, lifetime, SenderLimits::default()).await
    }

    async fn with_limits(
        identity: &LocalIdentity,
        port: u16,
        lifetime: Duration,
        sender: SenderLimits,
    ) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let certificate = Certificate::generate().unwrap();
        let router = Router::new()
            .route("/crustline/v1/greeting", get(|| async { "hello" }))
            .route("/crustline/v1/echo", post(|body: String| async { body }))
            .route("/crustline/v1/slow", get(|| async { slow(PARTS) }))
            .route("/crustline/v1/stalled", get(|| async { slow(2) }))
            .merge(hello::router(identity, certificate.channel()));
        let limits = Limits {
            connections: 10,
            lifetime,
            sender,
            stall: Duration::from_millis(300),
        };
        let (stop, stopped) = oneshot::channel::<()>();
        let stopped = async { drop(stopped.await) };
        let task = tokio::spawn(serve(listener, certificate, router, limits, stopped));
        Self { port, stop, task }
    }

    async fn new(phrase: u8) -> Self {
        Self::start(&identity(phrase, NET), 0, Duration::from_secs(60)).await
    }

    fn connector(&self) -> HubConnector {
        connector(self.port)
    }

    async fn stop(self) {
        drop(self.stop);
        self.task.await.unwrap();
    }
}

fn address(port: u16) -> HubAddress {
    format!("https://127.0.0.1:{port}").parse().unwrap()
}

fn connector(port: u16) -> HubConnector {
    HubConnector::new(address(port), NET)
}

fn impostor(result: Result<Option<Vec<u8>>>) -> Impostor {
    *result.unwrap_err().downcast_ref().unwrap()
}

#[tokio::test]
async fn requests_reach_a_hub_that_proves_its_identity() {
    let hub = TestHub::new(1).await;
    let id = identity(1, NET).id();
    let connector = HubConnector::new(address(hub.port).with_id(id), NET);
    let answer = connector.get("greeting", &[]).await.unwrap();
    assert_eq!(answer.as_deref(), Some(&b"hello"[..]));
    let answer = connector.post("echo", b"text".to_vec()).await.unwrap();
    assert_eq!(answer.as_deref(), Some(&b"text"[..]));
    assert_eq!(connector.get("nothing", &[]).await.unwrap(), None);
}

#[tokio::test]
async fn another_hub_at_the_address_is_noticed() {
    let hub = TestHub::new(1).await;
    let (id, other) = (identity(1, NET).id(), identity(2, NET).id());
    let connector = HubConnector::new(address(hub.port).with_id(other), NET);
    let result = connector.get("greeting", &[]).await;
    assert_eq!(impostor(result), Impostor::Other(id));
}

#[tokio::test]
async fn a_hub_of_another_network_is_refused() {
    let foreign = identity(1, Network([9; 8]));
    let hub = TestHub::start(&foreign, 0, Duration::from_secs(60)).await;
    let result = hub.connector().get("greeting", &[]).await;
    assert_eq!(impostor(result), Impostor::Identity(Code::WrongNetwork));
}

/// An intermediary passes everything on, but has to use its own certificate.
#[tokio::test]
async fn an_intermediary_is_noticed() {
    let hub = TestHub::new(1).await;
    let certificate = Certificate::generate().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hub_port = hub.port;
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut victim = certificate.accept(stream).await.unwrap();
        let (mut server, _) = connect(("127.0.0.1", hub_port)).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut victim, &mut server).await;
    });
    let result = connector(port).get("greeting", &[]).await;
    assert_eq!(impostor(result), Impostor::Proof);
}

#[tokio::test]
async fn a_restarted_hub_has_to_be_the_same_one() {
    let hub = TestHub::new(1).await;
    let port = hub.port;
    let connector = hub.connector();
    assert!(connector.get("greeting", &[]).await.is_ok());
    assert_eq!(connector.id().await, Some(identity(1, NET).id()));
    hub.stop().await;
    assert!(connector.get("greeting", &[]).await.is_err());

    // The same Hub with a new certificate and even a new working key.
    let hub = TestHub::start(&identity(1, NET), port, Duration::from_secs(60)).await;
    assert!(connector.get("greeting", &[]).await.is_ok());
    hub.stop().await;

    let other = identity(2, NET);
    let _hub = TestHub::start(&other, port, Duration::from_secs(60)).await;
    let result = connector.get("greeting", &[]).await;
    assert_eq!(impostor(result), Impostor::Other(other.id()));
}

#[tokio::test]
async fn the_end_of_a_connection_does_not_disturb_requests() {
    let lifetime = Duration::from_millis(30);
    let hub = TestHub::start(&identity(1, NET), 0, lifetime).await;
    let connector = hub.connector();
    for _ in 0..40 {
        assert!(connector.get("greeting", &[]).await.unwrap().is_some());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Release files are large, and some connections are slow.
#[tokio::test]
async fn only_a_transfer_without_progress_is_cut_off() {
    let lifetime = Duration::from_millis(50);
    let hub = TestHub::start(&identity(1, NET), 0, lifetime).await;
    let connector = hub.connector();
    let client = connector.connect().await.unwrap();
    let get = async |path| {
        let url = connector.url(path).unwrap();
        client.get(url).send().await.unwrap().bytes().await
    };
    assert_eq!(get("slow").await.unwrap().len(), PARTS * 4096);
    let limit = Duration::from_secs(5);
    let stalled = tokio::time::timeout(limit, get("stalled")).await;
    assert!(stalled.expect("the Hub ends the connection").is_err());
}

/// The client waits instead of giving up in the middle of a long catalog.
#[tokio::test]
async fn a_hub_with_little_time_is_not_overrun() {
    let limits = SenderLimits {
        connections: 2,
        burst: 10,
        rate: 10,
    };
    let lifetime = Duration::from_secs(60);
    let hub = TestHub::with_limits(&identity(1, NET), 0, lifetime, limits).await;
    let connector = hub.connector();
    let start = std::time::Instant::now();
    for _ in 0..25 {
        assert!(connector.get("greeting", &[]).await.unwrap().is_some());
    }
    assert!(start.elapsed() > Duration::from_secs(1));

    // One place is taken by the connector, so one of these gets no answer.
    let _first = connect(("127.0.0.1", hub.port)).await.unwrap();
    assert!(connect(("127.0.0.1", hub.port)).await.is_err());
}

/// Ten connections are all that this Hub has.
#[tokio::test]
async fn idle_connections_do_not_keep_others_out() {
    let hub = TestHub::new(1).await;
    let mut idle = Vec::new();
    for _ in 0..10 {
        let socket = TcpSocket::new_v4().unwrap();
        // Another network than that of the connector.
        socket.bind(([127, 0, 1, 1], 0).into()).unwrap();
        let address = ([127, 0, 0, 1], hub.port).into();
        idle.push(socket.connect(address).await.unwrap());
    }
    // Shorter than the time after which such connections end by themselves.
    let limit = Duration::from_secs(3);
    let connector = hub.connector();
    let answer = tokio::time::timeout(limit, connector.get("greeting", &[]));
    assert!(answer.await.expect("the Hub has room").unwrap().is_some());
}

#[test]
fn addresses_are_checked() {
    let id = "ab".repeat(32);
    for text in [
        format!("https://hub.example:8443#{id}"),
        "https://192.0.2.1".into(),
        "https://[2001:db8::1]:8443/".into(),
        "http://127.0.0.1:8080".into(),
        "http://[::1]:8080".into(),
        "http://localhost:8080".into(),
    ] {
        assert!(text.parse::<HubAddress>().is_ok(), "{text}");
    }
    for text in [
        "https://hub.example#ab".into(),
        "https://hub.example/path".into(),
        "https://user@hub.example".into(),
        "http://192.0.2.1:8080".into(),
        "http://localhost.example:8080".into(),
        format!("http://127.0.0.1:8080#{id}"),
        "ftp://127.0.0.1".into(),
        "127.0.0.1:8080".into(),
    ] {
        assert!(text.parse::<HubAddress>().is_err(), "{text}");
    }
    let address: HubAddress = format!("https://hub.example:8443#{id}").parse().unwrap();
    assert_eq!(address.to_string(), "https://hub.example:8443");
}
