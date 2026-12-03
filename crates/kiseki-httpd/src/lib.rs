// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-httpd`: the small synchronous HTTP front shared by
//! `kiseki-monitor --web` and `kiseki-printer`: an accept loop with one
//! thread per connection, the request head, plain replies, static files
//! and the WebSocket upgrade (synchronous `tungstenite`, no async
//! runtime). It knows nothing about what is served over the WebSocket.
//!
//! * [`serve`] binds and hands every connection to a handler on its own
//!   thread, with the read and write timeouts set.
//! * [`Request::peek`] reads the request line without consuming it (the
//!   WebSocket handshake reads the request itself).
//! * [`accept_websocket`] upgrades, with a check of the `Origin` header
//!   and a cap on inbound frames and messages.
//! * [`Limit`] bounds the connections served at once ([`serve_limited`]).
//! * [`static_file`] serves a file from a directory (`index.html` for
//!   `/`; files under `/assets/` carry a content hash in their name and
//!   are cached for a year, everything else is revalidated; symbolic
//!   links inside the directory are followed: a local tool's own build),
//!   or, without a directory, a placeholder page.
#![forbid(unsafe_code)]
// A real-time transport: real sockets, real threads; never part of a
// virtual world.
#![allow(clippy::disallowed_methods)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

pub use tungstenite;

/// A blocked client write longer than this fails (the caller disconnects
/// the client).
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a connection may take to send its request line.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// A server-side WebSocket on a TCP connection.
pub type WebSocket = tungstenite::WebSocket<TcpStream>;

/// A bound on connections served at once (one thread each), shared by
/// whatever listeners are given it.
#[derive(Debug)]
pub struct Limit {
    max: usize,
    live: std::sync::atomic::AtomicUsize,
}

/// One admitted connection; dropping it frees its place.
#[derive(Debug)]
pub struct Permit(std::sync::Arc<Limit>);

impl Limit {
    /// At most `max` connections at once.
    pub fn new(max: usize) -> std::sync::Arc<Limit> {
        std::sync::Arc::new(Limit {
            max,
            live: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// The bound.
    pub fn max(&self) -> usize {
        self.max
    }

    /// Connections admitted now.
    pub fn live(&self) -> usize {
        self.live.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A place for one more connection, or `None` when `max` are served.
    pub fn admit(self: &std::sync::Arc<Self>) -> Option<Permit> {
        use std::sync::atomic::Ordering::SeqCst;
        let mut n = self.live.load(SeqCst);
        while n < self.max {
            match self.live.compare_exchange(n, n + 1, SeqCst, SeqCst) {
                Ok(_) => return Some(Permit(self.clone())),
                Err(now) => n = now,
            }
        }
        None
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.0
            .live
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Serve on `addr` until the process ends; returns the bound address.
/// Every connection runs `handler` on its own thread (named
/// `<name>-conn`) with [`REQUEST_TIMEOUT`] and [`WRITE_TIMEOUT`] set; the
/// handler's error only ends that connection. No bound on connections:
/// see [`serve_limited`].
pub fn serve<F>(addr: &str, name: &str, handler: F) -> std::io::Result<SocketAddr>
where
    F: Fn(TcpStream) -> std::io::Result<()> + Send + Sync + 'static,
{
    serve_limited(addr, name, None, handler)
}

/// [`serve`] with a bound: a connection beyond `limit` is answered
/// `503 Service Unavailable` by the accept thread and closed, without a
/// thread of its own.
pub fn serve_limited<F>(
    addr: &str,
    name: &str,
    limit: Option<std::sync::Arc<Limit>>,
    handler: F,
) -> std::io::Result<SocketAddr>
where
    F: Fn(TcpStream) -> std::io::Result<()> + Send + Sync + 'static,
{
    let l = TcpListener::bind(addr)?;
    let bound = l.local_addr()?;
    let handler = std::sync::Arc::new(handler);
    let conn = format!("{name}-conn");
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            for mut s in l.incoming().map_while(Result::ok) {
                let permit = match &limit {
                    None => None,
                    Some(lim) => match lim.admit() {
                        Some(p) => Some(p),
                        None => {
                            // Short and bounded: this is the accept thread.
                            // The request is read first (a close with it
                            // unread could reset the connection before the
                            // answer is seen).
                            let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
                            let _ = s.set_write_timeout(Some(Duration::from_millis(100)));
                            consume_request(&mut s);
                            let body = format!("too many connections ({})\n", lim.max());
                            let _ = reply(
                                &mut s,
                                "GET",
                                "503 Service Unavailable",
                                "text/plain",
                                body.as_bytes(),
                            );
                            continue;
                        }
                    },
                };
                let h = handler.clone();
                let _ = std::thread::Builder::new()
                    .name(conn.clone())
                    .spawn(move || {
                        let _permit = permit;
                        let _ = s
                            .set_read_timeout(Some(REQUEST_TIMEOUT))
                            .and_then(|()| s.set_write_timeout(Some(WRITE_TIMEOUT)))
                            .and_then(|()| h(s));
                    });
            }
        })?;
    Ok(bound)
}

/// The request line of a connection, read without consuming it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// `GET`, `HEAD`, ...; empty when no request line arrived.
    pub method: String,
    /// The path without the query string.
    pub path: String,
    /// The query string (without `?`), empty when absent.
    pub query: String,
}

impl Request {
    /// Look at the request line of `s` without consuming it.
    pub fn peek(s: &TcpStream) -> std::io::Result<Request> {
        let mut buf = [0u8; 2048];
        let mut n = 0;
        for _ in 0..50 {
            n = s.peek(&mut buf)?;
            if n == 0 || buf[..n].windows(2).any(|w| w == b"\r\n") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let head = String::from_utf8_lossy(&buf[..n]);
        let mut parts = head.split_whitespace();
        let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        Ok(Request {
            method: method.into(),
            path: path.into(),
            query: query.into(),
        })
    }

    /// The query string.
    pub fn query(&self) -> Query<'_> {
        Query(&self.query)
    }
}

/// The query string of a request.
#[derive(Debug, Clone, Copy)]
pub struct Query<'a>(pub &'a str);

impl Query<'_> {
    /// The raw value of `k`.
    pub fn raw(&self, k: &str) -> Option<&str> {
        self.0
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v)
    }

    /// A finite number, `None` when absent or not a number.
    pub fn num(&self, k: &str) -> Option<f64> {
        self.raw(k)?.parse().ok().filter(|v: &f64| v.is_finite())
    }
}

/// Upgrade `s` to a WebSocket. `origin_ok` is given the request's `Origin`
/// header (`None` when absent: not a browser, which always sends one on a
/// WebSocket handshake); a `false` answers the handshake with
/// `403 Forbidden`. A frame or a message longer than `max_message` bytes
/// fails the read that meets it (the limit is checked on the frame header,
/// before the payload is buffered).
pub fn accept_websocket(
    s: TcpStream,
    max_message: usize,
    origin_ok: impl Fn(Option<&str>) -> bool,
) -> std::io::Result<WebSocket> {
    use tungstenite::handshake::server::{ErrorResponse, Request, Response};
    // The callback's error type is tungstenite's.
    #[allow(clippy::result_large_err)]
    let check = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
        // An `Origin` that is present but not readable text is refused,
        // never taken as absent.
        let ok = match req.headers().get("origin").map(|v| v.to_str()) {
            None => origin_ok(None),
            Some(Ok(o)) => origin_ok(Some(o)),
            Some(Err(_)) => false,
        };
        if ok {
            Ok(resp)
        } else {
            let mut r = ErrorResponse::new(Some("origin not allowed\n".into()));
            *r.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
            Err(r)
        }
    };
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(max_message))
        .max_frame_size(Some(max_message));
    tungstenite::accept_hdr_with_config(s, check, Some(config))
        .map_err(|e| std::io::Error::other(e.to_string()))
}

/// Read and drop the request (headers only: a `GET` has no body here).
pub fn consume_request(s: &mut TcpStream) {
    let mut sink = [0u8; 4096];
    let _ = s.read(&mut sink);
}

/// Cache policy: never stored.
pub const NO_STORE: &str = "no-store";
/// Cache policy: revalidate every time (index.html, unhashed files).
pub const NO_CACHE: &str = "no-cache";
/// Cache policy: hashed build assets (`/assets/<name>-<hash>.js`).
pub const IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// Write a complete response that is never cached and close.
pub fn reply(
    s: &mut TcpStream,
    method: &str,
    code: &str,
    ctype: &str,
    body: &[u8],
) -> std::io::Result<()> {
    reply_cached(s, method, code, ctype, NO_STORE, body)
}

/// Write a complete response with a cache policy and close (`HEAD`: no
/// body).
pub fn reply_cached(
    s: &mut TcpStream,
    method: &str,
    code: &str,
    ctype: &str,
    cache: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes())?;
    if method != "HEAD" {
        s.write_all(body)?;
    }
    s.flush()
}

/// `405` for anything but `GET` and `HEAD`; `true` when it was sent.
pub fn refuse_non_get(s: &mut TcpStream, method: &str) -> std::io::Result<bool> {
    if method == "GET" || method == "HEAD" {
        return Ok(false);
    }
    reply(
        s,
        method,
        "405 Method Not Allowed",
        "text/plain",
        b"GET only\n",
    )?;
    Ok(true)
}

fn content_type(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "wasm" => "application/wasm",
        "woff2" => "font/woff2",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        "map" => "application/json",
        _ => "application/octet-stream",
    }
}

/// Where the built web app is looked for without `--static`: `web/dist`
/// next to the binary or up to three directories above it (a repo's
/// `target/{debug,release}/`), then the source tree this binary was built
/// from. The first holding an `index.html` wins.
pub fn default_static_dir() -> Option<PathBuf> {
    let mut c: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let mut d = exe.parent().map(Path::to_path_buf);
        for _ in 0..4 {
            let Some(p) = d else { break };
            c.push(p.join("web/dist"));
            d = p.parent().map(Path::to_path_buf);
        }
    }
    c.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist"));
    c.into_iter().find(|p| p.join("index.html").is_file())
}

/// `path` under `dir`, refusing anything that climbs out.
fn resolve(dir: &Path, path: &str) -> Option<PathBuf> {
    let rel = Path::new(path.trim_start_matches('/'));
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let p = dir.join(rel);
    Some(if p.is_dir() { p.join("index.html") } else { p })
}

/// Answer a request for a file under `dir`; without a directory,
/// `placeholder` for `/` and `/index.html` and `404` for the rest.
pub fn static_file(
    mut s: TcpStream,
    method: &str,
    path: &str,
    dir: Option<&Path>,
    placeholder: &str,
) -> std::io::Result<()> {
    consume_request(&mut s);
    if refuse_non_get(&mut s, method)? {
        return Ok(());
    }
    let not_found =
        |s: &mut TcpStream| reply(s, method, "404 Not Found", "text/plain", b"not found\n");
    let Some(dir) = dir else {
        return if path == "/" || path == "/index.html" {
            reply(
                &mut s,
                method,
                "200 OK",
                "text/html; charset=utf-8",
                placeholder.as_bytes(),
            )
        } else {
            not_found(&mut s)
        };
    };
    match resolve(dir, path).and_then(|p| std::fs::read(&p).ok().map(|b| (p, b))) {
        Some((p, b)) => {
            let cache = if path.starts_with("/assets/") {
                IMMUTABLE
            } else {
                NO_CACHE
            };
            reply_cached(&mut s, method, "200 OK", content_type(&p), cache, &b)
        }
        None => not_found(&mut s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_refuses_escapes() {
        let d = Path::new("/srv/web");
        assert_eq!(resolve(d, "/../etc/passwd"), None);
        assert_eq!(resolve(d, "/a/../../b"), None);
        assert_eq!(
            resolve(d, "/app.js"),
            Some(PathBuf::from("/srv/web/app.js"))
        );
    }

    #[test]
    fn query_values() {
        let q = Query("a=1.5&b=x&c");
        assert_eq!(q.num("a"), Some(1.5));
        assert_eq!(q.num("b"), None);
        assert_eq!(q.raw("b"), Some("x"));
        assert_eq!(q.raw("c"), None);
    }
}
