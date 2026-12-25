//! What a mirror accepts from strangers, and what an updater gets from it.
//!
//! The repositories are the ones that the updater is tested with.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crust_mirror::{Mirror, Offered, offer, router};
use crust_updater::{Address, Error, Installed, RepoId, SourceStatus, Updater};
use crustline_core::cbor::{self, Value};
use crustline_core::record::Network;
use crustline_net::hub::{HubAddress, HubConnector};
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::server::{Limits, serve};
use crustline_net::tls::Certificate;
use crustline_net::{hello, system_clock};
use jiff::Timestamp;
use reqwest::{Client, StatusCode};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use url::Url;

fn now() -> Timestamp {
    "2026-12-25T13:00:00Z".parse().unwrap()
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../crust-updater/tests/fixtures")
        .join(name)
}

fn first_root() -> Vec<u8> {
    std::fs::read(fixture("older/metadata/1.root.json")).unwrap()
}

/// All files of a fixture's metadata, whether current or not.
fn metadata(name: &str) -> Vec<(String, Vec<u8>)> {
    let files = std::fs::read_dir(fixture(name).join("metadata")).unwrap();
    let files = files.map(|file| file.unwrap());
    files
        .map(|file| {
            let name = file.file_name().into_string().unwrap();
            (name, std::fs::read(file.path()).unwrap())
        })
        .collect()
}

struct Hub {
    mirror: Arc<Mirror>,
    url: Url,
    task: tokio::task::JoinHandle<()>,
}

impl Hub {
    async fn start(data: &Path) -> Self {
        Self::start_mirror(Mirror::new(data).clock(now)).await
    }

    /// For tests in which a sender stalls on purpose.
    async fn impatient(data: &Path) -> Self {
        let mirror = Mirror::new(data).clock(now);
        Self::start_mirror(mirror.stall_timeout(Duration::from_secs(3))).await
    }

    async fn start_mirror(mut mirror: Mirror) -> Self {
        let root = first_root();
        mirror.declare(&root, &RepoId::of(&root)).await.unwrap();
        Self::start_with(Arc::new(mirror)).await
    }

    async fn start_with(mirror: Arc<Mirror>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let app = router(mirror.clone());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            mirror,
            url: url.parse().unwrap(),
            task,
        }
    }

    fn connector(&self) -> HubConnector {
        HubConnector::new(self.url.as_str().parse().unwrap(), Network([0; 8]))
    }

    fn address(&self, path: &str) -> Url {
        let id = RepoId::of(&first_root());
        let path = format!("crustline/v1/mirror/{id}/{path}");
        self.url.join(&path).unwrap()
    }

    async fn post(&self, files: Vec<(String, Vec<u8>)>) -> (StatusCode, String) {
        let files = files
            .into_iter()
            .map(|(name, content)| Value::Array(vec![Value::text(name), Value::Bytes(content)]));
        let body = cbor::encode(&Value::Array(files.collect()));
        answer(Client::new().post(self.address("offer")).body(body)).await
    }

    async fn put(&self, path: &str, content: Vec<u8>) -> (StatusCode, String) {
        let url = self.address(&format!("targets/{path}"));
        answer(Client::new().put(url).body(content)).await
    }

    async fn get(&self, path: &str) -> (StatusCode, Vec<u8>) {
        let response = Client::new().get(self.address(path)).send().await.unwrap();
        (response.status(), response.bytes().await.unwrap().into())
    }

    /// Installs the newest release on a new node that knows only this Hub.
    async fn install(&self) -> Result<Installed, crust_updater::Error> {
        install_from(vec![self.address("").into()]).await
    }
}

/// Installs the newest release on a new node.
async fn install_from(sources: Vec<Address>) -> Result<Installed, Error> {
    let node = tempfile::tempdir().unwrap();
    let root = first_root();
    Updater::init(node.path(), &root, &RepoId::of(&root)).unwrap();
    let updater = Updater::open(node.path(), sources)
        .unwrap()
        .platform("linux-x86_64");
    let report = updater.check(now()).await?;
    updater.install(&report, None).await
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn answer(request: reqwest::RequestBuilder) -> (StatusCode, String) {
    let response = request.send().await.unwrap();
    let status = response.status();
    let text = String::from_utf8_lossy(&response.bytes().await.unwrap()).into_owned();
    (status, text)
}

fn data() -> TempDir {
    tempfile::tempdir().unwrap()
}

fn installed(version: &str) -> Installed {
    Installed::New(version.parse().unwrap())
}

const FILE: &str = "stable/e1ca8cc7be61dd31ab79364814989f11e1f4c9d21d08e7fdf998e34db9692db2.crustd-1.0.0-linux-x86_64";

#[tokio::test]
async fn a_node_installs_a_release_that_a_stranger_offered() {
    let data = data();
    let hub = Hub::start(data.path()).await;
    let offered = offer(&fixture("older"), &hub.connector()).await.unwrap();
    assert_eq!(offered, Offered { files_sent: 2 });
    assert_eq!(hub.install().await.unwrap(), installed("1.0.0"));
}

#[tokio::test]
async fn a_newer_offer_replaces_an_older_one() {
    let data = data();
    let hub = Hub::start(data.path()).await;
    offer(&fixture("older"), &hub.connector()).await.unwrap();
    let offered = offer(&fixture("newer"), &hub.connector()).await.unwrap();
    assert_eq!(offered, Offered { files_sent: 2 });
    assert_eq!(hub.install().await.unwrap(), installed("1.0.1"));

    let repeated = offer(&fixture("newer"), &hub.connector()).await.unwrap();
    assert_eq!(repeated, Offered { files_sent: 0 });
}

#[tokio::test]
async fn an_older_offer_is_refused() {
    let data = data();
    let hub = Hub::start(data.path()).await;
    offer(&fixture("newer"), &hub.connector()).await.unwrap();
    let (status, _) = hub.post(metadata("older")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(hub.install().await.unwrap(), installed("1.0.1"));
}

#[tokio::test]
async fn an_offer_with_a_missing_signature_changes_nothing() {
    for name in [
        "stable-one-signature",
        "stable-repeated-signature",
        "priority-two-signatures",
        "key-under-two-identifiers",
    ] {
        let data = data();
        let hub = Hub::start(data.path()).await;
        offer(&fixture("older"), &hub.connector()).await.unwrap();
        let before = hub.get("metadata/timestamp.json").await;
        let (status, reason) = hub.post(metadata(name)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}: {reason}");
        assert_eq!(hub.get("metadata/timestamp.json").await, before, "{name}");
        assert_eq!(hub.install().await.unwrap(), installed("1.0.0"));
    }
}

#[tokio::test]
async fn nobody_can_extend_the_expiry() {
    let data = data();
    let hub = Hub::start(data.path()).await;
    let mut files = metadata("older");
    let timestamp = files.iter_mut().find(|(name, _)| name == "timestamp.json");
    let (_, content) = timestamp.unwrap();
    let text = String::from_utf8(content.clone()).unwrap();
    let longer = text.replace("\"expires\":\"202", "\"expires\":\"203");
    let longer = longer.replace("\"expires\": \"202", "\"expires\": \"203");
    assert_ne!(longer, text);
    *content = longer.into_bytes();
    let (status, _) = hub.post(files).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(hub.get("metadata/timestamp.json").await.0, 404);
}

#[tokio::test]
async fn an_incomplete_offer_is_refused() {
    let data = data();
    let hub = Hub::start(data.path()).await;
    let mut files = metadata("newer");
    files.retain(|(name, _)| name != "2.stable.json");
    let (status, reason) = hub.post(files).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reason.contains("2.stable.json"), "{reason}");
}

#[tokio::test]
async fn an_undeclared_repository_is_unknown() {
    let data = data();
    let hub = Hub::start(data.path()).await;
    let other = RepoId::of(b"another root");
    let url = hub.url.join(&format!("crustline/v1/mirror/{other}/offer"));
    let (status, _) = answer(Client::new().post(url.unwrap())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn malformed_and_oversized_offers_are_refused() {
    let data = data();
    let hub = Hub::start(data.path()).await;
    let post = |body: Vec<u8>| answer(Client::new().post(hub.address("offer")).body(body));
    assert_eq!(post(b"{}".to_vec()).await.0, StatusCode::BAD_REQUEST);
    let array = cbor::encode(&Value::Array(vec![Value::Null]));
    assert_eq!(post(array).await.0, StatusCode::BAD_REQUEST);
    let large = vec![0; 2 << 20];
    assert_eq!(post(large).await.0, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn a_file_must_match_the_signed_metadata() {
    let data = data();
    let hub = Hub::start(data.path()).await;
    let content = std::fs::read(fixture("older/targets").join(FILE)).unwrap();

    // Not listed yet.
    let (status, _) = hub.put(FILE, content.clone()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = hub.post(metadata("older")).await;
    assert_eq!(status, StatusCode::OK);
    let mut changed = content.clone();
    changed[0] ^= 1;
    let longer = [&content[..], b"x"].concat();
    let shorter = content[1..].to_vec();
    for wrong in [changed, longer, shorter] {
        let (status, _) = hub.put(FILE, wrong).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let (status, _) = hub.get(&format!("targets/{FILE}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    assert!(hub.install().await.is_err());

    assert_eq!(hub.put(FILE, content.clone()).await.0, StatusCode::OK);
    let served = hub.get(&format!("targets/{FILE}")).await;
    assert_eq!(served, (StatusCode::OK, content));
    let incoming = data.path().join(RepoId::of(&first_root()).to_string());
    let left = std::fs::read_dir(incoming.join("incoming")).unwrap();
    assert_eq!(left.count(), 0, "rejected files are deleted");
}

#[tokio::test]
async fn only_published_files_are_served() {
    let data = data();
    std::fs::write(data.path().join("secret"), b"secret").unwrap();
    let hub = Hub::start(data.path()).await;
    for path in [
        "metadata/%2e%2e%2f%2e%2e%2f%2e%2e%2fsecret",
        "targets/..%2f..%2f..%2f/secret",
        "incoming/",
    ] {
        assert_eq!(hub.get(path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn an_interrupted_offer_is_completed_after_a_restart() {
    let data = data();
    let hub = Hub::start(data.path()).await;
    hub.post(metadata("newer")).await;
    drop(hub);

    let hub = Hub::start(data.path()).await;
    let (status, _) = hub.post(metadata("older")).await;
    assert_eq!(status, StatusCode::CONFLICT, "the version is remembered");
    let content = std::fs::read(fixture("newer/targets").join(FILE)).unwrap();
    assert_eq!(hub.put(FILE, content).await.0, StatusCode::OK);
    let offered = offer(&fixture("newer"), &hub.connector()).await.unwrap();
    assert_eq!(offered, Offered { files_sent: 3 });
}

#[tokio::test]
async fn expired_metadata_is_replaced_by_a_fresh_offer() {
    let data = data();
    let hub = Hub::start(data.path()).await;
    offer(&fixture("older"), &hub.connector()).await.unwrap();
    drop(hub);

    // The mirror still starts, and keeps serving the file.
    let later = now() + jiff::SignedDuration::from_hours(24 * 30);
    let hub = Hub::start_mirror(Mirror::new(data.path()).clock(move || later)).await;
    let served = hub.get(&format!("targets/{FILE}")).await;
    assert_eq!(served.0, StatusCode::OK);
    let (status, reason) = hub.post(metadata("newer")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reason.contains("expired"), "{reason}");
    drop(hub);

    let hub = Hub::start(data.path()).await;
    offer(&fixture("newer"), &hub.connector()).await.unwrap();
    assert_eq!(hub.install().await.unwrap(), installed("1.0.1"));
}

/// Starts to send a file and stops halfway.
async fn stalled_upload(hub: &Hub) -> TcpStream {
    let address = hub.url.socket_addrs(|| None).unwrap()[0];
    let mut stream = TcpStream::connect(address).await.unwrap();
    let path = hub.address(&format!("targets/{FILE}")).path().to_owned();
    let request = format!("PUT {path} HTTP/1.1\r\nhost: hub\r\ncontent-length: 14\r\n\r\nrel");
    stream.write_all(request.as_bytes()).await.unwrap();
    stream
}

#[tokio::test]
async fn stalled_uploads_cannot_block_others_for_long() {
    let data = data();
    let hub = Hub::impatient(data.path()).await;
    hub.post(metadata("older")).await;
    let mut stalled = Vec::new();
    for _ in 0..8 {
        stalled.push(stalled_upload(&hub).await);
    }
    // The first answer comes when the first upload is given up on.
    let mut answer = [0; 12];
    stalled[0].read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"HTTP/1.1 408");
    for mut stream in stalled.drain(1..) {
        stream.read_exact(&mut answer).await.unwrap();
    }
    let content = std::fs::read(fixture("older/targets").join(FILE)).unwrap();
    assert_eq!(hub.put(FILE, content).await.0, StatusCode::OK);
}

#[tokio::test]
async fn only_a_few_uploads_run_at_once() {
    let data = data();
    let hub = Hub::impatient(data.path()).await;
    hub.post(metadata("older")).await;
    let mut streams = Vec::new();
    for _ in 0..9 {
        streams.push(stalled_upload(&hub).await);
    }
    let mut statuses = Vec::new();
    for mut stream in streams {
        let mut answer = [0; 12];
        stream.read_exact(&mut answer).await.unwrap();
        statuses.push(String::from_utf8(answer[9..].to_vec()).unwrap());
    }
    statuses.sort();
    assert_eq!(statuses[7..], ["408", "503"]);
}

#[tokio::test]
async fn a_mirror_that_is_behind_is_no_problem() {
    let (first, second) = (data(), data());
    let old = Hub::start(first.path()).await;
    offer(&fixture("older"), &old.connector()).await.unwrap();
    let new = Hub::start(second.path()).await;
    offer(&fixture("newer"), &new.connector()).await.unwrap();
    let id = RepoId::of(&first_root());
    new.mirror.pull(&id, &old.address("")).await.unwrap();
    assert_eq!(new.install().await.unwrap(), installed("1.0.1"));
}

#[tokio::test]
async fn a_mirror_reads_another_mirror() {
    let (first, second) = (data(), data());
    let first = Hub::start(first.path()).await;
    let second = Hub::start(second.path()).await;
    let id = RepoId::of(&first_root());
    second
        .mirror
        .pull(&id, &first.address(""))
        .await
        .unwrap_err();

    offer(&fixture("newer"), &first.connector()).await.unwrap();
    second.mirror.pull(&id, &first.address("")).await.unwrap();
    drop(first);
    assert_eq!(second.install().await.unwrap(), installed("1.0.1"));
}

#[tokio::test]
async fn files_missing_at_one_source_come_from_the_next() {
    let (first, second, third) = (data(), data(), data());
    let without_files = Hub::start(first.path()).await;
    without_files.post(metadata("newer")).await;
    let complete = Hub::start(second.path()).await;
    offer(&fixture("newer"), &complete.connector())
        .await
        .unwrap();

    let hub = Hub::start(third.path()).await;
    let id = RepoId::of(&first_root());
    let source = without_files.address("");
    let error = hub.mirror.pull(&id, &source).await.unwrap_err();
    assert!(error.to_string().contains("missing"), "{error}");
    hub.mirror.pull(&id, &complete.address("")).await.unwrap();
    assert_eq!(hub.install().await.unwrap(), installed("1.0.1"));
}

#[tokio::test]
async fn the_operator_must_name_the_right_root() {
    let data = data();
    let mut mirror = Mirror::new(data.path());
    let error = mirror.declare(&first_root(), &RepoId::of(b"x")).await;
    assert!(error.unwrap_err().to_string().contains("RepoID"));
}

/// Serves a mirror as a Hub does: with TLS and a proof of its identity.
async fn serve_encrypted(
    mirror: Arc<Mirror>,
    identity: &LocalIdentity,
    port: u16,
) -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let certificate = Certificate::generate().unwrap();
    let app = router(mirror).merge(hello::router(identity, certificate.channel()));
    let limits = Limits {
        connections: 10,
        lifetime: Duration::from_secs(60),
    };
    let stop = std::future::pending();
    let task = tokio::spawn(serve(listener, certificate, app, limits, stop));
    (port, task)
}

async fn declared(data: &Path) -> Arc<Mirror> {
    let mut mirror = Mirror::new(data).clock(now);
    let root = first_root();
    mirror.declare(&root, &RepoId::of(&root)).await.unwrap();
    Arc::new(mirror)
}

#[tokio::test]
async fn updates_travel_over_encrypted_connections() {
    let (first, second) = (data(), data());
    let entropy = new_entropy().unwrap();
    let path = first.path().join("hub.identity");
    let network = Network([0; 8]);
    let identity = LocalIdentity::create(&path, network, &entropy, system_clock()).unwrap();
    let source = declared(first.path()).await;
    let (port, task) = serve_encrypted(source.clone(), &identity, 0).await;
    let address: HubAddress = format!("https://127.0.0.1:{port}").parse().unwrap();
    let connector = || HubConnector::new(address.clone().with_id(identity.id()), network);
    offer(&fixture("older"), &connector()).await.unwrap();

    let follower = declared(second.path()).await;
    let reader = follower.clone();
    let hub = connector();
    tokio::spawn(async move { reader.follow(&hub, Duration::from_millis(50)).await });
    let follower = Hub::start_with(follower).await;
    let wait_for = async |version| {
        let wait = async {
            while follower.install().await.ok() != Some(installed(version)) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), wait)
            .await
            .unwrap();
    };
    wait_for("1.0.0").await;

    // The source restarts, which gives it a new certificate.
    task.abort();
    assert!(task.await.is_err());
    let _restarted = serve_encrypted(source, &identity, port).await;
    offer(&fixture("newer"), &connector()).await.unwrap();
    wait_for("1.0.1").await;
}

fn new_identity(directory: &Path, network: Network) -> LocalIdentity {
    let entropy = new_entropy().unwrap();
    let path = directory.join("hub.identity");
    LocalIdentity::create(&path, network, &entropy, system_clock()).unwrap()
}

#[tokio::test]
async fn a_node_updates_from_a_hub_with_a_self_signed_certificate() {
    let data = data();
    let network = Network([0; 8]);
    let identity = new_identity(data.path(), network);
    let mirror = declared(data.path()).await;
    let (port, _task) = serve_encrypted(mirror, &identity, 0).await;
    let anyone: HubAddress = format!("https://127.0.0.1:{port}").parse().unwrap();
    let address = anyone.clone().with_id(identity.id());
    let connector = HubConnector::new(address.clone(), network);
    offer(&fixture("newer"), &connector).await.unwrap();

    for address in [address, anyone] {
        let source = Address::Hub(address, network);
        let result = install_from(vec![source]).await;
        assert_eq!(result.unwrap(), installed("1.0.1"));
    }
}

#[tokio::test]
async fn a_node_does_not_talk_to_another_hub_than_the_named_one() {
    let (data, other) = (data(), data());
    let network = Network([0; 8]);
    let identity = new_identity(data.path(), network);
    let expected = new_identity(other.path(), network).id();
    let mirror = declared(data.path()).await;
    let (port, _task) = serve_encrypted(mirror, &identity, 0).await;
    let address: HubAddress = format!("https://127.0.0.1:{port}").parse().unwrap();
    offer(
        &fixture("newer"),
        &HubConnector::new(address.clone(), network),
    )
    .await
    .unwrap();

    let wrong_id = Address::Hub(address.clone().with_id(expected), network);
    let wrong_network = Address::Hub(address, Network([1; 8]));
    for source in [wrong_id, wrong_network] {
        let error = install_from(vec![source]).await.unwrap_err();
        let Error::NoCurrentSource(sources) = error else {
            panic!("{error}");
        };
        assert!(
            matches!(&sources[0].1, SourceStatus::Rejected(reason) if reason.contains("identity")),
            "{sources:?}"
        );
    }
}
