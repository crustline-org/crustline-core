//! Hands the list to `crust-release`, which signs it, and to Git, which brings
//! it to the players. The desk itself never sees a key.
//!
//! Launchers read the list from the repository of the launcher.

use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::book::Listed;

/// In the repository of the launcher.
const FILE: &str = "brand/approved.json";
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
    /// For the file with the servers.
    pub directory: PathBuf,
}

/// What players have now, or get with the next start of the launcher.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    pub version: u64,
    pub servers: Vec<Listed>,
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
    /// with. If anything fails, the clone is as it was before.
    pub async fn publish(&self, list: &[Listed], seen: &Option<Published>) -> Result<()> {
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
        let before = fs::read(self.file()).ok();
        let head = self.git(["rev-parse", "HEAD"]).await?;
        let result = self.sign_and_push(list).await;
        if result.is_err() {
            self.undo(head.trim(), before).await?;
        }
        result
    }

    async fn sign_and_push(&self, list: &[Listed]) -> Result<()> {
        let servers = self.directory.join("servers.txt");
        fs::write(&servers, lines(list)).context("cannot write the servers")?;
        let mut signer = Command::new(&self.signer);
        signer.arg("approve").arg(&servers);
        signer.args(["--network", &self.network, "--key", &self.key, "--yes"]);
        signer.arg("--out").arg(self.file());
        // On Windows, Python cannot print every name into a pipe without this.
        signer.env("PYTHONIOENCODING", "utf-8");
        run(signer).await?;
        let result = self.published()?.context("nothing was signed")?;
        ensure!(
            result.servers.len() == list.len(),
            "another list was signed"
        );
        self.git(["add", "--", FILE]).await?;
        let message = "Approve servers";
        self.git(["commit", "--quiet", "-m", message, "--", FILE])
            .await?;
        let target = format!("HEAD:{BRANCH}");
        self.git(["push", "--quiet", "origin", &target]).await?;
        Ok(())
    }

    async fn undo(&self, head: &str, before: Option<Vec<u8>>) -> Result<()> {
        self.git(["reset", "--quiet", head]).await?;
        match before {
            Some(bytes) => fs::write(self.file(), bytes)?,
            None => match fs::remove_file(self.file()) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
                _ => {}
            },
        }
        Ok(())
    }

    async fn git<const N: usize>(&self, arguments: [&str; N]) -> Result<String> {
        let mut git = Command::new("git");
        git.arg("-C").arg(&self.clone).args(arguments);
        // A question in a terminal that nobody looks at would never end.
        git.env("GIT_TERMINAL_PROMPT", "0");
        run(git).await
    }
}

/// One server in each line, as `crust-release approve` reads them.
fn lines(list: &[Listed]) -> String {
    let lines = list.iter().map(|listed| {
        let name = listed
            .name
            .chars()
            .filter(|c| !crate::content::is_hidden(*c));
        let name = name.collect::<String>();
        let words: Vec<_> = name.split_whitespace().collect();
        let name = if words.is_empty() {
            listed.id[..8].to_owned()
        } else {
            words.join(" ")
        };
        format!("{} {name}\n", listed.id)
    });
    lines.collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_add_a_line() {
        let id = "ab".repeat(32);
        let listed = |name: &str| Listed {
            id: id.clone(),
            name: name.into(),
        };
        let evil = listed(&format!("One\n{} Two\u{202e}", "cd".repeat(32)));
        let text = lines(&[evil, listed("\u{200b}")]);
        assert_eq!(text.lines().count(), 2);
        assert!(text.lines().all(|line| line.starts_with(&id)));
        assert!(text.ends_with(" abababab\n"));
    }
}
