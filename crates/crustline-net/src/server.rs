//! Serves HTTP over TLS, with limits against connections that do nothing.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;

use crate::tls::Certificate;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// For requests that are under way when a connection has to end.
const FAREWELL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub struct Limits {
    /// Connections at the same time. Others wait.
    pub connections: usize,
    /// After this time, a connection takes no more requests. The other side
    /// can open a new one.
    pub lifetime: Duration,
}

/// Serves until `stop` completes, then ends the open requests.
pub async fn serve(
    listener: TcpListener,
    certificate: Certificate,
    router: Router,
    limits: Limits,
    stop: impl Future<Output = ()>,
) {
    let slots = Arc::new(Semaphore::new(limits.connections));
    let (stopping, stopped) = watch::channel(());
    let mut connections = JoinSet::new();
    tokio::pin!(stop);
    loop {
        let accept = async {
            let slot = slots.clone().acquire_owned().await;
            (listener.accept().await, slot)
        };
        let (result, slot) = tokio::select! {
            accepted = accept => accepted,
            Some(_) = connections.join_next() => continue,
            () = &mut stop => break,
        };
        let stream = match result {
            Ok((stream, _)) => stream,
            Err(error) => {
                // Such as too many open files, which passes.
                eprintln!("cannot accept a connection: {error}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let (certificate, router) = (certificate.clone(), router.clone());
        let mut stopped = stopped.clone();
        connections.spawn(async move {
            let end = async {
                tokio::select! {
                    () = tokio::time::sleep(limits.lifetime) => {}
                    // Fails when the sender is dropped.
                    _ = stopped.changed() => {}
                }
            };
            serve_connection(stream, &certificate, router, end).await;
            drop(slot);
        });
    }
    drop(stopping);
    drop(listener);
    let farewell = async { while connections.join_next().await.is_some() {} };
    let _ = tokio::time::timeout(2 * FAREWELL, farewell).await;
}

/// What goes wrong here concerns only the other side.
async fn serve_connection(
    stream: TcpStream,
    certificate: &Certificate,
    router: Router,
    end: impl Future<Output = ()>,
) {
    let handshake = certificate.accept(stream);
    let Ok(Ok(stream)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await else {
        return;
    };
    let builder = Builder::new(TokioExecutor::new());
    let service = TowerToHyperService::new(router);
    let connection = builder.serve_connection(TokioIo::new(stream), service);
    tokio::pin!(connection);
    tokio::select! {
        _ = connection.as_mut() => return,
        () = end => connection.as_mut().graceful_shutdown(),
    }
    let _ = tokio::time::timeout(FAREWELL, connection).await;
}
