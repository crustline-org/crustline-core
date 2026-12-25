//! A plain file server that can also misbehave in the ways a mirror might.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behaviour {
    Honest,
    /// Flips one byte of every release file.
    ChangesFiles,
    /// Sends the first bytes of a release file and then nothing.
    StallsOnFiles,
    /// Never stops sending a release file.
    EndlessFiles,
    /// Never stops sending metadata.
    EndlessMetadata,
    /// Flips one byte of every release description.
    ChangesDescriptions,
    /// Does not have the release descriptions.
    LacksDescriptions,
}

pub struct Server {
    pub url: Url,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    pub async fn start(fixture: &str, behaviour: Behaviour) -> Self {
        let directory = fixtures().join(fixture);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let task = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                tokio::spawn(answer(
                    stream,
                    directory.clone(),
                    behaviour,
                    Arc::clone(&log),
                ));
            }
        });
        Self {
            url: url.parse().unwrap(),
            requests,
            task,
        }
    }

    pub async fn honest(fixture: &str) -> Self {
        Self::start(fixture, Behaviour::Honest).await
    }

    pub fn requested(&self, prefix: &str) -> bool {
        let requests = self.requests.lock().unwrap();
        requests.iter().any(|path| path.starts_with(prefix))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// An address where nothing listens.
pub async fn unreachable() -> Url {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    format!("http://{}/", listener.local_addr().unwrap())
        .parse()
        .unwrap()
}

async fn answer(
    mut stream: TcpStream,
    directory: PathBuf,
    behaviour: Behaviour,
    log: Arc<Mutex<Vec<String>>>,
) {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => request.push(byte),
            Err(_) => return,
        }
    }
    let request = String::from_utf8(request).unwrap();
    let path = request.split(' ').nth(1).unwrap().to_owned();
    log.lock().unwrap().push(path.clone());

    // A client that gives up closes the connection, so write errors are expected.
    let _ = respond(&mut stream, &directory, &path, behaviour).await;
}

async fn respond(
    stream: &mut TcpStream,
    directory: &Path,
    path: &str,
    behaviour: Behaviour,
) -> std::io::Result<()> {
    let is_description = path.starts_with("/targets/") && path.ends_with(".json");
    let is_file = path.starts_with("/targets/") && !is_description;
    let missing = is_description && behaviour == Behaviour::LacksDescriptions;
    let content = std::fs::read(directory.join(&path[1..])).ok();
    let Some(mut body) = content.filter(|_| !missing) else {
        let head = "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        return stream.write_all(head.as_bytes()).await;
    };
    let endless = match behaviour {
        Behaviour::EndlessFiles => is_file,
        Behaviour::EndlessMetadata => path.starts_with("/metadata/"),
        _ => false,
    };
    if endless {
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n")
            .await?;
        loop {
            stream.write_all(&[b' '; 4096]).await?;
        }
    }
    if (is_file && behaviour == Behaviour::ChangesFiles)
        || (is_description && behaviour == Behaviour::ChangesDescriptions)
    {
        body[0] ^= 1;
    }
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    if is_file && behaviour == Behaviour::StallsOnFiles {
        stream.write_all(&body[..5]).await?;
        tokio::time::sleep(Duration::from_secs(600)).await;
    }
    stream.write_all(&body).await
}
