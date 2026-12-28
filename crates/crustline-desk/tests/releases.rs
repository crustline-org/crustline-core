//! Releases with a GitHub and a signer that only pretend. The real
//! `crust-release` needs Python packages, and is tested on its own.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path as Part, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use crustline_core::record::Network;
use crustline_desk::github::GitHub;
use crustline_desk::release::Releases;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

const LINUX: &str = "crustd-linux-x86_64";
const WINDOWS: &str = "crustd-windows-x86_64.exe";

/// The files of the draft, which anyone with access can replace. The log of the
/// build stays as it is.
type Draft = Arc<Mutex<Vec<(&'static str, &'static str)>>>;

async fn answer(
    State(draft): State<Draft>,
    Part(path): Part<String>,
    headers: HeaderMap,
) -> Result<Vec<u8>, StatusCode> {
    if headers.get("authorization").unwrap() != "Bearer secret" {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let files = draft.lock().unwrap().clone();
    let json = |value: Value| Ok(value.to_string().into_bytes());
    match path.as_str() {
        "releases" => {
            let assets = files.iter().enumerate().map(|(id, (name, content))| {
                json!({ "id": id, "name": name, "size": content.len(), "state": "uploaded" })
            });
            let assets: Vec<_> = assets.collect();
            json(json!([{
                "tag_name": "v1.1.0", "draft": true, "html_url": "https://example.org",
                "assets": assets,
            }]))
        }
        "commits/v1.1.0" => json(json!({ "sha": "c0" })),
        "actions/workflows/distribution.yml/runs" => json(json!({ "workflow_runs": [
            { "id": 1, "head_sha": "other", "conclusion": "success" },
            { "id": 2, "head_sha": "c0", "conclusion": "success" },
        ] })),
        "actions/runs/2/jobs" => json(json!({ "jobs": [{ "id": 3 }] })),
        "actions/jobs/3/logs" => {
            let line = |name: &str, content: &str| {
                format!("2026-12-28T18:53:41Z {}  {name}\n", hash(content))
            };
            Ok((line(LINUX, "for linux") + &line(WINDOWS, "for windows")).into_bytes())
        }
        path => {
            let id = path.strip_prefix("releases/assets/");
            let id = id.ok_or(StatusCode::NOT_FOUND)?;
            Ok(files[id.parse::<usize>().unwrap()].1.into())
        }
    }
}

fn hash(content: &str) -> String {
    hex::encode(Sha256::digest(content))
}

/// Pretends to be `crust-release`.
fn signer(directory: &Path) -> PathBuf {
    let script = r#"
import hashlib, json, pathlib, sys
command, options = sys.argv[1], sys.argv[2:]
def values(name):
    return [options[i + 1] for i, option in enumerate(options) if option == name]
staged = pathlib.Path("staging/metadata/stable.json")
if command == "add-release":
    document = json.loads(pathlib.Path("repo/metadata/2.stable.json").read_text())
    document["signatures"] = []
    version = values("--version")[0]
    entry = lambda content: {"length": len(content), "hashes": {"sha256": hashlib.sha256(content).hexdigest()}}
    targets = document["signed"]["targets"]
    targets[f"stable/crustd-{version}.json"] = entry(b"{}")
    for artifact in values("--artifact"):
        platform, file = artifact.split("=")
        targets[f"stable/crustd-{version}-{platform}"] = entry(pathlib.Path(file).read_bytes())
    staged.parent.mkdir(parents=True)
    staged.write_text(json.dumps(document))
elif command == "sign":
    document = json.loads(staged.read_text())
    targets = json.loads(pathlib.Path("repo/metadata/1.targets.json").read_text())
    name = pathlib.Path(values("--key")[0].removeprefix("tpm:")).stem
    keys = targets["signed"]["delegations"]["keys"].items()
    document["signatures"] += [{"keyid": id, "sig": ""} for id, key in keys if key["x-crustline-owner"] == name]
    staged.write_text(json.dumps(document))
else:
    sys.exit("error: not expected")
"#;
    std::fs::write(directory.join("signer.py"), script).unwrap();
    let (name, start) = if cfg!(windows) {
        ("signer.cmd", "@python \"%~dp0signer.py\" %*\r\n")
    } else {
        (
            "signer",
            "#!/bin/sh\nexec python3 \"$(dirname \"$0\")/signer.py\" \"$@\"\n",
        )
    };
    let path = directory.join(name);
    std::fs::write(&path, start).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    }
    path
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

/// With the published release 1.0.0, whose signers are alice, bob and carol.
async fn start(directory: &Path) -> (Releases, Draft) {
    let fixture = "../crust-updater/tests/fixtures/older/metadata";
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture);
    copy(&fixture, &directory.join("repo/metadata"));
    std::fs::create_dir(directory.join("drive")).unwrap();

    let draft: Draft = Arc::new(Mutex::new(vec![
        (LINUX, "for linux"),
        (WINDOWS, "for windows"),
        ("install.sh", "something else"),
    ]));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().route("/repos/owner/name/{*path}", get(answer));
    let router = router.with_state(draft.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });
    let github = GitHub::new(api, "owner/name".into()).unwrap();
    let releases = Releases {
        directory: directory.into(),
        signer: signer(directory),
        laptop_key: "tpm:alice".into(),
        online_key: "tpm:online".into(),
        drives: vec![directory.join("drive")],
        github: github.with_token("secret".into()),
        hubs: Vec::new(),
        network: Network(*b"desktest"),
        seen: Default::default(),
    };
    (releases, draft)
}

async fn view(releases: &Releases) -> Value {
    serde_json::to_value(releases.view().await.unwrap()).unwrap()
}

#[tokio::test]
async fn a_release_is_prepared_and_signed() {
    let directory = tempfile::tempdir().unwrap();
    let (releases, _) = start(directory.path()).await;
    releases.look().await.unwrap();
    let before = view(&releases).await;
    assert_eq!(before["candidates"][0]["version"], "1.1.0");
    assert_eq!(
        before["candidates"][0]["files"].as_array().unwrap().len(),
        2
    );

    releases.prepare("1.1.0").await.unwrap();
    let staged = view(&releases).await["staged"].clone();
    assert_eq!(staged["version"], "1.1.0");
    assert_eq!(staged["needed"], 2);
    assert_eq!(staged["signed_by"], json!([]));
    assert_eq!(staged["laptop"], true);
    assert_eq!(staged["drives"], json!([]));
    let fingerprint = staged["fingerprint"].as_str().unwrap();

    releases.sign_here(fingerprint).await.unwrap();
    assert!(releases.sign_with_drive(fingerprint, "bob").await.is_err());
    std::fs::write(directory.path().join("drive/bob.pem"), "").unwrap();
    assert_eq!(view(&releases).await["staged"]["drives"][0]["name"], "bob");
    releases.sign_with_drive(fingerprint, "bob").await.unwrap();
    let staged = view(&releases).await["staged"].clone();
    assert_eq!(staged["signed_by"], json!(["alice", "bob"]));
    assert_eq!(staged["laptop"], false);
}

#[tokio::test]
async fn only_what_was_built_is_signed() {
    let directory = tempfile::tempdir().unwrap();
    let (releases, draft) = start(directory.path()).await;
    let good = draft.lock().unwrap().clone();
    let bad = [
        vec![(LINUX, "for linux"), (WINDOWS, "a virus")],
        vec![(LINUX, "for linux")],
        [good.clone(), vec![("crustd-macos-arm64", "not built")]].concat(),
    ];
    for files in bad {
        *draft.lock().unwrap() = files;
        releases.prepare("1.1.0").await.unwrap_err();
        assert!(!directory.path().join("staging").exists());
    }

    // The staged files are changed after the owner has looked at them.
    *draft.lock().unwrap() = good;
    releases.prepare("1.1.0").await.unwrap();
    let staged = view(&releases).await["staged"].clone();
    let fingerprint = staged["fingerprint"].as_str().unwrap();
    let path = directory.path().join("staging/metadata/stable.json");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace(&hash("for linux"), &hash("a virus"))).unwrap();
    let error = releases.sign_here(fingerprint).await.unwrap_err();
    assert!(error.to_string().contains("has changed"), "{error}");
    let staged = view(&releases).await["staged"].clone();
    let fingerprint = staged["fingerprint"].as_str().unwrap();
    let error = releases.sign_here(fingerprint).await.unwrap_err();
    assert!(error.to_string().contains("not those"), "{error}");
}
