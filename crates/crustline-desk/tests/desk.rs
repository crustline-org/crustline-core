//! The desk with a real Hub, a storage that is like that of Bunny, and a signer whose
//! key everybody knows.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Uri};
use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use crustline_client::hub::HubClient;
use crustline_core::announcement::{About, Announcement, KIND, LIFETIME_MS};
use crustline_core::identity::{NewDelegation, RootKeys};
use crustline_core::phrase::Entropy;
use crustline_core::picture::{Picture, Size};
use crustline_core::record::{Draft, Network, Signer, SubjectId};
use crustline_core::signature::PublicKey;
use crustline_desk::book::Book;
use crustline_desk::look::Look;
use crustline_desk::page::Desk;
use crustline_desk::publish::{self, Place, Publisher};
use crustline_desk::storage::Storage;
use crustline_hub::http::Hub;
use crustline_hub::outside::Outside;
use crustline_hub::store::Store;
use crustline_net::hub::HubAddress;
use crustline_net::system_clock;
use ed25519_dalek::SigningKey;
use reqwest::{Client, StatusCode, header};
use serde_json::{Value, json};
use tokio::net::TcpListener;

const NET: Network = Network(*b"desktest");
const GAME: &str = "org.example.game";

fn picture(seed: u8) -> Picture {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x02\0\0\0\x01\0".to_vec();
    bytes.resize(100, seed);
    Picture::new(bytes, Size::List).unwrap()
}

/// Says something to the Hub in the name of a server.
async fn announce(hub: &HubClient, seed: u8, name: &str, picture: &Picture) -> SubjectId {
    let root = RootKeys::derive(&Entropy::new([seed; 32]), 0);
    let key = SigningKey::from_bytes(&[seed; 32]);
    let now = system_clock();
    let generation = now / 1000 - 3600;
    let inception = root.inception(NET);
    let delegation = NewDelegation {
        slot: "node".into(),
        generation,
        key: Some(PublicKey::ed25519(&key.verifying_key())),
        caps: vec!["announce".into()],
        not_before: generation,
        not_after: generation + 90 * 86_400,
    };
    let delegation = root.delegate(NET, generation * 1000, &delegation).unwrap();
    let announcement = Announcement {
        name: name.into(),
        game: GAME.into(),
        endpoints: Vec::new(),
        players: 1,
        max_players: 8,
        queue: 0,
        compat: None,
        about: About {
            picture: Some(picture.hash()),
            ..About::default()
        },
        project: None,
        has_join_screen: false,
    };
    let id = inception.subject_id();
    let draft = Draft {
        network: NET,
        kind: KIND.into(),
        subject: id,
        tag: GAME.into(),
        ts: now,
        expires: now + LIFETIME_MS,
        deleted: false,
        signer: Signer::Slot {
            slot: "node".into(),
            generation,
        },
        must: Vec::new(),
        body: announcement.to_body(),
    };
    let record = draft.sign(&key).unwrap();
    hub.publish(&[&inception, &delegation, &record])
        .await
        .unwrap();
    hub.give_pictures(std::slice::from_ref(picture))
        .await
        .unwrap();
    id
}

struct Page {
    client: Client,
    address: String,
    session: String,
}

impl Page {
    async fn get(&self) -> Value {
        self.post("refresh", json!({})).await.unwrap()
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value, String> {
        let request = self.client.post(format!("{}/api/{path}", self.address));
        let answer = request
            .bearer_auth(&self.session)
            .json(&body)
            .send()
            .await
            .unwrap();
        let is_fine = answer.status().is_success();
        let body: Value = answer.json().await.unwrap();
        if is_fine {
            Ok(body)
        } else {
            Err(body["code"].as_str().unwrap().into())
        }
    }

    async fn decide(&self, row: &Value, action: &str) -> Result<Value, String> {
        let body =
            json!({ "key": row["key"], "action": action, "fingerprint": row["fingerprint"] });
        self.post("decisions", body).await
    }
}

/// A Hub that carries the list of the owner.
async fn start_hub() -> HubAddress {
    start_hub_with(Router::new()).await
}

async fn start_hub_with(more: Router) -> HubAddress {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let mut store = Store::in_memory(NET).unwrap();
    store
        .set_approved_keys(vec![OWNER.parse().unwrap()])
        .unwrap();
    let router = crustline_hub::http::router(Arc::new(Hub::new(store, system_clock)));
    let router = router.merge(more);
    tokio::spawn(async move { axum::serve(listener, router).await });
    address.parse().unwrap()
}

async fn start(directory: &Path, publisher: Option<Publisher>) -> (HubClient, Page) {
    let hub = start_hub().await;
    start_with(directory, publisher, hub).await
}

async fn start_with(
    directory: &Path,
    publisher: Option<Publisher>,
    hub: HubAddress,
) -> (HubClient, Page) {
    let look = Look::new(NET, vec![hub.clone()], vec!["127.0.0.0/8".parse().unwrap()]);
    let book = Book::open(&directory.join("desk")).unwrap();
    let desk = Arc::new(Desk::new(look, book, publisher, None).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let code = desk.new_code().unwrap();
    tokio::spawn(async move { axum::serve(listener, desk.router()).await });
    let client = Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap();
    let signed_in = client
        .post(format!("{address}/api/session"))
        .json(&json!({ "code": code }));
    let session: Value = signed_in.send().await.unwrap().json().await.unwrap();
    let session = session["session"].as_str().unwrap().to_owned();
    (
        HubClient::new(hub, NET),
        Page {
            client,
            address,
            session,
        },
    )
}

#[tokio::test]
async fn only_what_was_looked_at_is_approved() {
    let directory = tempfile::tempdir().unwrap();
    let (hub, page) = start(directory.path(), None).await;
    let id = announce(&hub, 1, "Quiet Shore", &picture(1)).await;
    let view = page.get().await;
    let old = view["rows"][0].clone();
    assert_eq!(old["status"], "new");
    assert_eq!(old["key"]["id"], hex::encode(id.0));
    // Players see it already, but not its picture.
    assert_eq!(old["shown"]["name"], "Quiet Shore");
    assert_eq!(old["shown"]["picture"], Value::Null);
    assert_eq!(view["list"]["open"], true);

    // It changes while the owner still looks at the old page.
    announce(&hub, 1, "Rude Name", &picture(2)).await;
    page.get().await;
    assert_eq!(page.decide(&old, "approve").await.unwrap_err(), "outdated");

    let row = page.get().await["rows"][0].clone();
    let view = page.decide(&row, "approve").await.unwrap();
    assert_eq!(view["rows"][0]["status"], "approved");
    assert_eq!(view["list"]["servers"][0]["name"], "Rude Name");

    announce(&hub, 1, "Rude Name", &picture(3)).await;
    let view = page.get().await;
    assert_eq!(view["rows"][0]["status"], "changed");
    // The Hub forgot the approved picture, but the desk can still show it.
    let approved = &view["rows"][0]["approved"]["picture"];
    let path = format!(
        "{}/api/pictures/{}",
        page.address,
        approved.as_str().unwrap()
    );
    let kept = page
        .client
        .get(path)
        .bearer_auth(&page.session)
        .send()
        .await
        .unwrap();
    assert_eq!(kept.bytes().await.unwrap(), picture(2).bytes());

    let view = page.decide(&view["rows"][0], "reject").await.unwrap();
    assert_eq!(view["list"]["servers"], json!([]));
    assert_eq!(view["rows"][0]["shown"]["picture"], Value::Null);

    // Another server cannot take the name of one in the list.
    page.decide(&view["rows"][0], "approve").await.unwrap();
    let twin = announce(&hub, 2, "rude NAME", &picture(4)).await;
    let view = page.get().await;
    let twin = hex::encode(twin.0);
    let rows = view["rows"].as_array().unwrap();
    let row = rows.iter().find(|row| row["key"]["id"] == twin.as_str());
    let row = row.unwrap();
    assert_eq!(
        (&row["is_held"], &row["shown"]),
        (&json!(true), &Value::Null)
    );
    let view = page.decide(row, "block").await.unwrap();
    assert_eq!(view["list"]["refused"], json!([twin]));
}

#[tokio::test]
async fn a_server_without_a_node_can_only_be_hidden() {
    let site = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source = format!("app.vimp=http://{}/", site.local_addr().unwrap());
    let list = json!({ "servers": [{
        "name": "Harbor", "ip": "8.8.8.8", "port": 1, "players": 3, "max_players": 9,
    }]});
    let answer = move || async move { list.to_string() };
    let router = Router::new().route("/", axum::routing::get(answer));
    tokio::spawn(async move { axum::serve(site, router).await });
    let outside = Arc::new(Outside::new(vec![source.parse().unwrap()]).unwrap());
    outside.ask().await;

    let directory = tempfile::tempdir().unwrap();
    let hub = start_hub_with(crustline_hub::outside::router(outside)).await;
    let (_, page) = start_with(directory.path(), None, hub).await;
    let row = page.get().await["rows"][0].clone();
    assert_eq!(
        (&row["is_outside"], &row["now"]["name"], &row["players"]),
        (&json!(true), &json!("Harbor"), &json!(3))
    );
    assert!(page.decide(&row, "approve").await.is_err());
    let view = page.decide(&row, "block").await.unwrap();
    assert_eq!(view["list"]["refused"], json!([row["key"]["id"]]));
    assert_eq!(view["rows"][0]["status"], "blocked");
    let view = page.decide(&row, "unblock").await.unwrap();
    assert_eq!(view["list"]["refused"], json!([]));
    assert_eq!(view["list"]["servers"], json!([]));
}

#[tokio::test]
async fn strangers_do_not_get_in() {
    let directory = tempfile::tempdir().unwrap();
    let (_, page) = start(directory.path(), None).await;
    let get = |path: &str| page.client.get(format!("{}{path}", page.address));
    let status = async |request: reqwest::RequestBuilder| request.send().await.unwrap().status();
    let forbidden = StatusCode::FORBIDDEN;
    assert_eq!(status(get("/api/overview")).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        status(get("/").header(header::HOST, "evil.example")).await,
        forbidden
    );
    let foreign = get("/").header(header::ORIGIN, "https://evil.example");
    assert_eq!(status(foreign).await, forbidden);
    let picture = get("/api/pictures/..%2f..%2fdecisions.json").bearer_auth(&page.session);
    assert_eq!(status(picture).await, StatusCode::CONFLICT);
}

/// The public key of the private key 1.
const OWNER: &str = "036b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296";

/// Pretends to be `crust-release approve`.
fn signer(directory: &Path) -> PathBuf {
    let script = r#"
import hashlib, json, pathlib, sys
if pathlib.Path(__file__).with_name("refuse").exists():
    sys.exit("error: the PIN is wrong")
content = json.loads(pathlib.Path(sys.argv[2]).read_text(encoding="utf-8"))
option = lambda name: sys.argv[sys.argv.index(name) + 1]
out = pathlib.Path(option("--out"))
version = json.loads(json.loads(out.read_text())["signed"])["version"] + 1 if out.exists() else 1
text = json.dumps({"network": option("--network"), "version": version, "pictures": [option("--pictures")], **content})
# ECDSA on P-256 with 1 as the private key and as the random number.
r = 0x6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296
n = 0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551
digest = hashlib.sha256(b"opentrack approved servers v1\n" + text.encode()).digest()
number = lambda value: (lambda raw: bytes([2, len(raw)]) + raw)(value.to_bytes(value.bit_length() // 8 + 1, "big"))
body = number(r) + number((int.from_bytes(digest, "big") + r) % n)
out.write_text(json.dumps({"signed": text, "signature": (bytes([48, len(body)]) + body).hex()}))
"#;
    std::fs::write(directory.join("signer.py"), script).unwrap();
    if cfg!(windows) {
        let start = "@python \"%~dp0signer.py\" %*\r\n";
        program(&directory.join("signer.cmd"), start)
    } else {
        let start = "#!/bin/sh\nexec python3 \"$(dirname \"$0\")/signer.py\" \"$@\"\n";
        program(&directory.join("signer"), start)
    }
}

fn program(path: &Path, text: &str) -> PathBuf {
    std::fs::write(path, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, PermissionsExt::from_mode(0o755)).unwrap();
    }
    path.into()
}

type Files = Arc<Mutex<BTreeMap<String, Bytes>>>;

/// Answers like the storage of Bunny.
async fn start_storage() -> (String, Files) {
    async fn answer(
        State(files): State<Files>,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> (StatusCode, Bytes) {
        if headers.get("AccessKey").is_none_or(|key| key != "secret") {
            return (StatusCode::UNAUTHORIZED, Bytes::new());
        }
        let mut files = files.lock().unwrap();
        let path = uri.path().strip_prefix("/zone/").unwrap().to_owned();
        let found = match method {
            Method::PUT => {
                files.insert(path, body);
                return (StatusCode::CREATED, Bytes::new());
            }
            Method::DELETE => files.remove(&path),
            _ if path.ends_with('/') => {
                let names = files.keys().filter_map(|name| name.strip_prefix(&path));
                let names = names.map(|name| json!({ "ObjectName": name, "IsDirectory": false }));
                let names = Value::Array(names.collect());
                Some(names.to_string().into())
            }
            _ => files.get(&path).cloned(),
        };
        found.map_or((StatusCode::NOT_FOUND, Bytes::new()), |file| {
            (StatusCode::OK, file)
        })
    }
    let files = Files::default();
    let router = Router::new().fallback(answer).with_state(files.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/zone/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await });
    (address, files)
}

/// `first` is a list that somebody signed before.
fn publisher(
    path: &Path,
    storage: (&str, &str),
    hubs: &[HubAddress],
    first: Option<Vec<u8>>,
) -> Publisher {
    let (folder, password) = storage;
    let storage = Storage::new(folder.parse().unwrap(), password).unwrap();
    let hubs = hubs.iter().map(|hub| HubClient::new(hub.clone(), NET));
    let hubs = hubs.map(|hub| ("Hub".to_owned(), Place::Hub(hub)));
    let storage = ("Bunny".to_owned(), Place::Storage(Ok(storage)));
    std::fs::create_dir_all(path.join("desk")).unwrap();
    Publisher::new(publish::Options {
        signer: signer(path),
        key: "test".into(),
        owners: vec![OWNER.parse().unwrap()],
        network: NET,
        pictures: vec!["https://cdn.example.org/pictures/".into()],
        directory: path.join("desk"),
        places: [storage].into_iter().chain(hubs).collect(),
        first,
    })
    .unwrap()
}

/// Has the signer sign these servers.
fn sign_by_hand(path: &Path, ids: &[&str]) -> Vec<u8> {
    let servers = ids.iter().map(|id| json!({ "id": id, "name": "Old" }));
    let list = json!({ "servers": servers.collect::<Vec<_>>() });
    std::fs::write(path.join("hand.json"), list.to_string()).unwrap();
    let mut command = std::process::Command::new(signer(path));
    command.arg("approve").arg(path.join("hand.json"));
    command.args(["--network", &hex::encode(NET.0), "--pictures", "none"]);
    let out = path.join("hand-signed.json");
    assert!(command.arg("--out").arg(&out).status().unwrap().success());
    std::fs::read(out).unwrap()
}

fn problems(view: &Value) -> Vec<bool> {
    let places = view["places"].as_array().unwrap().iter();
    places.map(|place| !place["problem"].is_null()).collect()
}

#[tokio::test]
async fn a_list_goes_to_all_places_once_it_is_signed() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (folder, files) = start_storage().await;
    let stored = || files.lock().unwrap().clone();
    let (one, other) = (start_hub().await, start_hub().await);
    let hub = HubClient::new(one.clone(), NET);
    announce(&hub, 1, "One", &picture(1)).await;
    let two = announce(&hub, 2, "Two", &picture(2)).await;

    // Players have a server that no Hub lists now. It must not get lost.
    let away = "ab".repeat(32);
    let first = sign_by_hand(path, &[&away, &hex::encode(two.0)]);
    let hubs = [one.clone(), other.clone()];
    let publisher = publisher(path, (&folder, "secret"), &hubs, Some(first.clone()));
    let (hub, page) = start_with(path, Some(publisher), one).await;
    let view = page.get().await;
    assert_eq!(view["list"]["servers"][0]["name"], "Old");
    assert_eq!(view["list"]["servers"].as_array().unwrap().len(), 2);
    // The places had no list yet.
    assert_eq!(problems(&view), [false; 3]);
    let other = HubClient::new(other, NET);
    assert_eq!(stored()["approved.json"], first);
    assert_eq!(other.approved().await.unwrap(), Some(first.clone()));

    for row in view["rows"].as_array().unwrap() {
        page.decide(row, "approve").await.unwrap();
    }
    // The owner puts a picture of their own in place of that of the first server.
    let row = page.get().await["rows"][0].clone();
    let edit = |summary: &str, file: &[u8]| {
        json!({
            "key": row["key"], "edit": { "summary": summary, "picture": null },
            "file": BASE64_STANDARD.encode(file),
        })
    };
    let own = picture(9);
    let refusal = page.post("edits", edit("Two\nlines", own.bytes())).await;
    assert_eq!(refusal.unwrap_err(), "bad-text");
    let refusal = page.post("edits", edit("Ours", b"<svg>")).await;
    assert_eq!(refusal.unwrap_err(), "bad-picture");
    let view = page.post("edits", edit("Ours", own.bytes())).await.unwrap();
    assert_eq!(view["rows"][0]["status"], "approved");
    let view = page.get().await;
    let publication = json!({ "list": view["list"], "published": view["published"] });

    // Without a signature, nothing changes anywhere.
    std::fs::write(path.join("refuse"), "").unwrap();
    assert_eq!(
        page.post("publish", publication.clone()).await.unwrap_err(),
        "failed"
    );
    std::fs::remove_file(path.join("refuse")).unwrap();
    assert_eq!(page.get().await["published"], view["published"]);
    assert_eq!(stored()["approved.json"], first);

    let view = page.post("publish", publication.clone()).await.unwrap();
    for part in ["open", "refused", "rejected", "servers"] {
        assert_eq!(view["published"][part], view["list"][part]);
    }
    assert_eq!(problems(&view), [false; 3]);
    let servers = view["list"]["servers"].as_array().unwrap();
    assert_eq!((servers.len(), &servers[2]["name"]), (3, &json!("Old")));
    let edited = view["rows"][0]["shown"]["picture"].as_str().unwrap();
    assert_eq!(edited, hex::encode(own.hash().0));
    let shown = view["rows"][1]["shown"]["picture"].as_str().unwrap();
    let names = |hashes: &[&str]| {
        let pictures = hashes.iter().map(|hash| format!("pictures/{hash}"));
        let mut names: Vec<_> = pictures.chain(["approved.json".to_owned()]).collect();
        names.sort();
        names
    };
    let stored_names = || stored().into_keys().collect::<Vec<_>>();
    assert_eq!(stored_names(), names(&[edited, shown]));
    assert_eq!(stored()[&format!("pictures/{edited}")], own.bytes());
    let list = stored()["approved.json"].to_vec();
    for hub in [&hub, &other] {
        assert_eq!(hub.approved().await.unwrap().as_ref(), Some(&list));
        // No server names it.
        let found = hub.picture(own.hash(), Size::Screen).await.unwrap();
        assert_eq!(found.as_ref(), Some(&own));
    }
    let card = &view["published"]["servers"][0]["cards"][0];
    assert_eq!(
        (&card["summary"], &card["game"]),
        (&json!("Ours"), &json!(GAME))
    );
    // The owner compared the list with one that is no longer the last.
    assert_eq!(
        page.post("publish", publication).await.unwrap_err(),
        "failed"
    );

    // A picture that is no longer shown leaves the storage. What gets lost there comes
    // back.
    let back = json!({ "key": row["key"], "edit": {}, "file": null });
    let view = page.post("edits", back).await.unwrap();
    let publication = json!({ "list": view["list"], "published": view["published"] });
    let view = page.post("publish", publication).await.unwrap();
    let first = view["rows"][0]["shown"]["picture"].as_str().unwrap();
    assert_eq!(stored_names(), names(&[first, shown]));
    files.lock().unwrap().clear();
    page.get().await;
    assert_eq!(stored_names(), names(&[first, shown]));
}

#[tokio::test]
async fn one_place_is_enough_to_publish_and_the_others_are_named() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (folder, files) = start_storage().await;
    // Nobody listens there.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let away = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let away: HubAddress = away.parse().unwrap();
    let hub = start_hub().await;
    let hubs = [away.clone(), hub.clone()];
    let publisher = publisher(path, (&folder, "wrong"), &hubs, None);
    let (hub, page) = start_with(path, Some(publisher), hub).await;
    announce(&hub, 1, "One", &picture(1)).await;
    let view = page.get().await;
    let view = page.decide(&view["rows"][0], "approve").await.unwrap();
    let publication = json!({ "list": view["list"], "published": view["published"] });
    let view = page.post("publish", publication).await.unwrap();
    assert_eq!(problems(&view), [true, true, false]);
    assert!(hub.approved().await.unwrap().is_some());
    assert!(files.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_any_place_nothing_is_signed() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (folder, _) = start_storage().await;
    let publisher = publisher(path, (&folder, "wrong"), &[], None);
    let (_, page) = start(path, Some(publisher)).await;
    let view = page.get().await;
    let publication = json!({ "list": view["list"], "published": view["published"] });
    let refusal = page.post("publish", publication).await;
    assert_eq!(refusal.unwrap_err(), "failed");
    assert!(!path.join("desk/approved.json").exists());
}
