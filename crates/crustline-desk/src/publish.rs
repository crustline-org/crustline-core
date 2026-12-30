//! Hands the list to `crust-release`, which signs it, and to Git, which brings
//! it to the players. The desk itself never sees a key.
//!
//! Launchers read the list from the repository of the launcher.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::book::List;

/// In the repository of the launcher.
const FILE: &str = "brand/approved.json";
/// Beside it. The name of each file is its SHA-256.
const PICTURES: &str = "brand/pictures";
const BRANCH: &str = "main";

pub struct Publisher {
    /// A clone of the repository of the launcher.
    pub clone: PathBuf,
    /// The program that signs, usually `crust-release`.
    pub signer: PathBuf,
    /// Such as `tpm:servers`.
    pub key: String,
    /// 16 hexadecimal digits.
    pub network: String,
    /// Where players find the pictures, such as the address of a CDN that takes them
    /// from the repository.
    pub pictures: Vec<String>,
    /// For the file with the servers.
    pub directory: PathBuf,
}

/// Files in the clone, and what was in them before.
type Before = Vec<(PathBuf, Option<Vec<u8>>)>;

/// What players have now, or get with the next start of the launcher.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    pub version: u64,
    #[serde(flatten)]
    pub list: List,
}

#[derive(Deserialize)]
struct Signed {
    signed: String,
}

impl Publisher {
    fn file(&self) -> PathBuf {
        self.clone.join(FILE)
    }

    /// The list in the clone. Its signature is not checked, because launchers
    /// do that. `None` if there is no list yet.
    pub fn published(&self) -> Result<Option<Published>> {
        let path = self.file();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        let signed: Signed = serde_json::from_slice(&bytes)
            .with_context(|| format!("{} is not a signed list", path.display()))?;
        let list = serde_json::from_str(&signed.signed);
        list.map(Some)
            .with_context(|| format!("{} is not a signed list", path.display()))
    }

    /// One that players have already. `hash` has 64 hexadecimal digits.
    pub fn picture(&self, hash: &str) -> Option<Vec<u8>> {
        fs::read(self.clone.join(PICTURES).join(hash)).ok()
    }

    /// Brings the clone up to date.
    pub async fn update(&self) -> Result<()> {
        let branch = self.git(["symbolic-ref", "--short", "HEAD"]).await?;
        ensure!(
            branch.trim() == BRANCH,
            "{} is not on the branch {BRANCH}",
            self.clone.display()
        );
        self.git(["pull", "--quiet", "--ff-only", "origin", BRANCH])
            .await?;
        Ok(())
    }

    /// Signs and pushes this list. `seen` is the list that the owner compared it
    /// with, and `pictures` has all that the list names, by their hashes. If
    /// anything fails, the clone is as it was before.
    pub async fn publish(
        &self,
        list: &List,
        pictures: &BTreeMap<String, Vec<u8>>,
        seen: &Option<Published>,
    ) -> Result<()> {
        self.update().await?;
        ensure!(
            self.published()? == *seen,
            "the published list has changed in the meantime"
        );
        let ahead = format!("origin/{BRANCH}..HEAD");
        let ahead = self.git(["rev-list", "--count", &ahead]).await?;
        let staged = self.git(["diff", "--cached", "--name-only"]).await?;
        ensure!(
            ahead.trim() == "0" && staged.trim().is_empty(),
            "{} has changes of its own that were not pushed",
            self.clone.display()
        );
        let before = self.before(pictures)?;
        let head = self.git(["rev-parse", "HEAD"]).await?;
        let result = self.sign_and_push(list, pictures, &before).await;
        if result.is_err() {
            self.undo(head.trim(), before).await?;
        }
        result
    }

    /// The list, the pictures that come and those that go.
    fn before(&self, pictures: &BTreeMap<String, Vec<u8>>) -> Result<Before> {
        let mut names = BTreeSet::new();
        match fs::read_dir(self.clone.join(PICTURES)) {
            Ok(files) => {
                for file in files {
                    names.insert(file?.file_name().to_string_lossy().into_owned());
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("cannot read the published pictures"),
        }
        let wanted: BTreeSet<_> = pictures.keys().cloned().collect();
        let changed = names.symmetric_difference(&wanted);
        let changed = changed.map(|name| Path::new(PICTURES).join(name));
        let files = [PathBuf::from(FILE)].into_iter().chain(changed);
        let files = files.map(|file| {
            let bytes = fs::read(self.clone.join(&file)).ok();
            (file, bytes)
        });
        Ok(files.collect())
    }

    async fn sign_and_push(
        &self,
        list: &List,
        pictures: &BTreeMap<String, Vec<u8>>,
        before: &Before,
    ) -> Result<()> {
        let servers = self.directory.join("servers.json");
        fs::write(&servers, serde_json::to_vec_pretty(list)?)
            .context("cannot write the servers")?;
        let mut signer = Command::new(&self.signer);
        signer.arg("approve").arg(&servers);
        signer.args(["--network", &self.network, "--key", &self.key, "--yes"]);
        for folder in &self.pictures {
            signer.args(["--pictures", folder]);
        }
        signer.arg("--out").arg(self.file());
        // On Windows, Python cannot print every name into a pipe without this.
        signer.env("PYTHONIOENCODING", "utf-8");
        run(signer).await?;
        let result = self.published()?.context("nothing was signed")?;
        ensure!(result.list == *list, "another list was signed");
        fs::create_dir_all(self.clone.join(PICTURES)).context("cannot write the pictures")?;
        for (file, _) in &before[1..] {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let place = self.clone.join(file);
            match pictures.get(name.as_ref()) {
                Some(bytes) => fs::write(place, bytes),
                None => fs::remove_file(place),
            }
            .context("cannot write the pictures")?;
        }
        let files = || before.iter().map(|(file, _)| file.as_os_str());
        self.git(
            ["add", "--all", "--"]
                .map(OsStr::new)
                .into_iter()
                .chain(files()),
        )
        .await?;
        let commit = ["commit", "--quiet", "-m", "Approve servers", "--"].map(OsStr::new);
        self.git(commit.into_iter().chain(files())).await?;
        let target = format!("HEAD:{BRANCH}");
        self.git(["push", "--quiet", "origin", &target]).await?;
        Ok(())
    }

    async fn undo(&self, head: &str, before: Before) -> Result<()> {
        self.git(["reset", "--quiet", head]).await?;
        for (file, bytes) in before {
            let place = self.clone.join(file);
            match bytes {
                Some(bytes) => fs::write(place, bytes)?,
                None => match fs::remove_file(place) {
                    Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
                    _ => {}
                },
            }
        }
        Ok(())
    }

    async fn git<S: AsRef<OsStr>>(&self, arguments: impl IntoIterator<Item = S>) -> Result<String> {
        let mut git = Command::new("git");
        git.arg("-C").arg(&self.clone).args(arguments);
        // A question in a terminal that nobody looks at would never end.
        git.env("GIT_TERMINAL_PROMPT", "0");
        run(git).await
    }
}

pub(crate) async fn run(mut command: Command) -> Result<String> {
    let name = command.as_std().get_program().to_owned();
    let name = Path::new(&name)
        .file_name()
        .unwrap_or(OsStr::new(""))
        .to_owned();
    let name = name.to_string_lossy();
    command
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = command.output().await;
    let output = output.with_context(|| format!("cannot start {name}"))?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        bail!("{name}: {}", text.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
