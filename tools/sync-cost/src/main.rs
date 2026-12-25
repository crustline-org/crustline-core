//! Check K-6 of the roadmap: what it costs to synchronize 10,000 servers.
//!
//! Starts two real Hubs. The second one reads the first one through a proxy
//! that counts bytes. They speak HTTP without TLS, so that the numbers do not
//! depend on it. See the README for the use and the results.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use crustline_core::cbor::{self, Value};
use crustline_core::identity::{NewDelegation, RootKeys};
use crustline_core::phrase::Entropy;
use crustline_core::record::{Draft, Network, Record, Signer};
use crustline_core::signature::PublicKey;
use crustline_hub::client::HttpPeer;
use crustline_hub::http::MAX_BATCH;
use crustline_hub::store::Header;
use crustline_hub::sync::Peer;
use crustline_net::hub::HubConnector;
use crustline_net::identity::{LocalIdentity, new_entropy};
use ed25519_dalek::SigningKey;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};

const NETWORK: Network = Network(*b"sync-k6\0");
const SERVERS: usize = 10_000;
/// Servers announce themselves every 5 minutes and Hubs read every minute, so
/// a fifth of the announcements is new each time.
const RENEWED: usize = SERVERS / 5;
const PATIENCE: Duration = Duration::from_secs(120);

#[tokio::main]
async fn main() -> Result<()> {
    let program = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .context("usage: crustline-sync-cost <path of crustline-hub>")?;
    let dir = tempfile::tempdir()?;
    let mut servers = (0..SERVERS).map(Server::new).collect::<Vec<_>>();

    let a = RunningHub::start(&program, &dir.path().join("a.db"), None).await?;
    let start = Instant::now();
    let mut records = Vec::new();
    for server in &mut servers {
        records.extend([server.inception(), server.delegation(), server.announce()?]);
    }
    println!(
        "signed {} records in {:.1?}",
        records.len(),
        start.elapsed()
    );
    let size = records.iter().map(|record| record.wire().len());
    println!("all records: {}", bytes(size.sum::<usize>() as u64));
    let start = Instant::now();
    a.publish(&records).await?;
    println!(
        "published them to the first Hub in {:.1?}\n",
        start.elapsed()
    );

    let meter = Arc::new(Meter::default());
    let proxy = start_proxy(&a.address, meter.clone()).await?;
    println!("| Event | Time | Received | Sent |\n|---|---|---|---|");

    let b_path = dir.path().join("b.db");
    let start = Instant::now();
    let b = RunningHub::start(&program, &b_path, Some(&proxy)).await?;
    let mut expected = 2 * SERVERS as u64;
    b.wait_for(expected).await?;
    meter.report("First comparison, everything is missing", start);

    meter.settle().await;
    let start = Instant::now();
    tokio::time::sleep(Duration::from_secs(10)).await;
    meter.report("Ten readings without changes", start);

    let mut renewed = Vec::new();
    for server in &mut servers[..RENEWED] {
        renewed.push(server.announce()?);
    }
    let start = Instant::now();
    a.publish(&renewed).await?;
    expected += RENEWED as u64;
    b.wait_for(expected).await?;
    meter.report("One minute of new announcements, with publishing", start);

    meter.settle().await;
    let start = Instant::now();
    let through_proxy = HttpPeer::new(proxy.parse()?, NETWORK);
    let in_a = list(&through_proxy).await?;
    meter.report("List of all headers, nothing is missing", start);
    ensure!(in_a.len() == 2 * SERVERS, "a header is missing");
    ensure!(in_a == list(&b.peer).await?, "the Hubs differ");

    // The process was killed, so the second Hub does not trust its cursors.
    drop(b);
    tokio::time::sleep(Duration::from_millis(200)).await;
    meter.settle().await;
    let mut renewed = Vec::new();
    for server in &mut servers[RENEWED..2 * RENEWED] {
        renewed.push(server.announce()?);
    }
    a.publish(&renewed).await?;
    let start = Instant::now();
    let b = RunningHub::start(&program, &b_path, Some(&proxy)).await?;
    expected += RENEWED as u64;
    b.wait_for(expected).await?;
    meter.report("Return after a crash, a minute missed", start);
    ensure!(
        list(&a.peer).await? == list(&b.peer).await?,
        "the Hubs differ after the return"
    );
    println!("\nBoth Hubs hold the same {} records.", in_a.len());
    Ok(())
}

struct Server {
    root: RootKeys,
    key: SigningKey,
    generation: u64,
    ts: u64,
}

impl Server {
    fn new(index: usize) -> Self {
        let mut seed = [0; 32];
        seed[..8].copy_from_slice(&(index as u64).to_be_bytes());
        Self {
            root: RootKeys::derive(&Entropy::new(seed), 0),
            key: SigningKey::from_bytes(&seed),
            generation: now() / 1000,
            ts: 0,
        }
    }

    fn inception(&self) -> Record {
        self.root.inception(NETWORK)
    }

    fn delegation(&self) -> Record {
        let delegation = NewDelegation {
            slot: "node".into(),
            generation: self.generation,
            key: Some(PublicKey::ed25519(&self.key.verifying_key())),
            caps: vec!["announce".into()],
            not_before: self.generation,
            not_after: self.generation + 90 * 86_400,
        };
        self.root
            .delegate(NETWORK, self.generation * 1000, &delegation)
            .expect("the delegation is valid")
    }

    fn announce(&mut self) -> Result<Record> {
        self.ts = now().max(self.ts + 1);
        // About as much as a real announcement: addresses, name, game,
        // version, map and player counts.
        let body = "x".repeat(250);
        let draft = Draft {
            network: NETWORK,
            kind: "server.announce".into(),
            subject: self.inception().subject_id(),
            tag: b"org.example.game".to_vec(),
            ts: self.ts,
            expires: self.ts + 15 * 60_000,
            deleted: false,
            signer: Signer::Slot {
                slot: "node".into(),
                generation: self.generation,
            },
            must: Vec::new(),
            body: Value::Map(vec![(Value::Uint(0), Value::text(body))]),
        };
        draft
            .sign(&self.key)
            .ok()
            .context("the announcement is valid")
    }
}

fn now() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// Stops when dropped, without a chance to save anything.
struct RunningHub {
    _process: Child,
    address: String,
    peer: HttpPeer,
}

impl RunningHub {
    async fn start(program: &Path, database: &Path, neighbour: Option<&str>) -> Result<Self> {
        let identity = database.with_extension("identity");
        if !identity.exists() {
            LocalIdentity::create(&identity, NETWORK, &new_entropy()?, now())?;
        }
        let mut command = Command::new(program);
        command
            .arg("--database")
            .arg(database)
            .args(["--listen", "127.0.0.1:0", "--sync-interval", "1"])
            .arg("--identity")
            .arg(&identity)
            .arg("--plain-http")
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        if let Some(neighbour) = neighbour {
            command.args(["--peer", neighbour]);
        }
        let mut process = command.spawn().context("cannot start the Hub")?;
        let output = process.stdout.take().context("the output is captured")?;
        let line = BufReader::new(output).lines().next_line().await?;
        let address = line
            .as_deref()
            .and_then(|line| line.strip_prefix("listening on "))
            .context("the Hub did not start")?
            .to_owned();
        Ok(Self {
            _process: process,
            peer: HttpPeer::new(address.parse()?, NETWORK),
            address,
        })
    }

    async fn publish(&self, records: &[Record]) -> Result<()> {
        let hub = HubConnector::new(self.address.parse()?, NETWORK);
        for batch in records.chunks(MAX_BATCH) {
            let wires = batch
                .iter()
                .map(|record| Value::Bytes(record.wire().to_vec()));
            let body = cbor::encode(&Value::Array(wires.collect()));
            let answer = hub.post("records", body).await?;
            let accepted = vec![Value::text("accepted"); batch.len()];
            ensure!(
                answer == Some(cbor::encode(&Value::Array(accepted))),
                "the Hub refused a record"
            );
        }
        Ok(())
    }

    /// Waits until the Hub has made so many changes.
    async fn wait_for(&self, changes: u64) -> Result<()> {
        let start = Instant::now();
        while self.peer.log(None).await?.position.pos < changes {
            ensure!(start.elapsed() < PATIENCE, "the records do not arrive");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }
}

/// All headers of a Hub, in an order that does not depend on the Hub.
async fn list(peer: &HttpPeer) -> Result<Vec<Header>> {
    let mut headers = Vec::new();
    let mut after = None;
    loop {
        let page = peer.heads(after).await?;
        headers.extend(page.headers);
        after = page.next;
        if after.is_none() {
            headers.sort_by_key(|header| header.hash);
            return Ok(headers);
        }
    }
}

/// Counts bytes from the view of the reading Hub, including HTTP but not TCP.
#[derive(Default)]
struct Meter {
    received: AtomicU64,
    sent: AtomicU64,
}

impl Meter {
    /// Prints a row and starts again from zero.
    fn report(&self, event: &str, start: Instant) {
        println!(
            "| {event} | {:.1} s | {} | {} |",
            start.elapsed().as_secs_f64(),
            bytes(self.received.swap(0, Ordering::Relaxed)),
            bytes(self.sent.swap(0, Ordering::Relaxed)),
        );
    }

    /// Lets a reading that is under way come to its end and forgets it.
    async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(500)).await;
        self.received.store(0, Ordering::Relaxed);
        self.sent.store(0, Ordering::Relaxed);
    }
}

fn bytes(count: u64) -> String {
    match count {
        0..10_000 => format!("{count} B"),
        10_000..1_000_000 => format!("{:.0} kB", count as f64 / 1e3),
        _ => format!("{:.2} MB", count as f64 / 1e6),
    }
}

async fn start_proxy(target: &str, meter: Arc<Meter>) -> Result<String> {
    let target = target
        .strip_prefix("http://")
        .context("the address has no scheme")?
        .to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = format!("http://{}", listener.local_addr()?);
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let Ok(server) = TcpStream::connect(&target).await else {
                continue;
            };
            let _ = client.set_nodelay(true);
            let _ = server.set_nodelay(true);
            let (from_client, to_client) = client.into_split();
            let (from_server, to_server) = server.into_split();
            let up = meter.clone();
            tokio::spawn(async move { copy(from_client, to_server, &up.sent).await });
            let down = meter.clone();
            tokio::spawn(async move { copy(from_server, to_client, &down.received).await });
        }
    });
    Ok(address)
}

async fn copy(mut from: OwnedReadHalf, mut to: OwnedWriteHalf, count: &AtomicU64) {
    let mut buffer = vec![0; 64 * 1024];
    while let Ok(length @ 1..) = from.read(&mut buffer).await {
        count.fetch_add(length as u64, Ordering::Relaxed);
        if to.write_all(&buffer[..length]).await.is_err() {
            break;
        }
    }
}
