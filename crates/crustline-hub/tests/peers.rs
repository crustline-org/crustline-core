//! Hubs that read each other over real connections.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::response::Redirect;
use axum::routing::get;
use common::{NET, NOW, Server};
use crustline_core::cbor::{self, Value};
use crustline_core::record::Record;
use crustline_hub::client::HttpPeer;
use crustline_hub::http::{Hub, router};
use crustline_hub::store::Store;
use crustline_hub::sync::{Peer, pull};
use crustline_net::hub::HubConnector;
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Every signature of a record starts with this.
const LABEL: &[u8] = b"crustline/v1/record\0";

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

/// Signs a record again after adding a field that no version knows yet.
fn with_new_field(record: &Record, key: &SigningKey) -> Vec<u8> {
    let Ok(Value::Map(mut fields)) = cbor::decode(record.payload()) else {
        panic!("a payload is a map");
    };
    fields.push((Value::Uint(11), Value::text("from the future")));
    let payload = cbor::encode(&Value::Map(fields));
    let message = [LABEL, &Sha256::digest(&payload)[..]].concat();
    let signature = key.sign(&message).to_bytes();
    cbor::encode(&Value::Array(vec![
        Value::Bytes(payload),
        Value::Bytes(signature.into()),
    ]))
}

/// Check K-3 of the roadmap: later versions can add fields, types and
/// capabilities without waiting for all Hubs to be updated.
#[tokio::test]
async fn records_of_a_later_version_pass_through_unchanged() {
    let server = Server::new(1);
    let mut new_type = server.draft(NOW, "new type");
    new_type.kind = "server.weather".into();
    let mut new_capability = server.draft(NOW, "new capability");
    new_capability.tag = vec![1];
    new_capability.must = vec!["teleport".into()];
    let sent = [
        with_new_field(&server.announce(NOW, "new field"), &server.key),
        new_capability.sign(&server.key).unwrap().wire().to_vec(),
        new_type.sign(&server.key).unwrap().wire().to_vec(),
    ];

    let (a, b, c) = (new_hub(), new_hub(), new_hub());
    let first = HubConnector::new(listen(router(a.clone())).await.parse().unwrap(), NET);
    let identity = [server.inception(), server.delegation()];
    let identity = identity.iter().map(|record| record.wire().to_vec());
    let records = identity.chain(sent.clone()).map(Value::Bytes).collect();
    let results = first
        .post("records", cbor::encode(&Value::Array(records)))
        .await;
    let accepted = Value::Array(vec![Value::text("accepted"); 5]);
    assert_eq!(cbor::decode(&results.unwrap().unwrap()).unwrap(), accepted);
    pull(&b, "a", &serve(router(a)).await).await.unwrap();
    pull(&c, "b", &serve(router(b)).await).await.unwrap();

    let last = HubConnector::new(listen(router(c)).await.parse().unwrap(), NET);
    let id = hex::encode(server.id().0);
    let mut received = Vec::new();
    for kind in ["server.announce", "server.weather"] {
        let path = format!("records/{kind}/{id}");
        let answer = last.get(&path, &[]).await.unwrap().unwrap();
        let Ok(Value::Map(page)) = cbor::decode(&answer) else {
            panic!("a page is a map");
        };
        let Value::Array(records) = page[0].1.clone() else {
            panic!("a page starts with the records");
        };
        received.extend(records);
    }
    assert_eq!(received, sent.map(Value::Bytes));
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
