// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The monitor's stream through the daemon's port
//! (`docs/daemon-front-door-proposal.md` section 4, decision 8): the TCP
//! port forwards [`MONITOR_WS_PATH`] and [`MONITOR_HISTORY_PATH`] to a
//! running `kiseki-monitor --web` on loopback ([`Upstream`]).
//!
//! No open proxy: the upstream address is fixed at start and must be
//! loopback, only these two paths are forwarded, and the request sent
//! upstream is built here from scratch ([`upstream_request`]): the path
//! rewritten to the monitor's own (`/ws`, `/history`), the query reduced to
//! the endpoint's numeric parameters, and of the client's headers only the
//! WebSocket key and version (checked for their character set). `Cookie`,
//! `Authorization`, `Origin` and everything else stay behind.
//!
//! After the head it is a byte pipe ([`pipe`]): no WebSocket parsing, one
//! fixed [`PUMP_BUF`] buffer per direction, so a slow browser holds the
//! monitor back through TCP (the monitor then drops that client's records
//! or disconnects it, as it does for a direct client) and never grows the
//! daemon's memory. The token check, the Origin rule and the bound on
//! proxied connections are applied by the server before anything here
//! connects (`server.rs`).
// Real sockets and real threads, like the rest of the server: never part
// of a virtual world, never touching the machine.
#![allow(clippy::disallowed_methods)]

use kiseki_httpd::PeekedHead;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// The monitor's WebSocket feed on the daemon's port (`/ws` upstream).
pub const MONITOR_WS_PATH: &str = "/monitor/ws";
/// The monitor's history range on the daemon's port (`/history` upstream).
pub const MONITOR_HISTORY_PATH: &str = "/monitor/history";
/// Where `kiseki-monitor --web` listens unless told otherwise.
pub const DEFAULT_MONITOR: &str = "127.0.0.1:8765";
/// Proxied connections at once (the tap's own bound on monitor clients);
/// one more is answered `503`. They are among the server's
/// [`crate::server::MAX_CONNECTIONS`], so at least 56 places stay for
/// everything else.
pub const MAX_PROXIED: usize = 8;
/// Longest wait for the monitor to accept a connection.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
/// Longest silence from either side before a proxied connection is
/// closed. The monitor pings its WebSocket clients every
/// `kiseki_monitor::web::PING_EVERY` (30 s) when it has nothing else to
/// send and a browser answers each ping, so only a stopped or hung monitor
/// or a vanished client reaches this.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Bytes buffered per direction of a proxied connection.
pub const PUMP_BUF: usize = 16 * 1024;

/// The monitor the daemon forwards to (`--monitor ADDR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Upstream {
    /// A loopback address.
    pub addr: SocketAddr,
    /// [`CONNECT_TIMEOUT`] unless a test shortens it.
    pub connect: Duration,
    /// [`IDLE_TIMEOUT`] unless a test shortens it.
    pub idle: Duration,
}

impl Upstream {
    /// The monitor at `addr` (`HOST:PORT`, resolved now): refused unless
    /// every address it names is loopback, so the daemon never forwards to
    /// another machine.
    pub fn new(addr: &str) -> Result<Upstream, String> {
        let addrs: Vec<SocketAddr> = addr
            .to_socket_addrs()
            .map_err(|e| format!("--monitor {addr}: {e}"))?
            .collect();
        let Some(first) = addrs.first().copied() else {
            return Err(format!("--monitor {addr}: names no address"));
        };
        if addrs.iter().any(|a| !a.ip().is_loopback()) {
            return Err(format!(
                "--monitor {addr}: not a loopback address (the daemon forwards to a monitor on this machine only)"
            ));
        }
        Ok(Upstream {
            addr: first,
            connect: CONNECT_TIMEOUT,
            idle: IDLE_TIMEOUT,
        })
    }
}

/// Why a request is not forwarded: an HTTP status and a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// `400 Bad Request`, `405 Method Not Allowed`.
    pub status: &'static str,
    /// For the API error body.
    pub message: &'static str,
}

/// Query parameters forwarded per endpoint (everything else is dropped).
const WS_KEYS: &[&str] = &["full_s", "every_s", "cap"];
const HISTORY_KEYS: &[&str] = &["from", "to", "step"];

/// A query value forwarded: a number as text, short.
fn numeric(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 32
        && v.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E'))
}

/// The query of `head` reduced to `keys` with numeric values, in the
/// order given.
fn query(head: &PeekedHead, keys: &[&str]) -> String {
    let q = head.request.query();
    let mut out = String::new();
    for k in keys {
        if let Some(v) = q.raw(k).filter(|v| numeric(v)) {
            if !out.is_empty() {
                out.push('&');
            }
            out.push_str(k);
            out.push('=');
            out.push_str(v);
        }
    }
    out
}

/// The request sent to the monitor for the client's `head`, built from
/// scratch (module docs). `head` must be one of the two paths.
pub fn upstream_request(head: &PeekedHead, up: SocketAddr) -> Result<Vec<u8>, Refusal> {
    let method = head.request.method.as_str();
    let path = head.request.path.as_str();
    // HEAD is forwarded for the history range only: a WebSocket handshake
    // is a GET (RFC 6455 section 4.1).
    if method != "GET" && (method != "HEAD" || path == MONITOR_WS_PATH) {
        return Err(Refusal {
            status: "405 Method Not Allowed",
            message: "GET only",
        });
    }
    let bad = |message| Refusal {
        status: "400 Bad Request",
        message,
    };
    let (target, keys) = match path {
        MONITOR_WS_PATH => ("/ws", WS_KEYS),
        MONITOR_HISTORY_PATH => ("/history", HISTORY_KEYS),
        _ => return Err(bad("not a monitor path")),
    };
    let q = query(head, keys);
    let sep = if q.is_empty() { "" } else { "?" };
    let mut r = format!("{method} {target}{sep}{q} HTTP/1.1\r\nHost: {up}\r\n");
    if path == MONITOR_WS_PATH {
        let key = head
            .get("sec-websocket-key")
            .filter(|k| {
                (16..=64).contains(&k.len())
                    && k.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
            })
            .ok_or_else(|| bad("a WebSocket handshake is expected here"))?;
        let version = head
            .get("sec-websocket-version")
            .filter(|v| (1..=3).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| bad("a WebSocket handshake is expected here"))?;
        r.push_str("Upgrade: websocket\r\nConnection: Upgrade\r\n");
        r.push_str(&format!(
            "Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: {version}\r\n"
        ));
    } else {
        r.push_str("Connection: close\r\n");
    }
    r.push_str("\r\n");
    Ok(r.into_bytes())
}

/// The message of a `502` when the monitor cannot be reached.
pub fn absent_message(up: SocketAddr, e: &std::io::Error) -> String {
    match e.kind() {
        ErrorKind::ConnectionRefused => {
            format!("kiseki-monitor is not running at {up} (start it with kiseki-monitor --web)")
        }
        _ => format!(
            "kiseki-monitor at {up} cannot be reached ({e}; start it with kiseki-monitor --web)"
        ),
    }
}

/// Connect to the monitor within [`Upstream::connect`], with the pump's
/// timeouts set.
pub fn connect(up: &Upstream) -> std::io::Result<TcpStream> {
    let s = TcpStream::connect_timeout(&up.addr, up.connect)?;
    s.set_read_timeout(Some(up.idle))?;
    s.set_write_timeout(Some(kiseki_httpd::WRITE_TIMEOUT))?;
    let _ = s.set_nodelay(true);
    Ok(s)
}

/// How a direction of the pipe ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// `from` sent its EOF (a close or a half-close).
    Eof,
    /// A read failed or timed out, or a write failed or blocked past its
    /// timeout.
    Failed,
}

/// Copy `from` to `to` until `from` ends or either fails. Returns how it
/// ended and the bytes copied; the caller decides what to shut down.
fn copy(mut from: &TcpStream, mut to: &TcpStream) -> (End, u64) {
    let mut buf = vec![0u8; PUMP_BUF];
    let mut n = 0u64;
    loop {
        match from.read(&mut buf) {
            Ok(0) => return (End::Eof, n),
            Ok(m) => {
                if to.write_all(&buf[..m]).is_err() {
                    return (End::Failed, n);
                }
                n += m as u64;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return (End::Failed, n),
        }
    }
}

fn shut_both(a: &TcpStream, b: &TcpStream) {
    let _ = a.shutdown(std::net::Shutdown::Both);
    let _ = b.shutdown(std::net::Shutdown::Both);
}

/// Client to monitor. The client's EOF is passed on as a half-close (the
/// monitor still answers: a history client that half-closes after its
/// request gets the range); anything else ends both directions.
fn client_to_monitor(client: &TcpStream, up: &TcpStream) {
    match copy(client, up) {
        (End::Eof, _) => {
            let _ = up.shutdown(std::net::Shutdown::Write);
        }
        (End::Failed, _) => shut_both(client, up),
    }
}

/// Monitor to client: however it ends (the monitor's close, its idle
/// timeout, a client that stopped reading), both directions end.
fn monitor_to_client(up: &TcpStream, client: &TcpStream) {
    let _ = copy(up, client);
    shut_both(client, up);
}

/// The byte pipe between a client whose head is consumed and the monitor
/// that has been sent the rewritten head: client to monitor on a thread
/// of its own (holding `guard`), monitor to client on the caller's.
/// Returns when both have ended:
///
/// - the monitor closes, goes silent past [`Upstream::idle`] (it pings a
///   quiet WebSocket client every 30 s), or a write to the client blocks
///   past the write timeout: both directions end;
/// - the client half-closes: the half-close is passed on to the monitor,
///   whose answer still comes back, and whose close then ends the rest;
/// - the client sends nothing for `idle` (a browser answers each of the
///   monitor's pings with a pong, so a silent one is gone, for example a
///   phone that left the network without a FIN), or a write to the monitor
///   fails: both directions end;
/// - a closer (revocation, shutdown) shuts a socket down: the reads and
///   writes on it fail or end, and the monitor closes on the half-close.
pub fn pipe<G: Send + 'static>(client: &TcpStream, up: &TcpStream, guard: G, idle: Duration) {
    let _ = client.set_read_timeout(Some(idle));
    let _ = client.set_write_timeout(Some(kiseki_httpd::WRITE_TIMEOUT));
    let (c, u) = match (client.try_clone(), up.try_clone()) {
        (Ok(c), Ok(u)) => (c, u),
        _ => {
            shut_both(client, up);
            return;
        }
    };
    let up_dir = std::thread::Builder::new()
        .name("api-monitor-up".into())
        .spawn(move || {
            let _guard = guard;
            client_to_monitor(&c, &u);
        });
    // Without the other direction nothing would carry the client's pongs
    // or close: give up at once.
    let Ok(up_dir) = up_dir else {
        shut_both(client, up);
        return;
    };
    monitor_to_client(up, client);
    let _ = up_dir.join();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn up() -> SocketAddr {
        "127.0.0.1:8765".parse().unwrap()
    }

    fn req(raw: &str) -> Result<String, Refusal> {
        upstream_request(&PeekedHead::parse(raw.as_bytes()), up())
            .map(|b| String::from_utf8(b).unwrap())
    }

    #[test]
    fn websocket_head_is_rebuilt_without_credentials() {
        let r = req(
            "GET /monitor/ws?full_s=600&cap=20000&evil=x&every_s=1%0d HTTP/1.1\r\n\
             Host: printer:8780\r\nCookie: kiseki_token_8780=secret\r\n\
             Authorization: Bearer secret\r\nOrigin: http://printer:8780\r\n\
             Upgrade: websocket\r\nConnection: keep-alive, Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Extensions: permessage-deflate\r\nX-Other: 1\r\n\r\n",
        )
        .unwrap();
        assert_eq!(
            r,
            "GET /ws?full_s=600&cap=20000 HTTP/1.1\r\nHost: 127.0.0.1:8765\r\n\
             Upgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        assert!(!r.contains("secret"));
    }

    #[test]
    fn history_head_keeps_only_numbers() {
        let r = req(
            "GET /monitor/history?from=1.5&to=2e3&step=0.25&x=/etc HTTP/1.1\r\n\
             Cookie: a=b\r\n\r\n",
        )
        .unwrap();
        assert_eq!(
            r,
            "GET /history?from=1.5&to=2e3&step=0.25 HTTP/1.1\r\nHost: 127.0.0.1:8765\r\n\
             Connection: close\r\n\r\n"
        );
        let r = req("HEAD /monitor/history HTTP/1.1\r\n\r\n").unwrap();
        assert!(r.starts_with("HEAD /history HTTP/1.1\r\n"), "{r}");
        // Not a number, or too long: dropped.
        let r = req(&format!(
            "GET /monitor/history?from=a&to={} HTTP/1.1\r\n\r\n",
            "1".repeat(40)
        ))
        .unwrap();
        assert!(r.starts_with("GET /history HTTP/1.1\r\n"), "{r}");
    }

    #[test]
    fn refusals() {
        assert_eq!(
            req("POST /monitor/history HTTP/1.1\r\n\r\n")
                .unwrap_err()
                .status,
            "405 Method Not Allowed"
        );
        // A WebSocket handshake is a GET: HEAD is not forwarded there.
        assert_eq!(
            req(
                "HEAD /monitor/ws HTTP/1.1\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                 Sec-WebSocket-Version: 13\r\n\r\n"
            )
            .unwrap_err()
            .status,
            "405 Method Not Allowed"
        );
        // A WebSocket path without a (well-formed) handshake.
        for bad in [
            "GET /monitor/ws HTTP/1.1\r\n\r\n",
            "GET /monitor/ws HTTP/1.1\r\nSec-WebSocket-Key: a\rb\r\nSec-WebSocket-Version: 13\r\n\r\n",
            "GET /monitor/ws HTTP/1.1\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13x\r\n\r\n",
        ] {
            assert_eq!(req(bad).unwrap_err().status, "400 Bad Request", "{bad:?}");
        }
        assert_eq!(
            req("GET /monitor/other HTTP/1.1\r\n\r\n")
                .unwrap_err()
                .status,
            "400 Bad Request"
        );
    }

    #[test]
    fn upstream_must_be_loopback() {
        assert_eq!(Upstream::new("127.0.0.1:8765").unwrap().addr, up());
        assert!(Upstream::new("[::1]:8765").is_ok());
        assert!(Upstream::new("localhost:8765").is_ok());
        let e = Upstream::new("192.168.1.10:8765").unwrap_err();
        assert!(e.contains("not a loopback"), "{e}");
        assert!(Upstream::new("0.0.0.0:8765").is_err());
        assert!(Upstream::new("nonsense").is_err());
    }
}
