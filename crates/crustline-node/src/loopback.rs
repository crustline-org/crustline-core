//! What the servers for programs on this machine have in common.
//!
//! Every website that a browser on this machine shows can send requests to
//! them, so they look closely at where a request comes from.

use std::net::IpAddr;

use axum::http::uri::Authority;
use axum::http::{HeaderMap, header};

/// The host in the request, if it is a name of this machine. A website whose
/// name was made to point to this machine has another one.
pub fn local_host(headers: &HeaderMap) -> Option<&str> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    let authority: Authority = host.parse().ok()?;
    let name = authority.host().trim_matches(['[', ']']);
    let is_local = name.eq_ignore_ascii_case("localhost")
        || name.parse().is_ok_and(|ip: IpAddr| ip.is_loopback());
    is_local.then_some(host)
}

/// What follows `Bearer` in the request.
///
/// Secrets are in this header and not in a cookie, because browsers send the
/// cookies of this machine to every local port.
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    value.strip_prefix("Bearer ")
}
