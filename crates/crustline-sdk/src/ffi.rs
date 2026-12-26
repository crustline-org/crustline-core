//! The C interface. `include/crustline.h` describes it.
//!
//! No panic leaves the library: it becomes an error code.
#![allow(unsafe_code)]
#![allow(clippy::missing_safety_doc)] // The header has it.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{null, null_mut};
use std::slice;

use crate::client::Client;
use crate::error::{Error, Kind};
use crate::node::Node;

const ABI_VERSION: u32 = 1;
const OK: c_int = 0;
const NOTHING: c_int = 1;

thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::default();
}

/// Runs a function of the interface and returns its code.
fn guard(action: impl FnOnce() -> Result<c_int, Error>) -> c_int {
    let result = catch_unwind(AssertUnwindSafe(action));
    let result =
        result.unwrap_or_else(|_| Err(Error::new(Kind::Internal, "the library has failed")));
    match result {
        Ok(code) => code,
        Err(error) => {
            let _ = LAST_ERROR.try_with(|last| {
                if let Ok(mut last) = last.try_borrow_mut() {
                    *last = c_string(&error.message);
                }
            });
            error.kind as c_int
        }
    }
}

fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

fn missing(what: &str) -> Error {
    Error::new(Kind::Argument, format!("{what} is NULL"))
}

/// The caller promises that a pointer is NULL or valid.
unsafe fn object<'a, T>(pointer: *const T) -> Result<&'a T, Error> {
    unsafe { pointer.as_ref() }.ok_or_else(|| missing("the object"))
}

unsafe fn text<'a>(pointer: *const c_char) -> Result<&'a str, Error> {
    if pointer.is_null() {
        return Err(missing("a text"));
    }
    let text = unsafe { CStr::from_ptr(pointer) }.to_str();
    text.map_err(|_| Error::new(Kind::Argument, "a text is not UTF-8"))
}

unsafe fn bytes<'a>(pointer: *const u8, length: usize) -> Result<&'a [u8], Error> {
    if pointer.is_null() {
        return Err(missing("the binding"));
    }
    Ok(unsafe { slice::from_raw_parts(pointer, length) })
}

/// Where a result goes. It is NULL after a failure.
struct Out<T>(*mut *mut T);

impl<T> Out<T> {
    unsafe fn new(pointer: *mut *mut T) -> Result<Self, Error> {
        if pointer.is_null() {
            return Err(missing("the place for the result"));
        }
        unsafe { *pointer = null_mut() };
        Ok(Self(pointer))
    }

    fn put(self, value: *mut T) {
        // `new` has checked the pointer.
        unsafe { *self.0 = value }
    }
}

impl Out<c_char> {
    fn put_text(self, text: &str) {
        self.put(c_string(text).into_raw());
    }

    /// The details of a ban are a result too.
    fn put_result(self, result: Result<String, Error>) -> Result<c_int, Error> {
        match result {
            Ok(text) => self.put_text(&text),
            Err(error) => {
                if let Some(details) = &error.details {
                    self.put_text(details);
                }
                return Err(error);
            }
        }
        Ok(OK)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn crust_abi_version() -> u32 {
    ABI_VERSION
}

#[unsafe(no_mangle)]
pub extern "C" fn crust_last_error() -> *const c_char {
    let pointer = LAST_ERROR.try_with(|last| last.try_borrow().map(|last| last.as_ptr()));
    match pointer {
        Ok(Ok(pointer)) => pointer,
        _ => null(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_string_free(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_json_get(
    json: *const c_char,
    path: *const c_char,
    value: *mut *mut c_char,
) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(value) }?;
        let (json, path) = unsafe { (text(json)?, text(path)?) };
        match crate::json_get(json, path)? {
            Some(value) => {
                out.put_text(&value);
                Ok(OK)
            }
            None => Ok(NOTHING),
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_node_attach(config: *const c_char, node: *mut *mut Node) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(node) }?;
        let node = Node::attach(unsafe { text(config) }?)?;
        out.put(Box::into_raw(Box::new(node)));
        Ok(OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_node_detach(node: *mut Node) {
    guard(|| {
        if !node.is_null() {
            drop(unsafe { Box::from_raw(node) });
        }
        Ok(OK)
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_set_status(node: *const Node, status: *const c_char) -> c_int {
    guard(|| {
        let (node, status) = unsafe { (object(node)?, text(status)?) };
        node.set_status(status)?;
        Ok(OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_token_verify(
    node: *const Node,
    token: *const c_char,
    player: *mut *mut c_char,
) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(player) }?;
        let (node, token) = unsafe { (object(node)?, text(token)?) };
        out.put_result(node.verify_token(token))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_auth_begin(
    node: *const Node,
    hello: *const c_char,
    binding: *const u8,
    binding_length: usize,
    challenge: *mut *mut c_char,
) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(challenge) }?;
        let (node, hello) = unsafe { (object(node)?, text(hello)?) };
        let binding = unsafe { bytes(binding, binding_length) }?;
        out.put_result(node.begin_auth(hello, binding))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_auth_finish(
    node: *const Node,
    proof: *const c_char,
    player: *mut *mut c_char,
) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(player) }?;
        let (node, proof) = unsafe { (object(node)?, text(proof)?) };
        out.put_result(node.finish_auth(proof))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_session_end(node: *const Node, player: *const c_char) -> c_int {
    guard(|| {
        let (node, player) = unsafe { (object(node)?, text(player)?) };
        node.end_session(player)?;
        Ok(OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_poll_event(node: *const Node, event: *mut *mut c_char) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(event) }?;
        match unsafe { object(node) }?.poll_event() {
            Some(event) => {
                out.put_text(&event);
                Ok(OK)
            }
            None => Ok(NOTHING),
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_client_open(client: *mut *mut Client) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(client) }?;
        out.put(Box::into_raw(Box::new(Client::open()?)));
        Ok(OK)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_client_close(client: *mut Client) {
    guard(|| {
        if !client.is_null() {
            drop(unsafe { Box::from_raw(client) });
        }
        Ok(OK)
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_client_info(client: *const Client, info: *mut *mut c_char) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(info) }?;
        out.put_result(unsafe { object(client) }?.info())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_client_token(
    client: *const Client,
    token: *mut *mut c_char,
) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(token) }?;
        out.put_result(unsafe { object(client) }?.token())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_client_hello(
    client: *const Client,
    hello: *mut *mut c_char,
) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(hello) }?;
        out.put_result(unsafe { object(client) }?.hello())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_client_prove(
    client: *const Client,
    challenge: *const c_char,
    binding: *const u8,
    binding_length: usize,
    proof: *mut *mut c_char,
) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(proof) }?;
        let (client, challenge) = unsafe { (object(client)?, text(challenge)?) };
        let binding = unsafe { bytes(binding, binding_length) }?;
        out.put_result(client.prove(challenge, binding))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_client_servers(
    client: *const Client,
    servers: *mut *mut c_char,
) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(servers) }?;
        out.put_result(unsafe { object(client) }?.servers())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn crust_client_choose(
    client: *const Client,
    server_id: *const c_char,
    info: *mut *mut c_char,
) -> c_int {
    guard(|| {
        let out = unsafe { Out::new(info) }?;
        let (client, server_id) = unsafe { (object(client)?, text(server_id)?) };
        out.put_result(client.choose(server_id))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn last_error() -> String {
        let text = unsafe { CStr::from_ptr(crust_last_error()) };
        text.to_str().unwrap().into()
    }

    #[test]
    fn a_panic_becomes_an_error() {
        let code = guard(|| panic!("on purpose"));
        assert_eq!(code, Kind::Internal as c_int);
        assert_eq!(last_error(), "the library has failed");
    }

    #[test]
    fn null_is_an_error_everywhere() {
        let wrong = Kind::Argument as c_int;
        let mut out = null_mut();
        unsafe {
            assert_eq!(crust_node_attach(null(), null_mut()), wrong);
            assert_eq!(crust_node_attach(null(), &mut null_mut()), wrong);
            assert_eq!(crust_set_status(null(), null()), wrong);
            assert_eq!(crust_token_verify(null(), null(), &mut out), wrong);
            assert_eq!(crust_auth_begin(null(), null(), null(), 0, &mut out), wrong);
            assert_eq!(crust_auth_finish(null(), null(), &mut out), wrong);
            assert_eq!(crust_session_end(null(), null()), wrong);
            assert_eq!(crust_poll_event(null(), &mut out), wrong);
            assert_eq!(crust_client_info(null(), &mut out), wrong);
            assert_eq!(crust_client_token(null(), &mut out), wrong);
            assert_eq!(crust_client_hello(null(), &mut out), wrong);
            assert_eq!(
                crust_client_prove(null(), null(), null(), 0, &mut out),
                wrong
            );
            assert_eq!(crust_json_get(null(), null(), &mut out), wrong);
            crust_node_detach(null_mut());
            crust_client_close(null_mut());
            crust_string_free(null_mut());
        }
        assert!(out.is_null());
    }

    #[test]
    fn a_wrong_configuration_is_explained() {
        let mut node = null_mut();
        for config in [c"", c"[]", c"{}", c"{\"token\": 1}", c"{\"token\": \"\"}"] {
            let code = unsafe { crust_node_attach(config.as_ptr(), &mut node) };
            assert_eq!(code, Kind::Argument as c_int);
            assert!(!last_error().is_empty());
        }
    }

    /// The header is written by hand, so this keeps it complete.
    #[test]
    fn the_header_declares_every_function() {
        let find = |text: &str, before: &str| -> std::collections::BTreeSet<String> {
            let parts = text.split(before).skip(1);
            let name = |part: &str| part.split('(').next().unwrap_or_default().to_owned();
            parts.map(name).collect()
        };
        let source = find(include_str!("ffi.rs"), concat!("extern \"C\" ", "fn "));
        let header = include_str!("../include/crustline.h");
        let without_comments: String = header
            .split("/*")
            .map(|part| part.split_once("*/").map_or(part, |(_, code)| code))
            .collect();
        let declared: std::collections::BTreeSet<String> = without_comments
            .split(';')
            .filter_map(|statement| statement.split_once('('))
            .filter_map(|(start, _)| start.rsplit([' ', '*', '\n']).next())
            .filter(|name| name.starts_with("crust_"))
            .map(Into::into)
            .collect();
        assert_eq!(source, declared);
        let version = format!("#define CRUST_ABI_VERSION {ABI_VERSION}");
        assert!(header.lines().any(|line| line == version));
    }
}
