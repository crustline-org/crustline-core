//! Sending a repository to a Hub.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use crust_updater::RepoId;
use crustline_core::cbor::{self, Value};
use fs_err as fs;
use reqwest::{Client, RequestBuilder, redirect};
use url::Url;

use crate::layout::{current_metadata, is_safe_name};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Release files are large and connections can be slow.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60 * 60);
const MAX_ANSWER: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offered {
    /// How many release files the Hub did not have yet.
    pub files_sent: usize,
}

/// Offers the repository in `directory` to a Hub.
///
/// The Hub needs no reason to trust the sender, because it verifies everything.
pub async fn offer(directory: &Path, hub: &Url) -> Result<Offered> {
    let metadata = directory.join("metadata");
    let files = current_metadata(&metadata)?;
    let first_root = files
        .first()
        .with_context(|| format!("{} has no 1.root.json", metadata.display()))?;
    let id = RepoId::of(&first_root.content);
    let base = format!(
        "{}/crustline/v1/mirror/{id}",
        hub.as_str().trim_end_matches('/')
    );
    let client = Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .redirect(redirect::Policy::none())
        .build()?;

    let files = files
        .into_iter()
        .map(|file| Value::Array(vec![Value::Text(file.name), Value::Bytes(file.content)]));
    let body = cbor::encode(&Value::Array(files.collect()));
    let request = client
        .post(format!("{base}/offer"))
        .header("content-type", "application/cbor")
        .body(body);
    let answer = send(request).await?;
    let missing = read_missing(&answer).context("the answer of the Hub is malformed")?;
    for path in &missing {
        // The Hub names files on this computer, so it must not choose any other.
        let parts: Vec<_> = path.split('/').collect();
        ensure!(
            parts.len() == 2 && parts.iter().all(|part| is_safe_name(part)),
            "the Hub asked for the unexpected file {path:?}"
        );
        let content = fs::read(directory.join("targets").join(path))?;
        send(client.put(format!("{base}/targets/{path}")).body(content))
            .await
            .with_context(|| format!("cannot send {path}"))?;
    }
    Ok(Offered {
        files_sent: missing.len(),
    })
}

async fn send(request: RequestBuilder) -> Result<Vec<u8>> {
    let mut response = request.send().await?;
    let status = response.status();
    let mut answer = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            answer.len() + chunk.len() <= MAX_ANSWER,
            "the answer of the Hub is too large"
        );
        answer.extend_from_slice(&chunk);
    }
    ensure!(
        status.is_success(),
        "the Hub answered {status}: {}",
        String::from_utf8_lossy(&answer).escape_debug()
    );
    Ok(answer)
}

fn read_missing(answer: &[u8]) -> Option<Vec<String>> {
    let Value::Array(paths) = cbor::decode(answer).ok()? else {
        return None;
    };
    let paths = paths.into_iter().map(|path| match path {
        Value::Text(path) => Some(path),
        _ => None,
    });
    paths.collect()
}
