//! Hubs that read each other over real connections.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::response::Redirect;
use axum::routing::get;
use common::{NET, NOW, Server};
use crustline_hub::client::HttpPeer;
use crustline_hub::http::{Hub, router};
use crustline_hub::store::Store;
use crustline_hub::sync::{Peer, pull};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn new_hub() -> Arc<Hub> {
    Arc::new(Hub::new(Store::in_memory(NET).unwrap(), || NOW))
}

async fn listen(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await });
    address
}

async fn serve(router: Router) -> HttpPeer {
    HttpPeer::new(listen(router).await.parse().unwrap(), NET)
}

#[tokio::test]
async fn records_travel_over_http() {
    let (a, b, c) = (new_hub(), new_hub(), new_hub());
    let server = Server::new(1);
    let mut wires = vec![server.inception(), server.delegation()];
    for tag in 0..150_u8 {
        let mut draft = server.draft(NOW, &"x".repeat(1200));
        draft.tag = vec![tag];
        wires.push(draft.sign(&server.key).unwrap());
    }
    let wires: Vec<_> = wires.iter().map(|record| record.wire().to_vec()).collect();
    let peer = serve(router(a.clone())).await;
    assert_eq!(peer.network().await.unwrap(), NET);
    pull(&b, "a", &peer).await.unwrap();
    a.with_store(move |store, now| {
        store.publish(&wires.iter().map(Vec::as_slice).collect::<Vec<_>>(), now)
    })
    .await
    .unwrap();
    pull(&b, "a", &peer).await.unwrap(); // through the log
    pull(&c, "a", &peer).await.unwrap(); // through the list of headers
    let mut contents = Vec::new();
    for hub in [&a, &b, &c] {
        let mut hashes = Vec::new();
        let mut after = None;
        loop {
            let page = hub
                .with_store(move |store, now| store.heads_page(after, now))
                .await
                .unwrap();
            hashes.extend(page.headers.into_iter().map(|header| header.hash));
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        hashes.sort();
        contents.push(hashes);
    }
    assert_eq!(contents[0].len(), 151);
    assert_eq!(contents[0], contents[1]);
    assert_eq!(contents[0], contents[2]);
}

#[tokio::test]
async fn a_neighbour_cannot_redirect() {
    let target = listen(router(new_hub())).await;
    let elsewhere = format!("{target}/crustline/v1/sync/log");
    let answer = move || async move { Redirect::temporary(&elsewhere) };
    let peer = serve(Router::new().route("/crustline/v1/sync/log", get(answer))).await;
    let error = peer.log(None).await.unwrap_err();
    assert!(error.to_string().contains("307"), "{error:#}");
}

/// The answer never ends, so only the size limit can stop it.
#[tokio::test]
async fn an_endless_answer_is_cut_off() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = stream.read(&mut [0; 1024]).await;
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await;
        while stream.write_all(&[0; 4096]).await.is_ok() {}
    });
    let peer = HttpPeer::new(address.parse().unwrap(), NET);
    let result = tokio::time::timeout(Duration::from_secs(10), peer.log(None)).await;
    let error = result.expect("the limit applies soon").unwrap_err();
    assert!(error.to_string().contains("too large"), "{error:#}");
}

#[tokio::test]
async fn a_malformed_answer_is_refused() {
    let peer = serve(Router::new().fallback(|| async { "hello" })).await;
    for error in [
        peer.network().await.map(drop),
        peer.log(None).await.map(drop),
        peer.heads(None).await.map(drop),
        peer.fetch(Vec::new()).await.map(drop),
    ] {
        let error = error.unwrap_err();
        assert!(error.to_string().contains("malformed"), "{error:#}");
    }
}
