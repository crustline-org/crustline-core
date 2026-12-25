//! The connection between two Hubs: counts bytes, adds a delay, and can break.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

const LOG_REQUEST: &[u8] = b"GET /crustline/v1/sync/log";
const HEADS_REQUEST: &[u8] = b"GET /crustline/v1/sync/heads HTTP";

/// One Hub reads another one through this address.
pub struct Link {
    pub address: String,
    state: Arc<State>,
}

struct State {
    /// Where the Hub that is read listens.
    target: Mutex<String>,
    /// For one direction.
    delay: Duration,
    is_open: watch::Sender<bool>,
    received: AtomicU64,
    sent: AtomicU64,
    /// Full lists of headers that were requested.
    comparisons: AtomicU64,
    /// How long the link must have been silent before a request counts as the
    /// start of a new reading, if a comparison is due.
    comparison_due: Mutex<Option<Duration>>,
    last_used: Mutex<Instant>,
}

/// Bytes from the view of the reading Hub, including HTTP but not TCP.
#[derive(Clone, Copy, Default)]
pub struct Traffic {
    pub received: u64,
    pub sent: u64,
    pub comparisons: u64,
}

impl Link {
    pub async fn start(delay: Duration) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = format!("http://{}", listener.local_addr()?);
        let state = Arc::new(State {
            target: Mutex::default(),
            delay,
            is_open: watch::Sender::new(true),
            received: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            comparisons: AtomicU64::new(0),
            comparison_due: Mutex::new(None),
            last_used: Mutex::new(Instant::now()),
        });
        let accepting = state.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                tokio::spawn(connect(accepting.clone(), client));
            }
        });
        Ok(Self { address, state })
    }

    pub fn lead_to(&self, address: &str) {
        let target = address.trim_start_matches("http://");
        target.clone_into(&mut self.state.target.lock().unwrap());
    }

    /// Breaks all connections and refuses new ones, or allows them again.
    pub fn set_open(&self, is_open: bool) {
        self.state.is_open.send_replace(is_open);
    }

    /// Makes the next reading compare all headers, as if the reading Hub did
    /// this regularly: the request for the log loses its cursor, so that the
    /// answer is a reset.
    pub fn compare_next(&self, silence: Duration) {
        *self.state.comparison_due.lock().unwrap() = Some(silence);
    }

    /// Counted since the last call.
    pub fn take_traffic(&self) -> Traffic {
        Traffic {
            received: self.state.received.swap(0, Ordering::Relaxed),
            sent: self.state.sent.swap(0, Ordering::Relaxed),
            comparisons: self.state.comparisons.swap(0, Ordering::Relaxed),
        }
    }
}

impl State {
    /// Looks at bytes on the way to the Hub that is read. The client sends one
    /// request at a time, so a request starts at the start of a chunk.
    fn on_request(&self, chunk: Vec<u8>) -> Vec<u8> {
        self.sent.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        if chunk.starts_with(HEADS_REQUEST) {
            self.comparisons.fetch_add(1, Ordering::Relaxed);
        }
        let silence = self.touch();
        let mut due = self.comparison_due.lock().unwrap();
        // The log is read in pages. Only the first request of a reading may
        // be changed, because a reset in the middle is an error.
        if chunk.starts_with(LOG_REQUEST) && due.is_some_and(|needed| silence >= needed) {
            *due = None;
            return without_query(&chunk);
        }
        chunk
    }

    fn on_answer(&self, chunk: Vec<u8>) -> Vec<u8> {
        let length = chunk.len() as u64;
        self.received.fetch_add(length, Ordering::Relaxed);
        self.touch();
        chunk
    }

    /// Returns how long the link was silent.
    fn touch(&self) -> Duration {
        let mut last_used = self.last_used.lock().unwrap();
        std::mem::replace(&mut *last_used, Instant::now()).elapsed()
    }
}

/// Removes the query from the first line of an HTTP request.
fn without_query(request: &[u8]) -> Vec<u8> {
    let position = |byte| request.iter().position(|&other| other == byte);
    let line_end = position(b'\r').unwrap_or(request.len());
    let Some(start) = position(b'?').filter(|&start| start < line_end) else {
        return request.to_vec();
    };
    let length = request[start..].iter().position(|&byte| byte == b' ');
    let end = start + length.unwrap_or(line_end - start);
    [&request[..start], &request[end..]].concat()
}

async fn connect(state: Arc<State>, client: TcpStream) -> Result<()> {
    let mut is_open = state.is_open.subscribe();
    if !*is_open.borrow_and_update() {
        return Ok(());
    }
    // The handshake of TCP takes one more round trip.
    tokio::time::sleep(2 * state.delay).await;
    let target = state.target.lock().unwrap().clone();
    let server = TcpStream::connect(target).await?;
    client.set_nodelay(true)?;
    server.set_nodelay(true)?;
    let (from_client, to_client) = client.into_split();
    let (from_server, to_server) = server.into_split();
    tokio::select! {
        result = copy(from_client, to_server, state.delay, |chunk| state.on_request(chunk)) => result,
        result = copy(from_server, to_client, state.delay, |chunk| state.on_answer(chunk)) => result,
        changed = is_open.changed() => changed.context("the link is gone"),
    }
}

/// Copies until the end. Every byte arrives later by `delay`, but bytes do not
/// wait for each other.
async fn copy(
    mut from: impl AsyncReadExt + Unpin,
    mut to: impl AsyncWriteExt + Unpin,
    delay: Duration,
    look_at: impl Fn(Vec<u8>) -> Vec<u8>,
) -> Result<()> {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let read = async move {
        let mut buffer = vec![0; 64 * 1024];
        while let Ok(length @ 1..) = from.read(&mut buffer).await {
            let chunk = look_at(buffer[..length].to_vec());
            if sender.send((Instant::now() + delay, chunk)).is_err() {
                break;
            }
        }
    };
    let write = async move {
        while let Some((due, chunk)) = receiver.recv().await {
            // The timer rounds up to a millisecond, even without a delay.
            if !delay.is_zero() {
                tokio::time::sleep_until(due.into()).await;
            }
            to.write_all(&chunk).await?;
        }
        anyhow::Ok(())
    };
    tokio::join!(read, write).1
}

pub fn bytes(count: u64) -> String {
    match count {
        0..10_000 => format!("{count} B"),
        10_000..1_000_000 => format!("{:.0} kB", count as f64 / 1e3),
        _ => format!("{:.2} MB", count as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_only_the_query_of_the_first_line() {
        let request = b"GET /crustline/v1/sync/log?since=00:7 HTTP/1.1\r\nx: a?b\r\n\r\n";
        let expected = b"GET /crustline/v1/sync/log HTTP/1.1\r\nx: a?b\r\n\r\n";
        assert_eq!(without_query(request), expected);
        assert_eq!(without_query(expected), expected);
    }
}
