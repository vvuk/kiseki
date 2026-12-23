// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The monitor's live feed, as a library for a host that serves HTTP itself
//!: a WebSocket loop over an accepted
//! connection, the range reply, the [`Hub`] that fans records out, and the
//! monitor's own state ([`MonitorStatus`]). No static files, no listener:
//! the caller routes `/monitor/ws` ([`WS_PATH`]) to [`serve_websocket`] and
//! `/monitor/history` ([`HISTORY_PATH`]) to [`serve_range`].
//!
//! * The WebSocket carries one JSON record per text message, the tap's
//!   lines unchanged (`?full_s=60&every_s=1&cap=3600`). A new client gets,
//!   in order: the monitor state; the `hello`; a bounded backlog (the last
//!   `full_s` seconds of snapshots at full rate, as far as the history
//!   holds them at full rate, then two per `every_s` seconds before that
//!   carrying each bucket's minima and maxima ([`crate::history::thin`]),
//!   at most `cap` snapshots, oldest first), then every event kept (500 at
//!   most); `{"type":"backlog_end"}`; then every live record. Only the
//!   current session's data is served: earlier sessions are dropped. The
//!   monitor state ([`MonitorStatus`], `{"type":"monitor",...}`) comes
//!   again whenever it changes; on a new session it comes before the new
//!   stream's hello.
//! * The range reply (`?from=T&to=T[&step=S]`) returns the snapshots and
//!   events with `from <= t_s <= to` (the tap's `t_s`) as NDJSON, thinned
//!   to two snapshots (minima, maxima) per `step` seconds (default: chosen
//!   so that at most 3600 come back).
//!
//! The history lock is held only to copy `Arc` pointers. A client that does
//! not keep up loses live records (a bounded queue per client, dropped
//! when full), never a monitor state or a new stream's hello: those are
//! queued beyond the bound, in order, and a client with no room even for
//! one (another [`CLIENT_QUEUE`] lines) is disconnected, to get both on
//! reconnect. A client whose writes block for [`WRITE_TIMEOUT`] is
//! disconnected. A WebSocket client that has had nothing for
//! [`PING_EVERY`] is sent a ping. A client gone without a FIN is found only
//! once the records (or pings) fill the socket's send buffer and a write
//! blocks for [`WRITE_TIMEOUT`]; there is no read deadline.

use crate::history::{History, range_lines};
use kiseki_httpd::{Query, consume_request, refuse_non_get, reply};
use kiseki_telemetry::Record;
use std::net::TcpStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tungstenite::Message;

pub use kiseki_httpd::WRITE_TIMEOUT;

/// The path of the feed.
pub const WS_PATH: &str = "/monitor/ws";
/// The path of the history range.
pub const HISTORY_PATH: &str = "/monitor/history";
/// Longest silence towards a WebSocket client before a ping.
pub const PING_EVERY: Duration = Duration::from_secs(30);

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
/// Lines queued per client before live records are dropped.
pub const CLIENT_QUEUE: usize = 256;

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
    clients: Arc<Mutex<Clients>>,
    status: Arc<Mutex<(MonitorStatus, Option<Arc<str>>)>>,
}

/// The clients' queues, and whether [`Hub::disconnect_all`] closed the hub
/// for good (a later client is not registered).
#[derive(Default)]
struct Clients {
    queues: Vec<(SyncSender<Arc<str>>, Arc<AtomicUsize>)>,
    closed: bool,
}

/// A client's end of its queue.
struct Queue {
    rx: Receiver<Arc<str>>,
    /// Lines in the queue now.
    queued: Arc<AtomicUsize>,
}

impl Queue {
    fn recv_timeout(&self, t: Duration) -> Result<Arc<str>, RecvTimeoutError> {
        self.rx.recv_timeout(t).inspect(|_| self.took())
    }

    fn try_recv(&self) -> Option<Arc<str>> {
        self.rx.try_recv().ok().inspect(|_| self.took())
    }

    fn took(&self) {
        self.queued.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Hub {
    /// Send one live record to every client (dropped for a full one).
    pub fn broadcast(&self, line: &Arc<str>) {
        self.send(line, false);
    }

    /// Send a new stream's hello to every client, never dropped: a page
    /// that cleared on the new session shows nothing without it.
    pub fn broadcast_hello(&self, line: &Arc<str>) {
        self.send(line, true);
    }

    /// Queue `line`; with `keep` it may not be dropped: it goes past
    /// [`CLIENT_QUEUE`], and a client without room for it is removed.
    fn send(&self, line: &Arc<str>, keep: bool) {
        if let Ok(mut c) = self.clients.lock() {
            c.queues.retain(|(tx, queued)| {
                if !keep && queued.load(Ordering::SeqCst) >= CLIENT_QUEUE {
                    return true;
                }
                // Counted before the client can take it.
                queued.fetch_add(1, Ordering::SeqCst);
                // Full (only a kept line can find it so) or gone.
                tx.try_send(line.clone()).is_ok()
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
        // Sent under the lock, so the last state a client gets is the
        // current one.
        self.send(&line, true);
    }

    /// Connected WebSocket clients.
    pub fn clients(&self) -> usize {
        self.clients.lock().map_or(0, |c| c.queues.len())
    }

    /// Drop every client's queue and close the hub for good: each
    /// [`serve_websocket`] loop ends at its next look (within 100 ms), and
    /// one that registers later (its handshake was under way) ends at once.
    /// Works on a poisoned lock too (a host that abandons the feed after a
    /// panic in it).
    pub fn disconnect_all(&self) {
        let mut c = self
            .clients
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        c.queues.clear();
        c.closed = true;
    }

    /// Register a new client's queue; `None` when the hub is closed (or its
    /// lock poisoned): the client gets nothing more.
    fn register(&self) -> Option<Queue> {
        // Twice the bound: the upper half is for kept lines only.
        let (tx, rx) = sync_channel(2 * CLIENT_QUEUE);
        let queued = Arc::new(AtomicUsize::new(0));
        match self.clients.lock() {
            Ok(mut c) if !c.closed => {
                c.queues.push((tx, queued.clone()));
                Some(Queue { rx, queued })
            }
            _ => None,
        }
    }
}

/// Longest inbound WebSocket message (the feed takes none of substance).
const MAX_INBOUND: usize = 64 << 10;

/// How many backlog messages go out between flushes.
const FLUSH_EVERY: usize = 64;

/// Answer a WebSocket upgrade request on `s` (the request still unread:
/// [`kiseki_httpd::Request::peek`]) and serve the feed until the client
/// leaves, a write fails or the hub drops it. `q` is the request's query.
pub fn serve_websocket(
    s: TcpStream,
    q: &Query,
    history: &Mutex<History>,
    hub: &Hub,
    ping_every: Duration,
) -> std::io::Result<()> {
    let cap = q
        .num("cap")
        .map_or(BACKLOG_CAP, |c| (c.max(0.0) as usize).min(BACKLOG_CAP_MAX));
    let full_s = q.num("full_s").unwrap_or(BACKLOG_FULL_S);
    let every_s = q.num("every_s").unwrap_or(BACKLOG_EVERY_S);
    // No Origin check here: the feed is read-only (docs/monitor.md); a host
    // that wants one makes it before calling.
    let mut ws = kiseki_httpd::accept_websocket(s.try_clone()?, MAX_INBOUND, |_| true)?;
    // Register before copying the history: a record arriving in between
    // is then sent twice at worst (clients key snapshots by `seq`), never
    // lost. A closed hub (the host abandoned the feed during the
    // handshake) takes no new client: it would get a backlog and then
    // nothing, forever.
    let Some(rx) = hub.register() else {
        let _ = ws.close(None);
        let _ = ws.flush();
        return Ok(());
    };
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
        .chain(&b.load_cells)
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
                while let Some(l) = rx.try_recv() {
                    ws.write(Message::text(l.as_ref()))
                        .map_err(std::io::Error::other)?;
                }
                ws.flush().map_err(std::io::Error::other)?;
            }
            Err(RecvTimeoutError::Timeout) => {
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
            Ok(Message::Close(_)) => {
                kiseki_httpd::answer_close(&mut ws);
                return Ok(());
            }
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

/// `GET /monitor/history?from=&to=[&step=]`: NDJSON of a time range.
pub fn serve_range(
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn drain(q: &Queue) -> Vec<Arc<str>> {
        std::iter::from_fn(|| q.try_recv()).collect()
    }

    /// A client whose queue has overflowed still gets the monitor state,
    /// after the records queued before it.
    #[test]
    fn a_full_queue_drops_records_but_never_the_monitor_state() {
        let hub = Hub::default();
        let q = hub.register().unwrap();
        let record: Arc<str> = "record".into();
        for _ in 0..3 * CLIENT_QUEUE {
            hub.broadcast(&record);
        }
        hub.set_status("replay", "replayed x", true);
        hub.broadcast(&record);
        let got = drain(&q);
        assert_eq!(got.len(), CLIENT_QUEUE + 1);
        assert_eq!(got.last().unwrap().as_ref(), hub.status().to_line());
        // Read again: records flow again.
        hub.broadcast(&record);
        assert_eq!(drain(&q), [record]);
    }

    /// The hello of a new stream follows its monitor state into a full
    /// queue.
    #[test]
    fn a_full_queue_never_drops_a_new_streams_hello() {
        let hub = Hub::default();
        let q = hub.register().unwrap();
        for _ in 0..CLIENT_QUEUE {
            hub.broadcast(&"record".into());
        }
        hub.set_stream(2, 0);
        let hello: Arc<str> = "hello".into();
        hub.broadcast_hello(&hello);
        let got = drain(&q);
        assert_eq!(got.len(), CLIENT_QUEUE + 2);
        assert_eq!(got[CLIENT_QUEUE].as_ref(), hub.status().to_line());
        assert_eq!(got[CLIENT_QUEUE + 1], hello);
    }

    /// A client with no room even for the state is dropped (it reconnects
    /// and gets the state first).
    #[test]
    fn a_client_with_no_room_for_the_state_is_dropped() {
        let hub = Hub::default();
        let q = hub.register().unwrap();
        for i in 0..=2 * CLIENT_QUEUE {
            assert_eq!(hub.clients(), 1, "{i}");
            hub.set_stream(i as u64, 0);
        }
        assert_eq!(hub.clients(), 0);
        assert_eq!(drain(&q).len(), 2 * CLIENT_QUEUE);
    }
}
