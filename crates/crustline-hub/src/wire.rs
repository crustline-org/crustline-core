//! The messages that Hubs exchange, in CBOR.
//!
//! Provisional until CRUST-4 is written. The answers of a neighbour are not
//! trusted, so everything that is read is checked for its form.

use crustline_core::cbor::{self, Value};
use crustline_core::record::{Network, RecordHash, SubjectId};

use crate::store::{Header, HeadsPage, LogPage, MAX_FETCH, MAX_HEADERS, Position, Scope, State};

/// The start of the answer to `GET /crustline/v1/info`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub network: Network,
    pub now: u64,
    pub max_batch: u64,
    pub state: State,
    pub scope: Scope,
}

pub(crate) fn map<const N: usize>(values: [Value; N]) -> Value {
    let keys = (0..).map(Value::Uint);
    Value::Map(keys.zip(values).collect())
}

pub(crate) fn byte_strings(items: Vec<Vec<u8>>) -> Value {
    Value::Array(items.into_iter().map(Value::Bytes).collect())
}

pub fn write_info(info: &Info) -> Value {
    map([
        Value::Bytes(info.network.0.into()),
        Value::Uint(info.now),
        Value::Uint(info.max_batch),
        Value::text(info.state.as_str()),
        info.scope.games().map_or(Value::Null, |games| {
            byte_strings(games.map(<[u8]>::to_vec).collect())
        }),
    ])
}

/// Reads the network identifier of a neighbour.
pub fn read_network(body: &[u8]) -> Option<Network> {
    match read_info_field(body, 0)? {
        Value::Bytes(network) => Some(Network(network.try_into().ok()?)),
        _ => None,
    }
}

/// Reads which games a neighbour stores.
pub fn read_scope(body: &[u8]) -> Option<Scope> {
    match read_info_field(body, 4)? {
        Value::Null => Some(Scope::default()),
        games => {
            let games = read_byte_strings(games)?.into_iter();
            let games: Vec<_> = games
                .map(String::from_utf8)
                .collect::<Result<_, _>>()
                .ok()?;
            // An empty list would be confused with every game.
            (!games.is_empty()).then(|| Scope::new(games))
        }
    }
}

/// Later versions may add fields, so the others are not looked at.
fn read_info_field(body: &[u8], key: u64) -> Option<Value> {
    let Value::Map(fields) = cbor::decode(body).ok()? else {
        return None;
    };
    let mut fields = fields.into_iter();
    let (_, value) = fields.find(|(found, _)| *found == Value::Uint(key))?;
    Some(value)
}

/// Most games in a request. A Hub that stores more asks for all.
const MAX_GAMES: usize = 50;

/// Writes the games for `games=`, or `None` to ask for all.
pub fn write_games(scope: &Scope) -> Option<String> {
    let games: Vec<_> = scope.games()?.map(hex::encode).collect();
    (games.len() <= MAX_GAMES).then(|| games.join(","))
}

pub fn read_games(text: &str) -> Option<Scope> {
    let games = text.split(',').take(MAX_GAMES + 1).map(|game| {
        let game = String::from_utf8(hex::decode(game).ok()?).ok()?;
        Some(game).filter(|game| !game.is_empty())
    });
    let games = games.collect::<Option<Vec<_>>>()?;
    (games.len() <= MAX_GAMES).then(|| Scope::new(games))
}

pub fn write_log(page: &LogPage) -> Value {
    map([
        Value::Uint(page.now),
        Value::Bytes(page.position.log_id.into()),
        Value::Uint(page.position.pos),
        Value::Bool(page.reset),
        Value::Bool(page.more),
        write_headers(&page.headers),
    ])
}

pub fn read_log(body: &[u8]) -> Option<LogPage> {
    match fields(body)? {
        [
            Value::Uint(now),
            Value::Bytes(log_id),
            Value::Uint(pos),
            Value::Bool(reset),
            Value::Bool(more),
            headers,
        ] => Some(LogPage {
            now,
            position: Position {
                log_id: log_id.try_into().ok()?,
                pos,
            },
            reset,
            more,
            headers: read_headers(headers)?,
        }),
        _ => None,
    }
}

pub fn write_heads(page: &HeadsPage) -> Value {
    let next = page.next.map(|(section, row)| {
        let section = Value::Uint(section.into());
        Value::Array(vec![section, Value::Uint(row)])
    });
    map([
        Value::Uint(page.now),
        write_headers(&page.headers),
        next.unwrap_or(Value::Null),
    ])
}

pub fn read_heads(body: &[u8]) -> Option<HeadsPage> {
    let [Value::Uint(now), headers, next] = fields(body)? else {
        return None;
    };
    let next = match next {
        Value::Null => None,
        Value::Array(next) => match next[..] {
            [Value::Uint(section), Value::Uint(row)] => Some((section.try_into().ok()?, row)),
            _ => return None,
        },
        _ => return None,
    };
    Some(HeadsPage {
        now,
        headers: read_headers(headers)?,
        next,
    })
}

pub fn write_hashes(hashes: &[RecordHash]) -> Value {
    byte_strings(hashes.iter().map(|hash| hash.0.into()).collect())
}

/// Reads a request for records.
pub fn read_hashes(body: &[u8]) -> Option<Vec<RecordHash>> {
    let hashes = read_byte_strings(cbor::decode(body).ok()?)?;
    if !(1..=MAX_FETCH).contains(&hashes.len()) {
        return None;
    }
    let hashes = hashes.into_iter();
    hashes
        .map(|hash| Some(RecordHash(hash.try_into().ok()?)))
        .collect()
}

pub fn write_answers(answers: Vec<Vec<Vec<u8>>>) -> Value {
    Value::Array(answers.into_iter().map(byte_strings).collect())
}

pub fn read_answers(body: &[u8]) -> Option<Vec<Vec<Vec<u8>>>> {
    let Value::Array(answers) = cbor::decode(body).ok()? else {
        return None;
    };
    answers.into_iter().map(read_byte_strings).collect()
}

/// A map with exactly the keys from 0 to N - 1.
fn fields<const N: usize>(body: &[u8]) -> Option<[Value; N]> {
    let Value::Map(entries) = cbor::decode(body).ok()? else {
        return None;
    };
    let values = (0..)
        .zip(entries)
        .map(|(expected, (key, value))| (key == Value::Uint(expected)).then_some(value));
    values.collect::<Option<Vec<_>>>()?.try_into().ok()
}

pub(crate) fn read_byte_strings(value: Value) -> Option<Vec<Vec<u8>>> {
    let Value::Array(items) = value else {
        return None;
    };
    let items = items.into_iter().map(|item| match item {
        Value::Bytes(bytes) => Some(bytes),
        _ => None,
    });
    items.collect()
}

fn write_headers(headers: &[Header]) -> Value {
    let headers = headers.iter().map(|header| {
        Value::Array(vec![
            Value::text(&header.kind),
            Value::Bytes(header.subject.0.into()),
            Value::Bytes(header.tag.clone()),
            Value::Uint(header.generation),
            Value::Uint(header.ts),
            Value::Bytes(header.hash.0.into()),
            Value::Bool(header.evidence),
        ])
    });
    Value::Array(headers.collect())
}

fn read_headers(value: Value) -> Option<Vec<Header>> {
    let Value::Array(headers) = value else {
        return None;
    };
    if headers.len() > MAX_HEADERS {
        return None;
    }
    headers.into_iter().map(read_header).collect()
}

fn read_header(value: Value) -> Option<Header> {
    let Value::Array(fields) = value else {
        return None;
    };
    match <[Value; 7]>::try_from(fields).ok()? {
        [
            Value::Text(kind),
            Value::Bytes(subject),
            Value::Bytes(tag),
            Value::Uint(generation),
            Value::Uint(ts),
            Value::Bytes(hash),
            Value::Bool(evidence),
            // No record has longer names, and headers are kept for a while.
        ] if kind.len() <= 64 && tag.len() <= 64 => Some(Header {
            kind,
            subject: SubjectId(subject.try_into().ok()?),
            tag,
            generation,
            ts,
            hash: RecordHash(hash.try_into().ok()?),
            evidence,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Header {
        Header {
            kind: "server.announce".into(),
            subject: SubjectId([1; 32]),
            tag: vec![2],
            generation: 3,
            ts: 4,
            hash: RecordHash([5; 32]),
            evidence: true,
        }
    }

    #[test]
    fn a_full_log_page_survives_the_way() {
        let page = LogPage {
            now: 1,
            position: Position {
                log_id: [2; 16],
                pos: 3,
            },
            reset: false,
            more: true,
            headers: vec![header(); MAX_HEADERS],
        };
        assert_eq!(read_log(&cbor::encode(&write_log(&page))), Some(page));
    }

    #[test]
    fn a_full_heads_page_survives_the_way() {
        for next in [None, Some((2, 7))] {
            let page = HeadsPage {
                now: 1,
                headers: vec![header(); MAX_HEADERS],
                next,
            };
            assert_eq!(read_heads(&cbor::encode(&write_heads(&page))), Some(page));
        }
    }

    #[test]
    fn the_games_of_a_hub_survive_the_way() {
        let games = |count: usize| Scope::new((0..count).map(|game| format!("game {game}")));
        for scope in [games(0), games(1), games(3)] {
            let info = Info {
                network: Network([1; 8]),
                now: 2,
                max_batch: 3,
                state: State::Ok,
                scope: scope.clone(),
            };
            let body = cbor::encode(&write_info(&info));
            assert_eq!(read_scope(&body), Some(scope));
            assert_eq!(read_network(&body), Some(info.network));
        }
        assert_eq!(read_games(&write_games(&games(3)).unwrap()), Some(games(3)));
        assert_eq!(write_games(&games(0)), None);
        assert_eq!(write_games(&games(MAX_GAMES + 1)), None);
        for text in ["", "xx", "00,", &vec!["61"; MAX_GAMES + 1].join(",")] {
            assert_eq!(read_games(text), None, "{text}");
        }
    }

    #[test]
    fn requests_and_answers_survive_the_way() {
        let hashes = vec![RecordHash([1; 32]); MAX_FETCH];
        let body = cbor::encode(&write_hashes(&hashes));
        assert_eq!(read_hashes(&body), Some(hashes));
        let answers = vec![vec![vec![1], vec![2]]; MAX_FETCH];
        let body = cbor::encode(&write_answers(answers.clone()));
        assert_eq!(read_answers(&body), Some(answers));
    }

    #[test]
    fn other_forms_are_refused() {
        for hashes in [vec![], vec![vec![1; 32]; MAX_FETCH + 1], vec![vec![1; 31]]] {
            assert_eq!(read_hashes(&cbor::encode(&byte_strings(hashes))), None);
        }
        let too_many = map([
            Value::Uint(1),
            write_headers(&vec![header(); MAX_HEADERS + 1]),
            Value::Null,
        ]);
        let wrong_key = Value::Map(vec![(Value::Uint(1), Value::Null)]);
        let long_tag = Header {
            tag: vec![0; 65],
            ..header()
        };
        let long_tag = map([Value::Uint(1), write_headers(&[long_tag]), Value::Null]);
        for value in [
            too_many,
            long_tag,
            wrong_key,
            Value::Null,
            map([Value::Null]),
        ] {
            let body = cbor::encode(&value);
            assert_eq!(read_heads(&body), None);
            assert_eq!(read_log(&body), None);
            assert_eq!(read_network(&body), None);
        }
    }
}
