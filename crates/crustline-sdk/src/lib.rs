//! Connects a game and its server to Crustline.
//!
//! The library is small on purpose. It contains no keys and no cryptography,
//! and it talks to nothing but two programs on the same machine: `crustd`
//! beside a game server, and the player's program that has started the game.
//!
//! C programs use `include/crustline.h`, which documents every function. Rust
//! programs can use [`node`] and [`client`].

pub mod client;
mod error;
mod ffi;
mod http;
pub mod node;

pub use error::{Error, Kind};
use serde_json::Value;

/// Reads the value at a JSON pointer. Texts come without quotes.
pub fn json_get(json: &str, path: &str) -> Result<Option<String>, Error> {
    let json: Value = serde_json::from_str(json)
        .map_err(|error| Error::new(Kind::Argument, format!("this is not JSON: {error}")))?;
    Ok(match json.pointer(path) {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => Some(other.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_from_json() {
        let json = r#"{"a": [{"b": "c\"d"}, 7], "e": null}"#;
        let get = |path| json_get(json, path).unwrap();
        assert_eq!(get("/a/0/b").as_deref(), Some("c\"d"));
        assert_eq!(get("/a/1").as_deref(), Some("7"));
        assert_eq!((get("/e"), get("/f")), (None, None));
        assert!(json_get("{", "/a").is_err());
    }
}
