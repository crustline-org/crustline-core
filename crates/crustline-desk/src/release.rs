//! Releases of the node: takes what GitHub built, has `crust-release` sign it,
//! and brings it to the Hubs.
//!
//! The desk never sees a key, a PIN or a passphrase. `crust-release` checks all
//! signatures, and the Hubs check them again. What the desk adds is that only
//! files which GitHub itself says it built are signed.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use crust_mirror::offer;
use crustline_core::record::Network;
use crustline_net::hub::{HubAddress, HubConnector};
use jiff::{SignedDuration, Timestamp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::github::{Candidate, GitHub, is_version};
use crate::publish::run;

/// Where the node of everybody is released.
const CHANNEL: &str = "stable";
const HUB_TIMEOUT: Duration = Duration::from_secs(30);
/// Nodes refuse a timestamp after seven days, so it is renewed every day.
const RENEW_BELOW: SignedDuration = SignedDuration::from_hours(6 * 24);

pub struct Releases {
    /// Has `keys`, `repo` and, during a release, `staging`.
    pub directory: PathBuf,
    /// `crust-release`.
    pub signer: PathBuf,
    /// Such as `tpm:laptop`. The part after the colon is its name in the
    /// repository.
    pub laptop_key: String,
    /// Such as `tpm:online`.
    pub online_key: String,
    /// Where to look for `<name>.pem`. If empty, all drives of the computer.
    pub drives: Vec<PathBuf>,
    pub github: GitHub,
    pub hubs: Vec<HubAddress>,
    pub network: Network,
    /// What GitHub and the Hubs said last.
    pub seen: Mutex<Seen>,
}

#[derive(Clone, Default)]
pub struct Seen {
    candidates: Vec<Candidate>,
    /// Why GitHub could not be asked.
    problem: Option<String>,
    hubs: Vec<HubState>,
    is_asked: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct HubState {
    address: String,
    /// The version of its timestamp, or `None` if it has none.
    version: Option<u64>,
    problem: Option<String>,
}

/// What the page shows.
#[derive(Debug, Serialize)]
pub struct View {
    repo_id: String,
    /// The versions that nodes can get, as far as this computer knows.
    versions: Vec<String>,
    timestamp: u64,
    timestamp_expires: Timestamp,
    /// When the first of the roles that need a person expires.
    keys_expire: Timestamp,
    staged: Option<Staged>,
    /// Those that are neither released nor staged.
    candidates: Vec<Candidate>,
    problem: Option<String>,
    hubs: Vec<HubState>,
    is_asked: bool,
}

/// A release that waits for signatures.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Staged {
    pub version: String,
    files: Vec<StagedFile>,
    /// Names what is signed, whoever has signed it already.
    pub fingerprint: String,
    signed_by: Vec<String>,
    needed: usize,
    /// Those who may sign and have not yet.
    laptop: bool,
    drives: Vec<Drive>,
    /// The names of all keys that may still sign, whether they are here or not.
    waiting: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct StagedFile {
    name: String,
    platform: Option<String>,
    size: u64,
    hash: String,
}

/// A key file on a drive that is connected now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Drive {
    name: String,
    path: PathBuf,
}

// The parts of the metadata that are read here. `crust-release` checks it.

#[derive(Deserialize)]
struct Metadata<T> {
    #[serde(default)]
    signatures: Vec<Signature>,
    signed: T,
}

#[derive(Deserialize)]
struct Signature {
    keyid: String,
}

#[derive(Deserialize)]
struct Pins {
    version: u64,
    expires: Timestamp,
    meta: BTreeMap<String, Pin>,
}

#[derive(Deserialize)]
struct Pin {
    version: u64,
}

#[derive(Deserialize)]
struct Expiring {
    expires: Timestamp,
}

#[derive(Deserialize)]
struct Targets {
    expires: Timestamp,
    #[serde(default)]
    targets: BTreeMap<String, Target>,
    delegations: Option<Delegations>,
}

#[derive(Deserialize)]
struct Target {
    length: u64,
    hashes: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Delegations {
    keys: BTreeMap<String, Key>,
    roles: Vec<Role>,
}

#[derive(Deserialize)]
struct Key {
    #[serde(rename = "x-crustline-owner")]
    owner: Option<String>,
}

#[derive(Deserialize)]
struct Role {
    name: String,
    keyids: Vec<String>,
    threshold: usize,
}

/// What is published in the directory.
struct Published {
    repo_id: String,
    timestamp: Pins,
    root: Expiring,
    targets: Targets,
    channel: Targets,
}

impl Releases {
    fn metadata(&self) -> PathBuf {
        self.directory.join("repo").join("metadata")
    }

    fn published(&self) -> Result<Published> {
        let directory = self.metadata();
        let path = directory.join("1.root.json");
        let first = fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let mut version = 1;
        while directory
            .join(format!("{}.root.json", version + 1))
            .exists()
        {
            version += 1;
        }
        let root = signed(&directory.join(format!("{version}.root.json")))?;
        let timestamp: Pins = signed(&directory.join("timestamp.json"))?;
        let pin = |pins: &Pins, name: &str| {
            let pin = pins.meta.get(name).map(|pin| pin.version);
            pin.with_context(|| format!("the published metadata does not name {name}"))
        };
        let version = pin(&timestamp, "snapshot.json")?;
        let snapshot: Pins = signed(&directory.join(format!("{version}.snapshot.json")))?;
        let role = |name: &str| {
            let version = pin(&snapshot, &format!("{name}.json"))?;
            signed(&directory.join(format!("{version}.{name}.json")))
        };
        Ok(Published {
            repo_id: hex::encode(Sha256::digest(&first)),
            targets: role("targets")?,
            channel: role(CHANNEL)?,
            root,
            timestamp,
        })
    }

    /// `None` if nothing is staged.
    fn staged(&self, published: &Published) -> Result<Option<Staged>> {
        let directory = self.directory.join("staging");
        if !directory.exists() {
            return Ok(None);
        }
        let directory = directory.join("metadata");
        let mut names = Vec::new();
        for entry in fs::read_dir(&directory).context("the staged files cannot be read")? {
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        ensure!(
            names == [format!("{CHANNEL}.json")],
            "something other than a release is staged, finish it with crust-release"
        );
        let path = directory.join(&names[0]);
        let bytes = fs::read(&path)?;
        let staged: Metadata<Targets> = parse(&bytes, &path)?;
        let content: Metadata<serde_json::Value> = parse(&bytes, &path)?;
        let known = &published.channel.targets;
        let files = staged.signed.targets.iter();
        let files = files.filter(|(path, _)| !known.contains_key(*path));
        let files = files.map(|(path, target)| {
            let name = path.rsplit('/').next().unwrap_or_default();
            StagedFile {
                name: name.to_owned(),
                platform: None,
                size: target.length,
                hash: target.hashes.get("sha256").cloned().unwrap_or_default(),
            }
        });
        let mut files: Vec<_> = files.collect();
        let description = files.iter().find_map(|file| {
            let version = file.name.strip_prefix("crustd-")?.strip_suffix(".json")?;
            is_version(version).then(|| version.to_owned())
        });
        let version = description.context("the staged release has no version")?;
        let prefix = format!("crustd-{version}-");
        for file in &mut files {
            file.platform = file.name.strip_prefix(&prefix).map(str::to_owned);
        }
        let is_removed = known
            .keys()
            .any(|path| !staged.signed.targets.contains_key(path));
        let is_one = files.iter().filter(|file| file.platform.is_none()).count() == 1;
        ensure!(
            is_one && !is_removed,
            "the staged release does more than add one version, finish it with crust-release"
        );

        let delegations = published.targets.delegations.as_ref();
        let delegations = delegations.context("the repository has no channels")?;
        let role = delegations.roles.iter().find(|role| role.name == CHANNEL);
        let role = role.context("the repository has no stable channel")?;
        let has_signed = |id: &str| staged.signatures.iter().any(|made| made.keyid == id);
        let (signed_by, waiting): (Vec<_>, Vec<_>) =
            role.keyids.iter().partition(|id| has_signed(id));
        let names = |ids: Vec<&String>| -> Vec<String> {
            let name = |id: &String| {
                let owner = delegations.keys.get(id).and_then(|key| key.owner.clone());
                owner.unwrap_or_else(|| id.chars().take(16).collect())
            };
            ids.into_iter().map(name).collect()
        };
        let waiting = names(waiting);
        // `tpm:laptop`, or `laptop.pem` in a trial.
        let laptop = self.laptop_key.trim_start_matches("tpm:");
        let laptop = Path::new(laptop).file_stem().unwrap_or_default();
        Ok(Some(Staged {
            version,
            files,
            fingerprint: hex::encode(Sha256::digest(serde_json::to_vec(&content.signed)?)),
            signed_by: names(signed_by),
            needed: role.threshold,
            laptop: waiting.iter().any(|name| laptop == name.as_str()),
            drives: self.connected(&waiting),
            waiting,
        }))
    }

    fn connected(&self, names: &[String]) -> Vec<Drive> {
        let mut places = self.drives.clone();
        if places.is_empty() && cfg!(windows) {
            // A and B are floppy disks, which take long to answer.
            places = ('C'..='Z')
                .map(|letter| PathBuf::from(format!("{letter}:\\")))
                .collect();
        }
        let mut found = Vec::new();
        for place in places {
            for name in names {
                let path = place.join(format!("{name}.pem"));
                if path.is_file() {
                    let name = name.clone();
                    found.push(Drive { name, path });
                }
            }
        }
        found
    }

    pub async fn view(&self) -> Result<View> {
        let published = self.published()?;
        let staged = self.staged(&published)?;
        let versions = published.channel.targets.keys().filter_map(|path| {
            let name = path.rsplit('/').next()?;
            let version = name.strip_prefix("crustd-")?.strip_suffix(".json")?;
            Some(version.to_owned())
        });
        let versions: Vec<_> = versions.collect();
        let Seen {
            mut candidates,
            problem,
            hubs,
            is_asked,
        } = self.seen.lock().await.clone();
        candidates.retain(|candidate| {
            let version = &candidate.version;
            !versions.contains(version)
                && staged
                    .as_ref()
                    .is_none_or(|staged| staged.version != *version)
        });
        let expiry = [
            published.root.expires,
            published.targets.expires,
            published.channel.expires,
        ];
        Ok(View {
            repo_id: published.repo_id,
            versions,
            timestamp: published.timestamp.version,
            timestamp_expires: published.timestamp.expires,
            keys_expire: expiry.into_iter().min().unwrap_or_default(),
            staged,
            candidates,
            problem,
            hubs,
            is_asked,
        })
    }

    /// Asks GitHub and the Hubs.
    pub async fn look(&self) -> Result<()> {
        let repo_id = self.published()?.repo_id;
        let (candidates, hubs) = tokio::join!(self.github.candidates(), self.ask_hubs(&repo_id));
        let mut seen = self.seen.lock().await;
        seen.hubs = hubs;
        seen.is_asked = true;
        match candidates {
            Ok(candidates) => {
                seen.candidates = candidates;
                seen.problem = None;
            }
            Err(error) => seen.problem = Some(format!("{error:#}")),
        }
        Ok(())
    }

    async fn ask_hubs(&self, repo_id: &str) -> Vec<HubState> {
        let path = format!("mirror/{repo_id}/metadata/timestamp.json");
        let mut states = Vec::new();
        for hub in &self.hubs {
            let connector = HubConnector::new(hub.clone(), self.network);
            let answer = async {
                let answer = connector.get(&path, &[]).await?;
                let answer = answer.map(|bytes| parse(&bytes, Path::new("timestamp.json")));
                let answer: Option<Metadata<Pins>> = answer.transpose()?;
                Ok::<_, anyhow::Error>(answer.map(|timestamp| timestamp.signed.version))
            };
            let answer = tokio::time::timeout(HUB_TIMEOUT, answer).await;
            let answer = answer.unwrap_or_else(|_| bail!("no answer"));
            let (version, problem) = match answer {
                Ok(version) => (version, None),
                Err(error) => (None, Some(format!("{error:#}"))),
            };
            states.push(HubState {
                address: hub.to_string(),
                version,
                problem,
            });
        }
        states
    }

    /// Downloads what GitHub built for a version, and stages it.
    pub async fn prepare(&self, version: &str) -> Result<()> {
        let published = self.published()?;
        ensure!(
            self.staged(&published)?.is_none(),
            "another release is waiting for signatures"
        );
        let candidates = self.github.candidates().await?;
        let mut candidates = candidates.into_iter();
        let candidate = candidates.find(|candidate| candidate.version == version);
        let candidate = candidate.with_context(|| format!("GitHub has no files of {version}"))?;
        let build = self.github.build(version).await?;
        // Neither more nor less than what was built.
        let mut names: Vec<_> = candidate.files.iter().map(|file| &file.name).collect();
        names.sort();
        ensure!(
            names.into_iter().eq(build.hashes.keys()),
            "the draft on GitHub does not have the files that were built"
        );

        let directory = self.directory.join("files").join(version);
        fs::create_dir_all(&directory).context("cannot store the files")?;
        let mut arguments = Vec::new();
        for file in &candidate.files {
            let bytes = self.github.download(file).await?;
            let hash = hex::encode(Sha256::digest(&bytes));
            ensure!(
                build.hashes.get(&file.name) == Some(&hash),
                "{} is not the file that GitHub built: its SHA-256 is {hash}",
                file.name
            );
            let path = directory.join(&file.name);
            fs::write(&path, bytes).with_context(|| format!("cannot write {}", path.display()))?;
            // Relative, so that nothing in the path can be mistaken for more.
            arguments.push(format!("{}=files/{version}/{}", file.platform, file.name));
        }
        let mut command = self.command("add-release");
        command.args(["--channel", CHANNEL, "--version", version]);
        for argument in arguments {
            command.args(["--artifact", &argument]);
        }
        let result = run(command).await;
        if result.is_err() {
            // It was not there before.
            self.discard()?;
        }
        result?;
        self.check(None).await?;
        Ok(())
    }

    /// Makes sure that what is staged is what the owner looked at, and what
    /// GitHub built.
    async fn check(&self, fingerprint: Option<&str>) -> Result<Staged> {
        let staged = self.staged(&self.published()?)?;
        let staged = staged.context("no release is waiting for signatures")?;
        ensure!(
            fingerprint.is_none_or(|fingerprint| fingerprint == staged.fingerprint),
            "the release has changed in the meantime, look at it again"
        );
        let build = self.github.build(&staged.version).await?;
        let hashes = build.hashes.iter().map(|(name, hash)| {
            let platform = crate::github::platform(name).unwrap_or_default();
            (platform.to_owned(), hash.clone())
        });
        let hashes: BTreeMap<_, _> = hashes.collect();
        let files = staged.files.iter();
        let files = files.filter_map(|file| Some((file.platform.clone()?, file.hash.clone())));
        ensure!(
            files.collect::<BTreeMap<_, _>>() == hashes,
            "the staged files are not those that GitHub built"
        );
        Ok(staged)
    }

    /// Windows asks for the PIN in a window of its own.
    pub async fn sign_here(&self, fingerprint: &str) -> Result<String> {
        let staged = self.check(Some(fingerprint)).await?;
        let mut command = self.command("sign");
        command.args(["--yes", "--key", &self.laptop_key]);
        run(command).await?;
        Ok(staged.version)
    }

    /// `crust-release` asks for the passphrase in the terminal of the desk.
    pub async fn sign_with_drive(&self, fingerprint: &str, name: &str) -> Result<String> {
        let staged = self.check(Some(fingerprint)).await?;
        let drive = staged.drives.iter().find(|drive| drive.name == name);
        let drive = drive.with_context(|| format!("the drive with {name}.pem is not connected"))?;
        let mut command = self.command("sign");
        command.args(["--yes", "--key"]).arg(&drive.path);
        command.kill_on_drop(true).stderr(Stdio::piped());
        println!("\n{}: {}", staged.version, drive.path.display());
        let output = command.spawn().context("cannot start crust-release")?;
        let output = output.wait_with_output().await?;
        let text = String::from_utf8_lossy(&output.stderr);
        ensure!(output.status.success(), "crust-release: {}", text.trim());
        Ok(staged.version)
    }

    /// Publishes in the directory. Nobody else sees it before [`Self::send`].
    pub async fn publish(&self, fingerprint: &str) -> Result<String> {
        let staged = self.check(Some(fingerprint)).await?;
        let mut command = self.command("publish");
        command.args(["--online-key", &self.online_key]);
        run(command).await?;
        Ok(staged.version)
    }

    /// Offers what is published to all Hubs.
    pub async fn send(&self) -> Result<()> {
        let mut problems = Vec::new();
        for hub in &self.hubs {
            let connector = HubConnector::new(hub.clone(), self.network);
            if let Err(error) = offer(&self.directory.join("repo"), &connector).await {
                problems.push(format!("{hub}: {error:#}"));
            }
        }
        let hubs = self.ask_hubs(&self.published()?.repo_id).await;
        self.seen.lock().await.hubs = hubs;
        ensure!(problems.is_empty(), "{}", problems.join("; "));
        Ok(())
    }

    /// Signs that the published state is still the newest, if that is due.
    /// Returns whether it was.
    pub async fn renew(&self, is_forced: bool) -> Result<bool> {
        let expires = self.published()?.timestamp.expires;
        let is_due = is_forced || expires.duration_since(Timestamp::now()) < RENEW_BELOW;
        if is_due {
            let mut command = self.command("refresh");
            command.args(["--online-key", &self.online_key]);
            run(command).await?;
        }
        Ok(is_due)
    }

    /// Whether any Hub has a release, so that there is something to keep fresh.
    pub async fn is_on_a_hub(&self) -> bool {
        let seen = self.seen.lock().await;
        seen.hubs.iter().any(|hub| hub.version.is_some())
    }

    /// Forgets a release that was not published.
    pub fn discard(&self) -> Result<()> {
        match fs::remove_dir_all(self.directory.join("staging")) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(error).context("cannot remove the staged files")
            }
            _ => Ok(()),
        }
    }

    fn command(&self, name: &str) -> Command {
        let mut command = Command::new(&self.signer);
        command.current_dir(&self.directory).arg(name);
        // On Windows, Python cannot print every name into a pipe without this.
        command.env("PYTHONIOENCODING", "utf-8");
        command
    }
}

fn signed<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let metadata: Metadata<T> = parse(&bytes, path)?;
    Ok(metadata.signed)
}

fn parse<T: DeserializeOwned>(bytes: &[u8], path: &Path) -> Result<T> {
    serde_json::from_slice(bytes).with_context(|| format!("{} is malformed", path.display()))
}
