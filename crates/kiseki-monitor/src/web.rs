// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `--web`: a WebSocket feed, a history range request and a static-file
//! server on one port, for the web UI (part 2).
//!
//! * `GET /ws[?full_s=60&every_s=1&cap=3600]` upgrades to a WebSocket (one
//!   JSON record per text message, the tap's lines unchanged). A new client
//!   gets, in order: the `hello`; a bounded backlog (the last `full_s`
//!   seconds of snapshots at full rate, as far as the history holds them
//!   at full rate, then two per `every_s` seconds before that carrying
//!   each bucket's minima and maxima ([`crate::history::thin`]), at most
//!   `cap` snapshots, oldest first), then every event kept (500 at most);
//!   `{"type":"backlog_end"}`; then every live record. Only the current
//!   session's data is served: earlier sessions are dropped.
//!   The monitor's own state ([`MonitorStatus`], `{"type":"monitor",...}`)
//!   comes first and again whenever it changes; on a new session it comes
//!   before the new stream's hello.
//! * `GET /history?from=T&to=T[&step=S]` returns the snapshots and events
//!   with `from <= t_s <= to` (the tap's `t_s`) as NDJSON, thinned to two
//!   snapshots (minima, maxima) per `step` seconds (default: chosen so
//!   that at most 3600 come back).
//! * Anything else is a file from the static directory (`index.html` for
//!   `/`; files under `/assets/` carry a content hash in their name and are
//!   cached for a year, everything else is revalidated; symbolic links
//!   inside the directory are followed: a local tool's own build), or, without one, a built-in page that says how to build the web
//!   app.
//!
//! The history lock is held only to copy `Arc` pointers. A client that does
//! not keep up loses live records (a bounded queue per client, dropped
//! when full); a client whose writes block for [`WRITE_TIMEOUT`] is
//! disconnected.

use crate::history::{History, range_lines};
use kiseki_telemetry::Record;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tungstenite::Message;

/// Default listen address.
pub const DEFAULT_ADDR: &str = "127.0.0.1:8765";
/// Default full-rate part of a new client's backlog, s.
pub const BACKLOG_FULL_S: f64 = 60.0;
/// Default spacing of the older part of the backlog, s.
pub const BACKLOG_EVERY_S: f64 = 1.0;
/// Default cap on backlog snapshots (about 9 MB of JSON).
pub const BACKLOG_CAP: usize = 3600;
/// Largest `cap` a client may ask for.
pub const BACKLOG_CAP_MAX: usize = 20_000;
/// Snapshots `/history` returns without an explicit `step`.
pub const RANGE_AUTO_MAX: usize = 3600;
/// Live records queued per client before they are dropped.
pub const CLIENT_QUEUE: usize = 256;
/// A blocked client write longer than this disconnects the client.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// The page served without a static directory (how to build the web app).
pub const PLACEHOLDER: &str = include_str!("../web/index.html");

/// The monitor's own state, sent to the web clients as
/// `{"type":"monitor",...}` (`web/src/lib/telemetry/types.ts`
/// `MonitorStatus`, checked by `tests/schema.rs`).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MonitorStatus {
    /// `live` (reading a tap) or `replay` (playing a recording).
    pub mode: String,
    /// The monitor's connection state, e.g. `connected to ...`.
    pub status: String,
    /// A replay has played to its end.
    pub ended: bool,
    /// The stream session ([`History::session`]): a new value means a new
    /// stream (a second print, a restarted host); a page clears what it
    /// holds.
    pub session: u64,
    /// Snapshots missing from the tap's sequence as the monitor received
    /// it at full rate (thinning is not counted).
    pub dropped: u64,
}

impl MonitorStatus {
    /// The record as a line.
    pub fn to_line(&self) -> String {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            o.insert("type".into(), "monitor".into());
        }
        v.to_string()
    }
}

/// The live side: fans records out to the WebSocket clients.
#[derive(Clone, Default)]
pub struct Hub {
    clients: Arc<Mutex<Vec<SyncSender<Arc<str>>>>>,
    status: Arc<Mutex<(MonitorStatus, Option<Arc<str>>)>>,
}

impl Hub {
    /// Send one line to every client (dropped for a full one).
    pub fn broadcast(&self, line: &Arc<str>) {
        if let Ok(mut c) = self.clients.lock() {
            c.retain(|tx| {
                !matches!(
                    tx.try_send(line.clone()),
                    Err(TrySendError::Disconnected(_))
                )
            });
        }
    }

    /// Set the connection part of the monitor's state (sent now if it
    /// changed, and first to every new client).
    pub fn set_status(&self, mode: &str, status: &str, ended: bool) {
        self.update(|m| {
            m.mode = mode.into();
            m.status = status.into();
            m.ended = ended;
        });
    }

    /// Set the stream part (session, drops) of the monitor's state.
    pub fn set_stream(&self, session: u64, dropped: u64) {
        self.update(|m| {
            m.session = session;
            m.dropped = dropped;
        });
    }

    /// The current state.
    pub fn status(&self) -> MonitorStatus {
        self.status.lock().map(|s| s.0.clone()).unwrap_or_default()
    }

    fn update(&self, f: impl FnOnce(&mut MonitorStatus)) {
        let line = {
            let Ok(mut s) = self.status.lock() else {
                return;
            };
            let mut m = s.0.clone();
            f(&mut m);
            if s.1.is_some() && m == s.0 {
                return;
            }
            let line: Arc<str> = m.to_line().into();
            *s = (m, Some(line.clone()));
            line
        };
        self.broadcast(&line);
    }

    /// Connected WebSocket clients.
    pub fn clients(&self) -> usize {
        self.clients.lock().map_or(0, |c| c.len())
    }
}

/// Serve on `addr` until the process ends; returns the bound address.
pub fn serve(
    addr: &str,
    static_dir: Option<PathBuf>,
    history: Arc<Mutex<History>>,
    hub: Hub,
) -> std::io::Result<SocketAddr> {
    let l = TcpListener::bind(addr)?;
    let bound = l.local_addr()?;
    std::thread::Builder::new()
        .name("web".into())
        .spawn(move || {
            for s in l.incoming().map_while(Result::ok) {
                let (dir, h, hub) = (static_dir.clone(), history.clone(), hub.clone());
                let _ = std::thread::Builder::new()
                    .name("web-conn".into())
                    .spawn(move || {
                        let _ = handle(s, dir.as_deref(), &h, &hub);
                    });
            }
        })?;
    Ok(bound)
}

fn handle(
    s: TcpStream,
    dir: Option<&Path>,
    history: &Mutex<History>,
    hub: &Hub,
) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(WRITE_TIMEOUT))?;
    // Look at the request line without consuming it (the WebSocket
    // handshake reads the request itself).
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
    let q = Query(query);
    if path == "/ws" {
        let cap = q
            .num("cap")
            .map_or(BACKLOG_CAP, |c| (c.max(0.0) as usize).min(BACKLOG_CAP_MAX));
        return websocket(
            s,
            history,
            hub,
            q.num("full_s").unwrap_or(BACKLOG_FULL_S),
            q.num("every_s").unwrap_or(BACKLOG_EVERY_S),
            cap,
        );
    }
    if path == "/history" {
        return range(s, method, &q, history);
    }
    static_file(s, method, path, dir)
}

/// The query string of a request.
struct Query<'a>(&'a str);

impl Query<'_> {
    fn raw(&self, k: &str) -> Option<&str> {
        self.0
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v)
    }

    /// A finite number, `None` when absent or not a number.
    fn num(&self, k: &str) -> Option<f64> {
        self.raw(k)?.parse().ok().filter(|v: &f64| v.is_finite())
    }
}

/// How many backlog messages go out between flushes.
const FLUSH_EVERY: usize = 64;

fn websocket(
    s: TcpStream,
    history: &Mutex<History>,
    hub: &Hub,
    full_s: f64,
    every_s: f64,
    cap: usize,
) -> std::io::Result<()> {
    let mut ws = tungstenite::accept(s.try_clone()?).map_err(std::io::Error::other)?;
    // Register before copying the history: a record arriving in between
    // is then sent twice at worst (clients key snapshots by `seq`), never
    // lost.
    let (tx, rx): (SyncSender<Arc<str>>, Receiver<Arc<str>>) = sync_channel(CLIENT_QUEUE);
    if let Ok(mut c) = hub.clients.lock() {
        c.push(tx);
    }
    // Pointers only under the lock; nothing is serialised or sent.
    let b = history
        .lock()
        .map(|h| h.backlog(full_s.max(0.0)))
        .unwrap_or_default();
    // Thinned outside the lock.
    let snaps = b.snaps(every_s.max(0.0), cap);
    let end: Arc<str> = Record::BacklogEnd.to_line().into();
    let status = hub.status.lock().ok().and_then(|s| s.1.clone());
    let mut n = 0usize;
    for l in status
        .iter()
        .chain(&b.hello)
        .chain(&snaps)
        .chain(&b.events)
        .chain([&end])
    {
        ws.write(Message::text(l.as_ref()))
            .map_err(std::io::Error::other)?;
        n += 1;
        if n.is_multiple_of(FLUSH_EVERY) {
            ws.flush().map_err(std::io::Error::other)?;
        }
    }
    ws.flush().map_err(std::io::Error::other)?;
    s.set_read_timeout(Some(Duration::from_millis(20)))?;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(l) => {
                ws.write(Message::text(l.as_ref()))
                    .map_err(std::io::Error::other)?;
                // Everything else queued, then one flush.
                while let Ok(l) = rx.try_recv() {
                    ws.write(Message::text(l.as_ref()))
                        .map_err(std::io::Error::other)?;
                }
                ws.flush().map_err(std::io::Error::other)?;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return Ok(()),
        }
        // Answer pings, notice a close.
        match ws.read() {
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(std::io::Error::other(e)),
        }
    }
}

/// `GET /history?from=&to=[&step=]`: NDJSON of a time range.
fn range(
    mut s: TcpStream,
    method: &str,
    q: &Query,
    history: &Mutex<History>,
) -> std::io::Result<()> {
    let mut sink = [0u8; 4096];
    let _ = s.read(&mut sink);
    if method != "GET" && method != "HEAD" {
        return reply(
            &mut s,
            method,
            "405 Method Not Allowed",
            "text/plain",
            b"GET only\n",
        );
    }
    for k in ["from", "to", "step"] {
        if q.raw(k).is_some() && q.num(k).is_none() {
            let msg = format!("bad {k}: a number (seconds of the tap's t_s)\n");
            return reply(
                &mut s,
                method,
                "400 Bad Request",
                "text/plain",
                msg.as_bytes(),
            );
        }
    }
    let (from, to) = (
        q.num("from").unwrap_or(0.0),
        q.num("to").unwrap_or(f64::MAX),
    );
    let step = q.num("step").unwrap_or(0.0);
    let max = if step > 0.0 {
        BACKLOG_CAP_MAX
    } else {
        RANGE_AUTO_MAX
    };
    // Pointers only under the lock.
    let (snaps, events) = history
        .lock()
        .map(|h| h.range(from, to))
        .unwrap_or_default();
    let lines = range_lines(&snaps, events, step, max);
    let mut body = Vec::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
    for l in &lines {
        body.extend_from_slice(l.as_bytes());
        body.push(b'\n');
    }
    reply(&mut s, method, "200 OK", "application/x-ndjson", &body)
}

/// Cache policy of a response.
const NO_STORE: &str = "no-store";
/// Revalidate every time (index.html, unhashed files).
const NO_CACHE: &str = "no-cache";
/// Hashed build assets (`/assets/<name>-<hash>.js`).
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

fn reply(
    s: &mut TcpStream,
    method: &str,
    code: &str,
    ctype: &str,
    body: &[u8],
) -> std::io::Result<()> {
    reply_cached(s, method, code, ctype, NO_STORE, body)
}

fn reply_cached(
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

fn static_file(
    mut s: TcpStream,
    method: &str,
    path: &str,
    dir: Option<&Path>,
) -> std::io::Result<()> {
    // Consume the request (headers only: GET has no body here).
    let mut sink = [0u8; 4096];
    let _ = s.read(&mut sink);
    if method != "GET" && method != "HEAD" {
        return reply(
            &mut s,
            method,
            "405 Method Not Allowed",
            "text/plain",
            b"GET only\n",
        );
    }
    let Some(dir) = dir else {
        return if path == "/" || path == "/index.html" {
            reply(
                &mut s,
                method,
                "200 OK",
                "text/html; charset=utf-8",
                PLACEHOLDER.as_bytes(),
            )
        } else {
            reply(
                &mut s,
                method,
                "404 Not Found",
                "text/plain",
                b"not found\n",
            )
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
        None => reply(
            &mut s,
            method,
            "404 Not Found",
            "text/plain",
            b"not found\n",
        ),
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
}
