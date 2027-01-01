//! A storage zone of Bunny, from which its CDN takes the list and the pictures.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::{Client, Method, Response, StatusCode, Url};
use serde::Deserialize;

const PATIENCE: Duration = Duration::from_secs(30);

pub struct Storage {
    /// Ends with a slash, such as `https://storage.bunnycdn.com/zone/`.
    folder: Url,
    /// The password of the zone. It opens nothing else.
    password: String,
    client: Client,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Object {
    object_name: String,
}

impl Storage {
    pub fn new(folder: Url, password: &str) -> Result<Self> {
        ensure!(
            folder.path().ends_with('/'),
            "the address of the storage has to end with a slash"
        );
        ensure!(!password.trim().is_empty(), "the password is empty");
        Ok(Self {
            folder,
            password: password.trim().into(),
            client: Client::builder().timeout(PATIENCE).build()?,
        })
    }

    async fn send(&self, method: Method, path: &str, body: Option<Vec<u8>>) -> Result<Response> {
        let mut request = self
            .client
            .request(method, self.folder.join(path)?)
            .header("AccessKey", &self.password);
        if let Some(body) = body {
            request = request
                .header("Content-Type", "application/octet-stream")
                .body(body);
        }
        // The address in the error helps nobody, and the page shows the error.
        let answer = request.send().await.map_err(reqwest::Error::without_url);
        answer.context("the storage does not answer")
    }

    /// `None` if there is no such file.
    pub async fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        let answer = self.send(Method::GET, path, None).await?;
        if answer.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(checked(answer)?.bytes().await?.into()))
    }

    pub async fn write(&self, path: &str, file: Vec<u8>) -> Result<()> {
        checked(self.send(Method::PUT, path, Some(file)).await?).map(drop)
    }

    pub async fn delete(&self, path: &str) -> Result<()> {
        let answer = self.send(Method::DELETE, path, None).await?;
        if answer.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        checked(answer).map(drop)
    }

    /// The names of the files in a folder, which ends with a slash.
    pub async fn names(&self, folder: &str) -> Result<Vec<String>> {
        let Some(answer) = self.read(folder).await? else {
            return Ok(Vec::new());
        };
        let objects: Vec<Object> =
            serde_json::from_slice(&answer).context("the storage answers something unexpected")?;
        Ok(objects
            .into_iter()
            .map(|object| object.object_name)
            .collect())
    }
}

fn checked(answer: Response) -> Result<Response> {
    let status = answer.status();
    ensure!(
        status != StatusCode::UNAUTHORIZED,
        "the storage does not accept the password"
    );
    ensure!(status.is_success(), "the storage answers {status}");
    Ok(answer)
}
