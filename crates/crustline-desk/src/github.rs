//! What GitHub built for a tag: the files in the draft of a release, and their
//! hashes from the log of the build.
//!
//! A draft can be changed by whoever can write to the repository, and leaves no
//! trace. The log of a build cannot, so the hashes come from there.

use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::{Client, StatusCode, header};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Mutex;

/// The workflow that builds what a release signs.
const WORKFLOW: &str = "distribution.yml";
const PREFIX: &str = "crustd-";

const MAX_ANSWER: usize = 16 * 1024 * 1024;
const MAX_FILE: usize = 512 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Git may open a window in which the owner signs in.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub struct GitHub {
    client: Client,
    /// Such as `https://api.github.com`.
    api: String,
    /// Such as `crustline-org/crustline-core`.
    repository: String,
    token: Mutex<Option<String>>,
}

/// A release on GitHub, usually a draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Candidate {
    pub version: String,
    pub tag: String,
    pub is_draft: bool,
    /// Its page.
    pub url: String,
    pub files: Vec<File>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct File {
    /// Such as `crustd-windows-x86_64.exe`.
    pub name: String,
    /// Such as `windows-x86_64`.
    pub platform: String,
    pub size: u64,
    #[serde(skip)]
    id: u64,
}

/// What GitHub itself says that it built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    /// The commit of the tag.
    pub commit: String,
    /// SHA-256 by file name.
    pub hashes: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    html_url: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    size: u64,
    state: String,
}

#[derive(Deserialize)]
struct Commit {
    sha: String,
}

#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    head_sha: String,
    conclusion: Option<String>,
}

#[derive(Deserialize)]
struct Jobs {
    jobs: Vec<Job>,
}

#[derive(Deserialize)]
struct Job {
    id: u64,
}

impl GitHub {
    pub fn new(api: String, repository: String) -> Result<Self> {
        let client = Client::builder()
            .user_agent("crustline-desk")
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(REQUEST_TIMEOUT);
        Ok(Self {
            client: client.build()?,
            api,
            repository,
            token: Mutex::default(),
        })
    }

    /// Uses this login instead of asking Git for one.
    pub fn with_token(self, token: String) -> Self {
        Self {
            token: Mutex::new(Some(token)),
            ..self
        }
    }

    /// Releases with files of the node, the newest first.
    pub async fn candidates(&self) -> Result<Vec<Candidate>> {
        let releases: Vec<Release> = self.read("releases?per_page=20").await?;
        Ok(releases.into_iter().filter_map(candidate).collect())
    }

    /// What the workflow printed when it built the files of this tag.
    pub async fn build(&self, version: &str) -> Result<Build> {
        ensure!(is_version(version), "{version:?} is not a version");
        let tag = format!("v{version}");
        let Commit { sha } = self.read(&format!("commits/{tag}")).await?;
        let path = format!("actions/workflows/{WORKFLOW}/runs?event=push&branch={tag}");
        let runs: Runs = self.read(&path).await?;
        let mut runs = runs.workflow_runs.into_iter();
        let run = runs
            .find(|run| run.head_sha == sha && run.conclusion.as_deref() == Some("success"))
            .with_context(|| format!("GitHub has no successful build of {tag}"))?;
        let path = format!("actions/runs/{}/jobs?per_page=100", run.id);
        let jobs: Jobs = self.read(&path).await?;
        let mut hashes = BTreeMap::new();
        for job in jobs.jobs {
            let path = format!("actions/jobs/{}/logs", job.id);
            let log = self.get(&path, None, MAX_ANSWER, REQUEST_TIMEOUT).await?;
            for (name, hash) in printed_hashes(&String::from_utf8_lossy(&log)) {
                let before = hashes.insert(name.clone(), hash.clone());
                ensure!(
                    before.is_none_or(|before| before == hash),
                    "the build printed two hashes of {name}"
                );
            }
        }
        Ok(Build {
            commit: sha,
            hashes,
        })
    }

    pub async fn download(&self, file: &File) -> Result<Vec<u8>> {
        let path = format!("releases/assets/{}", file.id);
        let kind = Some("application/octet-stream");
        let bytes = self.get(&path, kind, MAX_FILE, DOWNLOAD_TIMEOUT).await;
        bytes.with_context(|| format!("cannot download {}", file.name))
    }

    async fn read<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let bytes = self.get(path, None, MAX_ANSWER, REQUEST_TIMEOUT).await?;
        serde_json::from_slice(&bytes).context("the answer of GitHub is malformed")
    }

    async fn get(
        &self,
        path: &str,
        accept: Option<&str>,
        limit: usize,
        timeout: Duration,
    ) -> Result<Vec<u8>> {
        let token = self.token().await?;
        let url = format!("{}/repos/{}/{path}", self.api, self.repository);
        // The token does not follow a redirect to another host.
        let request = self.client.get(url).bearer_auth(token);
        let accept = accept.unwrap_or("application/vnd.github+json");
        let request = request.header(header::ACCEPT, accept).timeout(timeout);
        let mut response = request.send().await.context("GitHub does not answer")?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            *self.token.lock().await = None;
        }
        ensure!(status.is_success(), "GitHub answered {status} to {path}");
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= limit,
                "the answer of GitHub is too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// The login that Git uses for `git push`. Nothing is stored here.
    async fn token(&self) -> Result<String> {
        let mut token = self.token.lock().await;
        if token.is_none() {
            let asked = tokio::time::timeout(LOGIN_TIMEOUT, ask_git(&self.repository)).await;
            *token = Some(asked.context("Git did not give a login for GitHub")??);
        }
        Ok(token.clone().unwrap_or_default())
    }
}

async fn ask_git(repository: &str) -> Result<String> {
    let mut git = Command::new("git");
    git.args(["credential", "fill"])
        // A question in a terminal that nobody looks at would never end.
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut git = git.spawn().context("cannot start git")?;
    let question = format!("protocol=https\nhost=github.com\npath={repository}.git\n\n");
    if let Some(mut input) = git.stdin.take() {
        input.write_all(question.as_bytes()).await?;
    }
    let output = git.wait_with_output().await?;
    let answer = String::from_utf8_lossy(&output.stdout);
    let mut lines = answer.lines();
    let password = lines.find_map(|line| line.strip_prefix("password="));
    let password = password.filter(|password| !password.is_empty());
    let password = password.context("Git has no login for GitHub on this computer")?;
    Ok(password.to_owned())
}

fn candidate(release: Release) -> Option<Candidate> {
    let version = release.tag_name.strip_prefix('v')?.to_owned();
    if !is_version(&version) {
        return None;
    }
    let files = release.assets.into_iter().filter_map(|asset| {
        let platform = platform(&asset.name)?.to_owned();
        (asset.state == "uploaded").then_some(File {
            platform,
            name: asset.name,
            size: asset.size,
            id: asset.id,
        })
    });
    let files: Vec<_> = files.collect();
    (!files.is_empty()).then_some(Candidate {
        version,
        tag: release.tag_name,
        is_draft: release.draft,
        url: release.html_url,
        files,
    })
}

/// The version becomes a part of paths and addresses.
pub fn is_version(text: &str) -> bool {
    let (numbers, label) = text.split_once('-').unwrap_or((text, "0"));
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let is_label = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric());
    text.len() <= 64
        && numbers.split('.').count() == 3
        && numbers.split('.').all(is_number)
        && label.split('.').all(is_label)
}

/// `windows-x86_64` for `crustd-windows-x86_64.exe`.
pub fn platform(name: &str) -> Option<&str> {
    let platform = name.strip_prefix(PREFIX)?;
    let platform = platform.strip_suffix(".exe").unwrap_or(platform);
    let (system, machine) = platform.split_once('-')?;
    let is_fine = |part: &str, more: &[u8]| {
        let allowed = |b: u8| b.is_ascii_lowercase() || more.contains(&b);
        !part.is_empty() && part.bytes().all(allowed)
    };
    (is_fine(system, b"") && is_fine(machine, b"0123456789_")).then_some(platform)
}

/// The lines of `sha256sum`, each after a time.
fn printed_hashes(log: &str) -> impl Iterator<Item = (String, String)> {
    log.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        let (_time, hash, name) = (words.next()?, words.next()?, words.next()?);
        // On Windows, a star before the name says that the file is binary.
        let name = name.strip_prefix('*').unwrap_or(name);
        let is_hash = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        let is_it = is_hash && words.next().is_none() && platform(name).is_some();
        is_it.then(|| (name.to_owned(), hash.to_ascii_lowercase()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_are_found_in_a_log_of_either_system() {
        let (a, b) = ("ab".repeat(32), "cd".repeat(32));
        let log = format!(
            "2026-12-28T18:50:14.6Z cp target/release/crustd dist/crustd-linux-x86_64\n\
             2026-12-28T18:53:41.4Z {a}  crustd-linux-x86_64\n\
             2026-12-28T18:53:41.4Z {a}  install.sh\n\
             2026-12-28T18:54:59.9Z {b} *crustd-windows-x86_64.exe\r\n"
        );
        let found: Vec<_> = printed_hashes(&log).collect();
        let expected = [
            ("crustd-linux-x86_64".to_owned(), a),
            ("crustd-windows-x86_64.exe".to_owned(), b),
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn names_cannot_lead_elsewhere() {
        assert!(is_version("0.1.0") && is_version("1.20.3-beta.1"));
        for bad in [
            "",
            "1.0",
            "1.0.0/..",
            "../1.0.0",
            "1.0.0-",
            "1.0.0?a",
            "1.0.0-a b",
        ] {
            assert!(!is_version(bad), "{bad}");
        }
        assert_eq!(platform("crustd-linux-x86_64"), Some("linux-x86_64"));
        for bad in [
            "crustd-",
            "crustd-linux",
            "crustd-../x",
            "crustline-setup-linux-x86_64",
        ] {
            assert_eq!(platform(bad), None, "{bad}");
        }
    }
}
