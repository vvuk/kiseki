// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Telemetry tap (`docs/monitor.md`): a low-rate sampler that copies the
//! machine's counters into [`kiseki_telemetry`] snapshots and writes them,
//! as newline-delimited JSON, to the clients of a local socket
//! (`kiseki-monitor`). A diagnostic tap, not the public API.
//!
//! Cost and isolation:
//! * One daemon thread on the machine's clock ([`Tap::start`]). Each
//!   interval (50 ms) it accepts clients (non-blocking) and, only when at
//!   least one is connected, takes the machine lock for one counter copy
//!   ([`Machine::telemetry_snapshot`]); rates, JSON and socket writes happen
//!   after the lock is released. With no client it takes no lock.
//! * Sockets are non-blocking: a client that does not read gets snapshots
//!   dropped (never back-pressure); a client whose backlog passes
//!   [`MAX_BACKLOG`] is disconnected. Socket errors only drop the client.
//! * With no client the sampler takes the machine lock once per
//!   [`WATCH_INTERVAL`] for a few-field copy (state, last fault, guarantee
//!   counters, link failures) so that faults and warnings are kept in a
//!   small ring of recent events and a late client sees them after the
//!   hello. Nothing is added to the motion path.
//! * The `--telemetry` socket path is never deleted unless it is a Unix
//!   socket nothing listens on ([`claim_socket_path`]).
//! * Nothing the tap does can fault the machine: it only reads.

use crate::kinematics::KinematicsModel;
use crate::machine::Machine;
use kiseki_telemetry::{
    ClockSnap, DeviceInfo, DeviceSnap, Event, FanSnap, HeaterSnap, Hello, LinkSnap, MotionSnap,
    MotorInfo, MotorSnap, Record, RelaySnap, Snapshot, finite,
};
use kiseki_time::{Clock, Joiner};
use std::collections::VecDeque;
use std::io::{ErrorKind, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// The job part of a snapshot (for job sources).
pub use kiseki_telemetry::JobSnap;

/// Snapshot interval. PROPOSED 50 ms (20 Hz).
pub const INTERVAL: Duration = Duration::from_millis(50);
/// Bytes a client may have waiting before it is disconnected.
pub const MAX_BACKLOG: usize = 1 << 20;
/// Recent events kept for a late client (sent after the hello).
const EVENT_HISTORY: usize = 64;
/// Clients served at once; further connections are closed at once.
pub const MAX_CLIENTS: usize = 8;
/// With no client: how often the sampler looks at the machine for events.
pub const WATCH_INTERVAL: Duration = Duration::from_millis(500);
/// Longest Unix socket path the kernel takes (`sun_path` is 108 bytes
/// including the NUL).
const MAX_SOCKET_PATH: usize = 107;

/// Items the in-process sink's channel holds (a slow feed loses snapshots
/// beyond this).
pub const SINK_DEPTH: usize = 64;
/// Hello and events waiting in the sampler for a full sink channel, at
/// most (as the event ring).
const SINK_QUEUE: usize = EVENT_HISTORY;

/// One record for the in-process feed, with its line.
#[derive(Debug, Clone)]
pub struct FeedItem {
    /// The record.
    pub record: Record,
    /// The record as the tap's line (no newline).
    pub line: Arc<str>,
}

/// The in-process consumer of the tap: the sampler treats it as a client
/// that is always connected. It only ever `try_send`s, so a feed that is
/// slow, stuck or gone never blocks the sampler (which may hold the
/// machine lock a moment before). Created by [`Sink::channel`].
#[derive(Debug, Clone)]
pub struct Sink(SyncSender<FeedItem>);

impl Sink {
    /// A sink and the receiver the feed reads, [`SINK_DEPTH`] deep.
    pub fn channel() -> (Self, Receiver<FeedItem>) {
        Self::channel_with(SINK_DEPTH)
    }

    /// [`Sink::channel`] with the depth given (tests).
    pub fn channel_with(depth: usize) -> (Self, Receiver<FeedItem>) {
        let (tx, rx) = sync_channel(depth);
        (Self(tx), rx)
    }
}

/// Where the tap listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listen {
    /// A Unix socket (created; a stale one is replaced; removed at stop).
    Unix(PathBuf),
    /// A TCP address.
    Tcp(SocketAddr),
}

impl Listen {
    /// `ADDR:PORT` (an IP socket address) is TCP, anything else a path.
    pub fn parse(s: &str) -> Self {
        match s.parse::<SocketAddr>() {
            Ok(a) => Self::Tcp(a),
            Err(_) => Self::Unix(PathBuf::from(s)),
        }
    }

    /// The default: `$XDG_RUNTIME_DIR/kiseki-telemetry.sock`, else the
    /// temporary directory.
    pub fn default_unix() -> Self {
        Self::Unix(kiseki_telemetry::default_socket())
    }

    /// A TCP listener that is not on a loopback address (anyone who can
    /// reach it can read the stream; there is no authentication).
    pub fn is_exposed(&self) -> bool {
        matches!(self, Self::Tcp(a) if !a.ip().is_loopback())
    }
}

impl std::fmt::Display for Listen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unix(p) => write!(f, "unix:{}", p.display()),
            Self::Tcp(a) => write!(f, "tcp:{a}"),
        }
    }
}

/// Tap options.
#[derive(Debug, Clone)]
pub struct TapOptions {
    /// Where to listen (none is fine with a `sink`).
    pub listen: Vec<Listen>,
    /// The in-process feed: kept across [`Tap::detach`] and the next
    /// start; removed when its receiver is gone.
    pub sink: Option<Sink>,
    /// What writes the stream (the hello's `source`).
    pub source: String,
    /// Snapshot interval.
    pub interval: Duration,
}

/// Job status for the snapshots (the job runner is above this crate).
pub type JobSource = Box<dyn Fn() -> Option<JobSnap> + Send + Sync>;

/// A running tap. [`Tap::stop`] (or drop) ends it.
pub struct Tap {
    stop: Arc<AtomicBool>,
    job: Arc<Mutex<Option<JobSource>>>,
    joiner: Option<Joiner<(Vec<Listener>, Option<Sink>)>>,
    unix_paths: Vec<PathBuf>,
    opts: TapOptions,
}

impl std::fmt::Debug for Tap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tap").finish()
    }
}

#[derive(Debug)]
enum Listener {
    Unix(UnixListener),
    Tcp(TcpListener),
}

enum Conn {
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Conn {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Unix(s) => s.write(b),
            Self::Tcp(s) => s.write(b),
        }
    }
}

struct Client {
    conn: Conn,
    out: VecDeque<u8>,
    dead: bool,
}

impl Client {
    /// Write what the socket takes now.
    fn flush(&mut self) {
        while !self.out.is_empty() && !self.dead {
            let (a, _) = self.out.as_slices();
            match self.conn.write(a) {
                Ok(0) => self.dead = true,
                Ok(n) => {
                    self.out.drain(..n);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => self.dead = true,
            }
        }
    }
    fn push(&mut self, line: &str) {
        self.out.extend(line.as_bytes());
        self.out.push_back(b'\n');
        if self.out.len() > MAX_BACKLOG {
            self.dead = true;
        }
    }
}

/// Make `p` free for a Unix socket. Never removes anything but a Unix
/// socket that nothing listens on: a regular file (a typo that names a
/// G-code file, say), a directory or a live tap is left untouched and
/// refused with an error.
pub fn claim_socket_path(p: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    if p.as_os_str().as_bytes().len() > MAX_SOCKET_PATH {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            format!(
                "{}: too long for a Unix socket path ({MAX_SOCKET_PATH} bytes at most)",
                p.display()
            ),
        ));
    }
    let md = match std::fs::symlink_metadata(p) {
        Ok(md) => md,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !md.file_type().is_socket() {
        return Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            format!(
                "{}: exists and is not a socket (left untouched)",
                p.display()
            ),
        ));
    }
    match UnixStream::connect(p) {
        Ok(_) => Err(std::io::Error::new(
            ErrorKind::AddrInUse,
            format!("{}: another tap is listening", p.display()),
        )),
        // Nothing accepts there: a stale socket, safe to replace.
        Err(e) if matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::NotFound) => {
            std::fs::remove_file(p)
        }
        Err(e) => Err(std::io::Error::new(
            e.kind(),
            format!(
                "{}: cannot tell if a tap listens ({e}); left untouched",
                p.display()
            ),
        )),
    }
}

/// A tap whose addresses are bound but that does not sample yet (so a bind
/// error is reported before the machine is brought up). Dropping it
/// removes the sockets it made.
#[derive(Debug)]
pub struct BoundTap {
    listeners: Vec<Listener>,
    unix_paths: Vec<PathBuf>,
    opts: TapOptions,
}

impl BoundTap {
    /// The Unix socket files this tap made (for cleanup on a signal exit).
    pub fn socket_paths(&self) -> &[PathBuf] {
        &self.unix_paths
    }

    /// Whether an in-process sink is still attached (it is removed when
    /// its receiver is gone).
    pub fn has_sink(&self) -> bool {
        self.opts.sink.is_some()
    }

    /// Start sampling `m` on its clock (a daemon participant in a virtual
    /// world).
    pub fn start(mut self, m: &Arc<Machine>) -> std::io::Result<Tap> {
        let stop = Arc::new(AtomicBool::new(false));
        let job: Arc<Mutex<Option<JobSource>>> = Arc::default();
        let hello = m.telemetry_hello(&self.opts.source, self.opts.interval);
        let hello_rec = Record::Hello(hello);
        let hello_line = hello_rec.to_line();
        let sink_hello = self.opts.sink.is_some().then(|| FeedItem {
            record: hello_rec,
            line: hello_line.as_str().into(),
        });
        let clock = m.clock().clone();
        let mut s = Sampler {
            m: Arc::downgrade(m),
            clock: clock.clone(),
            listeners: std::mem::take(&mut self.listeners),
            clients: Vec::new(),
            hello: hello_line,
            sink: self.opts.sink.clone(),
            sink_hello,
            sink_queue: VecDeque::new(),
            events: VecDeque::new(),
            ev_prev: None,
            prev: None,
            t0: clock.now(),
            seq: 0,
            hold_max_us: 0.0,
            job: job.clone(),
            stop: stop.clone(),
            interval: self.opts.interval.max(Duration::from_millis(1)),
        };
        // On an error the sockets are removed by `self`'s drop.
        let joiner = clock.spawn_daemon("kiseki-telemetry", move || {
            s.run();
            // Handed back to [`Tap::detach`]; clients are closed here.
            (std::mem::take(&mut s.listeners), s.sink.take())
        })?;
        Ok(Tap {
            stop,
            job,
            joiner: Some(joiner),
            unix_paths: std::mem::take(&mut self.unix_paths),
            opts: self.opts.clone(),
        })
    }
}

impl Drop for BoundTap {
    fn drop(&mut self) {
        for p in self.unix_paths.drain(..) {
            let _ = std::fs::remove_file(p);
        }
    }
}

impl Tap {
    /// Bind every listen address (a stale Unix socket is replaced, any
    /// other existing file is refused; see [`claim_socket_path`]).
    pub fn bind(opts: TapOptions) -> std::io::Result<BoundTap> {
        let mut b = BoundTap {
            listeners: Vec::new(),
            unix_paths: Vec::new(),
            opts,
        };
        let listen = b.opts.listen.clone();
        for l in &listen {
            match l {
                Listen::Unix(p) => {
                    claim_socket_path(p)?;
                    let u = UnixListener::bind(p)?;
                    b.unix_paths.push(p.clone());
                    u.set_nonblocking(true)?;
                    b.listeners.push(Listener::Unix(u));
                }
                Listen::Tcp(a) => {
                    let t = TcpListener::bind(a)?;
                    t.set_nonblocking(true)?;
                    b.listeners.push(Listener::Tcp(t));
                }
            }
        }
        Ok(b)
    }

    /// [`Tap::bind`] then [`BoundTap::start`].
    pub fn start(m: &Arc<Machine>, opts: TapOptions) -> std::io::Result<Self> {
        Self::bind(opts)?.start(m)
    }

    /// Install (or clear) the job status source.
    pub fn set_job(&self, f: Option<JobSource>) {
        if let Ok(mut g) = self.job.lock() {
            *g = f;
        }
    }

    /// Stop the sampler, close every client, remove the Unix sockets.
    pub fn stop(mut self) {
        self.end();
    }

    /// Stop the sampler and close every client, keeping the listening
    /// sockets bound: the returned [`BoundTap`] is started on the next
    /// machine (a daemon's new session; clients reconnect and get that
    /// machine's `hello`). `None` if the sampler thread could not be
    /// joined (the sockets are then removed).
    pub fn detach(mut self) -> Option<BoundTap> {
        self.stop.store(true, Ordering::SeqCst);
        let (listeners, sink) = self.joiner.take()?.join().ok()?;
        let mut opts = self.opts.clone();
        // The sink as the sampler left it: gone if its receiver was.
        opts.sink = sink;
        Some(BoundTap {
            listeners,
            unix_paths: std::mem::take(&mut self.unix_paths),
            opts,
        })
    }

    fn end(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.joiner.take() {
            let _ = j.join();
        }
        for p in self.unix_paths.drain(..) {
            let _ = std::fs::remove_file(p);
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.end();
    }
}

/// Counters of the previous snapshot (rates and events).
struct Prev {
    at: Instant,
    snap: Snapshot,
    toolhead: [Option<f64>; 3],
}

struct Sampler {
    m: Weak<Machine>,
    clock: Clock,
    listeners: Vec<Listener>,
    clients: Vec<Client>,
    hello: String,
    /// The in-process feed, dropped when its receiver is gone.
    sink: Option<Sink>,
    /// The hello, until the sink has taken it: held apart so a backlog of
    /// events never pushes it out (the feed needs it first).
    sink_hello: Option<FeedItem>,
    /// Events the sink has not taken yet (oldest first, at most
    /// [`SINK_QUEUE`], the oldest dropped); they go after the hello and
    /// before the next snapshot.
    sink_queue: VecDeque<FeedItem>,
    /// Recent events as lines (a late client gets them after the hello).
    events: VecDeque<String>,
    /// What the last look at the machine showed (events are its changes).
    ev_prev: Option<EvState>,
    /// The last full snapshot (rates), only while a client is connected.
    prev: Option<Prev>,
    t0: Instant,
    seq: u64,
    hold_max_us: f64,
    job: Arc<Mutex<Option<JobSource>>>,
    stop: Arc<AtomicBool>,
    interval: Duration,
}

impl Sampler {
    fn run(&mut self) {
        let mut next = self.clock.now();
        let mut idle_ticks = 0u64;
        let watch_every = (WATCH_INTERVAL.as_nanos() / self.interval.as_nanos()).max(1) as u64;
        while !self.stop.load(Ordering::SeqCst) {
            self.accept();
            self.pump_sink();
            if !self.clients.is_empty() || self.sink.is_some() {
                let Some(m) = self.m.upgrade() else { break };
                self.sample(&m, false);
                idle_ticks = 0;
            } else {
                // Rates restart with the next client; events do not.
                self.prev = None;
                if idle_ticks.is_multiple_of(watch_every) {
                    let Some(m) = self.m.upgrade() else { break };
                    self.watch(&m);
                }
                idle_ticks += 1;
            }
            for c in &mut self.clients {
                c.flush();
            }
            self.clients.retain(|c| !c.dead);
            next += self.interval;
            let now = self.clock.now();
            if next < now {
                next = now;
            }
            self.clock.sleep_until(next);
        }
        // A last snapshot (the final job state) for the clients still here.
        self.pump_sink();
        if (!self.clients.is_empty() || self.sink.is_some())
            && let Some(m) = self.m.upgrade()
        {
            self.sample(&m, true);
            for c in &mut self.clients {
                c.flush();
            }
        }
    }

    /// Events only (no client): a few-field copy under the machine lock.
    fn watch(&mut self, m: &Machine) {
        let t_s = self
            .clock
            .now()
            .saturating_duration_since(self.t0)
            .as_secs_f64();
        let mut s = m.telemetry_watch();
        s.job = self.job_status();
        self.events_from(&s, t_s);
    }

    /// Hand the hello, then the queued events, to the sink, as many as it
    /// takes now (`try_send`: never waits). A gone receiver removes the sink.
    fn pump_sink(&mut self) {
        let Some(sink) = &self.sink else {
            self.sink_queue.clear();
            self.sink_hello = None;
            return;
        };
        if let Some(item) = self.sink_hello.take() {
            match sink.0.try_send(item) {
                Ok(()) => {}
                Err(TrySendError::Full(item)) => {
                    self.sink_hello = Some(item);
                    return;
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.sink = None;
                    self.sink_queue.clear();
                    return;
                }
            }
        }
        while let Some(item) = self.sink_queue.pop_front() {
            match sink.0.try_send(item) {
                Ok(()) => {}
                Err(TrySendError::Full(item)) => {
                    self.sink_queue.push_front(item);
                    return;
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.sink = None;
                    self.sink_queue.clear();
                    return;
                }
            }
        }
    }

    fn job_status(&self) -> Option<JobSnap> {
        self.job
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|f| f()))
    }

    fn accept(&mut self) {
        for l in &self.listeners {
            loop {
                let conn = match l {
                    Listener::Unix(u) => u.accept().ok().and_then(|(s, _)| {
                        s.set_nonblocking(true).ok()?;
                        Some(Conn::Unix(s))
                    }),
                    Listener::Tcp(t) => t.accept().ok().and_then(|(s, _)| {
                        s.set_nonblocking(true).ok()?;
                        let _ = s.set_nodelay(true);
                        Some(Conn::Tcp(s))
                    }),
                };
                let Some(conn) = conn else { break };
                if self.clients.len() >= MAX_CLIENTS {
                    // Dropped at once: the extra client sees EOF.
                    continue;
                }
                let mut c = Client {
                    conn,
                    out: VecDeque::new(),
                    dead: false,
                };
                c.push(&self.hello);
                for e in &self.events {
                    c.push(e);
                }
                self.clients.push(c);
            }
        }
    }

    fn event(&mut self, t_s: f64, level: &str, source: &str, message: String) {
        let record = Record::Event(Event {
            t_s,
            level: level.into(),
            source: source.into(),
            message,
        });
        let line = record.to_line();
        for c in &mut self.clients {
            c.push(&line);
        }
        if self.sink.is_some() {
            self.sink_queue.push_back(FeedItem {
                record,
                line: line.as_str().into(),
            });
            if self.sink_queue.len() > SINK_QUEUE {
                self.sink_queue.pop_front();
            }
        }
        self.events.push_back(line);
        if self.events.len() > EVENT_HISTORY {
            self.events.pop_front();
        }
    }

    /// `last`: the final snapshot, queued even behind a backlog.
    fn sample(&mut self, m: &Machine, last: bool) {
        let now = self.clock.now();
        let (mut s, toolhead) = m.telemetry_snapshot();
        s.job = self.job_status();
        self.seq += 1;
        s.seq = self.seq;
        s.t_s = now.saturating_duration_since(self.t0).as_secs_f64();
        self.hold_max_us = self.hold_max_us.max(s.tap.hold_us);
        s.tap.hold_max_us = self.hold_max_us;
        s.tap.clients = self.clients.len() as u32;
        let t_s = s.t_s;
        if let Some(p) = self.prev.take() {
            let dt = now.saturating_duration_since(p.at).as_secs_f64();
            if dt > 0.0 {
                rates(&mut s, &p, &toolhead, dt);
            }
        }
        self.events_from(&s, t_s);
        let line = Record::Snap(s.clone()).to_line();
        self.pump_sink();
        // Behind hello and events still waiting, or on a full channel, the
        // snapshot is dropped (the feed counts the `seq` gap).
        if let Some(sink) = &self.sink
            && self.sink_hello.is_none()
            && self.sink_queue.is_empty()
            && let Err(TrySendError::Disconnected(_)) = sink.0.try_send(FeedItem {
                record: Record::Snap(s.clone()),
                line: line.as_str().into(),
            })
        {
            self.sink = None;
        }
        for c in &mut self.clients {
            // A client still behind gets this snapshot dropped.
            if c.out.is_empty() || last {
                c.push(&line);
            }
        }
        self.prev = Some(Prev {
            at: now,
            snap: s,
            toolhead,
        });
    }

    /// Events for what changed since the last look (the first look gives
    /// the initial state).
    fn events_from(&mut self, s: &Snapshot, t: f64) {
        let b = EvState::of(s);
        match self.ev_prev.take() {
            None => {
                self.event(t, "info", "machine", format!("state {}", b.state));
                if let Some((n, st)) = &b.job {
                    self.event(t, "info", "job", format!("{n}: {st}"));
                }
            }
            Some(a) => self.diff_events(&a, &b, t),
        }
        self.ev_prev = Some(b);
    }

    fn diff_events(&mut self, a: &EvState, b: &EvState, t: f64) {
        if a.state != b.state {
            let lvl = if b.state.starts_with("faulted") {
                "fault"
            } else {
                "info"
            };
            self.event(t, lvl, "machine", format!("state {}", b.state));
        }
        if a.job.as_ref().map(|j| &j.1) != b.job.as_ref().map(|j| &j.1)
            && let Some((name, st)) = &b.job
        {
            let lvl = if st.starts_with("failed") {
                "fault"
            } else {
                "info"
            };
            self.event(t, lvl, "job", format!("{name}: {st}"));
        }
        if a.last_fault != b.last_fault
            && let Some(f) = &b.last_fault
        {
            let lvl = if b.state.starts_with("faulted") {
                "fault"
            } else {
                "warn"
            };
            self.event(t, lvl, "queue", f.clone());
        }
        for i in 0..a.below.len().min(b.below.len()) {
            if b.below[i] > a.below[i] && a.below[i] == 0.0 {
                self.event(
                    t,
                    "warn",
                    &format!("device {i}"),
                    format!(
                        "queued motion below the guarantee ({:.1} ms)",
                        b.min_queued[i].unwrap_or(0.0) * 1e3
                    ),
                );
            }
            if a.failed[i].is_none()
                && let Some(f) = &b.failed[i]
            {
                self.event(
                    t,
                    "fault",
                    &format!("device {i}"),
                    format!("link failed: {f}"),
                );
            }
        }
    }
}

/// The parts of a snapshot events are made from.
struct EvState {
    state: String,
    job: Option<(String, String)>,
    last_fault: Option<String>,
    below: Vec<f64>,
    min_queued: Vec<Option<f64>>,
    failed: Vec<Option<String>>,
}

impl EvState {
    fn of(s: &Snapshot) -> Self {
        Self {
            state: s.state.clone(),
            job: s.job.as_ref().map(|j| (j.name.clone(), j.state.clone())),
            last_fault: s.motion.last_fault.clone(),
            below: s.devices.iter().map(|d| d.below_guarantee_s).collect(),
            min_queued: s.devices.iter().map(|d| d.min_queued_s).collect(),
            failed: s.devices.iter().map(|d| d.link.failed.clone()).collect(),
        }
    }
}

/// XYZ speed over an interval from the homed axes only. An axis that was
/// unhomed at the interval's start and is homed now had its position set in
/// it (bring-up or homing): that jump is not a speed, so the interval has
/// none. An axis unhomed at the end, or at both ends, adds nothing (a
/// printer that homes only X and Y still has a speed); no homed axis, no
/// speed.
fn speed_over(prev: &[Option<f64>; 3], now: &[Option<f64>; 3], dt: f64) -> Option<f64> {
    let mut d2 = 0.0;
    let mut any = false;
    for (a, b) in prev.iter().zip(now) {
        match (a, b) {
            (Some(a), Some(b)) => {
                d2 += (b - a).powi(2);
                any = true;
            }
            (None, Some(_)) => return None,
            _ => {}
        }
    }
    if any { finite(d2.sqrt() / dt) } else { None }
}

/// Rates over the last interval.
fn rates(s: &mut Snapshot, p: &Prev, toolhead: &[Option<f64>; 3], dt: f64) {
    let r = |a: u64, b: u64| finite(b.saturating_sub(a) as f64 / dt);
    s.motion.segments_per_s = r(p.snap.motion.segments, s.motion.segments);
    s.motion.speed_mm_s = speed_over(&p.toolhead, toolhead, dt);
    for (d, pd) in s.devices.iter_mut().zip(&p.snap.devices) {
        d.segments_per_s = r(pd.segments, d.segments);
        d.link.tx_bytes_per_s = r(pd.link.tx_bytes, d.link.tx_bytes);
        d.link.rx_bytes_per_s = r(pd.link.rx_bytes, d.link.rx_bytes);
        d.link.tx_msgs_per_s = r(pd.link.tx_msgs, d.link.tx_msgs);
        d.link.rx_msgs_per_s = r(pd.link.rx_msgs, d.link.rx_msgs);
        for (mo, pm) in d.motors.iter_mut().zip(&pd.motors) {
            mo.steps_per_s = finite((mo.usteps - pm.usteps) as f64 / dt);
        }
    }
}

impl Machine {
    /// The tap's hello: names and static limits.
    pub fn telemetry_hello(&self, source: &str, interval: Duration) -> Hello {
        let g = self.inner.lock();
        let q = &g.opts.queue;
        Hello {
            format: kiseki_telemetry::FORMAT,
            source: source.into(),
            printer: g
                .cfg
                .file
                .file_stem()
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned()),
            virtual_time: g.clock().is_virtual(),
            interval_s: interval.as_secs_f64(),
            min_queue_time_s: q.min_queue_time.as_secs_f64(),
            max_planned_ahead_s: q.window_time.as_secs_f64(),
            horizon_s: q.horizon.as_secs_f64(),
            devices: g
                .cfg
                .devices
                .iter()
                .enumerate()
                .map(|(i, dc)| {
                    let caps = &g.devs[i].info.caps;
                    let (rq, rl) = g.seg_rate_limits(i);
                    DeviceInfo {
                        name: dc.name.clone(),
                        board: dc.board.id.clone(),
                        link: match dc.link.transport {
                            kiseki_config::Transport::Sim => "sim".into(),
                            _ => format!("{:?}", dc.link.kind).to_lowercase(),
                        },
                        queue_depth: u32::from(caps.queue_depth),
                        motion_hz: f64::from(caps.tick_rate_hz)
                            / f64::from(caps.motion_tick_ticks.max(1)),
                        seg_rate_queue_per_s: finite(rq),
                        seg_rate_link_per_s: finite(rl),
                        motors: g
                            .motors
                            .iter()
                            .filter(|m| m.device == i)
                            .map(|m| MotorInfo {
                                name: m.stepper.clone(),
                                index: m.index,
                                usteps_per_mm: m.spm,
                            })
                            .collect(),
                    }
                })
                .collect(),
            heaters: g
                .peripherals
                .heaters
                .iter()
                .map(|h| h.cfg.name.clone())
                .collect(),
            fans: g
                .peripherals
                .fans
                .iter()
                .map(|f| f.cfg.name.clone())
                .collect(),
            fan_heaters: g
                .peripherals
                .fans
                .iter()
                .map(|f| f.cfg.heater.as_ref().map(|(h, _)| h.clone()))
                .collect(),
        }
    }

    /// The few fields events are made from (no client connected): state,
    /// last fault, guarantee counters, link failures. Everything else is
    /// default.
    pub fn telemetry_watch(&self) -> Snapshot {
        let g = self.inner.lock();
        let st = &g.engine.stats;
        Snapshot {
            state: g.state.to_string(),
            motion: MotionSnap {
                last_fault: st.last_fault.clone(),
                ..MotionSnap::default()
            },
            devices: (0..g.devs.len())
                .map(|i| DeviceSnap {
                    min_queued_s: st.min_buffered.get(i).copied().and_then(finite),
                    below_guarantee_s: st.below_guarantee.get(i).copied().unwrap_or(0.0),
                    link: LinkSnap {
                        failed: g.hub.link_failed(i),
                        ..LinkSnap::default()
                    },
                    ..DeviceSnap::default()
                })
                .collect(),
            ..Snapshot::default()
        }
    }

    /// One counter copy for the tap (cumulative counters; rates, `seq`,
    /// `t_s` and `job` are the tap's), and the toolhead position (unhomed
    /// axes too, for the speed). Holds the machine lock for the copy only;
    /// the hold (real time) is reported in `tap.hold_us`.
    #[allow(
        clippy::disallowed_methods,
        reason = "measures the real time the lock is held, in virtual runs too"
    )]
    pub fn telemetry_snapshot(&self) -> (Snapshot, [Option<f64>; 3]) {
        let pending = self.queue.lock().pending.len();
        let mut g = self.inner.lock();
        let held = Instant::now();
        let now = g.clock().now();
        // The least queued motion since the previous snapshot (reset here).
        let interval_min: Vec<f64> = g
            .engine
            .stats
            .min_buffered_interval
            .iter_mut()
            .map(|x| std::mem::replace(x, f64::INFINITY))
            .collect();
        let health = g.engine.health(now, pending);
        let st = &g.engine.stats;
        let fill = g.engine.stream_fill(g.motors.len());
        let raws: Vec<_> = (0..g.motors.len()).map(|i| g.live_raw(i)).collect();
        let mm: Vec<f64> = g
            .motors
            .iter()
            .zip(&raws)
            .map(|(m, &r)| m.mm_at(r))
            .collect();
        // Unhomed axes report no position, and every axis when the
        // kinematics has none for these motors; the speed skips them and
        // drops the interval in which one became known (`speed_over`).
        let p = g.kin.toolhead_from_motors(&mm);
        let toolhead = [0, 1, 2].map(|i| p.filter(|_| g.homed[i]).map(|p| p[i]));
        let segments: u64 = st.per_device.iter().map(|d| d.0).sum();
        let pieces = st.merged + st.generated;
        let snap = Snapshot {
            print_time_s: g.engine.print_time(now),
            state: g.state.to_string(),
            motion: MotionSnap {
                idle: health.idle,
                ahead_s: health.ahead.as_secs_f64(),
                pending: pending as u64,
                window: g.engine.window_len() as u64,
                toolhead_mm: toolhead,
                extruder_mm: g
                    .motors
                    .iter()
                    .zip(&mm)
                    .find(|(m, _)| m.e != 0.0)
                    .map(|(_, &v)| v),
                speed_mm_s: None,
                moves: st.moves,
                runs: st.runs,
                planned_s: st.planned_s,
                segments,
                segments_per_s: None,
                merged_share: (pieces > 0).then(|| st.merged as f64 / pieces as f64),
                last_fault: st.last_fault.clone(),
            },
            devices: (0..g.devs.len())
                .map(|i| {
                    let d = &g.devs[i];
                    let ls = g.hub.link_stats(i).unwrap_or_default();
                    DeviceSnap {
                        queued_s: health.buffered.get(i).copied().flatten().and_then(finite),
                        min_queued_s: st.min_buffered.get(i).copied().and_then(finite),
                        queued_min_interval_s: interval_min.get(i).copied().and_then(finite),
                        below_guarantee_s: st.below_guarantee.get(i).copied().unwrap_or(0.0),
                        segments: st.per_device.get(i).map_or(0, |x| x.0),
                        segments_per_s: None,
                        link: LinkSnap {
                            tx_msgs: ls.normal_written,
                            tx_bytes: ls.normal_bytes,
                            rx_msgs: ls.rx_messages,
                            rx_bytes: ls.rx_bytes,
                            prio_written: ls.prio_written,
                            prio_failed: ls.prio_failed,
                            alive_dropped: ls.alive_dropped,
                            stop_dropped: ls.stop_dropped,
                            prio_max_wait_s: ls.prio_max_wait.as_secs_f64(),
                            inbox_dropped: d.client.link().dropped(),
                            failed: g.hub.link_failed(i),
                            ..LinkSnap::default()
                        },
                        clock: ClockSnap {
                            ppm: d.clock.ppm(),
                            uncertainty_us: (d.clock.len() >= 2)
                                .then(|| d.clock.uncertainty(now))
                                .filter(|u| *u != Duration::MAX)
                                .map(|u| u.as_secs_f64() * 1e6),
                            samples: d.clock.len() as u64,
                            rtt_us: d.clock.last_rtt().map(|r| r.as_secs_f64() * 1e6),
                            min_rtt_us: d.clock.min_rtt().map(|r| r.as_secs_f64() * 1e6),
                        },
                        motors: g
                            .motors
                            .iter()
                            .enumerate()
                            .filter(|(_, m)| m.device == i)
                            .map(|(mi, _)| {
                                let f = fill[mi];
                                MotorSnap {
                                    outstanding: f.map(|x| x.0),
                                    credit: f.map(|x| x.1.saturating_sub(x.0)),
                                    waiting: f.map(|x| x.2),
                                    usteps: (raws[mi] >> kiseki_motion_eval::FRAC_BITS) as i64,
                                    steps_per_s: None,
                                }
                            })
                            .collect(),
                    }
                })
                .collect(),
            relay: RelaySnap {
                stops: g.hub.relay_count() as u64,
                alive_forwarded: g.hub.alive_forwarded(),
            },
            heaters: g
                .peripherals
                .heaters
                .iter()
                .map(|h| HeaterSnap {
                    temp_c: h.temp.and_then(finite),
                    target_c: h.target,
                    duty: h.duty_now(),
                })
                .collect(),
            fans: g
                .peripherals
                .fan_status()
                .into_iter()
                .map(|f| FanSnap {
                    duty: f.actual_duty(),
                    set_duty: Some(f.duty),
                    forced: f.forced,
                })
                .collect(),
            ..Snapshot::default()
        };
        let mut snap = snap;
        snap.tap.hold_us = held.elapsed().as_secs_f64() * 1e6;
        (snap, toolhead)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_skips_unhomed_axes_and_drops_the_interval_of_a_set_position() {
        let n = None;
        let s = |a, b| speed_over(&a, &b, 0.5);
        // X and Y homed, Z not: 3 mm in X in 0.5 s is 6 mm/s.
        assert_eq!(
            s([Some(0.0), Some(0.0), n], [Some(3.0), Some(0.0), n]),
            Some(6.0)
        );
        // All three homed.
        assert_eq!(
            s(
                [Some(0.0), Some(0.0), Some(0.0)],
                [Some(3.0), Some(4.0), Some(0.0)]
            ),
            Some(10.0)
        );
        // Nothing homed: no speed (not zero).
        assert_eq!(s([n; 3], [n; 3]), None);
        // The interval in which an axis became homed (its position was
        // set: the 786 mm/s artefact), whatever else moved: no speed.
        assert_eq!(
            s(
                [Some(0.0), Some(0.0), n],
                [Some(0.0), Some(0.0), Some(393.0)]
            ),
            None
        );
        assert_eq!(s([n; 3], [Some(100.0), Some(100.0), Some(5.0)]), None);
        // An axis that became unhomed adds nothing; the others still count.
        assert_eq!(
            s([Some(0.0), Some(0.0), Some(0.0)], [Some(3.0), Some(0.0), n]),
            Some(6.0)
        );
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kiseki-claim-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp dir");
        d
    }

    #[test]
    fn a_regular_file_is_never_removed() {
        let d = dir("file");
        let f = d.join("victim.gcode");
        std::fs::write(&f, "G28\n").expect("write");
        let e = claim_socket_path(&f).expect_err("refused");
        assert_eq!(e.kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&f).expect("still there"), b"G28\n");
        // Through the public entry point too, and a directory.
        let r = Tap::bind(TapOptions {
            listen: vec![Listen::Unix(f.clone())],
            source: String::new(),
            interval: INTERVAL,
            sink: None,
        });
        assert!(r.is_err());
        assert!(f.exists());
        assert!(claim_socket_path(&d).is_err());
        assert!(d.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_live_socket_is_refused_and_a_stale_one_replaced() {
        let d = dir("sock");
        let p = d.join("t.sock");
        let live = UnixListener::bind(&p).expect("bind");
        let e = claim_socket_path(&p).expect_err("live");
        assert_eq!(e.kind(), ErrorKind::AddrInUse);
        assert!(p.exists());
        // Closing the listener leaves the file behind: stale.
        drop(live);
        assert!(p.exists());
        claim_socket_path(&p).expect("stale replaced");
        assert!(!p.exists());
        // Absent is fine; a path too long for sun_path is refused up front.
        claim_socket_path(&p).expect("absent");
        let long = d.join("x".repeat(120));
        assert_eq!(
            claim_socket_path(&long).expect_err("long").kind(),
            ErrorKind::InvalidInput
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_bound_tap_removes_its_socket_when_dropped() {
        let d = dir("bound");
        let p = d.join("t.sock");
        let b = Tap::bind(TapOptions {
            listen: vec![Listen::Unix(p.clone())],
            source: String::new(),
            interval: INTERVAL,
            sink: None,
        })
        .expect("bind");
        assert!(p.exists());
        drop(b);
        assert!(!p.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn bare_sampler(sink: Sink, hello: FeedItem) -> Sampler {
        let clock = Clock::real();
        Sampler {
            m: Weak::new(),
            t0: clock.now(),
            clock,
            listeners: Vec::new(),
            clients: Vec::new(),
            hello: String::new(),
            sink: Some(sink),
            sink_hello: Some(hello),
            sink_queue: VecDeque::new(),
            events: VecDeque::new(),
            ev_prev: None,
            prev: None,
            seq: 0,
            hold_max_us: 0.0,
            job: Arc::default(),
            stop: Arc::default(),
            interval: Duration::from_millis(100),
        }
    }

    #[test]
    fn a_backlog_of_events_never_pushes_the_hello_out() {
        // A depth-1 channel, full of an old item: the new run's hello and
        // more events than the queue holds wait behind it.
        let (sink, rx) = Sink::channel_with(1);
        let old = FeedItem {
            record: Record::BacklogEnd,
            line: "old".into(),
        };
        sink.0.try_send(old).unwrap();
        let rec = Record::Hello(Default::default());
        let hello = FeedItem {
            line: rec.to_line().as_str().into(),
            record: rec,
        };
        let mut s = bare_sampler(sink, hello);
        s.pump_sink();
        for i in 0..(SINK_QUEUE + 5) {
            s.event(0.0, "info", "x", format!("e{i}"));
        }
        assert_eq!(s.sink_queue.len(), SINK_QUEUE);
        assert!(matches!(rx.recv().unwrap().record, Record::BacklogEnd));
        s.pump_sink();
        assert!(matches!(rx.recv().unwrap().record, Record::Hello(_)));
        // The oldest events were the ones dropped; the rest follow.
        s.pump_sink();
        let Record::Event(e) = rx.recv().unwrap().record else {
            panic!("an event after the hello");
        };
        assert_eq!(e.message, "e5");
    }
}
