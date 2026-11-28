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
//! * Nothing the tap does can fault the machine: it only reads.

use crate::machine::Machine;
use kiseki_telemetry::{
    ClockSnap, DeviceInfo, DeviceSnap, Event, FanSnap, HeaterSnap, Hello, LinkSnap, MotionSnap,
    MotorInfo, MotorSnap, Record, RelaySnap, Snapshot, finite,
};
use kiseki_time::{Clock, Joiner};
use std::collections::VecDeque;
use std::io::{ErrorKind, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// The job part of a snapshot (for job sources).
pub use kiseki_telemetry::JobSnap;

/// Snapshot interval. PROPOSED 50 ms (20 Hz).
pub const INTERVAL: Duration = Duration::from_millis(50);
/// Bytes a client may have waiting before it is disconnected.
pub const MAX_BACKLOG: usize = 1 << 20;
/// Recent events a new client gets after the hello.
const EVENT_HISTORY: usize = 64;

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
    /// Where to listen (at least one).
    pub listen: Vec<Listen>,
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
    joiner: Option<Joiner<()>>,
    unix_paths: Vec<PathBuf>,
}

impl std::fmt::Debug for Tap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tap").finish()
    }
}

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

impl Tap {
    /// Bind every listen address and start the sampler on the machine's
    /// clock (a daemon participant in a virtual world).
    pub fn start(m: &Arc<Machine>, opts: TapOptions) -> std::io::Result<Self> {
        let mut listeners = Vec::new();
        let mut unix_paths = Vec::new();
        for l in &opts.listen {
            match l {
                Listen::Unix(p) => {
                    if p.exists() {
                        // Replace a stale socket only: a live one answers.
                        if UnixStream::connect(p).is_ok() {
                            return Err(std::io::Error::new(
                                ErrorKind::AddrInUse,
                                format!("{}: another tap is listening", p.display()),
                            ));
                        }
                        std::fs::remove_file(p)?;
                    }
                    let u = UnixListener::bind(p)?;
                    u.set_nonblocking(true)?;
                    unix_paths.push(p.clone());
                    listeners.push(Listener::Unix(u));
                }
                Listen::Tcp(a) => {
                    let t = TcpListener::bind(a)?;
                    t.set_nonblocking(true)?;
                    listeners.push(Listener::Tcp(t));
                }
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let job: Arc<Mutex<Option<JobSource>>> = Arc::default();
        let hello = m.telemetry_hello(&opts.source, opts.interval);
        let clock = m.clock().clone();
        let mut s = Sampler {
            m: Arc::downgrade(m),
            clock: clock.clone(),
            listeners,
            clients: Vec::new(),
            hello: Record::Hello(hello).to_line(),
            events: VecDeque::new(),
            prev: None,
            t0: clock.now(),
            seq: 0,
            job: job.clone(),
            stop: stop.clone(),
            interval: opts.interval.max(Duration::from_millis(1)),
        };
        let joiner = clock.spawn_daemon("kiseki-telemetry", move || s.run())?;
        Ok(Self {
            stop,
            job,
            joiner: Some(joiner),
            unix_paths,
        })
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
    events: VecDeque<String>,
    prev: Option<Prev>,
    t0: Instant,
    seq: u64,
    job: Arc<Mutex<Option<JobSource>>>,
    stop: Arc<AtomicBool>,
    interval: Duration,
}

impl Sampler {
    fn run(&mut self) {
        let mut next = self.clock.now();
        while !self.stop.load(Ordering::SeqCst) {
            self.accept();
            if !self.clients.is_empty() {
                let Some(m) = self.m.upgrade() else { break };
                self.sample(&m, false);
            } else {
                // Rates and events restart with the next client.
                self.prev = None;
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
        if !self.clients.is_empty()
            && let Some(m) = self.m.upgrade()
        {
            self.sample(&m, true);
            for c in &mut self.clients {
                c.flush();
            }
        }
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
        let line = Record::Event(Event {
            t_s,
            level: level.into(),
            source: source.into(),
            message,
        })
        .to_line();
        for c in &mut self.clients {
            c.push(&line);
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
        let job = self
            .job
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|f| f()));
        s.job = job;
        self.seq += 1;
        s.seq = self.seq;
        s.t_s = now.saturating_duration_since(self.t0).as_secs_f64();
        let t_s = s.t_s;
        if let Some(p) = self.prev.take() {
            let dt = now.saturating_duration_since(p.at).as_secs_f64();
            if dt > 0.0 {
                rates(&mut s, &p, &toolhead, dt);
            }
            self.diff_events(&p.snap, &s, t_s);
        } else {
            self.event(t_s, "info", "machine", format!("state {}", s.state));
            if let Some(j) = &s.job {
                self.event(t_s, "info", "job", format!("{}: {}", j.name, j.state));
            }
        }
        let line = Record::Snap(s.clone()).to_line();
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

    fn diff_events(&mut self, a: &Snapshot, b: &Snapshot, t: f64) {
        if a.state != b.state {
            let lvl = if b.state.starts_with("faulted") {
                "fault"
            } else {
                "info"
            };
            self.event(t, lvl, "machine", format!("state {}", b.state));
        }
        let (ja, jb) = (
            a.job.as_ref().map(|j| &j.state),
            b.job.as_ref().map(|j| &j.state),
        );
        if ja != jb
            && let Some(j) = &b.job
        {
            let lvl = if j.state.starts_with("failed") {
                "fault"
            } else {
                "info"
            };
            self.event(t, lvl, "job", format!("{}: {}", j.name, j.state));
        }
        if a.motion.last_fault != b.motion.last_fault
            && let Some(f) = &b.motion.last_fault
        {
            let lvl = if b.state.starts_with("faulted") {
                "fault"
            } else {
                "warn"
            };
            self.event(t, lvl, "queue", f.clone());
        }
        for (i, (da, db)) in a.devices.iter().zip(&b.devices).enumerate() {
            if db.below_guarantee_s > da.below_guarantee_s && da.below_guarantee_s == 0.0 {
                self.event(
                    t,
                    "warn",
                    &format!("device {i}"),
                    format!(
                        "queued motion below the guarantee ({:.1} ms)",
                        db.min_queued_s.unwrap_or(0.0) * 1e3
                    ),
                );
            }
            if da.link.failed.is_none()
                && let Some(f) = &db.link.failed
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

/// Rates over the last interval.
fn rates(s: &mut Snapshot, p: &Prev, toolhead: &[Option<f64>; 3], dt: f64) {
    let r = |a: u64, b: u64| finite(b.saturating_sub(a) as f64 / dt);
    s.motion.segments_per_s = r(p.snap.motion.segments, s.motion.segments);
    let d2: Option<f64> = (0..3)
        .map(|i| Some((toolhead[i]? - p.toolhead[i]?).powi(2)))
        .sum();
    s.motion.speed_mm_s = d2.and_then(|d| finite(d.sqrt() / dt));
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
                .thermal
                .heaters
                .iter()
                .map(|h| h.cfg.name.clone())
                .collect(),
            fans: g.thermal.fans.iter().map(|f| f.cfg.name.clone()).collect(),
        }
    }

    /// One counter copy for the tap (cumulative counters; rates, `seq`,
    /// `t_s` and `job` are the tap's), and the toolhead position (unhomed
    /// axes too, for the speed). Holds the machine lock for the copy only.
    pub fn telemetry_snapshot(&self) -> (Snapshot, [Option<f64>; 3]) {
        let pending = self.queue.lock().pending.len();
        let g = self.inner.lock();
        let now = g.clock().now();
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
        let p = g.kin.toolhead_from_motors(&mm);
        let toolhead = [0, 1, 2].map(|i| Some(p[i]));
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
                toolhead_mm: [0, 1, 2].map(|i| g.homed[i].then_some(p[i])),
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
                            uncertainty_us: d.clock.uncertainty(now).as_secs_f64() * 1e6,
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
                .thermal
                .heaters
                .iter()
                .map(|h| HeaterSnap {
                    temp_c: h.temp.and_then(finite),
                    target_c: h.target,
                    duty: h.duty_now(),
                })
                .collect(),
            fans: g
                .thermal
                .fan_status()
                .into_iter()
                .map(|f| FanSnap {
                    duty: f.duty,
                    forced: f.forced,
                })
                .collect(),
            ..Snapshot::default()
        };
        (snap, toolhead)
    }
}
