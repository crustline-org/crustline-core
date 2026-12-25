//! `crustd run --home` as an installed node runs it.

use std::fs;
use std::io::Read;
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use crustline_client::hub::HubClient;
use crustline_core::record::Network;
use crustline_net::identity::{LocalIdentity, new_entropy};
use crustline_net::system_clock;
use crustline_node::home::Home;
use crustline_node::panel::access;
use reqwest::Method;
use serde_json::{Value, json};
use tempfile::TempDir;

const NET: Network = Network(*b"nodetest");
const PATIENCE: Duration = Duration::from_secs(20);

struct Installation {
    _directory: TempDir,
    home: Home,
    server: LocalIdentity,
    hub: HubClient,
}

/// A port that stays free until the node starts. The system would choose one from
/// the range that it also uses for outgoing connections, and could take it back.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(21_000);
    loop {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return port;
        }
    }
}

fn create_identity(path: &Path) -> LocalIdentity {
    LocalIdentity::create(path, NET, &new_entropy().unwrap(), system_clock()).unwrap()
}

/// A node with a Hub of its own and no other Hubs.
fn install(visibility: &str) -> Installation {
    let directory = tempfile::tempdir().unwrap();
    let home = Home::new(directory.path());
    for directory in home.writable() {
        fs::create_dir(directory).unwrap();
    }
    let server = create_identity(&home.server_identity());
    let hub_id = create_identity(&home.hub_identity()).id();
    let (hub_port, sign_in_port) = (free_port(), free_port());
    let settings = format!(
        r#"
        name = "Test"
        game = "org.example.game"
        address = "192.0.2.7:27015"
        visibility = "{visibility}"
        listen = "127.0.0.1:{sign_in_port}"
        [hub]
        enabled = true
        listen = "127.0.0.1:{hub_port}"
        "#
    );
    fs::write(home.settings(), settings).unwrap();
    let address: crustline_net::hub::HubAddress =
        format!("https://127.0.0.1:{hub_port}").parse().unwrap();
    Installation {
        _directory: directory,
        home,
        server,
        hub: HubClient::new(address.with_id(hub_id), NET),
    }
}

fn start(home: &Home) -> Child {
    Command::new(env!("CARGO_BIN_EXE_crustd"))
        .args(["run", "--stop-with-input", "--home"])
        .arg(home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Closes the input of the node and returns what it has printed.
fn stop(mut node: Child) -> String {
    drop(node.stdin.take());
    let start = Instant::now();
    let status = loop {
        if let Some(status) = node.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > PATIENCE {
            node.kill().unwrap();
            panic!("the node does not stop when its input is closed");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success());
    let mut output = String::new();
    node.stdout.unwrap().read_to_string(&mut output).unwrap();
    output
}

/// How many announcements the Hub has, as soon as it answers.
async fn announcements(installation: &Installation) -> usize {
    let start = Instant::now();
    loop {
        match installation.hub.server(installation.server.id()).await {
            Ok(entry) => return entry.announcements.len(),
            Err(error) if start.elapsed() > PATIENCE => panic!("the Hub is silent: {error:#}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

#[tokio::test]
async fn a_public_server_is_listed_by_its_own_hub() {
    let installation = install("public");
    let node = start(&installation.home);
    let begin = Instant::now();
    while announcements(&installation).await == 0 {
        assert!(begin.elapsed() < PATIENCE, "the server is not listed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let output = stop(node);
    assert!(output.contains(&hex::encode(installation.server.id().0)));
}

#[tokio::test]
async fn a_private_server_tells_no_hub() {
    let installation = install("private");
    let node = start(&installation.home);
    assert_eq!(announcements(&installation).await, 0);
    let output = stop(node);
    assert!(output.contains("private: no Hub is told"), "{output}");
    let identity = LocalIdentity::open(&installation.home.server_identity()).unwrap();
    assert_eq!(identity.last_game(), None, "nothing was signed");
}

/// The owner stays signed in at the same address while the node starts again.
#[tokio::test]
async fn the_owner_changes_the_settings_in_the_panel() {
    let installation = install("private");
    let node = start(&installation.home);
    let file = access::file_beside(&installation.home.server_identity());
    let begin = Instant::now();
    let link = loop {
        match access::request_link(&file).await {
            Ok(link) => break link,
            Err(error) if begin.elapsed() > PATIENCE => panic!("no panel: {error:#}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    let (address, code) = link.split_once("/#code=").unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let send = |method: Method, path: &str, session: &str, body: Value| {
        let request = client.request(method, format!("{address}/api/{path}"));
        let request = request.header("content-type", "application/json");
        let request = request.bearer_auth(session).body(body.to_string());
        async move {
            let answer = request.send().await?.error_for_status()?.bytes().await?;
            anyhow::Ok(serde_json::from_slice::<Value>(&answer).unwrap_or(Value::Null))
        }
    };
    let answer = send(Method::POST, "session", "", json!({ "code": code })).await;
    let answer = answer.unwrap();
    let session = answer["session"].as_str().unwrap();
    let mut settings = send(Method::GET, "settings", session, Value::Null)
        .await
        .unwrap();
    settings["name"] = json!("New name");
    settings["visibility"] = json!("public");
    let saved = send(Method::PUT, "settings", session, settings).await;
    saved.unwrap();

    let begin = Instant::now();
    while announcements(&installation).await == 0 {
        assert!(begin.elapsed() < PATIENCE, "the server is not listed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let overview = send(Method::GET, "overview", session, Value::Null).await;
    assert_eq!(overview.unwrap()["name"], "New name");
    let output = stop(node);
    assert!(
        output.contains("starting again with new settings"),
        "{output}"
    );
    assert!(!file.exists());
}
