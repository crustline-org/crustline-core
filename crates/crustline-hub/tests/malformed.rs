//! Random damage to everything that a Hub reads from strangers.
//!
//! The damage is the same in every run. For a longer search, set
//! `CRUSTLINE_ROUNDS` and `CRUSTLINE_SEED`.

mod common;

use std::sync::{Arc, Mutex};

use anyhow::Result;
use axum::body::Body;
use axum::http::Request;
use common::{NET, NOW, Server};
use crustline_core::announcement::{Announcement, Endpoint, Kind, Purpose, Transport};
use crustline_core::cbor::{self, Value};
use crustline_core::record::{Record, RecordHash};
use crustline_core::verifier::Verifier;
use crustline_hub::http::{Hub, router};
use crustline_hub::store::{Header, HeadsPage, LogPage, Position, Scope, Store};
use crustline_hub::sync::{Peer, pull};
use crustline_hub::wire;
use tower::ServiceExt;

fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |text| text.parse().unwrap())
}

/// xorshift64
struct Random(u64);

impl Random {
    fn new() -> Self {
        Self(setting("CRUSTLINE_SEED", 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    /// Changes a few bytes, or cuts, repeats or joins parts.
    fn damage(&mut self, samples: &[Vec<u8>]) -> Vec<u8> {
        const EDGES: [u8; 12] = [
            0x00, 0x17, 0x18, 0x1b, 0x3b, 0x5b, 0x7f, 0x80, 0x9f, 0xbb, 0xf6, 0xff,
        ];
        let mut bytes = self.pick(samples).clone();
        for _ in 0..=self.below(4) {
            if bytes.is_empty() {
                break;
            }
            let at = self.below(bytes.len());
            match self.below(7) {
                0 => bytes[at] ^= 1 << self.below(8),
                1 => bytes[at] = *self.pick(&EDGES),
                2 => bytes[at] = self.next() as u8,
                3 => bytes.truncate(at),
                4 => {
                    let end = at + self.below(bytes.len() - at);
                    let part = bytes[at..end].to_vec();
                    bytes.splice(at..at, part);
                }
                5 => {
                    let other = self.pick(samples);
                    let from = self.below(other.len());
                    bytes.splice(at.., other[from..].iter().copied());
                }
                _ => {
                    let length = self.below(9).min(bytes.len() - at);
                    bytes[at..at + length].fill(0xff);
                }
            }
        }
        bytes
    }

    /// Damages a value without breaking its encoding.
    fn distort(&mut self, value: &mut Value) {
        match value {
            Value::Array(items) if !items.is_empty() && self.below(8) > 0 => {
                let at = self.below(items.len());
                self.distort(&mut items[at]);
            }
            Value::Map(entries) if !entries.is_empty() && self.below(8) > 0 => {
                let at = self.below(entries.len());
                self.distort(&mut entries[at].1);
            }
            Value::Bytes(bytes) if !bytes.is_empty() && self.below(2) > 0 => {
                // Records and hashes are inside byte strings.
                match cbor::decode(bytes) {
                    Ok(mut inner) if self.below(4) > 0 => {
                        self.distort(&mut inner);
                        *bytes = cbor::encode(&inner);
                    }
                    _ => {
                        let at = self.below(bytes.len());
                        bytes[at] ^= 1 << self.below(8);
                    }
                }
            }
            _ => {
                *value = match self.below(9) {
                    0 => Value::Null,
                    1 => Value::Bool(self.below(2) == 0),
                    2 => Value::Uint(u64::MAX),
                    3 => Value::Uint(self.next() >> self.below(64)),
                    4 => Value::Negative(-1),
                    5 => Value::Bytes(vec![0; self.below(70)]),
                    6 => Value::text("x".repeat(self.below(70))),
                    7 => Value::Array(Vec::new()),
                    _ => Value::Map(Vec::new()),
                }
            }
        }
    }
}

/// An announcement that belongs into the catalog.
fn announce(server: &Server, ts: u64, name: &str) -> Record {
    let endpoint = Endpoint {
        kind: Kind::Direct,
        purpose: Purpose::Node,
        transport: Transport::Tcp,
        host: "192.0.2.1".into(),
        port: 7443,
        priority: 0,
    };
    let announcement = Announcement {
        name: name.into(),
        game: String::new(),
        endpoints: vec![endpoint],
        players: 1,
        max_players: 2,
        queue: 0,
        compat: None,
        about: Default::default(),
        project: None,
        has_join_screen: false,
    };
    let mut draft = server.draft(ts, name);
    draft.body = announcement.to_body();
    draft.sign(&server.key).unwrap()
}

fn records() -> Vec<Record> {
    let mut records = Vec::new();
    for seed in 1..=3 {
        let server = Server::new(seed);
        records.extend([server.inception(), server.delegation()]);
        for (ts, name) in [(NOW, "a"), (NOW, "b"), (NOW + 1, "c")] {
            records.push(announce(&server, ts, name));
        }
        let mut deletion = server.draft(NOW + 2, "");
        deletion.deleted = true;
        deletion.body = Value::Map(Vec::new());
        records.push(deletion.sign(&server.key).unwrap());
    }
    records
}

fn wires(records: &[Record]) -> Vec<Vec<u8>> {
    records.iter().map(|record| record.wire().into()).collect()
}

/// Pages and answers of a Hub that has these records.
fn messages(records: &[Record]) -> Vec<Vec<u8>> {
    let mut store = Store::in_memory(NET).unwrap();
    let origin = Position {
        log_id: store
            .log_page(None, &Scope::default(), NOW)
            .unwrap()
            .position
            .log_id,
        pos: 0,
    };
    store
        .publish(&records.iter().map(Record::wire).collect::<Vec<_>>(), NOW)
        .unwrap();
    let hashes: Vec<_> = records.iter().take(8).map(Record::hash).collect();
    let answers = store.fetch(&hashes, NOW).unwrap();
    [
        wire::write_log(
            &store
                .log_page(Some(origin), &Scope::default(), NOW)
                .unwrap(),
        ),
        wire::write_heads(&store.heads_page(None, &Scope::default(), NOW).unwrap()),
        wire::write_hashes(&hashes),
        wire::write_answers(answers),
        Value::Array(wires(records).into_iter().map(Value::Bytes).collect()),
    ]
    .iter()
    .map(cbor::encode)
    .collect()
}

#[test]
fn damaged_records_are_refused() {
    let mut random = Random::new();
    let records = records();
    let samples = wires(&records);
    let mut verifier = Verifier::new(NET);
    for wire in &samples {
        // Two records of one moment are both valid here.
        verifier.process(wire, NOW).unwrap();
    }
    for _ in 0..setting("CRUSTLINE_ROUNDS", 5_000) {
        let wire = if random.below(2) == 0 {
            random.damage(&samples)
        } else {
            let mut value = cbor::decode(random.pick(&samples)).unwrap();
            random.distort(&mut value);
            cbor::encode(&value)
        };
        if let Ok(value) = cbor::decode(&wire) {
            assert_eq!(cbor::encode(&value), wire);
        }
        let result = verifier.process(&wire, NOW);
        if let Ok(record) = &result {
            let _ = Announcement::from_record(record);
        }
        assert!(result.is_err() || samples.contains(&wire), "{wire:02x?}");
    }
}

#[test]
fn damaged_messages_cause_no_failure() {
    let mut random = Random::new();
    let samples = messages(&records());
    for _ in 0..setting("CRUSTLINE_ROUNDS", 5_000) {
        let body = random.damage(&samples);
        // What is understood has to survive the way back.
        if let Some(page) = wire::read_log(&body) {
            assert_eq!(cbor::encode(&wire::write_log(&page)), body);
        }
        if let Some(page) = wire::read_heads(&body) {
            assert_eq!(cbor::encode(&wire::write_heads(&page)), body);
        }
        if let Some(hashes) = wire::read_hashes(&body) {
            assert_eq!(cbor::encode(&wire::write_hashes(&hashes)), body);
        }
        if let Some(answers) = wire::read_answers(&body) {
            assert_eq!(cbor::encode(&wire::write_answers(answers)), body);
        }
        let _ = wire::read_network(&body);
    }
}

/// A request is answered or refused, but it never makes the Hub fail.
#[tokio::test]
async fn damaged_requests_cause_no_failure() {
    let mut random = Random::new();
    let records = records();
    let hub = Arc::new(Hub::new(Store::in_memory(NET).unwrap(), || NOW));
    let app = router(hub);
    let id = hex::encode(records[0].subject_id().0);
    let samples = messages(&records);
    let numbers = [
        "0",
        "1",
        "-1",
        "18446744073709551615",
        "9223372036854775808",
        "",
        "x",
    ];
    for _ in 0..setting("CRUSTLINE_ROUNDS", 5_000) / 5 {
        let (a, b) = (*random.pick(&numbers), *random.pick(&numbers));
        let log_id = "00".repeat(16);
        let request = match random.below(10) {
            0..3 => {
                let path = *random.pick(&["records", "sync/fetch"]);
                Request::post(format!("/crustline/v1/{path}"))
                    .body(Body::from(random.damage(&samples)))
            }
            kind => {
                let path = match kind {
                    3 => format!("servers?after={a}&game={b}"),
                    4 => format!("sync/log?since={log_id}:{a}"),
                    5 => format!("sync/heads?after={a}:{b}"),
                    6 => format!("sync/log?games={a}&since={log_id}:{b}"),
                    7 => format!("sync/heads?games={a},{b}"),
                    8 => format!("records/{a}/{id}?after={b}"),
                    _ => format!("id/{}{a}", &id[a.len().min(64)..]),
                };
                Request::get(format!("/crustline/v1/{path}")).body(Body::empty())
            }
        };
        let request = request.unwrap();
        let uri = request.uri().clone();
        let status = app.clone().oneshot(request).await.unwrap().status();
        assert!(!status.is_server_error(), "{uri}: {status}");
    }
}

/// A neighbour that mixes true and false answers.
struct Liar {
    random: Mutex<Random>,
    records: Vec<Record>,
}

impl Liar {
    fn random<T>(&self, action: impl FnOnce(&mut Random) -> T) -> T {
        action(&mut self.random.lock().unwrap())
    }

    fn headers(&self) -> Vec<Header> {
        self.random(|random| {
            let count = random.below(12);
            let header = |_| {
                let record = random.pick(&self.records);
                let kinds = ["id.delegation", "server.announce", "", "id.inception"];
                Header {
                    kind: match random.below(4) {
                        0 => (*random.pick(&kinds)).into(),
                        _ => record.kind().into(),
                    },
                    subject: random.pick(&self.records).subject_id(),
                    tag: record.tag().into(),
                    generation: *random.pick(&[0, common::GEN, common::GEN + 60, u64::MAX]),
                    ts: *random.pick(&[0, NOW, NOW + 1, NOW + 200_000, u64::MAX]),
                    hash: match random.below(4) {
                        0 => RecordHash([random.next() as u8; 32]),
                        _ => record.hash(),
                    },
                    evidence: random.below(2) == 0,
                }
            };
            (0..count).map(header).collect()
        })
    }

    fn now(&self) -> u64 {
        self.random(|random| *random.pick(&[0, NOW, NOW, NOW, u64::MAX]))
    }
}

impl Peer for Liar {
    async fn scope(&self) -> Result<Scope> {
        let is_partial = self.random(|random| random.below(2) == 0);
        Ok(Scope::new(is_partial.then(|| "other".into())))
    }

    async fn log(&self, since: Option<Position>) -> Result<LogPage> {
        let before = since.map_or(0, |since| since.pos);
        let (reset, more, step) = self.random(|random| {
            let step = random.below(3) as u64;
            (since.is_none(), random.below(2) == 0, step)
        });
        Ok(LogPage {
            now: self.now(),
            position: Position {
                log_id: [1; 16],
                pos: before + step,
            },
            reset,
            more: more && !reset,
            headers: self.headers(),
        })
    }

    async fn heads(&self, after: Option<(u8, u64)>) -> Result<HeadsPage> {
        let next = after.map_or(0, |(_, row)| row + 1);
        Ok(HeadsPage {
            now: self.now(),
            headers: self.headers(),
            next: self.random(|random| (random.below(3) > 0).then_some((0, next))),
        })
    }

    async fn fetch(&self, hashes: Vec<RecordHash>) -> Result<Vec<Vec<Vec<u8>>>> {
        Ok(self.random(|random| {
            let answer = |_| {
                let count = random.below(3);
                let wire = |_| random.pick(&self.records).wire().to_vec();
                (0..count).map(wire).collect()
            };
            hashes.iter().map(answer).collect()
        }))
    }
}

/// Whatever a neighbour answers, the Hub keeps working and stores nothing
/// that a client would refuse.
#[tokio::test]
async fn a_lying_neighbour_does_no_harm() {
    let mut pool = records();
    let mut rotated = Server::new(1);
    rotated.rotate(9);
    pool.extend([rotated.delegation(), announce(&rotated, NOW, "new key")]);
    let mut other = Server::new(2);
    other.key = Server::new(8).key;
    // The slot of the second server is disputed.
    pool.push(other.delegation());
    let honest = Server::new(4);
    let own = [
        honest.inception(),
        honest.delegation(),
        announce(&honest, NOW, "x"),
    ];
    for round in 0..setting("CRUSTLINE_ROUNDS", 5_000) / 50 {
        let mut random = Random::new();
        random.0 = random
            .0
            .wrapping_add(round.wrapping_mul(0x1234_5678_9abc_def1))
            | 1;
        let hub = Arc::new(Hub::new(Store::in_memory(NET).unwrap(), || NOW));
        let wires = wires(&own);
        let publish = move |store: &mut Store, now| {
            store.publish(&wires.iter().map(Vec::as_slice).collect::<Vec<_>>(), now)
        };
        hub.with_store(publish).await.unwrap();
        let liar = Liar {
            random: Mutex::new(random),
            records: pool.clone(),
        };
        for _ in 0..5 {
            if let Err(error) = pull(&hub, "liar", &liar).await {
                let text = format!("{error:#}");
                assert!(text.contains("the neighbour"), "{round}: {text}");
            }
        }
        let page = hub.with_store(|store, now| store.servers(None, 0, now));
        let servers = page.await.unwrap().servers;
        assert!(!servers.is_empty());
        for server in servers {
            let mut verifier = Verifier::new(NET);
            for wire in [server.inception, server.delegation, server.announcement] {
                verifier.process(&wire, NOW).unwrap();
            }
        }
    }
}
