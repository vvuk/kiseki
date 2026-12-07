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
//! * `/monitor/ws` and `/monitor/history` are the same two endpoints
//!   ([`WS_ALIAS`], [`HISTORY_ALIAS`]): the paths the daemon forwards to
//!   this server (`docs/daemon-front-door-proposal.md` section 4), so the
//!   Monitor page uses one path whichever server served it.
//! * Anything else is a file from the static directory (`index.html` for
//!   `/`; files under `/assets/` carry a content hash in their name and are
//!   cached for a year, everything else is revalidated; symbolic links
//!   inside the directory are followed: a local tool's own build; served by
//!   `kiseki-httpd`), or, without one, a built-in page that says how to build the web
//!   app.
//!
//! The history lock is held only to copy `Arc` pointers. A client that does
//! not keep up loses live records (a bounded queue per client, dropped
//! when full); a client whose writes block for [`WRITE_TIMEOUT`] is
//! disconnected. A WebSocket client that has had nothing for
//! [`PING_EVERY`] is sent a ping, so a proxy between the two (the
//! daemon's) can tell a quiet feed from a hung monitor.

use crate::history::{History, range_lines};
use kiseki_httpd::{Query, Request, consume_request, refuse_non_get, reply, static_file};
use kiseki_telemetry::Record;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tungstenite::Message;

pub use kiseki_httpd::{WRITE_TIMEOUT, default_static_dir};

/// The daemon's path of the feed, answered here too.
pub const WS_ALIAS: &str = "/monitor/ws";
/// The daemon's path of the history range, answered here too.
pub const HISTORY_ALIAS: &str = "/monitor/history";
/// Longest silence towards a WebSocket client before a ping (the daemon's
/// proxy closes a connection whose monitor is silent for 90 s).
pub const PING_EVERY: Duration = Duration::from_secs(30);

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
    serve_with(addr, static_dir, history, hub, PING_EVERY)
}

/// [`serve`] with the ping interval given ([`PING_EVERY`] in
/// production; tests shorten it).
pub fn serve_with(
    addr: &str,
    static_dir: Option<PathBuf>,
    history: Arc<Mutex<History>>,
    hub: Hub,
    ping_every: Duration,
) -> std::io::Result<SocketAddr> {
    kiseki_httpd::serve(addr, "web", move |s| {
        handle(s, static_dir.as_deref(), &history, &hub, ping_every)
    })
}

fn handle(
    s: TcpStream,
    dir: Option<&Path>,
    history: &Mutex<History>,
    hub: &Hub,
    ping_every: Duration,
) -> std::io::Result<()> {
    let req = Request::peek(&s)?;
    let q = req.query();
    if req.path == "/ws" || req.path == WS_ALIAS {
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
            ping_every,
        );
    }
    if req.path == "/history" || req.path == HISTORY_ALIAS {
        return range(s, &req.method, &q, history);
    }
    static_file(s, &req.method, &req.path, dir, PLACEHOLDER)
}

/// Longest inbound WebSocket message (the feed takes none of substance).
const MAX_INBOUND: usize = 64 << 10;

/// How many backlog messages go out between flushes.
const FLUSH_EVERY: usize = 64;

fn websocket(
    s: TcpStream,
    history: &Mutex<History>,
    hub: &Hub,
    full_s: f64,
    every_s: f64,
    cap: usize,
    ping_every: Duration,
) -> std::io::Result<()> {
    // No Origin check: the feed is read-only (docs/monitor.md).
    let mut ws = kiseki_httpd::accept_websocket(s.try_clone()?, MAX_INBOUND, |_| true)?;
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
    let mut sent = std::time::Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(l) => {
                sent = std::time::Instant::now();
                ws.write(Message::text(l.as_ref()))
                    .map_err(std::io::Error::other)?;
                // Everything else queued, then one flush.
                while let Ok(l) = rx.try_recv() {
                    ws.write(Message::text(l.as_ref()))
                        .map_err(std::io::Error::other)?;
                }
                ws.flush().map_err(std::io::Error::other)?;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if sent.elapsed() >= ping_every {
                    sent = std::time::Instant::now();
                    ws.send(Message::Ping(Default::default()))
                        .map_err(std::io::Error::other)?;
                }
            }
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
    consume_request(&mut s, kiseki_httpd::REQUEST_TIMEOUT);
    if refuse_non_get(&mut s, method)? {
        return Ok(());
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
