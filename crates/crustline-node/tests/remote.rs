//! The link to a panel on another machine, with a stand-in for that panel.

use std::fs;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use crustline_core::announcement::Announcement;
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_core::remote_panel::Opening;
use crustline_net::hello::current_key;
use crustline_net::identity::LocalIdentity;
use crustline_net::system_clock;
use crustline_node::accounts::Accounts;
use crustline_node::endpoint::Endpoint;
use crustline_node::home::Home;
use crustline_node::panel::Panel;
use crustline_node::panel::access::{Access, file_beside, request_remote_link};
use crustline_node::panel::config::Config;
use crustline_node::panel::report::Server;
use crustline_node::remote::Remote;
use crustline_node::settings::{Settings, Visibility};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

const NET: Network = Network(*b"nodetest");
const NONCE: [u8; 32] = [7; 32];
const SESSION: &str = "the session";
const PLAYER: [u8; 32] = [9; 32];
const SETTINGS: &str = r#"
    name = "Test"
    game = "org.example.game"
    address = "192.0.2.7:27015"
    max_players = 20
    visibility = "private"
"#;

struct Stand {
    origin: String,
    /// What the node has to do next.
    requests: tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>,
    answers: mpsc::UnboundedSender<Value>,
    opened: Mutex<Vec<SubjectId>>,
}

type Shared = State<Arc<Stand>>;

async fn open(State(stand): Shared, Json(proof): Json<Value>) -> Result<Json<Value>, StatusCode> {
    let records: Vec<Vec<u8>> = proof["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| hex::decode(record.as_str().unwrap()).unwrap())
        .collect();
    assert_eq!(proof["network"], hex::encode(NET.0));
    assert_eq!(proof["nonce"], hex::encode(NONCE));
    let (server, key) = current_key(NET, &records, system_clock()).unwrap();
    let opening = Opening {
        network: NET,
        server,
        nonce: NONCE,
        panel: stand.origin.clone(),
    };
    let signature = hex::decode(proof["signature"].as_str().unwrap()).unwrap();
    if !opening.is_signed_by(&key, &signature.try_into().unwrap()) {
        return Err(StatusCode::FORBIDDEN);
    }
    stand.opened.lock().unwrap().push(server);
    Ok(Json(json!({ "session": SESSION })))
}

fn take(stand: &Stand, headers: &HeaderMap, body: &Value) {
    assert_eq!(headers[header::AUTHORIZATION], format!("Bearer {SESSION}"));
    for answer in body["answers"].as_array().unwrap() {
        stand.answers.send(answer.clone()).unwrap();
    }
}

async fn poll(State(stand): Shared, headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
    take(&stand, &headers, &body);
    let request = stand.requests.lock().await.recv().await;
    Json(json!({ "requests": request.into_iter().collect::<Vec<_>>() }))
}

async fn leave(State(stand): Shared, headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
    take(&stand, &headers, &body);
    Json(json!({}))
}

struct Linked {
    server: SubjectId,
    stand: Arc<Stand>,
    requests: mpsc::UnboundedSender<Value>,
    answers: mpsc::UnboundedReceiver<Value>,
    home: Home,
    changed: Arc<Notify>,
    file: std::path::PathBuf,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
    next: u64,
    _dir: TempDir,
}

impl Linked {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        let origin = format!("http://{address}");
        let (requests, waiting) = mpsc::unbounded_channel();
        let (answered, answers) = mpsc::unbounded_channel();
        let stand = Arc::new(Stand {
            origin: origin.clone(),
            requests: waiting.into(),
            answers: answered,
            opened: Mutex::default(),
        });
        let link = format!("{origin}/K7M4");
        let router = Router::new()
            .route(
                "/crustline/v1/panel/begin",
                post(|| async { Json(json!({ "nonce": hex::encode(NONCE) })) }),
            )
            .route("/crustline/v1/panel/open", post(open))
            .route("/crustline/v1/panel/poll", post(poll))
            .route("/crustline/v1/panel/leave", post(leave))
            .route(
                "/crustline/v1/panel/link",
                post(move || async move { Json(json!({ "link": link })) }),
            )
            .with_state(stand.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.identity");
        let entropy = Entropy::new([1; 32]);
        let identity = LocalIdentity::create(&path, NET, &entropy, system_clock()).unwrap();
        let mut accounts = Accounts::in_memory().unwrap();
        accounts
            .sign_in(&PLAYER, Some("Fox"), system_clock())
            .unwrap();
        let endpoint = Endpoint::new(&identity, accounts, system_clock).unwrap();
        let (_, reports) = watch::channel(None);
        let server = Server {
            id: identity.id(),
            announcement: Announcement {
                name: "Test".into(),
                game: "org.example.game".into(),
                endpoints: Vec::new(),
                players: 0,
                max_players: 20,
                queue: 0,
                compat: None,
                about: Default::default(),
                project: None,
                has_join_screen: false,
            },
            visibility: Visibility::Private,
            query: None,
            reports,
            relays: None,
        };
        let home = Home::new(dir.path());
        fs::create_dir(dir.path().join("config")).unwrap();
        fs::write(home.settings(), SETTINGS).unwrap();
        let changed = Arc::new(Notify::new());
        let config = Config {
            home: home.clone(),
            changed: changed.clone(),
        };
        let remote = Arc::new(Remote::new(&origin, &identity).unwrap());
        let access = Arc::new(Access::new().unwrap());
        let panel = Panel::new(server, Arc::default(), endpoint, access, system_clock)
            .with_config(config)
            .with_remote(remote.clone());
        let panel = Arc::new(panel);
        let file = file_beside(&path);
        let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (served, access_file) = (panel.clone(), file.clone());
        tokio::spawn(async move {
            served
                .serve(local, &access_file, std::future::pending())
                .await
        });
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            remote.run(panel, async { drop(stopped.await) }).await;
        });
        Self {
            server: identity.id(),
            stand,
            requests,
            answers,
            home,
            changed,
            file,
            stop,
            task,
            next: 0,
            _dir: dir,
        }
    }

    fn send(&mut self, method: &str, path: &str, body: Option<Value>) {
        self.next += 1;
        let request = json!({ "id": self.next, "method": method, "path": path, "body": body });
        self.requests.send(request).unwrap();
    }

    async fn answer(&mut self) -> (u64, Value) {
        let answer = tokio::time::timeout(Duration::from_secs(10), self.answers.recv());
        let answer = answer.await.expect("an answer in time").unwrap();
        assert_eq!(answer["id"], self.next);
        (answer["status"].as_u64().unwrap(), answer["body"].clone())
    }

    async fn ask(&mut self, method: &str, path: &str, body: Option<Value>) -> (u64, Value) {
        self.send(method, path, body);
        self.answer().await
    }
}

impl Linked {
    /// Changes the card and lets the node stop, as it does before it starts
    /// again with new settings.
    async fn change_card(mut self, change: impl FnOnce(&mut Value)) -> Settings {
        let (_, mut card) = self.ask("GET", "/api/card", None).await;
        change(&mut card);
        self.send("PUT", "/api/card", Some(card));
        self.changed.notified().await;
        self.stop.send(()).unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(10), self.answers.recv());
        assert_eq!(answer.await.unwrap().unwrap()["status"], 204);
        self.task.await.unwrap();
        Settings::load(&self.home.settings()).unwrap()
    }
}

/// The smallest picture that a list takes.
fn png() -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend([0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0, 0, 0, 0]);
    png
}

#[tokio::test]
async fn the_panel_sees_and_bans_players() {
    let mut linked = Linked::start().await;
    let (status, overview) = linked.ask("GET", "/api/overview", None).await;
    assert_eq!(status, 200);
    assert_eq!(overview["server_id"], hex::encode(linked.server.0));
    assert_eq!(*linked.stand.opened.lock().unwrap(), [linked.server]);

    let player = hex::encode(PLAYER);
    let ban = json!({ "player": player, "reason": "cheats", "days": 7 });
    assert_eq!(linked.ask("POST", "/api/bans", Some(ban)).await.0, 204);
    let (_, players) = linked.ask("GET", "/api/players?find=fox", None).await;
    assert_eq!(players["items"][0]["ban"]["reason"], "cheats");
    assert_eq!(players["items"][0]["is_inside"], false);
    let (_, bans) = linked.ask("GET", "/api/bans", None).await;
    assert_eq!(bans["items"][0]["nickname"], "Fox");
    let path = format!("/api/bans/{player}");
    assert_eq!(linked.ask("DELETE", &path, None).await.0, 204);
}

#[tokio::test]
async fn the_panel_cannot_do_everything() {
    let mut linked = Linked::start().await;
    for (method, path) in [
        ("GET", "/api/settings"),
        ("PUT", "/api/settings"),
        ("POST", "/api/code"),
        ("POST", "/api/remote-link"),
        ("GET", "/"),
    ] {
        assert_eq!(linked.ask(method, path, None).await.0, 404, "{path}");
    }
    assert_eq!(linked.ask("GET", "not a path", None).await.0, 400);
}

#[tokio::test]
async fn a_new_card_restarts_the_node_and_is_answered() {
    let mut linked = Linked::start().await;
    let (_, mut card) = linked.ask("GET", "/api/card", None).await;
    assert_eq!(card["is_public"], false);
    card["name"] = "Night city".into();
    card["mode"] = "Drift".into();
    card["summary"] = "A city that never sleeps".into();
    card["languages"] = json!(["ru", "en"]);
    card["picture"] = STANDARD.encode(png()).into();
    card["is_public"] = true.into();
    let before = card.clone();
    linked.send("PUT", "/api/card", Some(card));
    // As the node does when the settings have changed.
    linked.changed.notified().await;
    linked.stop.send(()).unwrap();
    let answer = tokio::time::timeout(Duration::from_secs(10), linked.answers.recv());
    assert_eq!(answer.await.unwrap().unwrap()["status"], 204);
    linked.task.await.unwrap();

    let settings = Settings::load(&linked.home.settings()).unwrap();
    assert_eq!(settings.name.as_deref(), Some("Night city"));
    assert_eq!(settings.visibility, Visibility::Public);
    assert_eq!(settings.about.mode.as_deref(), Some("Drift"));
    let picture = settings.about.picture.unwrap();
    let config = linked.home.settings().parent().unwrap().to_owned();
    assert_eq!(fs::read(config.join(picture)).unwrap(), png());
    assert_ne!(before["revision"], Value::Null);
}

#[tokio::test]
async fn a_card_can_belong_to_a_project() {
    let leader = Linked::start().await;
    let other = "ab".repeat(32);
    let settings = leader
        .change_card(|card| {
            assert_eq!(card["project"], Value::Null);
            card["project"] = json!({
                "name": "Night",
                "servers": [other],
                "languages": ["en"],
                "mode": "Drift",
                "summary": "Three cities",
                "picture": STANDARD.encode(png()),
            });
        })
        .await;
    let project = settings.project.unwrap();
    assert_eq!(project.name.as_deref(), Some("Night"));
    assert_eq!(project.servers, std::slice::from_ref(&other));
    assert!(project.about.picture.is_some());

    let member = Linked::start().await;
    let settings = member
        .change_card(|card| card["project"] = json!({ "id": other }))
        .await;
    assert_eq!(settings.project.unwrap().id, Some(other));
}

#[tokio::test]
async fn mistakes_in_a_card_change_nothing() {
    let mut linked = Linked::start().await;
    let (_, card) = linked.ask("GET", "/api/card", None).await;
    let mistakes = [
        ("name", json!("")),
        ("address", json!("192.0.2.7")),
        ("mode", json!("x".repeat(25))),
        ("summary", json!("two\nlines")),
        ("languages", json!(["Russian"])),
        ("picture", json!(STANDARD.encode("not a picture"))),
        ("picture", json!("?")),
        ("project", json!({ "id": "not a ServerID" })),
    ];
    for (field, value) in mistakes {
        let mut card = card.clone();
        card[field] = value;
        let (status, body) = linked.ask("PUT", "/api/card", Some(card)).await;
        assert_eq!(status, 400, "{field}");
        assert!(body["error"].is_string());
    }
    let mut outdated = card;
    outdated["revision"] = "00".into();
    assert_eq!(linked.ask("PUT", "/api/card", Some(outdated)).await.0, 409);
    assert_eq!(
        fs::read_to_string(linked.home.settings()).unwrap(),
        SETTINGS
    );
}

#[tokio::test]
async fn the_owner_gets_a_link() {
    let mut linked = Linked::start().await;
    linked.ask("GET", "/api/overview", None).await;
    let link = request_remote_link(&linked.file).await.unwrap();
    assert_eq!(link, format!("{}/K7M4", linked.stand.origin));
}
