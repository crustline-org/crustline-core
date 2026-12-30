//! The desk with a real Hub, a real Git repository and a signer that only
//! pretends.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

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
use crustline_desk::publish::Publisher;
use crustline_hub::http::Hub;
use crustline_hub::store::Store;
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

fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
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

async fn start(directory: &Path, publisher: Option<Publisher>) -> (HubClient, Page) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let hub = Hub::new(Store::in_memory(NET).unwrap(), system_clock);
    let router = crustline_hub::http::router(Arc::new(hub));
    tokio::spawn(async move { axum::serve(listener, router).await });
    let hub = address.parse::<crustline_net::hub::HubAddress>().unwrap();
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

/// Pretends to be `crust-release approve`.
fn signer(directory: &Path) -> PathBuf {
    let script = r#"
import json, pathlib, sys
if pathlib.Path(__file__).with_name("refuse").exists():
    sys.exit("error: the PIN is wrong")
content = json.loads(pathlib.Path(sys.argv[2]).read_text(encoding="utf-8"))
out = pathlib.Path(sys.argv[sys.argv.index("--out") + 1])
version = json.loads(json.loads(out.read_text())["signed"])["version"] + 1 if out.exists() else 1
out.write_text(json.dumps({"signed": json.dumps({"network": "", "version": version, "pictures": [sys.argv[sys.argv.index("--pictures") + 1]], **content}), "signature": ""}))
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

#[tokio::test]
async fn a_list_is_published_completely_or_not_at_all() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (origin, clone) = (path.join("origin"), path.join("clone"));
    git(path, &["init", "-q", "--bare", "-b", "main", "origin"]);
    git(path, &["clone", "-q", "origin", "clone"]);
    git(&clone, &["config", "user.name", "Test"]);
    git(&clone, &["config", "user.email", "test@example.org"]);
    git(&clone, &["checkout", "-q", "-B", "main"]);
    std::fs::create_dir(clone.join("brand")).unwrap();
    std::fs::write(clone.join("brand/brand.json"), "{}").unwrap();
    git(&clone, &["add", "."]);
    git(&clone, &["commit", "-qm", "Begin"]);
    git(&clone, &["push", "-q", "origin", "main"]);
    std::fs::create_dir(path.join("desk")).unwrap();
    let publisher = Publisher {
        clone: clone.clone(),
        signer: signer(path),
        key: "test".into(),
        network: hex::encode(NET.0),
        pictures: vec!["https://cdn.example.org/pictures/".into()],
        directory: path.join("desk"),
    };
    let (hub, page) = start(path, Some(publisher)).await;
    announce(&hub, 1, "One", &picture(1)).await;
    let two = announce(&hub, 2, "Two", &picture(2)).await;

    // Players have a server that no Hub lists now. It must not get lost.
    let away = "ab".repeat(32);
    let hand_signed = |ids: &[&str]| {
        let servers: Vec<_> = ids
            .iter()
            .map(|id| json!({ "id": id, "name": "Old" }))
            .collect();
        let signed = json!({ "version": 1, "servers": servers }).to_string();
        let file = json!({ "signed": signed, "signature": "" }).to_string();
        std::fs::write(clone.join("brand/approved.json"), file).unwrap();
        git(&clone, &["add", "."]);
        git(&clone, &["commit", "-qm", "By hand"]);
        git(&clone, &["push", "-q", "origin", "main"]);
    };
    hand_signed(&[&away, &hex::encode(two.0)]);
    let view = page.get().await;
    assert_eq!(view["list"]["servers"][0]["name"], "Old");
    assert_eq!(view["list"]["servers"].as_array().unwrap().len(), 2);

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
    let begin = git(&origin, &["rev-parse", "main"]);
    std::fs::write(path.join("refuse"), "").unwrap();
    assert_eq!(
        page.post("publish", publication.clone()).await.unwrap_err(),
        "failed"
    );
    std::fs::remove_file(path.join("refuse")).unwrap();
    // Nor if GitHub refuses it.
    let hook = origin.join("hooks/pre-receive");
    program(&hook, "#!/bin/sh\nexit 1\n");
    assert_eq!(
        page.post("publish", publication.clone()).await.unwrap_err(),
        "failed"
    );
    std::fs::remove_file(&hook).unwrap();
    assert_eq!(git(&origin, &["rev-parse", "main"]), begin);
    assert_eq!(git(&clone, &["rev-parse", "HEAD"]), begin);
    assert_eq!(git(&clone, &["status", "--porcelain"]), "");

    let view = page.post("publish", publication.clone()).await.unwrap();
    for part in ["open", "refused", "rejected", "servers"] {
        assert_eq!(view["published"][part], view["list"][part]);
    }
    let servers = view["list"]["servers"].as_array().unwrap();
    assert_eq!((servers.len(), &servers[2]["name"]), (3, &json!("Old")));
    let shown = git(&origin, &["show", "--name-only", "--format=", "main"]);
    let edited = view["rows"][0]["shown"]["picture"].as_str().unwrap();
    assert_eq!(edited, hex::encode(own.hash().0));
    let other = view["rows"][1]["shown"]["picture"].as_str().unwrap();
    let files = |hashes: &[&str]| {
        let mut files: Vec<_> = hashes
            .iter()
            .map(|hash| format!("brand/pictures/{hash}"))
            .collect();
        files.push("brand/approved.json".into());
        files.sort();
        files.join("\n")
    };
    assert_eq!(shown.trim(), files(&[edited, other]));
    let kept = std::fs::read(clone.join("brand/pictures").join(edited)).unwrap();
    assert_eq!(kept, own.bytes());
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

    // A picture that is no longer shown leaves the repository.
    let back = json!({ "key": row["key"], "edit": {}, "file": null });
    let view = page.post("edits", back).await.unwrap();
    let publication = json!({ "list": view["list"], "published": view["published"] });
    let view = page.post("publish", publication).await.unwrap();
    let own = view["rows"][0]["shown"]["picture"].as_str().unwrap();
    let tracked = git(
        &origin,
        &["ls-tree", "-r", "--name-only", "main", "brand/pictures"],
    );
    let mut wanted = [own, other].map(|hash| format!("brand/pictures/{hash}"));
    wanted.sort();
    assert_eq!(tracked.trim(), wanted.join("\n"));
}
