//! For a game server: talks to the `crustd` beside it.

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{Builder, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};

use crate::error::{Error, Kind};
use crate::http::{Cancel, Link};

const DEFAULT_ADDRESS: &str = "127.0.0.1:7444";
/// For an answer that the game waits for.
const PATIENCE: Duration = Duration::from_secs(1);
/// How long `crustd` may keep a question about events, in seconds.
const WAIT: u64 = 25;
/// Before the next attempt when `crustd` does not answer.
const RETRY: Duration = Duration::from_secs(1);
/// Between two reports of the status. `crustd` forgets it after 60 seconds.
const REPEAT: Duration = Duration::from_secs(20);
/// Most events that wait for the game. The oldest one makes room.
const MAX_WAITING: usize = 10_000;
/// Most players that `crustd` checks at once.
const MAX_CHECKED: usize = 1000;

/// A connection to `crustd`. It works in the background and repeats what
/// fails, so `crustd` may start later and restart at any time.
pub struct Node {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

struct Shared {
    link: Link,
    events: Mutex<VecDeque<Value>>,
    /// Who is in the game, by their keys.
    present: Mutex<BTreeSet<String>>,
    task: Mutex<Task>,
    /// Signals a change of `task`.
    changed: Condvar,
    asking: Cancel,
    telling: Cancel,
}

#[derive(Default)]
struct Task {
    is_stopping: bool,
    status: Option<Value>,
    /// How often the game has set the status.
    version: u64,
}

impl Node {
    /// `config` is a JSON object with the `token` that `crustd adapter add`
    /// has printed, and optionally the `address` of `crustd`.
    pub fn attach(config: &str) -> Result<Self, Error> {
        let config = object("the configuration", config)?;
        let token = config["token"].as_str();
        let token = token.ok_or_else(|| argument("the configuration needs a token"))?;
        let address = match &config["address"] {
            Value::Null => DEFAULT_ADDRESS,
            address => (address.as_str()).ok_or_else(|| argument("the address must be a text"))?,
        };
        let shared = Arc::new(Shared {
            link: Link::new(address, token.trim())?,
            events: Mutex::default(),
            present: Mutex::default(),
            task: Mutex::default(),
            changed: Condvar::new(),
            asking: Cancel::default(),
            telling: Cancel::default(),
        });
        let mut node = Self {
            shared,
            workers: Vec::new(),
        };
        node.spawn("crustline-events", Shared::ask)?;
        node.spawn("crustline-status", Shared::tell)?;
        Ok(node)
    }

    fn spawn(&mut self, name: &str, work: fn(&Shared)) -> Result<(), Error> {
        let shared = self.shared.clone();
        let worker = Builder::new()
            .name(name.into())
            .spawn(move || work(&shared));
        let worker = worker.map_err(|error| Error::new(Kind::Internal, error.to_string()))?;
        self.workers.push(worker);
        Ok(())
    }

    /// Sets what `crustd` tells the Hubs. Returns at once. A status that
    /// `crustd` refuses causes the event `problem`.
    pub fn set_status(&self, status: &str) -> Result<(), Error> {
        let status = object("the status", status)?;
        let mut task = lock(&self.shared.task);
        task.status = Some(status);
        task.version += 1;
        self.shared.changed.notify_all();
        Ok(())
    }

    /// Exchanges the token of a player who wants to enter. Returns a JSON
    /// object with `player`, `nickname` and `is_new`.
    pub fn verify_token(&self, token: &str) -> Result<String, Error> {
        self.admit("token/verify", &json!({ "token": token }))
    }

    /// Begins a sign-in inside an encrypted connection of the game. `hello` is
    /// what the player's game has sent, and `binding` names the connection.
    /// Returns the challenge for the player's game.
    pub fn begin_auth(&self, hello: &str, binding: &[u8]) -> Result<String, Error> {
        let hello = object("the hello", hello)?;
        let body = json!({ "client_nonce": hello["client_nonce"], "binding": hex(binding) });
        self.post("auth/begin", &body)
            .map(|answer| answer.to_string())
    }

    /// Completes the sign-in with the proof that the player's game has sent.
    /// Returns the same as [`Self::verify_token`].
    pub fn finish_auth(&self, proof: &str) -> Result<String, Error> {
        let proof = object("the proof", proof)?;
        self.admit(
            "auth/finish",
            &json!({
                "server_nonce": proof["server_nonce"],
                "player": proof["player"],
                "signature": proof["signature"],
                "nickname": proof["nickname"],
            }),
        )
    }

    fn admit(&self, method: &str, body: &Value) -> Result<String, Error> {
        let welcome = self.post(method, body)?;
        if let Some(player) = welcome["player"].as_str() {
            lock(&self.shared.present).insert(player.into());
        }
        Ok(welcome.to_string())
    }

    /// The player has left the game.
    pub fn end_session(&self, player: &str) -> Result<(), Error> {
        lock(&self.shared.present).remove(player);
        self.post("session/end", &json!({ "player": player }))?;
        Ok(())
    }

    /// The next event, a JSON object with a `type`.
    pub fn poll_event(&self) -> Option<String> {
        let event = lock(&self.shared.events).pop_front();
        event.map(|event| event.to_string())
    }

    fn post(&self, method: &str, body: &Value) -> Result<Value, Error> {
        self.shared.send("POST", method, Some(body), PATIENCE, None)
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        lock(&self.shared.task).is_stopping = true;
        self.shared.changed.notify_all();
        self.shared.asking.cancel();
        self.shared.telling.cancel();
        // The library may be unloaded next, so no thread can stay.
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

impl Shared {
    fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
        cancel: Option<&Cancel>,
    ) -> Result<Value, Error> {
        let path = format!("/local/v1/{path}");
        self.link.send(method, &path, body, timeout, cancel)
    }

    fn add(&self, event: Value) {
        let mut events = lock(&self.events);
        if events.len() >= MAX_WAITING {
            events.pop_front();
        }
        events.push_back(event);
    }

    /// Returns `false` when the node is stopping.
    fn sleep(&self, time: Duration) -> bool {
        let task = lock(&self.task);
        let result = (self.changed).wait_timeout_while(task, time, |task| !task.is_stopping);
        !result.unwrap_or_else(PoisonError::into_inner).0.is_stopping
    }

    /// Asks for events all the time.
    fn ask(&self) {
        let mut cursor = None;
        let mut reporter = Reporter::default();
        loop {
            match self.next_events(&mut cursor) {
                Ok(()) => reporter.works(|| self.add(json!({ "type": "connected" }))),
                Err(error) => {
                    // An error may be the result of stopping.
                    if !self.sleep(Duration::ZERO) {
                        return;
                    }
                    reporter.fails(&error, |problem| self.add(problem));
                    if !self.sleep(RETRY) {
                        return;
                    }
                }
            }
        }
    }

    fn next_events(&self, cursor: &mut Option<String>) -> Result<(), Error> {
        let path = match cursor {
            Some(cursor) => format!("events?after={cursor}&wait={WAIT}"),
            None => "events".into(),
        };
        let patience = Duration::from_secs(WAIT + 5);
        let news = self.send("GET", &path, None, patience, Some(&self.asking))?;
        if cursor.is_none() || news["reset"] == true {
            // Nothing is known about the time before.
            *cursor = None;
            self.check_present()?;
        }
        for event in news["events"].as_array().into_iter().flatten() {
            self.add(event.clone());
        }
        let is_cursor = |c: char| c.is_ascii_alphanumeric() || c == '-';
        *cursor = (news["cursor"].as_str())
            .filter(|cursor| cursor.chars().all(is_cursor))
            .map(Into::into);
        Ok(())
    }

    /// Reports bans of players who are in the game.
    fn check_present(&self) -> Result<(), Error> {
        let present: Vec<_> = lock(&self.present).iter().cloned().collect();
        for players in present.chunks(MAX_CHECKED) {
            let body = json!({ "players": players });
            let path = "players/check";
            let answer = self.send("POST", path, Some(&body), PATIENCE, Some(&self.asking))?;
            for ban in answer["banned"].as_array().into_iter().flatten() {
                let mut event = ban.clone();
                event["type"] = "ban".into();
                self.add(event);
            }
        }
        Ok(())
    }

    /// Repeats the status, and sends a new one at once.
    fn tell(&self) {
        let mut reporter = Reporter::default();
        let mut told = 0;
        loop {
            let task = lock(&self.task);
            let is_idle = |task: &mut Task| !task.is_stopping && task.version == told;
            let task = if told == 0 {
                (self.changed.wait_while(task, is_idle)).unwrap_or_else(PoisonError::into_inner)
            } else {
                let result = self.changed.wait_timeout_while(task, REPEAT, is_idle);
                result.unwrap_or_else(PoisonError::into_inner).0
            };
            if task.is_stopping {
                return;
            }
            let (status, version) = (task.status.clone(), task.version);
            drop(task);
            let cancel = Some(&self.telling);
            match self.send("PUT", "status", status.as_ref(), PATIENCE, cancel) {
                Ok(_) => reporter.works(|| {}),
                // The other worker reports this already.
                Err(error) if error.kind == Kind::Unreachable => {
                    if !self.sleep(RETRY) {
                        return;
                    }
                    continue;
                }
                Err(error) => reporter.fails(&error, |problem| self.add(problem)),
            }
            told = version;
        }
    }
}

/// Reports a change once and not at every attempt.
#[derive(Default)]
struct Reporter {
    is_working: bool,
    problem: Option<Error>,
}

impl Reporter {
    fn works(&mut self, report: impl FnOnce()) {
        if !self.is_working {
            report();
        }
        self.is_working = true;
        self.problem = None;
    }

    fn fails(&mut self, error: &Error, report: impl FnOnce(Value)) {
        if self.problem.as_ref() != Some(error) {
            report(json!({
                "type": "problem", "code": error.kind as i32, "message": error.message
            }));
        }
        self.is_working = false;
        self.problem = Some(error.clone());
    }
}

fn argument(message: impl Into<String>) -> Error {
    Error::new(Kind::Argument, message)
}

pub(crate) fn object(what: &str, text: &str) -> Result<Value, Error> {
    match serde_json::from_str(text) {
        Ok(value @ Value::Object(_)) => Ok(value),
        Ok(_) => Err(argument(format!("{what} is not a JSON object"))),
        Err(error) => Err(argument(format!("{what} is not JSON: {error}"))),
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Every change under these locks is a single step, so a panic elsewhere
/// leaves nothing half done.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
