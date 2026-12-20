// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Monitor tab's own connection to the monitor feed (the daemon's TCP
//! port at `/monitor/ws`, `docs/monitor.md`), on a helper thread: the main
//! thread never connects, reads or waits on it. It is started the first
//! time the Monitor tab is shown and runs until the TUI leaves.
//!
//! The thread connects, reads records, parses them and hands them over on
//! a bounded channel; the connection's state is kept in a shared cell the
//! main thread copies each poll. Everything it takes from the server is
//! bounded, in bytes of what is held (the parsed form included):
//!
//! - the handshake's answer: [`MAX_HANDSHAKE`] bytes within the connect
//!   wait;
//! - a message: [`MAX_MESSAGE`] bytes and [`MAX_CONTAINERS`] JSON objects
//!   and arrays (counted before it is parsed, so a message cannot parse
//!   into more than that), and a snapshot or hello at most [`MAX_DEVICES`]
//!   devices of [`MAX_MOTORS`] motors, [`MAX_HEATERS`] heaters and
//!   [`MAX_FANS`] fans (and no more than its hello names); more is
//!   counted as not a record;
//! - an event's text: [`EVENT_TEXT`] bytes of message, [`EVENT_WORD`] of
//!   source and level (cut, not refused);
//! - the channel: [`CHANNEL`] records and [`CHANNEL_BYTES`] bytes. When it
//!   is full the thread stops reading the socket until the main thread has
//!   taken records (back-pressure): the backlog is never dropped for want
//!   of room;
//! - the backlog: [`MAX_BACKLOG`] records; live records: [`MAX_RATE`] a
//!   second. Over these: dropped and counted.
//!
//! What the tab keeps of it is bounded by `crate::monitor::FEED_BUDGET`.
//!
//! Time: no complete message for [`Timing::silent`] (10 s) ends the
//! connection, whatever the bytes trickle in at (the deadline is checked
//! on every read of the socket, not between messages), so a message's
//! first byte has at most that long to become a whole message. Time spent
//! waiting for room in the channel does not count. Dropping the [`Feed`]
//! shuts the TCP socket down at once and the thread ends within one read
//! poll ([`Timing::poll`], 250 ms). The name lookup of the feed's host is
//! the one wait without a bound (the system's resolver; the UI does not
//! wait on it).
//!
//! The credential goes only into the request's `Authorization` header: it
//! is in no state text, error or log line ([`FeedConfig`]'s `Debug` hides
//! it).

use kiseki_cli::monitor_cmd::Target;
use kiseki_monitor::feed::MonitorStatus;
use kiseki_telemetry::{Event, Hello, Record};
use kiseki_time::Clock;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::Message;
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::WebSocketConfig;

/// Where the feed is and the credential sent (already a credential: a
/// password hashed, the default password's when none was given).
#[derive(Clone)]
pub struct FeedConfig {
    /// The feed's address and path.
    pub target: Target,
    /// The `Authorization: Bearer` value (`None`: no header).
    pub credential: Option<String>,
}

impl std::fmt::Debug for FeedConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedConfig")
            .field("target", &self.target.to_string())
            .field("credential", &self.credential.as_ref().map(|_| "(set)"))
            .finish()
    }
}

/// The backlog asked for: 60 s at full rate, then one snapshot a second,
/// 1,800 at most (the monitor feed's query, `docs/monitor.md`).
pub const QUERY: &str = "?full_s=60&every_s=1&cap=1800";

/// The largest message taken, bytes; a longer one ends the connection.
/// The largest real record is a snapshot (two devices, six motors, two
/// heaters, four fans: the recorded Trident print): 3.0 KB as recorded,
/// 4.0 KB with the relay maxima and the device's link counters set on
/// both devices at full digits (a live daemon sends them); a hello is
/// under 1 KB. This is 16 times the 4.0 KB.
pub const MAX_MESSAGE: usize = 64 * 1024;

/// JSON objects and arrays one message may hold, counted before it is
/// parsed (each becomes a parsed struct or vector; a snapshot at the
/// limits below holds about 1,300).
pub const MAX_CONTAINERS: usize = 2048;

/// Devices a snapshot or hello may name.
pub const MAX_DEVICES: usize = 32;

/// Motors per device.
pub const MAX_MOTORS: usize = 32;

/// Heaters a snapshot or hello may name.
pub const MAX_HEATERS: usize = 64;

/// Fans a snapshot or hello may name.
pub const MAX_FANS: usize = 64;

/// Load cells a hello may name.
pub const MAX_LOAD_CELLS: usize = 16;

/// Readings one `load_cell` record may hold (the tap writes at most 256).
pub const MAX_LOAD_CELL_READINGS: usize = 1024;

/// Marks one `load_cell` record may hold.
pub const MAX_LOAD_CELL_MARKS: usize = 64;

/// An event's message is cut to this many bytes.
pub const EVENT_TEXT: usize = 256;

/// An event's source and level are cut to this many bytes.
pub const EVENT_WORD: usize = 64;

/// The most bytes the HTTP handshake's answer may take.
pub const MAX_HANDSHAKE: u64 = 64 * 1024;

/// Records of the backlog taken at most (the query asks for fewer); the
/// rest is dropped and counted.
pub const MAX_BACKLOG: u64 = 4000;

/// Live records taken per second at most (the feed sends about 20
/// snapshots a second and a few events); the rest is dropped and counted.
pub const MAX_RATE: u64 = 200;

/// Records waiting for the main thread at most.
pub const CHANNEL: usize = 1024;

/// Bytes (as [`held_bytes`] counts them) waiting for the main thread at
/// most; one record is always let through.
pub const CHANNEL_BYTES: usize = 2 << 20;

/// How often the thread looks for room in a full channel.
const ROOM_POLL: Duration = Duration::from_millis(20);

/// How long the feed's waits are.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// The connect and the handshake each.
    pub connect: Duration,
    /// One read's wait (how often the thread looks at its stop flag).
    pub poll: Duration,
    /// No complete message for this long: the connection is given up and
    /// made again (the feed sends 20 a second).
    pub silent: Duration,
    /// The first wait after a failed attempt; doubled per failure, back
    /// to this after a connection that held for [`Timing::silent`] and
    /// gave a snapshot.
    pub backoff: Duration,
    /// The longest wait between attempts.
    pub backoff_max: Duration,
    /// The wait after a refusal (401, 403, 404, a redirect): a refused
    /// credential does not become right by itself, and each refusal takes
    /// a turn of the daemon's login throttle.
    pub refused: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            connect: Duration::from_secs(2),
            poll: Duration::from_millis(250),
            silent: Duration::from_secs(10),
            backoff: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            refused: Duration::from_secs(30),
        }
    }
}

/// The connection's state.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    /// The first attempt runs.
    Connecting,
    /// Connected since then.
    Live {
        /// When the handshake ended.
        since: Instant,
    },
    /// The last attempt failed or the connection was lost; the next one
    /// is at `next`.
    Retrying {
        /// Why (no credential in it).
        why: String,
        /// The next attempt.
        next: Instant,
    },
    /// The server refused the request (401, 403, 404, a redirect); asked
    /// again at `next`.
    Refused {
        /// Why, with what to pass.
        why: String,
        /// The next attempt.
        next: Instant,
    },
}

/// What was dropped, counted by the thread.
#[derive(Debug, Default)]
pub struct Counters {
    /// Records dropped: over the rate or the backlog cap.
    pub dropped: AtomicU64,
    /// Messages that are not records (not JSON of the stream, binary,
    /// over the counts above).
    pub garbage: AtomicU64,
    /// Records taken.
    pub taken: AtomicU64,
    /// Bytes in the channel now ([`held_bytes`]).
    pub queued: AtomicUsize,
    /// The most bytes the channel held.
    pub queued_max: AtomicUsize,
}

/// A record handed over: the record, its line, its [`held_bytes`].
type Item = (Record, Arc<str>, usize);

/// Shuts the connection's socket down (from the owner's side).
type Closer = Box<dyn Fn() + Send>;

/// The feed thread, seen from the main thread. Dropping it stops the
/// thread: the socket is shut down at once, the thread ends within a
/// read poll.
pub struct Feed {
    rx: Receiver<Item>,
    link: Arc<Mutex<Link>>,
    status: Arc<Mutex<Option<MonitorStatus>>>,
    stop: Arc<AtomicBool>,
    closer: Arc<Mutex<Option<Closer>>>,
    /// What was dropped.
    pub counters: Arc<Counters>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut c) = self.closer.lock()
            && let Some(close) = c.take()
        {
            close();
        }
    }
}

impl Feed {
    /// The connection's state now.
    pub fn link(&self) -> Link {
        self.link
            .lock()
            .map(|l| l.clone())
            .unwrap_or(Link::Connecting)
    }

    /// The feed's own state line (`{"type":"monitor",...}`), the last one
    /// received: whether it plays a recording.
    pub fn status(&self) -> Option<MonitorStatus> {
        self.status.lock().ok().and_then(|s| s.clone())
    }

    /// The next record waiting with its line, if any (never blocks).
    pub fn next(&self) -> Option<(Record, Arc<str>)> {
        let (r, l, cost) = self.rx.try_recv().ok()?;
        self.counters.queued.fetch_sub(cost, Ordering::SeqCst);
        Some((r, l))
    }
}

/// A byte stream to the feed: TCP ([`tcp`]); tests use an in-memory one.
pub trait Stream: Read + Write + Send {
    /// What shuts this stream down from another thread, so that a read in
    /// progress returns at once (`None`: the read poll bounds it).
    fn closer(&self) -> Option<Closer> {
        None
    }
}

impl Stream for TcpStream {
    fn closer(&self) -> Option<Closer> {
        let s = self.try_clone().ok()?;
        Some(Box::new(move || {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }))
    }
}

/// Opens a stream to `HOST:PORT` within `connect`; each read on it waits
/// at most `poll` (then fails `WouldBlock` or `TimedOut`). Its error text
/// is shown on the tab.
pub type Connector =
    Arc<dyn Fn(&str, Duration, Duration) -> std::io::Result<Box<dyn Stream>> + Send + Sync>;

/// The TCP connector: every address of `HOST` in turn, each within the
/// connect wait.
pub fn tcp() -> Connector {
    Arc::new(|addr, connect, poll| {
        use std::net::ToSocketAddrs;
        let mut last = std::io::Error::other("no address");
        for a in addr.to_socket_addrs()? {
            match TcpStream::connect_timeout(&a, connect) {
                Ok(s) => {
                    let _ = s.set_nodelay(true);
                    s.set_read_timeout(Some(poll))?;
                    s.set_write_timeout(Some(connect))?;
                    return Ok(Box::new(s) as Box<dyn Stream>);
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    })
}

/// Start the feed thread on `clock` (a daemon thread), over TCP.
pub fn spawn(clock: &Clock, cfg: FeedConfig, t: Timing) -> std::io::Result<Feed> {
    spawn_with(clock, cfg, t, tcp())
}

/// [`spawn`] over `connector`.
pub fn spawn_with(
    clock: &Clock,
    cfg: FeedConfig,
    t: Timing,
    connector: Connector,
) -> std::io::Result<Feed> {
    let (tx, rx) = sync_channel(CHANNEL);
    let link = Arc::new(Mutex::new(Link::Connecting));
    let status = Arc::new(Mutex::new(None));
    let stop = Arc::new(AtomicBool::new(false));
    let closer = Arc::new(Mutex::new(None));
    let counters = Arc::new(Counters::default());
    let r = Reader {
        clock: clock.clone(),
        cfg,
        t,
        connector,
        tx,
        link: link.clone(),
        status: status.clone(),
        stop: stop.clone(),
        closer: closer.clone(),
        n: counters.clone(),
    };
    clock.spawn_daemon("ks-tui-monitor", move || r.run())?;
    Ok(Feed {
        rx,
        link,
        status,
        stop,
        closer,
        counters,
    })
}

/// Bytes a record handed over holds: its line, its parsed form (the
/// structs and what their vectors and strings hold) and its channel slot.
pub fn held_bytes(r: &Record, line: usize) -> usize {
    const ALLOC: usize = 16;
    let st = |s: &String| {
        if s.capacity() > 0 {
            s.capacity() + ALLOC
        } else {
            0
        }
    };
    let parsed = match r {
        Record::Snap(s) => kiseki_monitor::history::snapshot_bytes(s),
        Record::Event(e) => st(&e.level) + st(&e.source) + st(&e.message),
        Record::Hello(h) => {
            let mut n = st(&h.source) + st(&h.printer);
            n += h.devices.capacity() * std::mem::size_of::<kiseki_telemetry::DeviceInfo>();
            for d in &h.devices {
                n += st(&d.name) + st(&d.board) + st(&d.link);
                n += d.motors.capacity() * std::mem::size_of::<kiseki_telemetry::MotorInfo>();
                n += d.motors.iter().map(|m| st(&m.name)).sum::<usize>();
            }
            n += h.heaters.iter().chain(&h.fans).map(st).sum::<usize>();
            n += (h.heaters.capacity() + h.fans.capacity()) * std::mem::size_of::<String>();
            n += h.fan_heaters.capacity() * std::mem::size_of::<Option<String>>();
            n += h.fan_heaters.iter().flatten().map(st).sum::<usize>();
            n += h.load_cells.capacity() * std::mem::size_of::<kiseki_telemetry::LoadCellInfo>();
            n + h
                .load_cells
                .iter()
                .map(|l| st(&l.name) + st(&l.device) + st(&l.direction))
                .sum::<usize>()
        }
        Record::LoadCell(l) => {
            let v = |cap: usize, each: usize| if cap > 0 { cap * each + ALLOC } else { 0 };
            st(&l.name)
                + v(l.sample_t_s.capacity(), 8)
                + v(l.ticks.capacity(), 8)
                + v(l.counts.capacity(), 8)
                + v(
                    l.marks.capacity(),
                    std::mem::size_of::<kiseki_telemetry::LoadCellMark>(),
                )
                + l.marks.iter().map(|m| st(&m.kind)).sum::<usize>()
        }
        Record::BacklogEnd => 0,
    };
    line + ALLOC + std::mem::size_of::<Item>() + parsed
}

/// JSON objects and arrays in `t` outside strings, counting stops past
/// `max` (a scan of the bytes, nothing allocated).
pub fn containers(t: &str, max: usize) -> usize {
    let (mut n, mut in_str, mut esc) = (0, false, false);
    for b in t.bytes() {
        if in_str {
            match b {
                _ if esc => esc = false,
                b'\\' => esc = true,
                b'"' => in_str = false,
                _ => {}
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'{' | b'[' => {
                    n += 1;
                    if n > max {
                        return n;
                    }
                }
                _ => {}
            }
        }
    }
    n
}

/// A record within the counts above (`hello`: this connection's, whose
/// names a snapshot may not exceed).
pub(crate) fn within(r: &Record, hello: Option<&Hello>) -> bool {
    match r {
        Record::Snap(s) => {
            let h = hello;
            s.devices.len() <= MAX_DEVICES.min(h.map_or(MAX_DEVICES, |h| h.devices.len()))
                && s.heaters.len() <= MAX_HEATERS.min(h.map_or(MAX_HEATERS, |h| h.heaters.len()))
                && s.fans.len() <= MAX_FANS.min(h.map_or(MAX_FANS, |h| h.fans.len()))
                && s.devices.iter().enumerate().all(|(i, d)| {
                    d.motors.len()
                        <= MAX_MOTORS.min(
                            h.and_then(|h| h.devices.get(i))
                                .map_or(MAX_MOTORS, |di| di.motors.len()),
                        )
                })
        }
        Record::Hello(h) => {
            h.devices.len() <= MAX_DEVICES
                && h.heaters.len() <= MAX_HEATERS
                && h.fans.len() <= MAX_FANS
                && h.fan_heaters.len() <= MAX_FANS
                && h.load_cells.len() <= MAX_LOAD_CELLS
                && h.devices.iter().all(|d| d.motors.len() <= MAX_MOTORS)
        }
        Record::LoadCell(l) => {
            l.ticks.len() <= MAX_LOAD_CELL_READINGS
                && l.sample_t_s.len() == l.ticks.len()
                && l.counts.len() == l.ticks.len()
                && l.marks.len() <= MAX_LOAD_CELL_MARKS
                && l.name.len() <= EVENT_WORD
                && l.marks.iter().all(|m| m.kind.len() <= EVENT_WORD)
                && hello.is_none_or(|h| h.load_cells.iter().any(|c| c.name == l.name))
        }
        _ => true,
    }
}

/// `s` cut to at most `max` bytes at a character boundary (with `…`).
fn cut(s: &mut String, max: usize) -> bool {
    if s.len() <= max {
        return false;
    }
    let mut i = max.saturating_sub('…'.len_utf8());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    s.truncate(i);
    s.push('…');
    s.shrink_to_fit();
    true
}

/// An event's text cut to [`EVENT_TEXT`] and [`EVENT_WORD`]; whether
/// anything was cut.
fn cut_event(e: &mut Event) -> bool {
    let a = cut(&mut e.message, EVENT_TEXT);
    let b = cut(&mut e.source, EVENT_WORD);
    let c = cut(&mut e.level, EVENT_WORD);
    a || b || c
}

/// How an attempt or a connection ended.
enum End {
    /// Try again after the back-off.
    Retry(String),
    /// Refused: try again after [`Timing::refused`].
    Refused(String),
    /// Stopped (the TUI leaves), or the main thread is gone.
    Stop,
}

struct Reader {
    clock: Clock,
    cfg: FeedConfig,
    t: Timing,
    connector: Connector,
    tx: SyncSender<Item>,
    link: Arc<Mutex<Link>>,
    status: Arc<Mutex<Option<MonitorStatus>>>,
    stop: Arc<AtomicBool>,
    closer: Arc<Mutex<Option<Closer>>>,
    n: Arc<Counters>,
}

impl Reader {
    fn set(&self, l: Link) {
        if let Ok(mut g) = self.link.lock() {
            *g = l;
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn run(self) {
        let mut backoff = self.t.backoff;
        while !self.stopped() {
            let end = match self.connect() {
                Ok(ws) => {
                    let since = self.clock.now();
                    self.set(Link::Live { since });
                    let mut took = false;
                    let end = self.read(ws, &mut took);
                    if let Ok(mut c) = self.closer.lock() {
                        *c = None;
                    }
                    // Only a connection that held and gave data: one that
                    // fails at once, or accepts and stays silent, keeps
                    // backing off.
                    if took && self.clock.now().saturating_duration_since(since) >= self.t.silent {
                        backoff = self.t.backoff;
                    }
                    end
                }
                Err(e) => e,
            };
            let wait = match end {
                End::Stop => return,
                End::Retry(why) => {
                    let w = backoff;
                    backoff = (backoff * 2).min(self.t.backoff_max);
                    let next = self.clock.now() + w;
                    self.set(Link::Retrying { why, next });
                    w
                }
                End::Refused(why) => {
                    let next = self.clock.now() + self.t.refused;
                    self.set(Link::Refused { why, next });
                    self.t.refused
                }
            };
            let until = self.clock.now() + wait;
            while !self.stopped() && self.clock.now() < until {
                self.clock.sleep(self.t.poll.min(wait));
            }
        }
    }

    fn connect(&self) -> Result<tungstenite::WebSocket<Guarded>, End> {
        let t = &self.cfg.target;
        let s = (self.connector)(&t.addr, self.t.connect, self.t.poll)
            .map_err(|e| End::Retry(format!("{}: {e}", t.addr)))?;
        if let Ok(mut c) = self.closer.lock() {
            *c = s.closer();
        }
        if self.stopped() {
            return Err(End::Stop);
        }
        let g = Guarded {
            s,
            clock: self.clock.clone(),
            limit: Some((MAX_HANDSHAKE, self.clock.now() + self.t.connect)),
            stop: self.stop.clone(),
            quiet: None,
        };
        let mut req = format!("ws://{}{}{QUERY}", t.addr, t.path)
            .into_client_request()
            .map_err(|e| End::Refused(format!("{t}: {e}")))?;
        if let Some(c) = &self.cfg.credential {
            let v = format!("Bearer {c}").parse().map_err(|_| {
                End::Refused("the token has characters a header cannot hold".into())
            })?;
            req.headers_mut().insert("Authorization", v);
        }
        let cfg = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let mut hs = tungstenite::client::client_with_config(req, g, Some(cfg));
        loop {
            match hs {
                Ok((mut ws, _)) => {
                    ws.get_mut().limit = None;
                    return Ok(ws);
                }
                Err(tungstenite::HandshakeError::Interrupted(m)) => {
                    // A read that timed out: the guard ends it at its
                    // deadline.
                    if self.stopped() {
                        return Err(End::Stop);
                    }
                    hs = m.handshake();
                }
                Err(tungstenite::HandshakeError::Failure(e)) => {
                    if self.stopped() {
                        return Err(End::Stop);
                    }
                    return Err(refusal(&e, self.cfg.credential.as_deref()));
                }
            }
        }
    }

    /// Read until the connection ends; how it ended. `took`: a snapshot
    /// was handed over.
    fn read(&self, mut ws: tungstenite::WebSocket<Guarded>, took: &mut bool) -> End {
        let mut in_backlog = true;
        let mut backlog: u64 = 0;
        let mut second = self.clock.now();
        let mut in_second: u64 = 0;
        let mut hello: Option<Hello> = None;
        ws.get_mut().quiet = Some((self.clock.now(), self.t.silent));
        loop {
            if self.stopped() {
                return End::Stop;
            }
            if ws.get_ref().expired() {
                return End::Retry(format!(
                    "no complete message for {} s: connecting again",
                    self.t.silent.as_secs()
                ));
            }
            let text = match ws.read() {
                Ok(Message::Text(t)) => t,
                Ok(Message::Binary(_)) => {
                    ws.get_mut().message_done();
                    self.n.garbage.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                Ok(Message::Close(_)) => return End::Retry("the server closed the feed".into()),
                Ok(_) => continue,
                Err(_) if self.stopped() => return End::Stop,
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(tungstenite::Error::Capacity(_)) => {
                    return End::Retry(format!(
                        "a message over {} bytes: connecting again",
                        MAX_MESSAGE
                    ));
                }
                Err(
                    tungstenite::Error::ConnectionClosed
                    | tungstenite::Error::AlreadyClosed
                    | tungstenite::Error::Protocol(
                        tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
                    ),
                ) => return End::Retry("the connection closed".into()),
                Err(e) => return End::Retry(format!("bad data from the server: {e}")),
            };
            ws.get_mut().message_done();
            let now = self.clock.now();
            // The rate: counted before the record is parsed, so a flood
            // costs this thread only the read.
            if in_backlog {
                backlog += 1;
                if backlog > MAX_BACKLOG && !is_backlog_end(&text) {
                    self.n.dropped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            } else {
                if now.saturating_duration_since(second) >= Duration::from_secs(1) {
                    second = now;
                    in_second = 0;
                }
                in_second += 1;
                if in_second > MAX_RATE {
                    self.n.dropped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            }
            // Bounded before it is parsed: no more structs than this.
            if containers(text.as_str(), MAX_CONTAINERS) > MAX_CONTAINERS {
                self.n.garbage.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let Ok(mut r) = Record::from_line(text.as_str()) else {
                // The feed's own state (`{"type":"monitor",...}`): not a
                // record, not garbage; kept for the tab (a replay).
                match text
                    .contains("\"type\":\"monitor\"")
                    .then(|| serde_json::from_str::<MonitorStatus>(text.as_str()).ok())
                    .flatten()
                {
                    Some(st) => {
                        if let Ok(mut g) = self.status.lock() {
                            *g = Some(st);
                        }
                    }
                    None => {
                        self.n.garbage.fetch_add(1, Ordering::Relaxed);
                    }
                }
                continue;
            };
            if !within(&r, hello.as_ref()) {
                self.n.garbage.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let mut line: Arc<str> = Arc::from(text.as_str());
            drop(text);
            match &mut r {
                Record::BacklogEnd => {
                    in_backlog = false;
                    second = now;
                    in_second = 0;
                }
                Record::Hello(h) => hello = Some(h.clone()),
                Record::Event(e) => {
                    // Its line as written from the event cut: padding or
                    // fields the stream does not have are not kept.
                    cut_event(e);
                    line = Arc::from(r.to_line().as_str());
                }
                Record::Snap(_) => *took = true,
                Record::LoadCell(_) => {}
            }
            match self.hand_over(r, line) {
                Some(waited) => {
                    if waited {
                        // Waiting for room is not the server's silence.
                        ws.get_mut().message_done();
                    }
                }
                None => return End::Stop,
            }
        }
    }

    /// Put a record in the channel, waiting (not reading) while it is
    /// full; whether it waited (`None`: stopped, or the main thread is
    /// gone).
    fn hand_over(&self, r: Record, line: Arc<str>) -> Option<bool> {
        let cost = held_bytes(&r, line.len());
        let mut item = (r, line, cost);
        let mut waited = false;
        loop {
            if self.stopped() {
                return None;
            }
            let q = self.n.queued.load(Ordering::SeqCst);
            if q == 0 || q + cost <= CHANNEL_BYTES {
                let q = self.n.queued.fetch_add(cost, Ordering::SeqCst) + cost;
                match self.tx.try_send(item) {
                    Ok(()) => {
                        self.n.queued_max.fetch_max(q, Ordering::SeqCst);
                        self.n.taken.fetch_add(1, Ordering::Relaxed);
                        return Some(waited);
                    }
                    Err(TrySendError::Full(back)) => {
                        self.n.queued.fetch_sub(cost, Ordering::SeqCst);
                        item = back;
                    }
                    Err(TrySendError::Disconnected(_)) => return None,
                }
            }
            waited = true;
            self.clock.sleep(ROOM_POLL);
        }
    }
}

fn is_backlog_end(t: &str) -> bool {
    t.len() < 64 && t.contains("\"backlog_end\"")
}

/// Why a handshake failed, for the tab; `credential` is the one sent.
/// Refusals that a retry cannot fix wait [`Timing::refused`].
fn refusal(e: &tungstenite::Error, credential: Option<&str>) -> End {
    match e {
        tungstenite::Error::Http(r) => {
            let code = r.status().as_u16();
            match code {
                401 if credential.is_some_and(kiseki_api::is_default_credential) => {
                    End::Refused(format!(
                        "{}: start ks-tui with --token-file FILE (or KISEKI_TOKEN)",
                        kiseki_api::DEFAULT_REFUSED
                    ))
                }
                401 => End::Refused(
                    "401: the daemon refused the token or password: start ks-tui with \
                     --token-file FILE (or KISEKI_TOKEN)"
                        .into(),
                ),
                403 => End::Refused("403: refused (the Origin or the token)".into()),
                404 => End::Refused(
                    "404: no monitor feed here (the daemon runs with --no-telemetry, or this \
                     is not a daemon)"
                        .into(),
                ),
                300..=399 => {
                    let to = r
                        .headers()
                        .get("location")
                        .and_then(|v| v.to_str().ok())
                        .map(|l| crate::panel::show(l, 80))
                        .unwrap_or_else(|| "nowhere said".into());
                    End::Refused(format!(
                        "HTTP {code}: the server redirected to {to}; not followed (check the \
                         address)"
                    ))
                }
                503 => End::Retry("503: the feed is busy (8 clients) or has failed".into()),
                c => End::Retry(format!("HTTP {c}")),
            }
        }
        tungstenite::Error::Io(e) => End::Retry(format!("handshake: {e}")),
        e => End::Retry(format!("handshake: {e}")),
    }
}

/// The TCP stream with the feed's deadlines, checked on every read of the
/// socket (a server that sends a byte now and then never lets a read time
/// out): the handshake's bytes and time; once connected, no complete
/// message for the quiet wait; and the stop.
struct Guarded {
    s: Box<dyn Stream>,
    clock: Clock,
    limit: Option<(u64, Instant)>,
    stop: Arc<AtomicBool>,
    /// Since the last complete message (or the connection), and the
    /// longest wait for the next.
    quiet: Option<(Instant, Duration)>,
}

impl Guarded {
    /// The quiet wait has passed.
    fn expired(&self) -> bool {
        self.quiet
            .is_some_and(|(t, d)| self.clock.now().saturating_duration_since(t) >= d)
    }

    /// A whole message was read (or the thread waited for room).
    fn message_done(&mut self) {
        if let Some((t, _)) = &mut self.quiet {
            *t = self.clock.now();
        }
    }
}

impl Read for Guarded {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // Stopped, or past the quiet wait: the read loop sees which and
        // ends the connection.
        if self.stop.load(Ordering::SeqCst) || self.expired() {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        if let Some((left, until)) = &mut self.limit {
            if self.clock.now() >= *until {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "the handshake took too long",
                ));
            }
            if *left == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "the handshake's answer is too long",
                ));
            }
            let n = buf.len().min(*left as usize);
            let got = self.s.read(&mut buf[..n])?;
            *left -= got as u64;
            return Ok(got);
        }
        self.s.read(buf)
    }
}

impl Write for Guarded {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.s.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.s.flush()
    }
}
