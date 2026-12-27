//! The local API, over HTTP as a game server would use it.

use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crustline_client::join::{Joined, Target, join};
use crustline_core::announcement::{Endpoint as Address, Kind, Purpose, Transport};
use crustline_core::compat::Descriptor;
use crustline_core::join::{Attempt, Place, game_channel, player_key};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Network, SubjectId};
use crustline_net::identity::LocalIdentity;
use crustline_net::system_clock;
use crustline_node::accounts::Accounts;
use crustline_node::adapters::{Adapters, Right, follow};
use crustline_node::endpoint::Endpoint;
use crustline_node::local_api::LocalApi;
use crustline_node::status::Told;
use reqwest::{Client, RequestBuilder, StatusCode, header};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

const NET: Network = Network(*b"nodetest");
const ALL: [Right; 3] = [Right::Status, Right::Auth, Right::Events];

struct Node {
    id: SubjectId,
    endpoint: Arc<Endpoint>,
    sign_in_port: u16,
    api: SocketAddr,
    adapters: PathBuf,
    token: String,
    told: watch::Receiver<Option<Told>>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
    client: Client,
    _dir: TempDir,
}

impl Node {
    async fn start(rights: impl IntoIterator<Item = Right>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.identity");
        let entropy = Entropy::new([1; 32]);
        let identity = LocalIdentity::create(&path, NET, &entropy, system_clock()).unwrap();
        let accounts = Accounts::in_memory().unwrap();
        let endpoint = Endpoint::new(&identity, accounts, system_clock).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sign_in_port = listener.local_addr().unwrap().port();
        tokio::spawn(endpoint.clone().serve(listener, std::future::pending()));

        let file = dir.path().join("server.adapters");
        let mut adapters = Adapters::default();
        let token = adapters.add("game", rights).unwrap();
        adapters.save(&file).unwrap();
        let mut adapters = follow(file.clone());
        adapters.wait_for(|known| !known.is_empty()).await.unwrap();
        let (sender, told) = watch::channel(None);
        let local_api = LocalApi {
            endpoint: endpoint.clone(),
            game: "org.example.game".into(),
            adapters,
            told: sender,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = listener.local_addr().unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let stopped = async { drop(stopped.await) };
            local_api.serve(listener, stopped).await.unwrap();
        });
        Self {
            id: identity.id(),
            endpoint,
            sign_in_port,
            api,
            adapters: file,
            token,
            told,
            stop,
            task,
            client: Client::new(),
            _dir: dir,
        }
    }

    fn url(&self, method: &str) -> String {
        format!("http://{}/local/v1/{method}", self.api)
    }

    async fn send(&self, request: RequestBuilder) -> (StatusCode, Value) {
        let answer = request.bearer_auth(&self.token).send().await.unwrap();
        (answer.status(), answer.json().await.unwrap())
    }

    async fn get(&self, method: &str) -> (StatusCode, Value) {
        self.send(self.client.get(self.url(method))).await
    }

    async fn post(&self, method: &str, body: Value) -> (StatusCode, Value) {
        self.send(self.client.post(self.url(method)).json(&body))
            .await
    }

    async fn verify(&self, token: &str) -> (StatusCode, Value) {
        self.post("token/verify", json!({ "token": token })).await
    }

    async fn join(&self, player: u8, nickname: Option<&str>) -> anyhow::Result<Joined> {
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
        join(
            &target,
            &[address],
            &this_machine,
            &secret,
            system_clock(),
            nickname,
        )
        .await
    }

    async fn token(&self, player: u8) -> (String, [u8; 32]) {
        let joined = self.join(player, None).await.unwrap();
        (joined.token.unwrap().text, joined.player)
    }
}

#[tokio::test]
async fn a_player_enters_the_game_with_a_token() {
    let node = Node::start(ALL).await;
    let joined = node.join(1, Some("Alice")).await.unwrap();
    let token = joined.token.unwrap().text;
    let welcome = json!({
        "player": hex::encode(joined.player), "nickname": "Alice", "is_new": true
    });
    assert_eq!(node.verify(&token).await, (StatusCode::OK, welcome));
    let (status, answer) = node.verify(&token).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(answer["error"], "token_invalid");

    let player = json!({ "player": hex::encode(joined.player) });
    let left = node.post("session/end", player).await;
    assert_eq!(left, (StatusCode::OK, json!({})));
    assert_eq!(node.join(2, None).await.unwrap().present.len(), 1);
}

#[tokio::test]
async fn a_nickname_has_to_fit_every_game() {
    let node = Node::start(ALL).await;
    for nickname in ["", " a", "Имя", "a\nb", &"a".repeat(25)] {
        assert!(node.join(1, Some(nickname)).await.is_err(), "{nickname:?}");
    }
    node.join(1, Some(&"a".repeat(24))).await.unwrap();
}

#[tokio::test]
async fn the_game_hears_of_a_ban_at_once() {
    let node = Node::start(ALL).await;
    let (_, player) = node.token(1).await;
    let (open, _) = node.token(1).await;
    let (_, start) = node.get("events").await;
    assert_eq!(start["events"], json!([]));
    let query = format!("events?wait=20&after={}", start["cursor"].as_str().unwrap());
    let ban = async {
        // The question should be waiting already.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let now = system_clock();
        node.endpoint.ban(&player, "spam", None, now).unwrap();
    };
    let ((_, news), ()) = tokio::join!(node.get(&query), ban);
    let notice = json!({
        "player": hex::encode(player), "reason": "spam", "expires": null
    });
    let mut event = notice.clone();
    event["type"] = json!("ban");
    assert_eq!(news["events"], json!([event]));
    assert_eq!(news["reset"], false);

    let (status, answer) = node.verify(&open).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        (&answer["error"], &answer["reason"]),
        (&json!("banned"), &json!("spam"))
    );
    let players = json!({ "players": [hex::encode(player), "00".repeat(32)] });
    let (_, checked) = node.post("players/check", players).await;
    assert_eq!(checked, json!({ "banned": [notice] }));
}

#[tokio::test]
async fn a_cursor_of_an_earlier_run_is_reset() {
    let node = Node::start(ALL).await;
    let (_, news) = node.get("events?wait=20&after=0011223344556677-3").await;
    assert_eq!(news["reset"], true);
}

#[tokio::test]
async fn the_game_tells_its_status() {
    let node = Node::start(ALL).await;
    let put = |body: Value| node.client.put(node.url("status")).json(&body);
    let good = json!({ "name": " Город ", "players": 3, "max_players": 50 });
    assert_eq!(node.send(put(good)).await.0, StatusCode::OK);
    let told = node.told.borrow().clone().unwrap();
    assert_eq!(told.name.as_deref(), Some("Город"));
    assert_eq!((told.players, told.max_players, told.queue), (3, 50, 0));
    let full = json!({ "players": 50, "max_players": 50, "queue": 4 });
    assert_eq!(node.send(put(full)).await.0, StatusCode::OK);
    assert_eq!(node.told.borrow().as_ref().unwrap().queue, 4);
    for bad in [
        json!({ "players": 3 }),
        json!({ "players": -1, "max_players": 50 }),
        json!({ "name": "", "players": 3, "max_players": 50 }),
        json!({ "name": "a\u{1b}b", "players": 3, "max_players": 50 }),
        json!({ "players": 3, "max_players": 1_000_000 }),
        json!({ "players": 3, "max_players": 50, "queue": -1 }),
        json!({ "players": 3, "max_players": 50, "queue": 1_000_000 }),
    ] {
        let (status, answer) = node.send(put(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(answer["error"], "malformed");
    }
}

/// Signs in inside a connection of the game, as the player's program would.
async fn sign_in_game(node: &Node, own: &[u8], servers: &[u8]) -> (StatusCode, Value) {
    let client_nonce = [9; 32];
    let hello = json!({
        "client_nonce": hex::encode(client_nonce), "binding": hex::encode(servers)
    });
    let (status, challenge) = node.post("auth/begin", hello).await;
    assert_eq!(status, StatusCode::OK, "{challenge}");
    let bytes = |name: &str| hex::decode(challenge[name].as_str().unwrap()).unwrap();
    let attempt = Attempt {
        place: Place::Game,
        network: NET,
        server: node.id,
        client_nonce,
        server_nonce: bytes("server_nonce").try_into().unwrap(),
        channel: game_channel(own),
        expires: challenge["expires"].as_u64().unwrap(),
    };
    let key = player_key(&Entropy::new([1; 32]), node.id);
    let proof = json!({
        "server_nonce": challenge["server_nonce"],
        "player": hex::encode(key.verifying_key().to_bytes()),
        "signature": hex::encode(attempt.sign_as_player(&key)),
        "nickname": "Alice",
    });
    node.post("auth/finish", proof).await
}

/// Part of test R9-7 of the architecture plan.
#[tokio::test]
async fn a_player_signs_in_only_on_the_same_connection_of_the_game() {
    let node = Node::start(ALL).await;
    let (status, welcome) = sign_in_game(&node, &[1; 32], &[1; 32]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (&welcome["nickname"], &welcome["is_new"]),
        (&json!("Alice"), &json!(true))
    );
    let (status, answer) = sign_in_game(&node, &[1; 32], &[2; 32]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(answer["error"], "unproven");

    let player = hex::decode(welcome["player"].as_str().unwrap()).unwrap();
    let ban = |player: &[u8; 32]| node.endpoint.ban(player, "spam", None, system_clock());
    ban(&player.try_into().unwrap()).unwrap();
    let (status, answer) = sign_in_game(&node, &[1; 32], &[1; 32]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(answer["error"], "banned");
}

#[tokio::test]
async fn players_learn_what_the_server_needs() {
    let node = Node::start(ALL).await;
    let before = node.join(1, None).await.unwrap().compat;
    assert_eq!(before, Descriptor::default());
    let put = |compat: Value| {
        let status = json!({ "players": 0, "max_players": 5, "compat": compat });
        node.send(node.client.put(node.url("status")).json(&status))
    };
    let (status, answer) = put(json!({ "engine": "" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    let protocol = json!({ "name": "wire", "min": 1, "max": 2 });
    let (status, _) = put(json!({ "engine": "arena", "protocol": protocol })).await;
    assert_eq!(status, StatusCode::OK);
    let compat = node.join(1, None).await.unwrap().compat;
    assert_eq!(compat.engine.as_deref(), Some("arena"));
    assert_eq!(compat.protocol.unwrap().max, 2);
}

/// Test R7-8 of the architecture plan.
#[tokio::test]
async fn an_adapter_cannot_exceed_its_rights() {
    let node = Node::start([Right::Status]).await;
    let (token, _) = node.token(1).await;
    for (status, answer) in [
        node.verify(&token).await,
        node.post("players/check", json!({ "players": [] })).await,
        node.post("session/end", json!({ "player": "00" })).await,
        node.get("events").await,
    ] {
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(answer["error"], "missing_right");
    }
    let (status, info) = node.get("info").await;
    assert_eq!(status, StatusCode::OK);
    let mut fields: Vec<_> = info.as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(fields, ["api", "game", "network", "server_id"]);
    let (status, answer) = node.get("identity").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["error"], "unknown_method");
}

#[tokio::test]
async fn others_have_no_access() {
    let node = Node::start(ALL).await;
    let request = || node.client.get(node.url("info"));
    let refused = |request: RequestBuilder| async { request.send().await.unwrap().status() };
    assert_eq!(refused(request()).await, StatusCode::UNAUTHORIZED);
    let wrong = request().bearer_auth("00".repeat(32));
    assert_eq!(refused(wrong).await, StatusCode::UNAUTHORIZED);
    // A website in a browser on this machine, or one with a rebound name.
    let own_origin = format!("http://{}", node.api);
    for (name, value) in [
        (header::ORIGIN, own_origin.as_str()),
        (header::HOST, "evil.example"),
    ] {
        let website = request().bearer_auth(&node.token).header(name, value);
        assert_eq!(refused(website).await, StatusCode::FORBIDDEN);
    }

    Adapters::default().save(&node.adapters).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while node.get("info").await.0 != StatusCode::UNAUTHORIZED {
        assert!(tokio::time::Instant::now() < deadline, "still has access");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // A file that cannot be read gives nobody access.
    fs::write(&node.adapters, "nonsense").unwrap();
    assert!(Adapters::load(&node.adapters).is_err());
}

#[tokio::test]
async fn a_waiting_question_does_not_keep_the_node() {
    let node = Node::start(ALL).await;
    let (_, start) = node.get("events").await;
    let query = format!("events?wait=25&after={}", start["cursor"].as_str().unwrap());
    let request = node.client.get(node.url(&query)).bearer_auth(&node.token);
    let waiting = tokio::spawn(request.send());
    tokio::time::sleep(Duration::from_millis(100)).await;
    node.stop.send(()).unwrap();
    let stopped = tokio::time::timeout(Duration::from_secs(5), node.task);
    stopped.await.expect("the node stops").unwrap();
    assert!(waiting.await.unwrap().unwrap().status().is_success());
}

#[tokio::test]
async fn an_adapter_with_the_right_keeps_the_bans() {
    let node = Node::start([Right::Bans]).await;
    let (_, player) = node.token(1).await;
    let player = hex::encode(player);
    assert_eq!(node.get("bans").await.1, json!({ "bans": [] }));
    assert_eq!(node.get("door/players").await.1, json!({ "players": [] }));
    let end = system_clock() + 60_001;
    // The second one replaces the first one.
    for expires in [json!(null), json!(end)] {
        let ban = json!({ "player": player, "reason": "Читы", "expires": expires });
        let added = node.post("bans/add", ban.clone()).await;
        assert_eq!(added, (StatusCode::OK, json!({})));
        assert_eq!(node.get("bans").await.1, json!({ "bans": [ban] }));
    }
    assert!(node.join(1, None).await.is_err());
    let pardon = json!({ "player": player });
    for lifted in [true, false] {
        let answer = node.post("bans/lift", pardon.clone()).await;
        assert_eq!(answer, (StatusCode::OK, json!({ "lifted": lifted })));
    }
    assert_eq!(node.get("bans").await.1, json!({ "bans": [] }));
    node.join(1, None).await.unwrap();
}

#[tokio::test]
async fn a_mistake_in_a_ban_is_explained() {
    let node = Node::start([Right::Bans]).await;
    let (_, player) = node.token(1).await;
    let ban = |player: [u8; 32], reason: &str, expires: u64| json!({ "player": hex::encode(player), "reason": reason, "expires": expires });
    let far = system_clock() + 1000;
    for (ban, status, error) in [
        (
            ban([9; 32], "", far),
            StatusCode::NOT_FOUND,
            "unknown_player",
        ),
        (
            ban(player, "a\nb", far),
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            ban(player, &"a".repeat(201), far),
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            ban(player, "", u64::MAX),
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
        (
            json!({ "player": "ab" }),
            StatusCode::BAD_REQUEST,
            "malformed",
        ),
    ] {
        let answer = node.post("bans/add", ban).await;
        assert_eq!((answer.0, &answer.1["error"]), (status, &json!(error)));
    }
}

#[tokio::test]
async fn the_usual_rights_do_not_reach_the_bans() {
    let node = Node::start(ALL).await;
    let (_, player) = node.token(1).await;
    let player = json!({ "player": hex::encode(player) });
    for (status, answer) in [
        node.get("bans").await,
        node.get("door/players").await,
        node.post("bans/add", player.clone()).await,
        node.post("bans/lift", player).await,
    ] {
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(answer["error"], "missing_right");
    }
    assert_eq!(node.endpoint.all_active_bans().unwrap(), []);
}
