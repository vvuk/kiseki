// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-httpd`: the small synchronous HTTP front shared by
//! `ks-printer` (the daemon and `replay`): an accept loop with one
//! thread per connection, the request head, plain replies, static files
//! and the WebSocket upgrade (synchronous `tungstenite`, no async
//! runtime). It knows nothing about what is served over the WebSocket.
//!
//! * [`serve`] binds and hands every connection to a handler on its own
//!   thread, with the read and write timeouts set.
//! * [`PeekedHead::peek`] reads the whole request head (at most
//!   [`MAX_HEAD`]) without consuming it, with its cookies and Bearer
//!   credentials (the daemon's token check); a head that arrives in
//!   several reads is waited for, within the budget it is given.
//! * [`Request::peek`] reads the request line without consuming it (the
//!   WebSocket handshake reads the request itself).
//! * [`accept_websocket`] upgrades, with a check of the `Origin` header
//!   and a cap on inbound frames and messages.
//! * [`Limit`] bounds connections served at once (the daemon's own
//!   listeners use it; [`serve`] here has no bound).
//! * [`multipart`] reads a `multipart/form-data` upload as a stream.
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

use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

pub use tungstenite;

pub mod multipart;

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
/// handler's error only ends that connection. No bound on connections.
///
/// A transient `accept` error (EMFILE/ENFILE, ECONNABORTED, a pending
/// network error handed back from accept) does not end the listener: it is
/// logged once per error kind, backed off briefly, and accepting resumes.
pub fn serve<F>(addr: &str, name: &str, handler: F) -> std::io::Result<SocketAddr>
where
    F: Fn(TcpStream) -> std::io::Result<()> + Send + Sync + 'static,
{
    let l = TcpListener::bind(addr)?;
    let bound = l.local_addr()?;
    let handler = std::sync::Arc::new(handler);
    let conn = format!("{name}-conn");
    let who = name.to_string();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            // Kinds already logged (never reset: a kind that keeps coming
            // back between successful accepts is logged once).
            let mut said: Vec<ErrorKind> = Vec::new();
            for s in l.incoming() {
                let s = match s {
                    Ok(s) => s,
                    Err(e) => {
                        if !said.contains(&e.kind()) {
                            said.push(e.kind());
                            eprintln!("{who}: accept failed ({e}); continuing");
                        }
                        // EMFILE/ENFILE spin without a pause; a pause on
                        // every rare error is harmless.
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                };
                let h = handler.clone();
                let _ = std::thread::Builder::new()
                    .name(conn.clone())
                    .spawn(move || {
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

/// A whole request head (request line and headers), read without
/// consuming it: [`PeekedHead::peek`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeekedHead {
    /// The request line's method, path and query.
    pub request: Request,
    /// The headers in order, names lower case, values trimmed.
    pub headers: Vec<(String, String)>,
    /// The blank line ending the head arrived within the bounds; when
    /// `false` the headers are whatever arrived (possibly none).
    pub complete: bool,
    /// Bytes of the head up to and including its blank line (`0` when not
    /// complete): what a reader consumes to reach the body.
    pub len: usize,
}

/// Least time one `peek` waits: a zero read timeout means "no timeout"
/// to the kernel.
const MIN_PEEK: Duration = Duration::from_millis(1);
/// How long to wait before peeking again when the last peek brought
/// nothing new. A peek returns at once while the receive queue holds
/// anything at all, so without this the wait for the rest of a head
/// would be a busy loop.
const PEEK_AGAIN: Duration = Duration::from_millis(10);

impl PeekedHead {
    /// Look at the head of `s` without consuming it: at most [`MAX_HEAD`]
    /// bytes, waiting at most `budget` in all for the blank line. One
    /// buffer of [`MAX_HEAD`] bytes per call, whatever the client sends.
    ///
    /// `MSG_PEEK` does not consume, so every peek answers the receive
    /// queue **from its start**: the length it returns is the total so
    /// far, never an increment (K-731 was reading it as an increment,
    /// which copied a partial head into the buffer again at a growing
    /// offset until the buffer was full and then called it incomplete).
    pub fn peek(s: &TcpStream, budget: Duration) -> std::io::Result<PeekedHead> {
        let end = std::time::Instant::now() + budget;
        let old = s.read_timeout()?;
        let mut buf = vec![0u8; MAX_HEAD];
        let mut n = 0;
        loop {
            // The read timeout is the budget left: one deadline for a
            // peek that has to wait for the first byte.
            let left = end.saturating_duration_since(std::time::Instant::now());
            let _ = s.set_read_timeout(Some(left.max(MIN_PEEK)));
            match s.peek(&mut buf) {
                Ok(0) => break,
                Ok(m) => {
                    let grew = m > n;
                    n = m;
                    if n == buf.len() || head_end(&buf[..n]).is_some() {
                        break;
                    }
                    if left.is_zero() {
                        break;
                    }
                    // The head is still arriving: a peek would answer the
                    // same bytes at once, so wait for more first.
                    if !grew {
                        std::thread::sleep(PEEK_AGAIN.min(left));
                    }
                }
                // The budget passed: judged on what arrived.
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                Err(e) => {
                    let _ = s.set_read_timeout(old);
                    return Err(e);
                }
            }
        }
        let _ = s.set_read_timeout(old);
        Ok(Self::parse(&buf[..n]))
    }

    /// Parse a head from `bytes` (anything after the blank line is
    /// ignored).
    pub fn parse(bytes: &[u8]) -> PeekedHead {
        let (head, complete, len) = match head_end(bytes) {
            Some(e) => (&bytes[..e], true, e),
            None => (bytes, false, 0),
        };
        let text = String::from_utf8_lossy(head);
        let mut lines = text.split('\n').map(|l| l.trim_end_matches('\r'));
        let first = lines.next().unwrap_or("");
        let mut parts = first.split_whitespace();
        let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let mut headers = Vec::new();
        let mut rest: Vec<&str> = lines.collect();
        if !complete {
            // The last line may be cut short: not a header.
            rest.pop();
        }
        for l in rest {
            if let Some((k, v)) = l.split_once(':') {
                headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
        PeekedHead {
            request: Request {
                method: method.into(),
                path: path.into(),
                query: query.into(),
            },
            headers,
            complete,
            len,
        }
    }

    /// Every value of header `name` (lower case), in order.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .iter()
            .filter(move |(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The first value of header `name` (lower case).
    pub fn get(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The value of cookie `name` (the first one sent).
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.all("cookie")
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.trim().trim_matches('"'))
    }

    /// The credentials of `Authorization: Bearer <token>`.
    pub fn bearer(&self) -> Option<&str> {
        let v = self.get("authorization")?;
        let (scheme, rest) = v.split_once(' ')?;
        scheme
            .eq_ignore_ascii_case("bearer")
            .then(|| rest.trim())
            .filter(|t| !t.is_empty())
    }
}

/// The length of the head in `b` up to and including its blank line
/// (`\r\n\r\n` or a bare-LF `\n\n`), if it is there.
fn head_end(b: &[u8]) -> Option<usize> {
    let crlf = b.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
    let lf = b.windows(2).position(|w| w == b"\n\n").map(|i| i + 2);
    match (crlf, lf) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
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

/// Send the reply to a close frame just read from `ws`: tungstenite only
/// queues it, and a connection dropped without it is an abnormal close
/// (1006) to the client, which Firefox counts as a failed connection.
/// Bounded by the connection's write timeout.
pub fn answer_close(ws: &mut WebSocket) {
    // `ConnectionClosed` is the success here; nothing is left to do about
    // any other error.
    let _ = ws.flush();
}

/// Longest request head [`consume_request`] reads before giving up, bytes.
/// A browser `GET`/`HEAD` head (method line + headers) fits in well under
/// this; beyond it the rest is dropped anyway (no body is read here).
pub const MAX_HEAD: usize = 16 * 1024;

/// Read and drop the request head (headers only: a `GET` has no body
/// here) up to the blank line, at most [`MAX_HEAD`] bytes, and stop reading
/// once `budget` has passed (the connection's own read timeout bounds each
/// read, so the whole call takes at most `budget` plus one read timeout: a
/// client that trickles bytes cannot hold the caller longer). Reading to
/// the blank line instead of one chunk means a head over 4 KiB, or one
/// split across TCP segments, is fully consumed before the connection
/// closes, so the later response is not undone by a reset the client sees
/// before it.
pub fn consume_request(s: &mut impl Read, budget: Duration) {
    let end = std::time::Instant::now() + budget;
    let mut head = Vec::with_capacity(4096);
    let mut buf = [0u8; 4096];
    loop {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                // Only the new bytes and the two before them can complete
                // the blank line: `\n\r\n` (which `\r\n\r\n` ends with)
                // or a bare-LF `\n\n` (RFC 9112 lets a server accept a
                // bare LF as a line end).
                let from = head.len().saturating_sub(2);
                head.extend_from_slice(&buf[..n]);
                let tail = &head[from..];
                if tail.windows(3).any(|w| w == b"\n\r\n")
                    || tail.windows(2).any(|w| w == b"\n\n")
                    || head.len() >= MAX_HEAD
                    || std::time::Instant::now() >= end
                {
                    return;
                }
            }
        }
    }
}

/// Longest time [`end_refused`] reads on after an answer.
pub const DRAIN_WITHIN: Duration = Duration::from_secs(2);
/// Most bytes [`end_refused`] reads after an answer.
pub const DRAIN_MAX: u64 = 64 << 20;

/// End a connection that was answered before its request was read in full
/// (a refused upload): shut the sending side, then read and drop what the
/// client still sends, until it closes and for at most [`DRAIN_WITHIN`]
/// and [`DRAIN_MAX`] bytes in all. Closing a socket with unread data sends
/// a reset, which can overtake or discard the answer at the client. A
/// client still sending at the limit can lose the answer all the same. Call
/// it with nothing held that another request waits for.
pub fn end_refused(s: &mut TcpStream) {
    let _ = s.shutdown(std::net::Shutdown::Write);
    drain(s, DRAIN_MAX, DRAIN_WITHIN);
}

/// Read and drop until the peer closes, `max` bytes or `within`; the bytes
/// read. One deadline for all the reads, so a client that trickles its
/// body holds the caller no longer than a silent one.
fn drain(s: &mut TcpStream, max: u64, within: Duration) -> u64 {
    let end = std::time::Instant::now() + within;
    let mut buf = [0u8; 16 * 1024];
    let mut total = 0;
    while total < max {
        let left = end.saturating_duration_since(std::time::Instant::now());
        // A zero timeout is an error (it would mean none).
        if left.is_zero() || s.set_read_timeout(Some(left)).is_err() {
            break;
        }
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => total += n as u64,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    total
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
    reply_with(s, method, code, ctype, cache, &[], body)
}

/// [`reply_cached`] with further headers (`Set-Cookie`,
/// `WWW-Authenticate`); names and values are written as given.
pub fn reply_with(
    s: &mut TcpStream,
    method: &str,
    code: &str,
    ctype: &str,
    cache: &str,
    extra: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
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
    consume_request(&mut s, REQUEST_TIMEOUT);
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
    fn consume_request_reads_to_the_blank_line() {
        // A head larger than one read chunk (split across reads on any
        // real socket): one 4 KiB read would leave the rest unread.
        let head = format!("GET / HTTP/1.1\r\nX-Test: {}\r\n\r\n", "y".repeat(8192));
        let bytes = head.into_bytes();
        let mut c = std::io::Cursor::new(bytes.clone());
        consume_request(&mut c, REQUEST_TIMEOUT);
        assert_eq!(
            c.position() as usize,
            bytes.len(),
            "the whole head was consumed"
        );
    }

    #[test]
    fn consume_request_is_bounded_without_a_blank_line() {
        let mut c = std::io::Cursor::new(vec![b'x'; MAX_HEAD + 100]);
        consume_request(&mut c, REQUEST_TIMEOUT);
        let read = c.position() as usize;
        assert!(read <= MAX_HEAD + 4096, "bounded: read {read} bytes");
    }

    /// A connected pair on loopback.
    fn tcp_pair() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        (l.accept().unwrap().0, c)
    }

    #[test]
    fn draining_ends_at_the_byte_limit() {
        let (mut s, mut c) = tcp_pair();
        c.write_all(&[0u8; 64 * 1024]).unwrap();
        // The client stays connected: only the limit ends this.
        let n = drain(&mut s, 20_000, Duration::from_secs(600));
        assert!((20_000..20_000 + 16 * 1024).contains(&n), "{n}");
    }

    /// Each byte comes well inside the time limit; the limit still holds
    /// for all of them together, whatever the client does.
    #[test]
    fn draining_a_trickling_client_ends_at_the_deadline() {
        let (mut s, mut c) = tcp_pair();
        // Ends with a write error once this side is dropped, else after
        // 20 s with all its bytes sent.
        let j = std::thread::spawn(move || {
            (0..2000).all(|_| {
                std::thread::sleep(Duration::from_millis(10));
                c.write_all(b"x").is_ok()
            })
        });
        drain(&mut s, u64::MAX, Duration::from_millis(200));
        drop(s);
        assert!(!j.join().unwrap(), "read until the client was done");
    }

    /// One byte per read, each read `pause` long: a head split everywhere,
    /// or a client trickling it.
    struct Drip {
        data: Vec<u8>,
        at: usize,
        pause: Duration,
    }

    impl Read for Drip {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(self.pause);
            if self.at >= self.data.len() || buf.is_empty() {
                return Ok(0);
            }
            buf[0] = self.data[self.at];
            self.at += 1;
            Ok(1)
        }
    }

    #[test]
    fn consume_request_finds_a_blank_line_split_across_reads() {
        let head = b"GET / HTTP/1.1\r\nHost: x\r\n\r\nNEXT".to_vec();
        let end = head.len() - 4;
        let mut d = Drip {
            data: head,
            at: 0,
            pause: Duration::ZERO,
        };
        consume_request(&mut d, REQUEST_TIMEOUT);
        assert_eq!(d.at, end, "stops right after the blank line");
        // Review finding 2: a head ending in a bare-LF blank line (or a
        // mix) ends there too, not at the read timeout or the budget.
        for head in [
            &b"GET / HTTP/1.0\n\nNEXT"[..],
            b"GET / HTTP/1.1\nHost: x\n\nNEXT",
            b"GET / HTTP/1.1\nHost: x\n\r\nNEXT",
            b"GET / HTTP/1.1\r\nHost: x\r\n\nNEXT",
        ] {
            let mut d = Drip {
                data: head.to_vec(),
                at: 0,
                pause: Duration::ZERO,
            };
            consume_request(&mut d, REQUEST_TIMEOUT);
            assert_eq!(d.at, head.len() - 4, "{:?}", String::from_utf8_lossy(head));
        }
    }

    #[test]
    fn consume_request_stops_a_trickling_client_at_its_budget() {
        // 16 KiB at 2 ms a byte would take half a minute.
        let mut d = Drip {
            data: vec![b'x'; MAX_HEAD + 100],
            at: 0,
            pause: Duration::from_millis(2),
        };
        let t = std::time::Instant::now();
        consume_request(&mut d, Duration::from_millis(50));
        let took = t.elapsed();
        assert!(
            took < Duration::from_secs(2),
            "bounded by the budget: {took:?}"
        );
        assert!(d.at < MAX_HEAD, "stopped by time, not by the size cap");
    }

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
    fn peeked_head_parses_headers_cookies_and_bearer() {
        let raw: &[u8] =
            b"GET /api/ws?x=1 HTTP/1.1\r\nHost: a\r\nCookie: a=1; kiseki_token=abc\r\n\
              Cookie: b=2\r\nAuthorization: Bearer  t0k \r\n\r\nBODY";
        let h = PeekedHead::parse(raw);
        assert!(h.complete);
        assert_eq!(h.len, raw.len() - 4, "the head ends before BODY");
        assert_eq!(h.request.method, "GET");
        assert_eq!(h.request.path, "/api/ws");
        assert_eq!(h.request.query, "x=1");
        assert_eq!(h.get("host"), Some("a"));
        assert_eq!(h.cookie("kiseki_token"), Some("abc"));
        assert_eq!(h.cookie("b"), Some("2"));
        assert_eq!(h.cookie("c"), None);
        assert_eq!(h.bearer(), Some("t0k"));
        let basic = PeekedHead::parse(b"GET / HTTP/1.1\nAuthorization: Basic eA==\n\n");
        assert!(basic.complete);
        assert_eq!(basic.bearer(), None);
        // Cut short: the partial last line is not a header.
        let cut = PeekedHead::parse(b"GET / HTTP/1.1\r\nCookie: kiseki_token=ab");
        assert!(!cut.complete);
        assert_eq!(cut.len, 0);
        assert_eq!(cut.cookie("kiseki_token"), None);
        assert_eq!(PeekedHead::parse(b"").request.method, "");
    }

    /// A head that arrives in two writes is read whole, not called
    /// incomplete at once (K-731: `MSG_PEEK` answers the queue from its
    /// start, so the length it returns is the total, not an increment).
    #[test]
    fn peek_reads_a_head_that_arrives_in_two_writes() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let writer = std::thread::spawn(move || {
            let mut c = TcpStream::connect(addr).unwrap();
            c.write_all(b"GET /server/info HTTP/1.1\r\nHost: shim\r\n")
                .unwrap();
            c.flush().unwrap();
            // The rest only after the server has had a good look at the
            // first part: exactly the shape a split head has.
            std::thread::sleep(Duration::from_millis(150));
            c.write_all(b"Accept: application/json\r\nConnection: close\r\n\r\n")
                .unwrap();
            c.flush().unwrap();
            // Hold the connection open until the server is done.
            std::thread::sleep(Duration::from_millis(200));
        });
        let (s, _) = l.accept().unwrap();
        let t = std::time::Instant::now();
        let head = PeekedHead::peek(&s, Duration::from_secs(2)).unwrap();
        let took = t.elapsed();
        assert!(head.complete, "the whole head was read: {head:?}");
        assert_eq!(head.request.method, "GET");
        assert_eq!(head.request.path, "/server/info");
        assert_eq!(head.get("host"), Some("shim"));
        assert_eq!(head.get("accept"), Some("application/json"));
        assert_eq!(
            head.len,
            b"GET /server/info HTTP/1.1\r\nHost: shim\r\nAccept: application/json\r\nConnection: close\r\n\r\n".len(),
            "the length is the whole head, counted once"
        );
        assert!(
            took >= Duration::from_millis(100) && took < Duration::from_secs(2),
            "it waited for the rest and no longer: {took:?}"
        );
        // The head is still there to be read: peeking consumed nothing.
        let again = PeekedHead::peek(&s, Duration::from_millis(100)).unwrap();
        assert_eq!(again.len, head.len);
        writer.join().unwrap();
    }

    /// A client that says nothing is judged on nothing, at its budget.
    #[test]
    fn peek_gives_up_on_a_silent_client_at_its_budget() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let silent = std::thread::spawn(move || {
            let c = TcpStream::connect(addr).unwrap();
            std::thread::sleep(Duration::from_millis(400));
            drop(c);
        });
        let (s, _) = l.accept().unwrap();
        let t = std::time::Instant::now();
        let head = PeekedHead::peek(&s, Duration::from_millis(100)).unwrap();
        let took = t.elapsed();
        assert!(!head.complete && head.len == 0 && head.request.method.is_empty());
        assert!(took < Duration::from_secs(1), "{took:?}");
        silent.join().unwrap();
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
