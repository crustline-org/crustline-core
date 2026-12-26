//! Just enough HTTP for a program on the same machine.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::error::{Error, Kind};

const MAX_ANSWER: usize = 1024 * 1024;
const MAX_HEADERS: usize = 32;

/// Where the other program is, and what it knows us by.
pub struct Link {
    address: SocketAddr,
    password: String,
}

/// Ends requests from another thread.
#[derive(Default)]
pub struct Cancel(Mutex<State>);

#[derive(Default)]
struct State {
    is_cancelled: bool,
    stream: Option<TcpStream>,
}

impl Cancel {
    pub fn cancel(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.is_cancelled = true;
        if let Some(stream) = &state.stream {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn watch(&self, stream: &TcpStream) -> io::Result<()> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.is_cancelled {
            return Err(ErrorKind::Interrupted.into());
        }
        state.stream = Some(stream.try_clone()?);
        Ok(())
    }
}

impl Link {
    pub fn new(address: &str, password: &str) -> Result<Self, Error> {
        let wrong = |message| Error::new(Kind::Argument, message);
        let address: SocketAddr = address
            .parse()
            .map_err(|_| wrong("the address must look like 127.0.0.1:7444"))?;
        if !address.ip().is_loopback() {
            return Err(wrong("the address must be on this machine"));
        }
        if password.is_empty() || !password.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(wrong("the token is malformed"));
        }
        Ok(Self {
            address,
            password: password.into(),
        })
    }

    /// Returns the answer if it is a success.
    pub fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
        cancel: Option<&Cancel>,
    ) -> Result<Value, Error> {
        let answer = self.exchange(method, path, body, timeout, cancel);
        let (status, body) = answer.map_err(|error| {
            let message = format!("no answer at {}: {error}", self.address);
            Error::new(Kind::Unreachable, message)
        })?;
        let body: Value = serde_json::from_slice(&body)
            .map_err(|_| Error::new(Kind::Internal, "the answer is not JSON"))?;
        if (200..300).contains(&status) {
            Ok(body)
        } else {
            Err(refusal(&body))
        }
    }

    fn exchange(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
        cancel: Option<&Cancel>,
    ) -> io::Result<(u16, Vec<u8>)> {
        let deadline = Instant::now() + timeout;
        let mut stream = TcpStream::connect_timeout(&self.address, timeout)?;
        if let Some(cancel) = cancel {
            cancel.watch(&stream)?;
        }
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(timeout))?;
        let body = body.map_or_else(String::new, Value::to_string);
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.address,
            self.password,
            body.len(),
        );
        stream.write_all(request.as_bytes())?;
        let mut answer = Vec::new();
        let mut piece = [0; 8192];
        loop {
            if let Some(answer) = parse(&answer)? {
                return Ok(answer);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ErrorKind::TimedOut.into());
            }
            stream.set_read_timeout(Some(left))?;
            let length = match stream.read(&mut piece) {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                // How Unix reports a timeout.
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    return Err(ErrorKind::TimedOut.into());
                }
                length => length?,
            };
            if length == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            answer.extend(&piece[..length]);
            if answer.len() > MAX_ANSWER {
                return Err(malformed("too long"));
            }
        }
    }
}

fn malformed(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

/// Returns the status and the body as soon as both are complete.
fn parse(answer: &[u8]) -> io::Result<Option<(u16, Vec<u8>)>> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut response = httparse::Response::new(&mut headers);
    let start = match response.parse(answer) {
        Ok(httparse::Status::Complete(start)) => start,
        Ok(httparse::Status::Partial) => return Ok(None),
        Err(_) => return Err(malformed("not HTTP")),
    };
    let mut headers = response.headers.iter();
    let length = headers
        .find(|header| header.name.eq_ignore_ascii_case("content-length"))
        .and_then(|header| std::str::from_utf8(header.value).ok()?.parse().ok())
        .ok_or_else(|| malformed("no length"))?;
    let body = answer[start..].get(..length);
    Ok(response.code.zip(body.map(Into::into)))
}

fn refusal(body: &Value) -> Error {
    let text = |field: &str| body[field].as_str().unwrap_or_default();
    let kind = match text("error") {
        "malformed" => Kind::Argument,
        "no_access" | "missing_right" | "forbidden" | "not_offered" => Kind::NoAccess,
        "token_invalid" | "unproven" | "refused" => Kind::Refused,
        "banned" => Kind::Banned,
        _ => Kind::Internal,
    };
    let details = json!({ "reason": body["reason"], "expires": body["expires"] });
    Error {
        kind,
        message: text("message").into(),
        details: (kind == Kind::Banned).then(|| details.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_when_it_is_complete() {
        let answer = b"HTTP/1.1 403 Forbidden\r\ncontent-LENGTH: 4\r\n\r\nnull";
        for length in 0..answer.len() {
            assert!(parse(&answer[..length]).unwrap().is_none(), "{length}");
        }
        assert_eq!(parse(answer).unwrap(), Some((403, b"null".to_vec())));
        assert!(parse(b"nonsense\r\n\r\n").is_err());
        assert!(parse(b"HTTP/1.1 200 OK\r\n\r\n").is_err());
    }

    #[test]
    fn only_this_machine_is_contacted() {
        assert!(Link::new("127.0.0.1:1", "abc").is_ok());
        assert!(Link::new("[::1]:1", "abc").is_ok());
        for (address, password) in [
            ("192.0.2.1:1", "abc"),
            ("localhost:1", "abc"),
            ("127.0.0.1:1", ""),
            ("127.0.0.1:1", "a\r\nb"),
        ] {
            assert!(Link::new(address, password).is_err(), "{address}");
        }
    }
}
