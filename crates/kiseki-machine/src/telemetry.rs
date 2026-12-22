// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Telemetry tap (`docs/monitor.md`): a low-rate sampler that copies the
//! machine's counters into [`kiseki_telemetry`] snapshots and hands them,
//! with their JSON lines, to an in-process [`Sink`] (the daemon's monitor
//! feed). A diagnostic tap, not the
//! public API.
//!
//! Cost and isolation:
//! * One daemon thread on the machine's clock ([`Tap::start`]). Each
//!   interval (50 ms) it takes the machine lock for one counter copy
//!   ([`Machine::telemetry_snapshot`]) while a sink is attached; rates,
//!   JSON and the hand-over happen after the lock is released.
//! * The sink is a bounded channel the sampler only `try_send`s into: a
//!   feed that does not keep up loses snapshots (the feed counts the `seq`
//!   gap), and never holds the sampler back.
//! * With no sink the sampler takes the machine lock once per
//!   [`WATCH_INTERVAL`] for a few-field copy (state, last fault, guarantee
//!   counters, link failures) so that faults and warnings are kept in a
//!   small queue. Nothing is added to the motion path.
//! * Nothing the tap does can fault the machine: it only reads.

use crate::kinematics::KinematicsModel;
use crate::machine::Machine;
use kiseki_telemetry::{
    ClockSnap, DeviceInfo, DeviceLinkSnap, DeviceSnap, Event, FanSnap, HeaterSnap, Hello, LinkSnap,
    LoadCellInfo, LoadCellMark, LoadCellRec, MotionSnap, MotorInfo, MotorSnap, Record, RelaySnap,
    Snapshot, finite,
};
use kiseki_time::{Clock, Joiner};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// The job part of a snapshot (for job sources).
pub use kiseki_telemetry::JobSnap;

/// Snapshot interval. PROPOSED 50 ms (20 Hz).
pub const INTERVAL: Duration = Duration::from_millis(50);
/// Events the sampler holds for a sink that is behind.
const EVENT_HISTORY: usize = 64;
/// With no client: how often the sampler looks at the machine for events.
pub const WATCH_INTERVAL: Duration = Duration::from_millis(500);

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

/// Tap options.
#[derive(Debug, Clone)]
pub struct TapOptions {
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
    joiner: Option<Joiner<Option<Sink>>>,
    opts: TapOptions,
}

impl std::fmt::Debug for Tap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tap").finish()
    }
}

/// A tap that does not sample yet: its options, kept (with the sink) across
/// sessions of a daemon and started on each machine.
#[derive(Debug)]
pub struct BoundTap {
    opts: TapOptions,
}

impl BoundTap {
    /// Whether an in-process sink is still attached (it is removed when
    /// its receiver is gone).
    pub fn has_sink(&self) -> bool {
        self.opts.sink.is_some()
    }

    /// Start sampling `m` on its clock (a daemon participant in a virtual
    /// world).
    pub fn start(self, m: &Arc<Machine>) -> std::io::Result<Tap> {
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
            sink: self.opts.sink.clone(),
            sink_hello,
            sink_queue: VecDeque::new(),
            ev_prev: None,
            prev: None,
            t0: clock.now(),
            seq: 0,
            hold_max_us: 0.0,
            lc_lost: Vec::new(),
            lc_marks_lost: Vec::new(),
            lc_on: false,
            job: job.clone(),
            stop: stop.clone(),
            interval: self.opts.interval.max(Duration::from_millis(1)),
        };
        let joiner = clock.spawn_daemon("kiseki-telemetry", move || {
            s.run();
            // Handed back to [`Tap::detach`].
            s.sink.take()
        })?;
        Ok(Tap {
            stop,
            job,
            joiner: Some(joiner),
            opts: self.opts.clone(),
        })
    }
}

impl Tap {
    /// A tap that starts on a machine with [`BoundTap::start`].
    pub fn bind(opts: TapOptions) -> std::io::Result<BoundTap> {
        Ok(BoundTap { opts })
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

    /// Stop the sampler.
    pub fn stop(mut self) {
        self.end();
    }

    /// Stop the sampler, keeping the sink: the returned [`BoundTap`] is
    /// started on the next machine (a daemon's new session; the feed gets
    /// that machine's `hello`). `None` if the sampler thread could not be
    /// joined.
    pub fn detach(mut self) -> Option<BoundTap> {
        self.stop.store(true, Ordering::SeqCst);
        let sink = self.joiner.take()?.join().ok()?;
        let mut opts = self.opts.clone();
        // The sink as the sampler left it: gone if its receiver was.
        opts.sink = sink;
        Some(BoundTap { opts })
    }

    fn end(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.joiner.take() {
            let _ = j.join();
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.end();
    }
}

/// Most readings in one `load_cell` record (more are split over several
/// records with the same `t_s`).
const LC_RECORD_READINGS: usize = 256;

/// The load-cell readings and marks a snapshot's copy took
/// (`crate::load_cell::LcTele`).
struct LcDrain {
    /// The cells' names (empty when nothing was taken).
    names: Vec<String>,
    /// When they were taken (in the lock: a snapshot's `t_s` is read
    /// before it waits for the lock, which homing holds for seconds).
    at: Instant,
    readings: Vec<crate::load_cell::LcTeleReading>,
    marks: Vec<crate::load_cell::LcTeleMark>,
    dropped: Vec<u64>,
    marks_dropped: Vec<u64>,
}

impl LcDrain {
    /// One `load_cell` record per cell with anything to say, instants on
    /// the time base starting at `t0`. `lost`, `marks_lost`: readings and
    /// marks per cell the sink did not take before, added to `dropped` and
    /// `marks_dropped` (and reset).
    fn records(self, t0: Instant, lost: &mut [u64], marks_lost: &mut [u64]) -> Vec<Record> {
        // To the microsecond: shorter lines.
        let at = |i: Instant| {
            let s = match i.checked_duration_since(t0) {
                Some(d) => d.as_secs_f64(),
                None => -t0.saturating_duration_since(i).as_secs_f64(),
            };
            (s * 1e6).round() / 1e6
        };
        let t_s = at(self.at);
        let mut out = Vec::new();
        for (cell, name) in self.names.iter().enumerate() {
            let mut r = LoadCellRec {
                t_s,
                name: name.clone(),
                dropped: self.dropped.get(cell).copied().unwrap_or(0)
                    + lost.get(cell).copied().unwrap_or(0),
                marks_dropped: self.marks_dropped.get(cell).copied().unwrap_or(0)
                    + marks_lost.get(cell).copied().unwrap_or(0),
                ..LoadCellRec::default()
            };
            for m in self.marks.iter().filter(|m| m.cell == cell) {
                r.marks.push(LoadCellMark {
                    t_s: at(m.at),
                    kind: m.kind.into(),
                    counts: m.counts,
                });
            }
            for x in self.readings.iter().filter(|x| x.cell == cell) {
                if r.ticks.len() == LC_RECORD_READINGS {
                    let next = LoadCellRec {
                        t_s,
                        name: name.clone(),
                        ..LoadCellRec::default()
                    };
                    out.push(Record::LoadCell(std::mem::replace(&mut r, next)));
                }
                r.sample_t_s.push(at(x.at));
                r.ticks.push(x.tick);
                r.counts.push(x.counts);
            }
            if r.ticks.is_empty() && r.marks.is_empty() && r.dropped == 0 && r.marks_dropped == 0 {
                continue;
            }
            if let Some(l) = lost.get_mut(cell) {
                *l = 0;
            }
            if let Some(l) = marks_lost.get_mut(cell) {
                *l = 0;
            }
            out.push(Record::LoadCell(r));
        }
        out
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
    /// The in-process feed, dropped when its receiver is gone.
    sink: Option<Sink>,
    /// The hello, until the sink has taken it: held apart so a backlog of
    /// events never pushes it out (the feed needs it first).
    sink_hello: Option<FeedItem>,
    /// Events the sink has not taken yet (oldest first, at most
    /// [`SINK_QUEUE`], the oldest dropped); they go after the hello and
    /// before the next snapshot.
    sink_queue: VecDeque<FeedItem>,
    /// What the last look at the machine showed (events are its changes).
    ev_prev: Option<EvState>,
    /// The last full snapshot (rates), only while a sink is attached.
    prev: Option<Prev>,
    t0: Instant,
    seq: u64,
    hold_max_us: f64,
    /// Load-cell readings per cell the sink did not take (a full
    /// channel), reported in the cell's next record.
    lc_lost: Vec<u64>,
    /// The same for marks.
    lc_marks_lost: Vec<u64>,
    /// The machine holds load-cell readings for this tap (it sampled with
    /// a feed).
    lc_on: bool,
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
            self.pump_sink();
            if self.sink.is_none() && self.lc_on {
                // The feed is gone: the machine holds no more readings.
                let Some(m) = self.m.upgrade() else { break };
                m.inner.lock().lc_tele_off();
                self.lc_on = false;
            }
            if self.sink.is_some() {
                let Some(m) = self.m.upgrade() else { break };
                self.sample(&m);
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
            next += self.interval;
            let now = self.clock.now();
            if next < now {
                next = now;
            }
            self.clock.sleep_until(next);
        }
        // A last snapshot (the final job state) for the sink, if it is
        // still there.
        self.pump_sink();
        if self.sink.is_some()
            && let Some(m) = self.m.upgrade()
        {
            self.sample(&m);
        }
        if self.lc_on
            && let Some(m) = self.m.upgrade()
        {
            m.inner.lock().lc_tele_off();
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

    fn event(&mut self, t_s: f64, level: &str, source: &str, message: String) {
        let record = Record::Event(Event {
            t_s,
            level: level.into(),
            source: source.into(),
            message,
        });
        let line = record.to_line();
        if self.sink.is_some() {
            self.sink_queue.push_back(FeedItem {
                record,
                line: line.as_str().into(),
            });
            if self.sink_queue.len() > SINK_QUEUE {
                self.sink_queue.pop_front();
            }
        }
    }

    fn sample(&mut self, m: &Machine) {
        let now = self.clock.now();
        let (mut s, toolhead, lc) = m.telemetry_copy(true);
        self.lc_on = true;
        s.job = self.job_status();
        self.seq += 1;
        s.seq = self.seq;
        s.t_s = now.saturating_duration_since(self.t0).as_secs_f64();
        self.hold_max_us = self.hold_max_us.max(s.tap.hold_us);
        s.tap.hold_max_us = self.hold_max_us;
        s.tap.clients = u32::from(self.sink.is_some());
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
        self.send_load_cells(lc);
        self.prev = Some(Prev {
            at: now,
            snap: s,
            toolhead,
        });
    }

    /// The load-cell records of a copy, after its snapshot: `try_send`
    /// like it; what a full channel refuses is counted in the cell's next
    /// record's `dropped`.
    fn send_load_cells(&mut self, lc: LcDrain) {
        if lc.names.is_empty() {
            return;
        }
        if self.lc_lost.len() < lc.names.len() {
            self.lc_lost.resize(lc.names.len(), 0);
        }
        if self.lc_marks_lost.len() < lc.names.len() {
            self.lc_marks_lost.resize(lc.names.len(), 0);
        }
        let names = lc.names.clone();
        for record in lc.records(self.t0, &mut self.lc_lost, &mut self.lc_marks_lost) {
            let Some(sink) = &self.sink else { return };
            let line = record.to_line();
            match sink.0.try_send(FeedItem {
                record,
                line: line.as_str().into(),
            }) {
                Ok(()) => {}
                Err(TrySendError::Full(item)) => {
                    if let Record::LoadCell(r) = item.record
                        && let Some(i) = names.iter().position(|n| *n == r.name)
                    {
                        self.lc_lost[i] += r.ticks.len() as u64 + r.dropped;
                        self.lc_marks_lost[i] += r.marks.len() as u64 + r.marks_dropped;
                    }
                }
                Err(TrySendError::Disconnected(_)) => self.sink = None,
            }
        }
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
                    let (_, rl) = g.seg_rate_limits(i);
                    let rq = g.seg_budget_rate(i);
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
            load_cells: g
                .load_cells
                .iter()
                .map(|l| LoadCellInfo {
                    name: l.cfg.name.clone(),
                    device: g
                        .cfg
                        .devices
                        .get(l.cfg.device)
                        .map_or_else(String::new, |d| d.name.clone()),
                    rate_sps: u32::from(l.cfg.rate_sps),
                    threshold: l.cfg.threshold,
                    direction: match l.cfg.direction {
                        kiseki_proto::LoadCellDirection::Positive => "positive",
                        kiseki_proto::LoadCellDirection::Negative => "negative",
                        kiseki_proto::LoadCellDirection::Either => "either",
                    }
                    .into(),
                })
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
        let (s, t, _) = self.telemetry_copy(false);
        (s, t)
    }

    /// [`Machine::telemetry_snapshot`] and, for the tap (`lc`), the
    /// load-cell readings held for it, taken in the same lock hold (the
    /// first such take turns the holding on).
    #[allow(
        clippy::disallowed_methods,
        reason = "measures the real time the lock is held, in virtual runs too"
    )]
    fn telemetry_copy(&self, lc: bool) -> (Snapshot, [Option<f64>; 3], LcDrain) {
        let mut g = self.inner.lock();
        let held = Instant::now();
        let now = g.clock().now();
        // The tap (and only the tap) turns the link-counter polling on.
        g.link_stats_wanted |= lc;
        // The least queued motion since the previous snapshot (reset here).
        let interval_min: Vec<f64> = g
            .engine
            .stats
            .min_buffered_interval
            .iter_mut()
            .map(|x| std::mem::replace(x, f64::INFINITY))
            .collect();
        let pass_max = std::mem::take(&mut g.engine.stats.pass_max_interval);
        let late_max = std::mem::take(&mut g.engine.stats.wake_late_max_interval);
        let inflight_max = std::mem::take(&mut g.engine.stats.inflight_max_interval);
        let health = g
            .engine
            .health(now, &self.queue.lock(), self.queue_options().horizon);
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
                pending: health.pending as u64,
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
                pass_max_us: Some(pass_max.as_secs_f64() * 1e6),
                wake_late_max_us: Some(late_max.as_secs_f64() * 1e6),
            },
            devices: (0..g.devs.len())
                .map(|i| {
                    let d = &g.devs[i];
                    let ls = g.hub.link_stats(i).unwrap_or_default();
                    let send = g.hub.take_send_interval(i).unwrap_or_default();
                    let relay = g.hub.take_relay_interval(i).unwrap_or_default();
                    let us = |d: Duration| d.as_secs_f64() * 1e6;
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
                            send_us: Some(send.total.as_secs_f64() * 1e6),
                            send_max_us: Some(send.max.as_secs_f64() * 1e6),
                            tx_timeouts: g.hub.link_tx_timeouts(i),
                            rx_gap_max_us: Some(us(relay.rx_gap_max)),
                            prio_write_max_us: Some(us(relay.prio_write_max)),
                            alive_in_gap_max_us: Some(us(relay.alive_in_gap_max)),
                            alive_write_gap_max_us: Some(us(relay.alive_write_gap_max)),
                            alive_latency_max_us: Some(us(relay.alive_latency_max)),
                            ..LinkSnap::default()
                        },
                        device_link: g.link_stats.get(i).copied().flatten().map(|(at, c)| {
                            DeviceLinkSnap {
                                age_s: now.saturating_duration_since(at).as_secs_f64(),
                                line_overrun: c.line_overrun.into(),
                                line_framing: c.line_framing.into(),
                                line_noise: c.line_noise.into(),
                                line_parity: c.line_parity.into(),
                                rx_overruns: c.rx_overruns.into(),
                                frames_dropped: c.frames_dropped.into(),
                                rx_bad: c.rx_bad.into(),
                                alive_unmatched: c.alive_unmatched.into(),
                                rx_gap_max_ms: f64::from(c.rx_gap_max) * 1e3
                                    / d.clock.rate.max(1.0),
                            }
                        }),
                        inflight: g.engine.inflight_now(i).map(|n| n as u64),
                        inflight_max_interval: Some(inflight_max.get(i).map_or(0, |&n| n as u64)),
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
        let taken = if lc {
            g.lc_tele_drain()
        } else {
            crate::load_cell::LcTaken::default()
        };
        let lc = LcDrain {
            at: now,
            names: if taken.readings.is_empty()
                && taken.marks.is_empty()
                && taken.dropped.is_empty()
                && taken.marks_dropped.is_empty()
            {
                Vec::new()
            } else {
                g.load_cells.iter().map(|l| l.cfg.name.clone()).collect()
            },
            readings: taken.readings,
            marks: taken.marks,
            dropped: taken.dropped,
            marks_dropped: taken.marks_dropped,
        };
        let mut snap = snap;
        snap.tap.hold_us = held.elapsed().as_secs_f64() * 1e6;
        (snap, toolhead, lc)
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

    fn bare_sampler(sink: Sink, hello: FeedItem) -> Sampler {
        let clock = Clock::real();
        Sampler {
            m: Weak::new(),
            t0: clock.now(),
            clock,
            sink: Some(sink),
            sink_hello: Some(hello),
            sink_queue: VecDeque::new(),
            ev_prev: None,
            prev: None,
            seq: 0,
            hold_max_us: 0.0,
            lc_lost: Vec::new(),
            lc_marks_lost: Vec::new(),
            lc_on: false,
            job: Arc::default(),
            stop: Arc::default(),
            interval: Duration::from_millis(100),
        }
    }

    /// Load-cell readings a full sink refuses are counted in the cell's
    /// next record; times are on the tap's base.
    #[test]
    fn load_cell_records_count_what_a_full_sink_refused() {
        use crate::load_cell::LcTeleReading;
        let (sink, rx) = Sink::channel_with(1);
        let hello = FeedItem {
            record: Record::BacklogEnd,
            line: "".into(),
        };
        let mut s = bare_sampler(sink, hello);
        s.sink_hello = None;
        let t0 = s.t0;
        let drain = |n: u64| LcDrain {
            at: t0 + Duration::from_secs(1),
            names: vec!["a".into(), "b".into()],
            readings: (0..n)
                .map(|i| LcTeleReading {
                    cell: 1,
                    at: t0 + Duration::from_millis(10 * i),
                    tick: 100 + i,
                    counts: (i != 1).then_some(i as i32),
                })
                .collect(),
            marks: Vec::new(),
            dropped: vec![0, 2],
            marks_dropped: Vec::new(),
        };
        // The channel takes the first record; the second is refused.
        s.send_load_cells(drain(3));
        s.send_load_cells(drain(4));
        let Record::LoadCell(r) = rx.try_recv().unwrap().record else {
            panic!("not a load-cell record");
        };
        assert_eq!((r.name.as_str(), r.t_s), ("b", 1.0));
        assert_eq!(r.ticks, [100, 101, 102]);
        assert_eq!(r.counts, [Some(0), None, Some(2)]);
        assert_eq!(r.dropped, 2);
        assert!((r.sample_t_s[2] - 0.02).abs() < 1e-9);
        // Cell `a` had nothing: no record.
        assert!(rx.try_recv().is_err());
        // The next record carries the refused 4 readings and their 2 drops.
        s.send_load_cells(drain(1));
        let Record::LoadCell(r) = rx.try_recv().unwrap().record else {
            panic!("not a load-cell record");
        };
        assert_eq!(r.dropped, 2 + 4 + 2);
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
        assert!(matches!(rx.try_recv().unwrap().record, Record::BacklogEnd));
        s.pump_sink();
        assert!(matches!(rx.try_recv().unwrap().record, Record::Hello(_)));
        // The oldest events were the ones dropped; the rest follow.
        s.pump_sink();
        let Record::Event(e) = rx.try_recv().unwrap().record else {
            panic!("an event after the hello");
        };
        assert_eq!(e.message, "e5");
    }
}
