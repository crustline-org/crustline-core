//! Serves HTTP over TLS, with limits against connections that do nothing.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::HttpBody;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Router};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;

use crate::files;
use crate::progress::Progress;
pub use crate::senders::SenderLimits;
use crate::senders::{Place, Senders};
use crate::tls::Certificate;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// For requests that are under way when the server stops.
const FAREWELL: Duration = Duration::from_secs(5);

/// How often idle senders are forgotten.
const CLEANING: Duration = Duration::from_secs(10);
/// A request costs one more for each of these parts of its body, in bytes.
const COST_UNIT: u64 = 4096;
/// The most that one request costs. A large file is not much work.
const MAX_COST: u64 = 100;

#[derive(Clone, Copy)]
pub struct Limits {
    /// Connections at the same time. A further one takes the place of the
    /// oldest one from the network that has the most.
    pub connections: usize,
    /// After this time, a connection takes no more requests and ends with the
    /// last transfer. The other side can open a new one.
    pub lifetime: Duration,
    pub sender: SenderLimits,
    /// After its lifetime, a connection ends when a transfer makes no progress
    /// for this long.
    pub stall: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connections: 1024,
            lifetime: Duration::from_secs(5 * 60),
            sender: SenderLimits::default(),
            stall: Duration::from_secs(10),
        }
    }
}

/// Who has opened the connection of a request. [`serve`] adds it to every one.
#[derive(Clone, Copy, Debug)]
pub struct Sender(pub IpAddr);

/// Serves until `stop` completes, then ends the open requests.
pub async fn serve(
    listener: TcpListener,
    certificate: Certificate,
    router: Router,
    limits: Limits,
    stop: impl Future<Output = ()>,
) {
    let slots = Arc::new(Semaphore::new(limits.connections.min(files::allow_many())));
    let (stopping, stopped) = watch::channel(());
    let senders = Senders::new(limits.sender);
    let mut cleaning = tokio::time::interval(CLEANING);
    let mut connections = JoinSet::new();
    tokio::pin!(stop);
    loop {
        let result = tokio::select! {
            accepted = listener.accept() => accepted,
            Some(_) = connections.join_next() => continue,
            _ = cleaning.tick() => {
                senders.forget_idle(Instant::now());
                continue;
            }
            () = &mut stop => break,
        };
        let (stream, address) = match result {
            Ok(accepted) => accepted,
            Err(error) => {
                // Such as too many open files, which passes.
                eprintln!("cannot accept a connection: {error}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let Some(place) = senders.connect(address.ip(), Instant::now()) else {
            continue;
        };
        let slot = match slots.clone().try_acquire_owned() {
            Ok(slot) => Ok(slot),
            Err(_) => {
                senders.make_room();
                slots.clone().acquire_owned().await
            }
        };
        let closed = place.closed();
        let certificate = certificate.clone();
        let router = router
            .clone()
            .layer(Extension(Sender(address.ip().to_canonical())))
            .layer(from_fn_with_state(Arc::new(place), limit_requests));
        let mut stopped = stopped.clone();
        connections.spawn(async move {
            // Fails when the sender is dropped.
            let stop = async { drop(stopped.changed().await) };
            tokio::select! {
                () = serve_connection(stream, &certificate, router, limits, stop) => {}
                () = closed.notified() => {}
            }
            drop(slot);
        });
    }
    drop(stopping);
    drop(listener);
    let farewell = async { while connections.join_next().await.is_some() {} };
    let _ = tokio::time::timeout(2 * FAREWELL, farewell).await;
}

async fn limit_requests(State(place): State<Arc<Place>>, request: Request, next: Next) -> Response {
    // A body of unknown size may be a large one.
    let size = request.body().size_hint().upper().unwrap_or(u64::MAX);
    let cost = (1 + size / COST_UNIT).min(MAX_COST);
    if place.spend(cost as u32, Instant::now()) {
        next.run(request).await
    } else {
        let wait = [(header::RETRY_AFTER, "1")];
        (StatusCode::TOO_MANY_REQUESTS, wait, "rate_limited").into_response()
    }
}

/// What goes wrong here concerns only the other side.
async fn serve_connection(
    stream: TcpStream,
    certificate: &Certificate,
    router: Router,
    limits: Limits,
    stop: impl Future<Output = ()>,
) {
    let handshake = certificate.accept(stream);
    let Ok(Ok(stream)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await else {
        return;
    };
    let builder = Builder::new(TokioExecutor::new());
    let service = TowerToHyperService::new(router);
    let progress = Progress::default();
    let stream = TokioIo::new(progress.watch(stream));
    let connection = builder.serve_connection(stream, service);
    tokio::pin!(connection, stop);
    tokio::select! {
        _ = connection.as_mut() => return,
        () = &mut stop => connection.as_mut().graceful_shutdown(),
        () = tokio::time::sleep(limits.lifetime) => {
            connection.as_mut().graceful_shutdown();
            tokio::select! {
                _ = connection.as_mut() => return,
                () = progress.stalled(limits.stall) => return,
                () = &mut stop => {}
            }
        }
    }
    let _ = tokio::time::timeout(FAREWELL, connection).await;
}
