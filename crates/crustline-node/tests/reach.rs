//! A Hub that tells servers whether they can be reached.

use std::sync::Arc;
use std::time::Duration;

use crustline_client::hub::HubClient;
use crustline_core::announcement::{Announcement, Endpoint as Address, Kind, Purpose, Transport};
use crustline_core::record::Network;
use crustline_hub::http::{Hub, router};
use crustline_hub::reach::{self, Checker};
use crustline_hub::store::Store;
use crustline_net::hello;
use crustline_net::hub::HubAddress;
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::outgoing::AddressRange;
use crustline_net::reach::{Checked, Outcome, Report};
use crustline_net::server::{Limits, serve};
use crustline_net::system_clock;
use crustline_net::tls::Certificate;
use crustline_node::accounts::Accounts;
use crustline_node::endpoint::Endpoint;
use crustline_node::hub_state::HubBoard;
use crustline_node::publisher::{Destinations, Details, Schedule, run};
use crustline_node::status::{self, Status};
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

const NET: Network = Network(*b"reachtst");
const PATIENCE: Duration = Duration::from_secs(20);

/// The directory has to stay, because an identity remembers what it signed.
fn new_identity() -> (LocalIdentity, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identity");
    let identity = LocalIdentity::create(&path, NET, &new_entropy().unwrap(), system_clock());
    (identity.unwrap(), dir)
}

/// A Hub that may connect to addresses in the network `allowed`.
async fn start_hub(allowed: &[&str]) -> HubClient {
    let hub = Arc::new(Hub::new(Store::in_memory(NET).unwrap(), system_clock));
    let allowed: Vec<AddressRange> = allowed.iter().map(|text| text.parse().unwrap()).collect();
    let checker = Checker::new(hub.clone(), NET, allowed, None);
    let (identity, _dir) = new_identity();
    let certificate = Certificate::generate().unwrap();
    let router = router(hub)
        .merge(reach::router(checker))
        .merge(hello::router(&identity, certificate.channel()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("https://{}", listener.local_addr().unwrap());
    let stop = std::future::pending();
    tokio::spawn(serve(
        listener,
        certificate,
        router,
        Limits::default(),
        stop,
    ));
    let address: HubAddress = address.parse().unwrap();
    HubClient::new(address.with_id(identity.id()), NET)
}

/// Lets players sign in to the server, and returns the port.
async fn start_node(identity: &LocalIdentity, ip: &str) -> u16 {
    let listener = TcpListener::bind((ip, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accounts = Accounts::in_memory().unwrap();
    let endpoint = Endpoint::new(identity, accounts, system_clock).unwrap();
    tokio::spawn(endpoint.serve(listener, std::future::pending()));
    port
}

fn announcement(host: &str, port: u16) -> Announcement {
    let address = |purpose, transport, port| Address {
        kind: Kind::Direct,
        purpose,
        transport,
        host: host.into(),
        port,
        priority: 0,
    };
    Announcement {
        name: "A server".into(),
        game: "org.example.game".into(),
        endpoints: vec![
            address(Purpose::Node, Transport::Tcp, port),
            address(Purpose::Game, Transport::Udp, 7777),
        ],
        players: 0,
        max_players: 10,
        queue: 0,
        compat: None,
        about: Default::default(),
        project: None,
        has_join_screen: false,
    }
}

async fn publish(hub: &HubClient, identity: &mut LocalIdentity, host: &str, port: u16) {
    let record = identity
        .announce(&announcement(host, port), system_clock())
        .unwrap();
    let [inception, delegation] = identity.records();
    let results = hub.publish(&[inception, delegation, &record]).await;
    assert_eq!(results.unwrap().last().unwrap(), "accepted");
}

/// Asks until the Hub has finished.
async fn ask(hub: &HubClient, identity: &LocalIdentity) -> Report {
    let wait = async {
        loop {
            let report = hub.reach(identity.id()).await.unwrap().unwrap();
            if report.checked.is_some() {
                return report;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(PATIENCE, wait).await.unwrap()
}

async fn outcome(hub: &HubClient, host: &str, port: u16) -> Outcome {
    let (mut identity, _dir) = new_identity();
    publish(hub, &mut identity, host, port).await;
    let checked = ask(hub, &identity).await.checked.unwrap();
    assert_eq!(checked.len(), 1, "only the sign-in can be checked");
    checked[0].outcome
}

#[tokio::test]
async fn a_server_that_proves_its_key_is_reachable() {
    let hub = start_hub(&["127.0.0.0/8"]).await;
    let (mut identity, _dir) = new_identity();
    assert_eq!(hub.reach(identity.id()).await.unwrap(), None, "unknown");
    let port = start_node(&identity, "127.0.0.1").await;
    publish(&hub, &mut identity, "127.0.0.1", port).await;
    let expected = Report {
        observed: Some("127.0.0.1".parse().unwrap()),
        checked: Some(vec![Checked {
            host: "127.0.0.1".into(),
            port,
            outcome: Outcome::Reachable,
        }]),
    };
    assert_eq!(ask(&hub, &identity).await, expected);
}

#[tokio::test]
async fn the_hub_says_what_is_wrong() {
    let hub = start_hub(&["127.0.0.0/8"]).await;
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    assert_eq!(outcome(&hub, "127.0.0.1", port).await, Outcome::Refused);

    let port = start_node(&new_identity().0, "127.0.0.1").await;
    assert_eq!(outcome(&hub, "127.0.0.1", port).await, Outcome::OtherServer);

    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = other.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = other.accept().await {
            let _ = stream.write_all(b"220 mail.example ESMTP\r\n").await;
        }
    });
    let result = outcome(&hub, "127.0.0.1", port).await;
    assert_eq!(result, Outcome::OtherProgram);

    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    assert_eq!(outcome(&hub, "127.0.0.1", port).await, Outcome::Timeout);
}

#[tokio::test]
async fn local_addresses_are_never_contacted() {
    let hub = start_hub(&[]).await;
    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = target.local_addr().unwrap().port();
    for host in [
        "127.0.0.1",
        "::1",
        "::ffff:127.0.0.1",
        "localhost",
        "10.0.0.1",
        "169.254.169.254",
        "2130706433",
    ] {
        let result = outcome(&hub, host, port).await;
        assert_eq!(result, Outcome::NotChecked, "{host}");
    }
    let contact = tokio::time::timeout(Duration::from_millis(200), target.accept()).await;
    assert!(contact.is_err(), "the Hub has connected");
}

#[tokio::test]
async fn a_new_address_is_checked_at_once() {
    let hub = start_hub(&["127.0.0.0/8"]).await;
    let (mut identity, _dir) = new_identity();
    let port = start_node(&identity, "127.0.0.1").await;
    publish(&hub, &mut identity, "127.0.0.1", port).await;
    ask(&hub, &identity).await;
    let port = start_node(&identity, "127.0.0.1").await;
    publish(&hub, &mut identity, "127.0.0.1", port).await;
    let checked = ask(&hub, &identity).await.checked.unwrap();
    assert_eq!(
        (checked[0].port, checked[0].outcome),
        (port, Outcome::Reachable)
    );
}

#[tokio::test]
async fn strangers_learn_little_about_other_addresses() {
    let hub = start_hub(&["127.0.0.0/8"]).await;
    let closed = TcpListener::bind("127.0.0.2:0").await.unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let result = outcome(&hub, "127.0.0.2", port).await;
    assert_eq!(result, Outcome::Unreachable, "without details");
    let result = outcome(&hub, "127.0.0.2", port + 1).await;
    assert_eq!(result, Outcome::RateLimited, "one attempt per address");
}

#[tokio::test]
async fn a_node_learns_the_result_by_itself() {
    let hub = start_hub(&["127.0.0.0/8"]).await;
    let (mut identity, _dir) = new_identity();
    let port = start_node(&identity, "127.0.0.1").await;
    let board = Arc::new(HubBoard::default());
    let destinations = Destinations {
        pictures: Arc::default(),
        chosen: vec![hub],
        search: None,
        board: board.clone(),
    };
    let reports = status::fixed(Status::default());
    let schedule = Schedule {
        poll: Duration::from_millis(50),
        ..Schedule::default()
    };
    tokio::spawn(async move {
        let announcement = announcement("127.0.0.1", port);
        let stop = std::future::pending();
        run(
            &mut identity,
            &announcement,
            &Details::default(),
            reports,
            destinations,
            schedule,
            stop,
        )
        .await
    });
    let wait = async {
        loop {
            let hub = board.hubs().pop();
            if let Some(reach) = hub.and_then(|hub| hub.reach) {
                return reach;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let reach = tokio::time::timeout(PATIENCE, wait).await.unwrap();
    assert_eq!(reach.checked[0].outcome, Outcome::Reachable);
}
