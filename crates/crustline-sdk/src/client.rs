//! For the game of a player: talks to the player's program that has started
//! it. The secret of the player stays in that program.

use std::time::Duration;

use serde_json::{Value, json};

use crate::error::{Error, Kind};
use crate::http::Link;
use crate::node::{hex, object};

/// The player's program sets it for the game: `127.0.0.1:PORT/SECRET`.
pub const VARIABLE: &str = "CRUSTLINE_SESSION";

/// For answers that need nothing from the network.
const PATIENCE: Duration = Duration::from_secs(2);
/// For a new sign-in at the server.
const SIGN_IN_PATIENCE: Duration = Duration::from_secs(30);

pub struct Client(Link);

impl Client {
    /// Finds the program that has started the game.
    pub fn open() -> Result<Self, Error> {
        let missing = || {
            let message = "the game was not started by a Crustline program";
            Error::new(Kind::NoSession, message)
        };
        let session = std::env::var(VARIABLE).map_err(|_| missing())?;
        let (address, secret) = session.split_once('/').ok_or_else(missing)?;
        Ok(Self(Link::new(address, secret)?))
    }

    /// About the server that the player has chosen: a JSON object with
    /// `server_id`, `game`, `name`, `nickname` and `addresses`.
    pub fn info(&self) -> Result<String, Error> {
        let info = self.send("GET", "info", None, PATIENCE)?;
        Ok(info.to_string())
    }

    /// Signs in and returns a token for the game server. Takes as long as the
    /// server needs to answer.
    pub fn token(&self) -> Result<String, Error> {
        let answer = self.send("POST", "token", None, SIGN_IN_PATIENCE)?;
        let token = answer["token"].as_str().map(Into::into);
        token.ok_or_else(|| Error::new(Kind::Internal, "the answer has no token"))
    }

    /// Begins a sign-in inside an encrypted connection of the game. Send the
    /// result to the game server.
    pub fn hello(&self) -> Result<String, Error> {
        let hello = self.send("POST", "hello", None, PATIENCE)?;
        Ok(hello.to_string())
    }

    /// Checks that the connection ends at the chosen server, and proves who the
    /// player is. `binding` names the connection. Send the result to the game
    /// server.
    pub fn prove(&self, challenge: &str, binding: &[u8]) -> Result<String, Error> {
        let challenge = object("the challenge", challenge)?;
        let body = json!({ "binding": hex(binding), "challenge": challenge });
        let proof = self.send("POST", "prove", Some(&body), PATIENCE)?;
        Ok(proof.to_string())
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<Value, Error> {
        let path = format!("/game/v1/{path}");
        self.0.send(method, &path, body, timeout, None)
    }
}
