//! The owner panel, over HTTP as a browser would use it.

use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crustline_client::join::{Refusal, Target, join};
use crustline_core::announcement::{Announcement, Endpoint as Address, Kind, Purpose, Transport};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_net::identity::LocalIdentity;
use crustline_net::system_clock;
use crustline_node::accounts::Accounts;
use crustline_node::endpoint::Endpoint;
use crustline_node::home::Home;
use crustline_node::hub_state::HubBoard;
use crustline_node::panel::Panel;
use crustline_node::panel::access::{Access, file_beside, request_link};
use crustline_node::panel::config::Config;
use crustline_node::panel::report::Server;
use crustline_node::settings::{Settings, Visibility};
use crustline_node::status::Status;
use reqwest::{Client, Method, RequestBuilder, StatusCode, header};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::{Notify, oneshot, watch};
use tokio::task::JoinHandle;

const SETTINGS: &str = r#"
    name = "Test"
    game = "org.example.game"
    address = "192.0.2.7:27015"
    visibility = "private"
"#;

const NET: Network = Network(*b"nodetest");

struct Node {
    id: SubjectId,
    sign_in_port: u16,
    panel: SocketAddr,
    file: PathBuf,
    home: Home,
    game: watch::Sender<Option<Status>>,
    changed: Arc<Notify>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
    client: Client,
    _dir: TempDir,
}

impl Node {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.identity");
        let entropy = Entropy::new([1; 32]);
        let identity = LocalIdentity::create(&path, NET, &entropy, system_clock()).unwrap();
        let accounts = Accounts::in_memory().unwrap();
        let endpoint = Endpoint::new(&identity, accounts, system_clock).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sign_in_port = listener.local_addr().unwrap().port();
        tokio::spawn(endpoint.clone().serve(listener, std::future::pending()));

        let (game, reports) = watch::channel(None);
        let server = Server {
            id: identity.id(),
            announcement: Announcement {
                name: "<b>Test</b>".into(),
                game: "org.example.game".into(),
                endpoints: Vec::new(),
                players: 0,
                max_players: 50,
                queue: 0,
                compat: None,
                about: Default::default(),
                project: None,
                has_join_screen: false,
            },
            visibility: Visibility::Public,
            query: Some("127.0.0.1:7777".parse().unwrap()),
            reports,
            relays: None,
        };
        let hubs = Arc::new(HubBoard::default());
        hubs.add("https://hub.example".into(), false);
        let access = Arc::new(Access::new().unwrap());
        let home = Home::new(dir.path());
        fs::create_dir(dir.path().join("config")).unwrap();
        fs::write(home.settings(), SETTINGS).unwrap();
        let changed = Arc::new(Notify::new());
        let config = Config {
            home: home.clone(),
            changed: changed.clone(),
        };
        let panel = Panel::new(server, hubs, endpoint, access, system_clock).with_config(config);
        let (stop, stopped) = oneshot::channel::<()>();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let file = file_beside(&path);
        let access_file = file.clone();
        let task = tokio::spawn(async move {
            let stopped = async { drop(stopped.await) };
            let served = Arc::new(panel).serve(listener, &access_file, stopped);
            served.await.unwrap()
        });
        while !file.exists() {
            tokio::task::yield_now().await;
        }
        Self {
            id: identity.id(),
            sign_in_port,
            panel: address,
            file,
            home,
            game,
            changed,
            stop,
            task,
            client: Client::builder().no_proxy().build().unwrap(),
            _dir: dir,
        }
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("http://{}{path}", self.panel))
    }

    async fn code(&self) -> String {
        let link = request_link(&self.file).await.unwrap();
        let (address, code) = link.split_once("/#code=").unwrap();
        assert_eq!(address, format!("http://{}", self.panel));
        code.into()
    }

    async fn redeem(&self, code: &str) -> Option<String> {
        let request = self.post("/api/session", json!({ "code": code }));
        let answer = request.send().await.unwrap();
        if answer.status() == StatusCode::UNAUTHORIZED {
            return None;
        }
        let body: Value = serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap();
        Some(body["session"].as_str().unwrap().into())
    }

    fn post(&self, path: &str, body: Value) -> RequestBuilder {
        self.request(Method::POST, path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.to_string())
    }

    async fn session(&self) -> String {
        self.redeem(&self.code().await).await.unwrap()
    }

    async fn read(&self, session: &str, path: &str) -> Value {
        let answer = self.request(Method::GET, path).bearer_auth(session);
        let answer = answer.send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
        serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap()
    }

    /// Returns the key of the player.
    async fn join(&self, player: u8) -> anyhow::Result<String> {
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
            port: self.sign_in_port,
            priority: 0,
        };
        let this_machine = ["127.0.0.0/8".parse().unwrap()];
        let secret = Entropy::new([player; 32]);
        let joined = join(
            &target,
            &[address],
            &this_machine,
            &secret,
            system_clock(),
            Some("Alice"),
        )
        .await?;
        Ok(hex::encode(joined.player))
    }
}

async fn status(request: RequestBuilder) -> StatusCode {
    request.send().await.unwrap().status()
}

#[tokio::test]
async fn the_owner_opens_the_panel_with_a_link_that_works_once() {
    let node = Node::start().await;
    let code = node.code().await;
    let session = node.redeem(&code).await.unwrap();
    assert_eq!(node.redeem(&code).await, None);
    let overview = node.read(&session, "/api/overview").await;
    assert_eq!(overview["name"], "<b>Test</b>");
    assert_eq!(overview["server_id"], hex::encode(node.id.0));
    assert_eq!(overview["hubs"][0]["state"], "waiting");

    let leave = node.request(Method::DELETE, "/api/session");
    let left = status(leave.bearer_auth(&session)).await;
    assert_eq!(left, StatusCode::NO_CONTENT);
    let request = node.request(Method::GET, "/api/overview");
    let after = status(request.bearer_auth(&session)).await;
    assert_eq!(after, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn nothing_is_shown_or_changed_without_a_session() {
    let node = Node::start().await;
    let player = "00".repeat(32);
    let ban = format!("/api/bans/{player}");
    for (method, path) in [
        (Method::GET, "/api/overview"),
        (Method::GET, "/api/players"),
        (Method::GET, "/api/bans"),
        (Method::GET, "/api/settings"),
        (Method::PUT, "/api/settings"),
        (Method::GET, "/api/updates"),
        (Method::PUT, "/api/updates"),
        (Method::POST, "/api/bans"),
        (Method::DELETE, ban.as_str()),
        (Method::POST, "/api/code"),
    ] {
        let request = || node.request(method.clone(), path);
        assert_eq!(status(request()).await, StatusCode::UNAUTHORIZED, "{path}");
        let guess = request().bearer_auth("00".repeat(32));
        assert_eq!(status(guess).await, StatusCode::UNAUTHORIZED, "{path}");
    }
}

/// Check R7-2 of the plan: DNS rebinding and requests from other websites.
#[tokio::test]
async fn other_websites_cannot_use_the_panel() {
    let node = Node::start().await;
    let session = node.session().await;
    let port = node.panel.port();
    let request = |host: String, origin: Option<String>| {
        let mut request = node
            .request(Method::GET, "/api/overview")
            .bearer_auth(&session)
            .header(header::HOST, host);
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        status(request)
    };
    let local = format!("127.0.0.1:{port}");
    for host in [&local, "localhost:9000", "[::1]:9000"] {
        assert_eq!(request(host.into(), None).await, StatusCode::OK, "{host}");
    }
    let same = Some(format!("http://{local}"));
    assert_eq!(request(local.clone(), same).await, StatusCode::OK);

    for host in ["evil.example", "127.0.0.1.evil.example", "192.0.2.1"] {
        let host = format!("{host}:{port}");
        assert_eq!(request(host, None).await, StatusCode::FORBIDDEN);
    }
    for origin in ["http://evil.example", "null", "http://127.0.0.1:1"] {
        let result = request(local.clone(), Some(origin.into())).await;
        assert_eq!(result, StatusCode::FORBIDDEN, "{origin}");
    }
}

#[tokio::test]
async fn a_banned_player_cannot_sign_in_until_the_ban_is_lifted() {
    let node = Node::start().await;
    let session = node.session().await;
    let player = node.join(1).await.unwrap();
    node.join(2).await.unwrap();

    let ban = json!({ "player": player, "reason": "Cheating", "days": 7 });
    let result = status(node.post("/api/bans", ban).bearer_auth(&session)).await;
    assert_eq!(result, StatusCode::NO_CONTENT);
    let error = node.join(1).await.unwrap_err();
    assert!(error.is::<Refusal>(), "{error}");
    let error = error.to_string();
    assert!(
        error.contains("banned from this server for another 7 days: Cheating"),
        "{error}"
    );
    node.join(2).await.unwrap();
    let found = node
        .read(&session, &format!("/api/players?find={}", &player[..8]))
        .await;
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert_eq!(found["items"][0]["ban"]["reason"], "Cheating");
    assert_eq!(found["items"][0]["nickname"], "Alice");
    let named = node.read(&session, "/api/players?find=ALI").await;
    assert_eq!(named["items"].as_array().unwrap().len(), 2);
    let overview = node.read(&session, "/api/overview").await;
    assert_eq!(overview["active_bans"], 1);
    assert_eq!(overview["known_players"], 2);

    let lift = || {
        node.request(Method::DELETE, &format!("/api/bans/{player}"))
            .bearer_auth(&session)
    };
    assert_eq!(status(lift()).await, StatusCode::NO_CONTENT);
    assert_eq!(status(lift()).await, StatusCode::NOT_FOUND);
    node.join(1).await.unwrap();
    let history = node.read(&session, "/api/bans").await;
    assert_eq!(history["items"][0]["is_active"], false);
}

#[tokio::test]
async fn mistakes_in_a_ban_are_refused() {
    let node = Node::start().await;
    let session = node.session().await;
    let player = node.join(1).await.unwrap();
    let long = "x".repeat(201);
    for (body, expected) in [
        (json!({ "player": "xyz", "reason": "" }), 400),
        (json!({ "player": player }), 400),
        (json!({ "player": player, "reason": "", "days": 0 }), 400),
        (json!({ "player": player, "reason": "a\nb" }), 400),
        (json!({ "player": player, "reason": long }), 400),
        (json!({ "player": "00".repeat(32), "reason": "" }), 404),
    ] {
        let request = node.post("/api/bans", body.clone()).bearer_auth(&session);
        assert_eq!(status(request).await, expected, "{body}");
    }
    assert!(node.join(1).await.is_ok());
}

#[tokio::test]
async fn the_page_can_load_only_its_own_files() {
    let node = Node::start().await;
    for path in [
        "/",
        "/panel.js",
        "/panel.css",
        "/logo-light.png",
        "/logo-dark.png",
        "/fonts/figtree-latin.woff2",
        "/fonts/inter-cyrillic.woff2",
    ] {
        let answer = node.request(Method::GET, path).send().await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
        let policy = &answer.headers()[header::CONTENT_SECURITY_POLICY];
        assert!(policy.to_str().unwrap().starts_with("default-src 'none'"));
    }
}

#[tokio::test]
async fn the_access_file_is_private_and_disappears_with_the_panel() {
    let node = Node::start().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = node.file.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // The client keeps its connection open, as browsers do.
    node.session().await;
    drop(node.stop);
    tokio::time::timeout(Duration::from_secs(5), node.task)
        .await
        .expect("an idle connection does not keep the panel")
        .unwrap();
    assert!(!node.file.exists());
    assert!(request_link(&node.file).await.is_err());
}

#[tokio::test]
async fn the_panel_refuses_to_listen_for_other_machines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.identity");
    let identity =
        LocalIdentity::create(&path, NET, &Entropy::new([1; 32]), system_clock()).unwrap();
    let endpoint = Endpoint::new(&identity, Accounts::in_memory().unwrap(), system_clock).unwrap();
    let server = Server {
        id: identity.id(),
        announcement: Announcement {
            name: "Test".into(),
            game: "org.example.game".into(),
            endpoints: Vec::new(),
            players: 0,
            max_players: 0,
            queue: 0,
            compat: None,
            about: Default::default(),
            project: None,
            has_join_screen: false,
        },
        visibility: Visibility::Public,
        query: None,
        reports: watch::channel(None).1,
        relays: None,
    };
    let hubs = Arc::new(HubBoard::default());
    let access = Arc::new(Access::new().unwrap());
    let panel = Arc::new(Panel::new(server, hubs, endpoint, access, system_clock));
    let listener = TcpListener::bind("0.0.0.0:0").await.unwrap();
    let file = file_beside(&path);
    let result = panel.serve(listener, &file, std::future::pending()).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn new_settings_are_saved_and_restart_the_node() {
    let node = Node::start().await;
    let session = node.session().await;
    let old = node.read(&session, "/api/settings").await;
    let save = |settings: &Value| {
        let request = node.request(Method::PUT, "/api/settings");
        let request = request.header(header::CONTENT_TYPE, "application/json");
        status(request.bearer_auth(&session).body(settings.to_string()))
    };
    let mut wrong = old.clone();
    wrong["address"] = json!("nowhere");
    assert_eq!(save(&wrong).await, StatusCode::BAD_REQUEST);
    let early = tokio::time::timeout(Duration::from_millis(50), node.changed.notified());
    assert!(early.await.is_err(), "a mistake restarts the node");

    let mut new = old.clone();
    new["name"] = json!("New name");
    assert_eq!(save(&new).await, StatusCode::NO_CONTENT);
    node.changed.notified().await;
    let saved = Settings::load(&node.home.settings()).unwrap();
    assert_eq!(saved.name.as_deref(), Some("New name"));
    // Another tab still shows the old settings.
    assert_eq!(save(&old).await, StatusCode::CONFLICT);
}

#[tokio::test]
async fn the_name_and_the_players_come_from_the_game() {
    let node = Node::start().await;
    let session = node.session().await;
    let silent = node.read(&session, "/api/overview").await;
    assert_eq!(silent["game_state"], "silent");
    assert_eq!(silent["players"], Value::Null);
    node.game.send_replace(Some(Status {
        name: "From the game".into(),
        players: 7,
        max_players: 200,
        ..Status::default()
    }));
    let overview = node.read(&session, "/api/overview").await;
    assert_eq!(overview["game_state"], "answers");
    assert_eq!(overview["name"], "From the game");
    assert_eq!(overview["players"], 7);
    assert_eq!(overview["max_players"], 200);
}

/// Records an installed version as the updater does.
fn install(home: &Home, version: &str) {
    let checksum = hex::encode(Sha256::digest(format!("1 {version}")));
    let record = json!({ "number": 1, "version": version, "checksum": checksum });
    fs::create_dir(home.path().join("state")).unwrap();
    fs::write(home.path().join("state/active.0"), record.to_string()).unwrap();
}

#[tokio::test]
async fn the_owner_sees_new_versions_and_chooses_when_to_install_them() {
    let node = Node::start().await;
    let session = node.session().await;
    let read = || async { node.read(&session, "/api/overview").await };
    let titles = |overview: &Value| {
        let checks = overview["checks"].as_array().unwrap().clone();
        let titles = checks.iter().map(|check| check["title"].clone());
        titles.collect::<Vec<_>>()
    };
    // In a container, nothing is installed that could be updated.
    let request = node.request(Method::GET, "/api/updates");
    let missing = status(request.bearer_auth(&session)).await;
    assert_eq!(missing, StatusCode::NOT_FOUND);
    assert!(!titles(&read().await).contains(&json!("Updates")));

    install(&node.home, "1.2.3");
    let report = json!({
        "checked": "2027-01-01T12:00:00Z",
        "available": { "version": "1.3.0", "kind": "critical", "wait": { "for": "players" } },
    });
    fs::write(node.home.update_report(), report.to_string()).unwrap();
    assert!(titles(&read().await).contains(&json!("Updates")));
    let old = node.read(&session, "/api/updates").await;
    assert_eq!(old["installed"], "1.2.3");
    assert_eq!(old["available"]["version"], "1.3.0");
    assert_eq!(old["choice"], Value::Null);

    let choose = |choice: Value| {
        let body = json!({ "revision": old["revision"], "choice": choice });
        let request = node.request(Method::PUT, "/api/updates");
        let request = request.header(header::CONTENT_TYPE, "application/json");
        status(request.bearer_auth(&session).body(body.to_string()))
    };
    let choice = json!({
        "mode": "manual",
        "delay_days": 3,
        "window": "23:00-04:30",
        "with_players": "below:5",
    });
    for (name, value) in [
        ("mode", json!("never")),
        ("window", json!("at night")),
        ("with_players", json!("below:0")),
    ] {
        let mut wrong = choice.clone();
        wrong[name] = value;
        assert_eq!(choose(wrong).await, StatusCode::BAD_REQUEST, "{name}");
    }
    assert_eq!(choose(choice.clone()).await, StatusCode::NO_CONTENT);
    let new = node.read(&session, "/api/updates").await;
    assert_eq!(new["choice"], choice);
    // Another tab still shows the old settings.
    assert_eq!(choose(choice).await, StatusCode::CONFLICT);
    let restart = tokio::time::timeout(Duration::from_millis(50), node.changed.notified());
    assert!(restart.await.is_err(), "the updater reads the file itself");
}
