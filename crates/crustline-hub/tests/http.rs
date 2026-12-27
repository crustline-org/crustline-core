mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use common::{NET, NOW, Server};
use crustline_core::announcement::Announcement;
use crustline_core::cbor::{self, Value};
use crustline_core::record::Record;
use crustline_hub::http::{Hub, router};
use crustline_hub::store::Store;
use http_body_util::BodyExt;
use tower::ServiceExt;

struct TestHub {
    router: axum::Router,
    clock: Arc<AtomicU64>,
}

impl TestHub {
    fn new() -> Self {
        let clock = Arc::new(AtomicU64::new(NOW));
        let reading = clock.clone();
        let hub = Hub::new(Store::in_memory(NET).unwrap(), move || {
            reading.load(Ordering::Relaxed)
        });
        Self {
            router: router(Arc::new(hub)),
            clock,
        }
    }

    async fn send(&self, request: Request<Body>) -> Response {
        self.router.clone().oneshot(request).await.unwrap()
    }

    async fn post(&self, body: Vec<u8>) -> Response {
        let request = Request::post("/crustline/v1/records")
            .header("content-type", "application/cbor")
            .body(body.into())
            .unwrap();
        self.send(request).await
    }

    async fn publish(&self, records: &[&Record]) -> Value {
        let wires = records.iter().map(|record| record.wire().to_vec());
        let response = self.post(batch(wires)).await;
        assert_eq!(response.status(), StatusCode::OK);
        read(response).await
    }

    async fn get(&self, path: &str) -> Response {
        self.send(Request::get(path).body(Body::empty()).unwrap())
            .await
    }
}

fn batch(wires: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
    cbor::encode(&Value::Array(wires.into_iter().map(Value::Bytes).collect()))
}

async fn read(response: Response) -> Value {
    assert_eq!(response.headers()["content-type"], "application/cbor");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    cbor::decode(&bytes).unwrap()
}

fn texts(items: &[&str]) -> Value {
    Value::Array(items.iter().copied().map(Value::text).collect())
}

fn bytes(record: &Record) -> Value {
    Value::Bytes(record.wire().to_vec())
}

fn map<const N: usize>(entries: [(u64, Value); N]) -> Value {
    Value::Map(entries.map(|(key, value)| (Value::Uint(key), value)).into())
}

fn id_path(server: &Server) -> String {
    format!("/crustline/v1/id/{}", hex::encode(server.id().0))
}

fn records_path(server: &Server) -> String {
    let id = hex::encode(server.id().0);
    format!("/crustline/v1/records/server.announce/{id}")
}

#[tokio::test]
async fn published_records_can_be_read_back_unchanged() {
    let hub = TestHub::new();
    let server = Server::new(1);
    let (inception, delegation) = (server.inception(), server.delegation());
    let record = server.announce(NOW, "one");
    let unknown = Server::new(2).announce(NOW, "two");
    let results = hub
        .publish(&[&inception, &delegation, &record, &record, &unknown])
        .await;
    let expected = ["accepted", "accepted", "accepted", "duplicate", "bad_chain"];
    assert_eq!(results, texts(&expected));

    let identity = read(hub.get(&id_path(&server)).await).await;
    let expected = map([
        (0, bytes(&inception)),
        (1, Value::Array(vec![bytes(&delegation)])),
        (2, Value::Bool(false)),
    ]);
    assert_eq!(identity, expected);

    let page = read(hub.get(&records_path(&server)).await).await;
    let expected = map([(0, Value::Array(vec![bytes(&record)])), (1, Value::Null)]);
    assert_eq!(page, expected);
}

#[tokio::test]
async fn pages_continue_after_a_tag() {
    let hub = TestHub::new();
    let server = Server::new(1);
    hub.publish(&[&server.inception(), &server.delegation()])
        .await;
    let mut published = Vec::new();
    for tag in 0..12_u8 {
        let mut draft = server.draft(NOW, &"x".repeat(1500));
        draft.tag = vec![tag];
        published.push(draft.sign(&server.key).unwrap());
    }
    hub.publish(&published.iter().collect::<Vec<_>>()).await;

    let mut found = Vec::new();
    let mut path = records_path(&server);
    for _ in 0..3 {
        let Value::Map(page) = read(hub.get(&path).await).await else {
            panic!("a page is a map");
        };
        let [(_, Value::Array(wires)), (_, next)] = &page[..] else {
            panic!("a page has two fields");
        };
        found.extend(wires.clone());
        match next {
            Value::Bytes(tag) => {
                path = format!("{}?after={}", records_path(&server), hex::encode(tag));
            }
            _ => break,
        }
    }
    assert_eq!(found, published.iter().map(bytes).collect::<Vec<_>>());
}

#[tokio::test]
async fn info_reports_network_time_and_limits() {
    let hub = TestHub::new();
    let expected = |now| {
        map([
            (0, Value::Bytes(NET.0.to_vec())),
            (1, Value::Uint(now)),
            (2, Value::Uint(64)),
            (3, Value::text("ok")),
            (4, Value::Null),
        ])
    };
    assert_eq!(
        read(hub.get("/crustline/v1/info").await).await,
        expected(NOW)
    );
    hub.clock.store(NOW - 1, Ordering::Relaxed);
    assert_eq!(
        read(hub.get("/crustline/v1/info").await).await,
        expected(NOW)
    );
}

#[tokio::test]
async fn the_clock_decides_what_is_served() {
    let hub = TestHub::new();
    let server = Server::new(1);
    let record = server.announce(NOW, "one");
    hub.publish(&[&server.inception(), &server.delegation(), &record])
        .await;
    hub.clock.store(record.expires(), Ordering::Relaxed);
    let page = read(hub.get(&records_path(&server)).await).await;
    assert_eq!(page, map([(0, Value::Array(vec![])), (1, Value::Null)]));
    assert_eq!(hub.publish(&[&record]).await, texts(&["expired"]));
}

#[tokio::test]
async fn malformed_requests_are_refused() {
    let hub = TestHub::new();
    let not_a_list = cbor::encode(&Value::Null);
    let not_bytes = cbor::encode(&Value::Array(vec![Value::Uint(1)]));
    let too_many = batch(vec![vec![0]; 65]);
    let too_long = vec![0; 1024 * 1024];
    for (body, status) in [
        (Vec::new(), StatusCode::BAD_REQUEST),
        (not_a_list, StatusCode::BAD_REQUEST),
        (not_bytes, StatusCode::BAD_REQUEST),
        (batch([]), StatusCode::BAD_REQUEST),
        (too_many, StatusCode::BAD_REQUEST),
        (too_long, StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        assert_eq!(hub.post(body).await.status(), status);
    }
    let server = Server::new(1);
    let unknown = hub.get(&id_path(&server)).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    for path in [
        "/crustline/v1/id/00".to_owned(),
        "/crustline/v1/id/zz".to_owned(),
        format!("{}?after=x", records_path(&server)),
        "/crustline/v1/sync/log?since=00:1".to_owned(),
        format!("/crustline/v1/sync/log?since={}:-1", "00".repeat(16)),
        "/crustline/v1/sync/heads?after=1".to_owned(),
        "/crustline/v1/sync/heads?after=256:1".to_owned(),
        format!("/crustline/v1/sync/heads?after=1:{}", u64::MAX),
        format!("/crustline/v1/servers?after={}", u64::MAX),
    ] {
        let response = hub.get(&path).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
    }
}

#[tokio::test]
async fn the_largest_permitted_batch_fits() {
    let hub = TestHub::new();
    let response = hub.post(batch(vec![vec![0xff; 8193]; 64])).await;
    assert_eq!(read(response).await, texts(&["too_large"; 64]));
}

#[tokio::test]
async fn the_catalog_carries_the_identity_of_each_server() {
    let hub = TestHub::new();
    let server = Server::new(1);
    let mut draft = server.draft(NOW, "");
    draft.tag = b"chess".to_vec();
    draft.body = Announcement {
        name: "A server".into(),
        game: "chess".into(),
        endpoints: Vec::new(),
        players: 0,
        max_players: 8,
        queue: 0,
        compat: None,
        about: Default::default(),
        project: None,
        has_join_screen: false,
    }
    .to_body();
    let records = [
        server.inception(),
        server.delegation(),
        draft.sign(&server.key).unwrap(),
    ];
    hub.publish(&records.iter().collect::<Vec<_>>()).await;
    let entry = Value::Array(records.iter().map(bytes).collect());
    for (query, expected) in [
        ("", vec![entry.clone()]),
        ("?game=chess", vec![entry]),
        ("?game=go", vec![]),
    ] {
        let page = read(hub.get(&format!("/crustline/v1/servers{query}")).await).await;
        assert_eq!(
            page,
            map([(0, Value::Array(expected)), (1, Value::Null)]),
            "{query}"
        );
    }
}

#[tokio::test]
async fn a_picture_is_asked_for_sent_and_shown() {
    let hub = TestHub::new();
    let (server, picture) = (Server::new(1), common::picture(1, 100));
    let hash = Value::Bytes(picture.hash().0.into());
    let send = |path: &str, body: Value| {
        let request = Request::post(format!("/crustline/v1/{path}"));
        hub.send(request.body(cbor::encode(&body).into()).unwrap())
    };
    let wanted = || send("pictures/wanted", Value::Array(vec![hash.clone()]));
    let file = || send("pictures", Value::Bytes(picture.bytes().into()));
    let path = format!("/crustline/v1/pictures/{}", hex::encode(picture.hash().0));

    assert_eq!(read(wanted().await).await, Value::Array(vec![]));
    assert_eq!(read(file().await).await, Value::text("unwanted"));
    let record = server.announce_picture(NOW, "org.example.game", &picture);
    hub.publish(&[&server.inception(), &server.delegation(), &record])
        .await;
    assert_eq!(read(wanted().await).await, Value::Array(vec![hash.clone()]));
    assert_eq!(hub.get(&path).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(read(file().await).await, Value::text("accepted"));
    assert_eq!(read(wanted().await).await, Value::Array(vec![]));

    let response = hub.get(&path).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body, picture.bytes());

    for body in [Value::Bytes(b"<script>".into()), Value::Null] {
        let response = send("pictures", body).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let response = hub.get("/crustline/v1/pictures/zz").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}
