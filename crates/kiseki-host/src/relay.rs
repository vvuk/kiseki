// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The host-relayed stop path (see `docs/triggered-stops.md`).
//!
//! A [`Hub`] owns one reader thread per device link. Each reader blocks on
//! its link and hands every datagram to that device's [`HubLink`] (which a
//! normal [`crate::Client`] uses), except that it acts on the relay table
//! first, without going through any higher layer:
//!
//! * a `Triggered` for an installed (group, seq) from its source device is
//!   answered by writing the prebuilt `group/stop` message to every target
//!   device's link, then passed on to the client;
//! * a trigger keepalive is forwarded as the prebuilt `group/alive` and not
//!   passed on.
//!
//! The relay table is built at arm time ([`Hub::install`]) and removed at
//! disarm ([`Hub::remove`]). Every relayed stop is timestamped
//! ([`RelayRecord`]).
//!
//! Writes: each link has a send half behind a mutex, a small priority queue
//! for prebuilt stop/alive messages and its own priority writer thread. A
//! reader never writes: it posts the stop to each target's priority queue
//! (no I/O, no waiting) and goes on. Whoever takes a link's send lock next,
//! its priority writer or a client sending bulk traffic, first writes what
//! is queued there. So a stop waits behind at most the one message already
//! being written on *its own* link, and a slow, stalled or dead link only
//! delays its own writer (every send half is bounded by its link's write
//! timeout). See `docs/triggered-stops.md`, "Relay over real links".
//!
//! Threads can optionally ask for real-time scheduling
//! ([`HubConfig::rt_priority`]); without the privilege they run normally.

use crate::HostError;
use kiseki_link::{BlockingLink, Link, LinkRx, LinkTx, SplitLink};
use kiseki_proto::*;
use kiseki_time::{Clock, Joiner, Monitor};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

type TxFn = Box<dyn FnMut(&[u8]) -> Result<(), String> + Send>;

/// One relay route: what to do when device `source` reports on `group`.
/// Built once at arm time; the readers share it through an `Arc`, so the
/// relay path neither allocates nor encodes.
#[derive(Debug)]
pub struct Route {
    /// Device (hub link index) the trigger is on.
    pub source: usize,
    /// The arming.
    pub group: GroupRef,
    /// Devices whose motors are in the group (never `source`).
    pub targets: Vec<usize>,
    stop_msg: Arc<[u8]>,
    alive_msg: Arc<[u8]>,
    state: Mutex<RouteState>,
}

#[derive(Debug, Default)]
struct RouteState {
    /// Trigger tick, once a `Triggered` was seen.
    fired: Option<Tick>,
    /// Per target: a `group/stopped` for this arming was seen.
    confirmed: Vec<bool>,
    last_stop: Option<Instant>,
    stops_sent: u32,
    alive_forwarded: u32,
    /// `trigger/alive` arrivals from the source (every one, fired or not):
    /// count, the newest's read instant, the longest gap between two.
    alives_in: u32,
    last_alive_in: Option<Instant>,
    alive_in_gap_max: Duration,
    /// Per target (in [`Route::targets`] order): this route's alive writes.
    writes: Vec<AliveWrites>,
}

/// One target's writes of one route's alive.
#[derive(Debug, Default, Clone, Copy)]
struct AliveWrites {
    count: u32,
    last: Option<Instant>,
    gap_max: Duration,
    latency_max: Duration,
}

/// Relay timing of one arming, from [`Hub::route_timing`], or captured by
/// a target's reader when it read that target's `group/stopped` with cause
/// `KeepaliveLost` ([`Hub::take_keepalive_lost`]). Host instants, so the
/// values are host time; the link maxima are since the route's install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteTiming {
    /// The arming.
    pub group: GroupRef,
    /// Source link (the trigger's device).
    pub source: usize,
    /// When this was taken.
    pub at: Instant,
    /// `trigger/alive` messages read from the source for this arming.
    pub alives_in: u32,
    /// Longest gap between two consecutive ones (read instants).
    pub alive_in_gap_max: Duration,
    /// Read instant of the newest one.
    pub last_alive_in: Option<Instant>,
    /// Longest the source link's reader went between two reads that
    /// returned data (an idle device counts too).
    pub source_rx_gap_max: Duration,
    /// Per target link.
    pub targets: Vec<TargetTiming>,
}

/// One target link of a [`RouteTiming`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetTiming {
    /// Hub link index.
    pub link: usize,
    /// This route's alives written to it.
    pub alives_written: u32,
    /// Longest gap between two consecutive such writes (write ends).
    pub write_gap_max: Duration,
    /// End of the newest such write.
    pub last_write: Option<Instant>,
    /// Longest time from an alive's read (source reader) to the end of its
    /// write to this link.
    pub latency_max: Duration,
    /// Longest single priority write on this link (time inside the write
    /// call, any route's stop or alive).
    pub prio_write_max: Duration,
    /// Longest the link's reader went between two reads that returned
    /// data.
    pub rx_gap_max: Duration,
}

/// Per-link timing maxima since the previous [`Hub::take_relay_interval`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelayInterval {
    /// Longest the reader went between two reads that returned data.
    pub rx_gap_max: Duration,
    /// Longest single priority write (inside the write call).
    pub prio_write_max: Duration,
    /// As a source: longest gap between two `trigger/alive` of one route.
    pub alive_in_gap_max: Duration,
    /// As a target: longest gap between two writes of one route's alive.
    pub alive_write_gap_max: Duration,
    /// As a target: longest time from an alive's read to its write's end.
    pub alive_latency_max: Duration,
}

fn as_nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// Raise a maximum kept as nanoseconds.
fn raise(a: &AtomicU64, d: Duration) {
    a.fetch_max(as_nanos(d), Ordering::Relaxed);
}

/// Read a maximum kept as nanoseconds, resetting it if `take`.
fn read_max(a: &AtomicU64, take: bool) -> Duration {
    Duration::from_nanos(if take {
        a.swap(0, Ordering::Relaxed)
    } else {
        a.load(Ordering::Relaxed)
    })
}

/// A link's timing maxima: since the last route install that involved it
/// (`arm_*`) and since the last telemetry take (`iv_*`).
#[derive(Default)]
struct LinkTiming {
    arm_rx_gap: AtomicU64,
    arm_prio_write: AtomicU64,
    iv_rx_gap: AtomicU64,
    iv_prio_write: AtomicU64,
    iv_alive_in_gap: AtomicU64,
    iv_alive_write_gap: AtomicU64,
    iv_alive_latency: AtomicU64,
}

/// Captured [`RouteTiming`]s kept until taken (oldest dropped).
const LOST_KEPT: usize = 8;

/// Minimum spacing of repeated stop messages to one route's targets.
pub const STOP_RESEND: Duration = Duration::from_millis(5);

impl Route {
    /// Build a route with its stop and keepalive messages encoded now.
    pub fn new(source: usize, group: GroupRef, targets: Vec<usize>) -> Result<Self, HostError> {
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let n = encode(&mut buf, GroupStopTopic::TOPIC_ID, 0, &group).map_err(HostError::Encode)?;
        let stop_msg = buf[..n].to_vec();
        let n =
            encode(&mut buf, GroupAliveTopic::TOPIC_ID, 0, &group).map_err(HostError::Encode)?;
        let confirmed = vec![false; targets.len()];
        let writes = vec![AliveWrites::default(); targets.len()];
        Ok(Self {
            source,
            group,
            targets,
            stop_msg: stop_msg.into(),
            alive_msg: buf[..n].to_vec().into(),
            state: Mutex::new(RouteState {
                confirmed,
                writes,
                ..RouteState::default()
            }),
        })
    }
}

/// Relay state of one route, from [`Hub::route_status`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteStatus {
    /// Trigger tick seen.
    pub fired: Option<Tick>,
    /// Targets that confirmed the stop (`group/stopped`).
    pub confirmed: Vec<usize>,
    /// Stop messages written (all targets, all repeats).
    pub stops_sent: u32,
    /// Keepalives forwarded.
    pub alive_forwarded: u32,
}

/// A stop the relay forwarded (the first one of an arming).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayRecord {
    /// The arming.
    pub group: GroupRef,
    /// Trigger tick reported by the source device.
    pub trigger_tick: Tick,
    /// When the reader received the `Triggered` (taken right after the read).
    pub received: Instant,
    /// When the stop was queued for every target.
    pub queued: Instant,
    /// Per target (in [`Route::targets`] order): when the stop was written
    /// to that target's link (`None`: not yet, or the write failed).
    pub written: Vec<Option<Instant>>,
}

impl RelayRecord {
    /// When the last target's stop was written, if all were.
    pub fn sent(&self) -> Option<Instant> {
        self.written
            .iter()
            .try_fold(self.queued, |a, w| w.map(|w| a.max(w)))
    }
}

/// Most messages waiting in one link's priority queue. Only prebuilt stop
/// and alive messages go there, at most one copy of each (so at most one
/// alive per route). Stops are strictly ahead of alives: a stop goes in
/// front of every queued alive, purges its own route's alive, and when the
/// queue is full evicts the oldest alive. A stop is dropped only when the
/// queue holds `PRIO_QUEUE` stops (counted); an alive is dropped when the
/// queue is full (counted).
pub const PRIO_QUEUE: usize = 8;

/// Most relay records kept ([`Hub::relay_log`]); older ones are dropped.
/// The two readers want the recent tail (a move report) and the last one
/// (an eddy-probe error), never the whole session.
pub const MAX_LOG: usize = 1024;

/// Most datagrams a reader keeps for its client before dropping the oldest
/// (counted in [`HubLink::dropped`]), like the client's own event queue.
pub const INBOX: usize = crate::MAX_EVENTS;

/// A prebuilt message waiting for a link's priority writer.
struct Prio {
    msg: Arc<[u8]>,
    stop: bool,
    posted: Instant,
    /// When the reader read what caused it (an alive's `trigger/alive`).
    received: Instant,
    /// An alive: its route and this link's position in its targets.
    alive_of: Option<(Arc<Route>, usize)>,
    /// (relay record id, target position) to stamp when written; the id is
    /// the record's index in the relay log (absolute, still valid when
    /// older records are dropped).
    record: Option<(usize, usize)>,
}

/// Write-side counters of one hub link, from [`Hub::link_stats`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkWriteStats {
    /// Priority (stop/alive) messages written.
    pub prio_written: u64,
    /// Priority messages whose write failed.
    pub prio_failed: u64,
    /// Alives dropped (queue full) or evicted by a stop.
    pub alive_dropped: u64,
    /// Stops dropped because the queue held only stops.
    pub stop_dropped: u64,
    /// Longest time a priority message waited between queueing and the
    /// end of its write.
    pub prio_max_wait: Duration,
    /// Client (normal) messages written.
    pub normal_written: u64,
    /// Bytes of the client messages written (datagram bytes, before link
    /// framing).
    pub normal_bytes: u64,
    /// Datagrams received from the device (every one, relayed or not).
    pub rx_messages: u64,
    /// Bytes of those datagrams.
    pub rx_bytes: u64,
}

/// Lock, recovering the data of a poisoned lock (the guarded state of
/// queues and counters stays usable when a holder panicked).
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Datagrams from a reader to its client: bounded, oldest dropped.
struct Inbox {
    q: Monitor<InboxState>,
}

#[derive(Default)]
struct InboxState {
    items: VecDeque<(Vec<u8>, Instant)>,
    /// Set when the link failed; reported after the queued items.
    err: Option<String>,
    dropped: u64,
}

impl Inbox {
    fn push(&self, m: Vec<u8>, at: Instant) {
        {
            let mut q = self.q.lock();
            if q.items.len() >= INBOX {
                q.items.pop_front();
                q.dropped += 1;
            }
            q.items.push_back((m, at));
        }
        self.q.notify_all();
    }

    fn fail(&self, e: String) {
        self.q.lock().err.get_or_insert(e);
        self.q.notify_all();
    }

    fn pop(&self, timeout: Duration) -> Result<Option<(Vec<u8>, Instant)>, String> {
        let r = self.q.wait_timeout(timeout, |q| {
            if let Some(m) = q.items.pop_front() {
                return Some(Ok(m));
            }
            q.err.as_ref().map(|e| Err(e.clone()))
        });
        r.transpose()
    }
}

/// One device link's write side.
/// Time spent inside the link's `send` (every write, priority ones too),
/// kept per interval, and the link's write-timeout count.
struct SendTiming {
    /// (total, longest single) since the last [`Hub::take_send_interval`].
    interval: Mutex<(Duration, Duration)>,
    /// The link's `tx_timeouts`; [`u64::MAX`]: the link does not count.
    timeouts: AtomicU64,
}

impl Default for SendTiming {
    fn default() -> Self {
        Self {
            interval: Mutex::default(),
            timeouts: AtomicU64::new(u64::MAX),
        }
    }
}

/// Time inside link sends since the previous take
/// ([`Hub::take_send_interval`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SendInterval {
    /// Total time inside `send` calls.
    pub total: Duration,
    /// Longest single `send`.
    pub max: Duration,
}

struct Port {
    timing: Arc<SendTiming>,
    tx: Mutex<TxFn>,
    prio: Monitor<VecDeque<Prio>>,
    stats: Mutex<LinkWriteStats>,
    /// Receive counters: atomics, so the reader thread never takes a lock
    /// before the stop relay sees a datagram.
    rx_messages: AtomicU64,
    rx_bytes: AtomicU64,
    /// Relay timing maxima (atomics, as the receive counters).
    relay: LinkTiming,
    inbox: Arc<Inbox>,
    /// Why the link is unusable (link error, or a link thread died).
    failed: Mutex<Option<String>>,
}

impl Port {
    /// Mark the link failed: sends error, the client sees the error after
    /// the datagrams already received.
    fn fail(&self, why: String) {
        lock(&self.failed).get_or_insert_with(|| why.clone());
        self.inbox.fail(why);
    }

    fn failed(&self) -> Option<String> {
        lock(&self.failed).clone()
    }

    /// Queue a stop for this link; never blocks on I/O. `alive`: the
    /// route's alive, purged from the queue (it is never sent after the
    /// stop).
    fn post_stop(
        &self,
        msg: &Arc<[u8]>,
        alive: Option<&Arc<[u8]>>,
        record: Option<(usize, usize)>,
    ) {
        let now = self.prio.clock().now();
        let mut q = self.prio.lock();
        if let Some(a) = alive {
            q.retain(|p| !Arc::ptr_eq(&p.msg, a));
        }
        if let Some(p) = q.iter_mut().find(|p| Arc::ptr_eq(&p.msg, msg)) {
            // Already waiting: one write serves both.
            if p.record.is_none() {
                p.record = record;
            }
            return;
        }
        let mut evicted = false;
        if q.len() >= PRIO_QUEUE {
            match q.iter().position(|p| !p.stop) {
                Some(i) => {
                    q.remove(i);
                    evicted = true;
                }
                None => {
                    drop(q);
                    lock(&self.stats).stop_dropped += 1;
                    return;
                }
            }
        }
        // Behind the stops already queued (FIFO among stops), ahead of
        // every alive.
        let at = q.iter().position(|p| !p.stop).unwrap_or(q.len());
        q.insert(
            at,
            Prio {
                msg: msg.clone(),
                stop: true,
                posted: now,
                received: now,
                alive_of: None,
                record,
            },
        );
        drop(q);
        if evicted {
            lock(&self.stats).alive_dropped += 1;
        }
        self.prio.notify_all();
    }

    /// Queue an alive (at most one copy per message, i.e. per route), read
    /// by the source's reader at `received`; `route` and this link's
    /// position in its targets, for its write timing.
    fn post_alive(&self, msg: &Arc<[u8]>, received: Instant, route: (Arc<Route>, usize)) {
        let now = self.prio.clock().now();
        let mut q = self.prio.lock();
        if q.iter().any(|p| Arc::ptr_eq(&p.msg, msg)) {
            return;
        }
        if q.len() >= PRIO_QUEUE {
            drop(q);
            lock(&self.stats).alive_dropped += 1;
            return;
        }
        q.push_back(Prio {
            msg: msg.clone(),
            stop: false,
            posted: now,
            received,
            alive_of: Some(route),
            record: None,
        });
        drop(q);
        self.prio.notify_all();
    }

    /// Write everything queued, with the send lock (`f`) held.
    fn drain(&self, f: &mut TxFn, log: &Mutex<RelayLog>) {
        loop {
            let Some(p) = self.prio.lock().pop_front() else {
                return;
            };
            // A lost or failed write is covered by the resend until the
            // target confirms, and by the device keepalive.
            let t0 = self.prio.clock().now();
            let ok = f(&p.msg).is_ok();
            let done = self.prio.clock().now();
            let took = done.saturating_duration_since(t0);
            raise(&self.relay.arm_prio_write, took);
            raise(&self.relay.iv_prio_write, took);
            if ok && let Some((route, pos)) = &p.alive_of {
                let latency = done.saturating_duration_since(p.received);
                let mut gap = None;
                if let Ok(mut st) = route.state.lock()
                    && let Some(w) = st.writes.get_mut(*pos)
                {
                    w.count = w.count.saturating_add(1);
                    if let Some(last) = w.last {
                        let g = done.saturating_duration_since(last);
                        w.gap_max = w.gap_max.max(g);
                        gap = Some(g);
                    }
                    w.last = Some(done);
                    w.latency_max = w.latency_max.max(latency);
                }
                raise(&self.relay.iv_alive_latency, latency);
                if let Some(g) = gap {
                    raise(&self.relay.iv_alive_write_gap, g);
                }
            }
            {
                let mut s = lock(&self.stats);
                if ok {
                    s.prio_written += 1;
                } else {
                    s.prio_failed += 1;
                }
                s.prio_max_wait = s.prio_max_wait.max(done.duration_since(p.posted));
            }
            if ok
                && let Some((i, t)) = p.record
                && let Some(w) = lock(log).get_mut(i).and_then(|r| r.written.get_mut(t))
            {
                *w = Some(done);
            }
            if !ok {
                // The link took nothing within its write timeout: do not
                // spend another timeout per queued message. Stops come back
                // with the 5 ms resend; alives with the next interval.
                let n = {
                    let mut q = self.prio.lock();
                    let n = q.len();
                    q.clear();
                    n
                };
                lock(&self.stats).prio_failed += n as u64;
                return;
            }
        }
    }

    fn has_prio(&self) -> bool {
        !self.prio.lock().is_empty()
    }
}

/// Marks its link failed when a link thread ends other than by hub
/// shutdown (error return, poisoned lock, panic).
struct ThreadWatch {
    port: Arc<Port>,
    shared: Arc<Shared>,
    what: &'static str,
}

impl Drop for ThreadWatch {
    fn drop(&mut self) {
        if !self.shared.stop.load(Ordering::Relaxed) {
            let why = if std::thread::panicking() {
                format!("{} thread panicked", self.what)
            } else {
                format!("{} thread ended", self.what)
            };
            self.port.fail(why);
        }
    }
}

/// The relay log: the most recent [`MAX_LOG`] [`RelayRecord`]s, addressed
/// by an absolute id so a queued stop can still stamp its record after
/// older records were dropped. `len` counts every record pushed (the
/// cumulative total), not only the retained ones.
struct RelayLog {
    records: VecDeque<RelayRecord>,
    /// Absolute id of `records[0]`.
    first: usize,
}

impl RelayLog {
    fn new() -> Self {
        Self {
            records: VecDeque::new(),
            first: 0,
        }
    }

    /// Push a record; returns its absolute id.
    fn push(&mut self, r: RelayRecord) -> usize {
        let id = self.first + self.records.len();
        self.records.push_back(r);
        if self.records.len() > MAX_LOG {
            self.records.pop_front();
            self.first += 1;
        }
        id
    }

    fn get_mut(&mut self, id: usize) -> Option<&mut RelayRecord> {
        self.records.get_mut(id.checked_sub(self.first)?)
    }

    /// Cumulative number of records pushed.
    fn len(&self) -> usize {
        self.first + self.records.len()
    }

    fn last(&self) -> Option<RelayRecord> {
        self.records.back().cloned()
    }

    fn to_vec(&self) -> Vec<RelayRecord> {
        self.records.iter().cloned().collect()
    }
}

struct Shared {
    ports: Mutex<Vec<Arc<Port>>>,
    routes: Mutex<Vec<Arc<Route>>>,
    enabled: AtomicBool,
    stop: AtomicBool,
    log: Mutex<RelayLog>,
    alive_forwarded: AtomicU64,
    /// Route timing captured when a target reported `KeepaliveLost`, with
    /// that target's link index ([`Hub::take_keepalive_lost`]).
    lost: Mutex<VecDeque<(usize, RouteTiming)>>,
    /// Time source, from the first attached link.
    clock: OnceLock<Clock>,
}

impl Shared {
    /// `route`'s timing now.
    fn timing(&self, route: &Route) -> RouteTiming {
        let st = lock(&route.state);
        let link = |i: usize| self.port(i);
        RouteTiming {
            group: route.group,
            source: route.source,
            at: self.clock().now(),
            alives_in: st.alives_in,
            alive_in_gap_max: st.alive_in_gap_max,
            last_alive_in: st.last_alive_in,
            source_rx_gap_max: link(route.source)
                .map(|p| read_max(&p.relay.arm_rx_gap, false))
                .unwrap_or_default(),
            targets: route
                .targets
                .iter()
                .zip(&st.writes)
                .map(|(&t, w)| {
                    let p = link(t);
                    TargetTiming {
                        link: t,
                        alives_written: w.count,
                        write_gap_max: w.gap_max,
                        last_write: w.last,
                        latency_max: w.latency_max,
                        prio_write_max: p
                            .as_ref()
                            .map(|p| read_max(&p.relay.arm_prio_write, false))
                            .unwrap_or_default(),
                        rx_gap_max: p
                            .as_ref()
                            .map(|p| read_max(&p.relay.arm_rx_gap, false))
                            .unwrap_or_default(),
                    }
                })
                .collect(),
        }
    }

    fn clock(&self) -> Clock {
        self.clock.get().cloned().unwrap_or_default()
    }

    fn port(&self, i: usize) -> Option<Arc<Port>> {
        self.ports.lock().ok().and_then(|t| t.get(i).cloned())
    }

    /// Queue `route`'s stop for link `i` (its priority writer sends it).
    fn post_stop(&self, i: usize, route: &Route, record: Option<(usize, usize)>) {
        if let Some(p) = self.port(i) {
            p.post_stop(&route.stop_msg, Some(&route.alive_msg), record);
        }
    }

    fn find(&self, pred: impl Fn(&Route) -> bool) -> Vec<Arc<Route>> {
        self.routes
            .lock()
            .map(|r| r.iter().filter(|x| pred(x)).cloned().collect())
            .unwrap_or_default()
    }

    /// The first matching route (one `Arc` clone, no allocation).
    fn find_one(&self, pred: impl Fn(&Route) -> bool) -> Option<Arc<Route>> {
        self.routes
            .lock()
            .ok()
            .and_then(|r| r.iter().find(|x| pred(x)).cloned())
    }

    /// Queue the stop for every unconfirmed target of `route` if the last
    /// send is older than [`STOP_RESEND`] (or `force`). `record`: relay log
    /// index whose per-target write times to fill in.
    fn send_stop(&self, route: &Route, force: bool, record: Option<usize>) {
        let targets: Vec<usize> = {
            let Ok(mut st) = route.state.lock() else {
                return;
            };
            let now = self.clock().now();
            if !force
                && st
                    .last_stop
                    .is_some_and(|t| now.duration_since(t) < STOP_RESEND)
            {
                return;
            }
            let t: Vec<usize> = route
                .targets
                .iter()
                .zip(&st.confirmed)
                .filter(|(_, c)| !**c)
                .map(|(t, _)| *t)
                .collect();
            if t.is_empty() {
                return;
            }
            st.last_stop = Some(now);
            st.stops_sent = st.stops_sent.saturating_add(t.len() as u32);
            t
        };
        for t in targets {
            let pos = route.targets.iter().position(|x| *x == t);
            self.post_stop(t, route, record.zip(pos));
        }
    }

    /// Periodic work of every reader: repeat unconfirmed stops.
    fn resend_due(&self) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        for r in self.find(|r| r.state.lock().is_ok_and(|s| s.fired.is_some())) {
            self.send_stop(&r, false, None);
        }
    }

    /// Relay step. Returns whether the datagram is passed on to the client.
    fn inspect(&self, source: usize, msg: &[u8], received: Instant) -> bool {
        let Ok((hdr, body)) = split(msg) else {
            return true;
        };
        if hdr.key == GroupStoppedTopic::TOPIC_ID {
            if let Ok(s) = decode::<GroupStopped>(body)
                && let Some(r) = self.find_one(|r| r.group == s.group)
            {
                {
                    if let Ok(mut st) = r.state.lock()
                        && let Some(i) = r.targets.iter().position(|t| *t == source)
                        && let Some(c) = st.confirmed.get_mut(i)
                    {
                        *c = true;
                    }
                }
                // What the relay did for this arming, as of the moment the
                // target said its keepalive ran out (K-1193).
                if s.cause == StopCause::KeepaliveLost && r.targets.contains(&source) {
                    let t = self.timing(&r);
                    let mut l = lock(&self.lost);
                    if l.len() >= LOST_KEPT {
                        l.pop_front();
                    }
                    l.push_back((source, t));
                }
            }
            return true;
        }
        let is_trig = hdr.key == TriggeredTopic::TOPIC_ID;
        let is_alive = hdr.key == TriggerAliveTopic::TOPIC_ID;
        if !is_trig && !is_alive {
            return true;
        }
        let (group, tick) = if is_trig {
            match decode::<Triggered>(body) {
                Ok(t) => (t.group, Some(t.tick)),
                Err(_) => return true,
            }
        } else {
            match decode::<GroupRef>(body) {
                Ok(g) => (g, None),
                Err(_) => return true,
            }
        };
        if !self.enabled.load(Ordering::Relaxed) {
            return is_trig;
        }
        let Some(route) = self.find_one(|r| r.source == source && r.group == group) else {
            return is_trig;
        };
        match tick {
            Some(trigger_tick) => {
                let first = route
                    .state
                    .lock()
                    .map(|mut s| s.fired.replace(trigger_tick).is_none())
                    .unwrap_or(false);
                // The first Triggered goes out at once; repeats (the device
                // repeats it until disarm) are rate-limited.
                let record = if first {
                    self.log.lock().ok().map(|mut l| {
                        l.push(RelayRecord {
                            group,
                            trigger_tick,
                            received,
                            queued: received,
                            written: vec![None; route.targets.len()],
                        })
                    })
                } else {
                    None
                };
                self.send_stop(&route, first, record);
                if let Some(i) = record
                    && let Ok(mut l) = self.log.lock()
                    && let Some(r) = l.get_mut(i)
                {
                    r.queued = self.clock().now();
                }
                first
            }
            None => {
                // Never keep a fired group alive: once the trigger was seen
                // the motor devices only hear stops, and their keepalive
                // timeout is the backstop if every stop is lost.
                let (fired, gap) = route.state.lock().map_or((true, None), |mut s| {
                    s.alives_in = s.alives_in.saturating_add(1);
                    let gap = s
                        .last_alive_in
                        .map(|l| received.saturating_duration_since(l));
                    if let Some(g) = gap {
                        s.alive_in_gap_max = s.alive_in_gap_max.max(g);
                    }
                    s.last_alive_in = Some(received);
                    (s.fired.is_some(), gap)
                });
                if let (Some(g), Some(p)) = (gap, self.port(source)) {
                    raise(&p.relay.iv_alive_in_gap, g);
                }
                if !fired {
                    for (pos, &t) in route.targets.iter().enumerate() {
                        if let Some(p) = self.port(t) {
                            p.post_alive(&route.alive_msg, received, (route.clone(), pos));
                        }
                    }
                    if let Ok(mut s) = route.state.lock() {
                        s.alive_forwarded = s.alive_forwarded.saturating_add(1);
                    }
                    self.alive_forwarded.fetch_add(1, Ordering::Relaxed);
                }
                false
            }
        }
    }
}

/// Per thread name: whether its real-time request succeeded.
pub type RtStatus = Vec<(String, Result<(), String>)>;

/// `SCHED_FIFO` priority a real machine's relay threads ask for by default
/// (user decision 2026-11-26, bean ksk-56x5). Low on purpose: above every
/// normal process, below the kernel's own real-time threads.
pub const DEFAULT_RT_PRIORITY: u8 = 10;

/// Hub options. `Default` is normal scheduling (tests, simulators, tools);
/// a real machine uses [`HubConfig::realtime`] unless turned off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HubConfig {
    /// Ask for `SCHED_FIFO` at this priority (1..=99) for every reader and
    /// priority writer thread. Best effort: without the privilege
    /// (`CAP_SYS_NICE` or an `rtprio` limit) the threads run normally and
    /// [`Hub::rt_status`] says why. `None` (default): normal scheduling.
    pub rt_priority: Option<u8>,
}

impl HubConfig {
    /// Ask for `SCHED_FIFO` at [`DEFAULT_RT_PRIORITY`] (falls back
    /// silently without the privilege; see [`Hub::rt_status`]).
    pub fn realtime() -> Self {
        Self {
            rt_priority: Some(DEFAULT_RT_PRIORITY),
        }
    }
}

/// Reader threads, per-link priority writers and relay table for a set of
/// device links. The index a link gets from [`Hub::attach`] is the device
/// index used in [`Route`]s (and by [`crate::trigger`]).
pub struct Hub {
    shared: Arc<Shared>,
    cfg: HubConfig,
    threads: Vec<Joiner<()>>,
    rt: Arc<Mutex<RtStatus>>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub")
            .field("threads", &self.threads.len())
            .finish()
    }
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

/// How long a reader blocks on its link before checking for shutdown and
/// due stop resends.
const READER_WAIT: Duration = Duration::from_millis(2);
/// How long an idle priority writer sleeps before checking for shutdown.
const WRITER_WAIT: Duration = Duration::from_millis(50);

/// Ask for `SCHED_FIFO` at `prio` for the calling thread (the relay
/// threads; the machine's motion thread uses it too).
pub fn request_realtime(prio: u8) -> Result<(), String> {
    use thread_priority::*;
    let p = ThreadPriorityValue::try_from(prio).map_err(|e| format!("priority {prio}: {e}"))?;
    set_thread_priority_and_policy(
        thread_native_id(),
        ThreadPriority::Crossplatform(p),
        ThreadSchedulePolicy::Realtime(RealtimeThreadSchedulePolicy::Fifo),
    )
    .map_err(|e| format!("{e:?}"))
}

/// How much [`request_background`] adds to a thread's nice value.
pub const BACKGROUND_NICE_STEP: u32 = 9;

/// Put the calling thread behind the process's other normal threads, for
/// bulk work nothing waits for: [`BACKGROUND_NICE_STEP`] above its own
/// nice value (19 at most), so never a raise, whatever the process runs
/// at. It stays there: without the privilege a thread cannot raise itself
/// again, so call it only on a thread that ends with that work. Lowering
/// needs no privilege. Linux only; an error elsewhere.
pub fn request_background() -> Result<(), String> {
    use thread_priority::*;
    let nice = thread_nice().ok_or("the thread's nice value is unknown")?;
    // A process above normal (a negative value) starts from 0.
    let nice = (nice.max(0).unsigned_abs() + BACKGROUND_NICE_STEP).min(19);
    // The crate maps 0..=99 onto nice 19..=-20; exact for 9..=19.
    let p =
        ThreadPriorityValue::try_from(((19 - nice) * 99 / 39) as u8).map_err(|e| e.to_string())?;
    // `SCHED_IDLE` and `SCHED_BATCH` stay what they are.
    let policy = match thread_schedule_policy() {
        Ok(p @ ThreadSchedulePolicy::Normal(_)) => p,
        _ => ThreadSchedulePolicy::Normal(NormalThreadSchedulePolicy::Other),
    };
    set_thread_priority_and_policy(thread_native_id(), ThreadPriority::Crossplatform(p), policy)
        .map_err(|e| format!("{e:?}"))
}

/// The calling thread's nice value (`None`: no `/proc`, so not Linux).
pub fn thread_nice() -> Option<i32> {
    let s = std::fs::read_to_string("/proc/thread-self/stat").ok()?;
    // `proc_pid_stat(5)`: the fields after the name's closing parenthesis
    // start at 3, nice is 19.
    s.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(16)?
        .parse()
        .ok()
}

impl Hub {
    /// Empty hub, normal scheduling.
    pub fn new() -> Self {
        Self::with_config(HubConfig::default())
    }

    /// Empty hub with options.
    pub fn with_config(cfg: HubConfig) -> Self {
        Self {
            shared: Arc::new(Shared {
                ports: Mutex::new(Vec::new()),
                routes: Mutex::new(Vec::new()),
                enabled: AtomicBool::new(true),
                stop: AtomicBool::new(false),
                log: Mutex::new(RelayLog::new()),
                alive_forwarded: AtomicU64::new(0),
                lost: Mutex::default(),
                clock: OnceLock::new(),
            }),
            cfg,
            threads: Vec::new(),
            rt: Arc::default(),
        }
    }

    /// Per thread: whether the real-time request succeeded (empty when
    /// [`HubConfig::rt_priority`] is `None`).
    pub fn rt_status(&self) -> RtStatus {
        self.rt.lock().map(|r| r.clone()).unwrap_or_default()
    }

    /// The hub's time source (that of its links; real time before the
    /// first [`Hub::attach`]).
    pub fn clock(&self) -> Clock {
        self.shared.clock()
    }

    /// Start a relay thread: a daemon participant (periodic polling, not
    /// progress of its own; see `kiseki_time::Clock::spawn_daemon`).
    fn spawn(&mut self, name: String, body: impl FnOnce() + Send + 'static) {
        let clock = self.shared.clock();
        // Real-time scheduling means nothing in a virtual world.
        let rt = self.cfg.rt_priority.filter(|_| !clock.is_virtual());
        let status = self.rt.clone();
        let n2 = name.clone();
        let h = clock.spawn_daemon(name, move || {
            if let Some(p) = rt {
                let r = request_realtime(p);
                if let Ok(mut s) = status.lock() {
                    s.push((n2, r));
                }
            }
            body();
        });
        // Spawning only fails when the system is out of threads; the link
        // then simply has no reader/writer, which its client sees as
        // silence (timeouts).
        if let Ok(h) = h {
            self.threads.push(h);
        }
    }

    /// Take over a device link: start its reader thread and its priority
    /// writer thread and return the link a [`crate::Client`] for that device
    /// uses. Its index is the number of links attached before it.
    /// Fails with [`HostError::ClockMismatch`] when the link's clock is not
    /// the hub's (that of its first link).
    pub fn attach<L: SplitLink>(&mut self, link: L) -> Result<HubLink, HostError>
    where
        L::Error: std::fmt::Debug,
    {
        let mtu = link.mtu();
        let clock = self.shared.clock.get_or_init(|| link.clock()).clone();
        if !clock.same(&link.clock()) {
            return Err(HostError::ClockMismatch);
        }
        let (mut tx, mut rx) = link.split();
        let timing = Arc::new(SendTiming::default());
        let t = timing.clone();
        let tclock = clock.clone();
        let txf: TxFn = Box::new(move |m: &[u8]| {
            let t0 = tclock.now();
            let r = tx.send(m).map_err(|e| format!("{e:?}"));
            let d = tclock.now().saturating_duration_since(t0);
            {
                let mut i = lock(&t.interval);
                i.0 += d;
                i.1 = i.1.max(d);
            }
            t.timeouts
                .store(tx.tx_timeouts().unwrap_or(u64::MAX), Ordering::Relaxed);
            r
        });
        let inbox = Arc::new(Inbox {
            q: Monitor::new(&clock, InboxState::default()),
        });
        let port = Arc::new(Port {
            timing,
            tx: Mutex::new(txf),
            prio: Monitor::new(&clock, VecDeque::new()),
            stats: Mutex::default(),
            rx_messages: AtomicU64::new(0),
            rx_bytes: AtomicU64::new(0),
            relay: LinkTiming::default(),
            inbox: inbox.clone(),
            failed: Mutex::new(None),
        });
        let idx = match self.shared.ports.lock() {
            Ok(mut t) => {
                t.push(port.clone());
                t.len() - 1
            }
            Err(_) => 0,
        };
        let shared = self.shared.clone();
        let watch = ThreadWatch {
            port: port.clone(),
            shared: shared.clone(),
            what: "reader",
        };
        let watch_port = port.clone();
        self.spawn(format!("kiseki-rx{idx}"), move || {
            let _watch = watch;
            let mut buf = vec![0u8; mtu];
            // The previous read that returned data (the reader's gap).
            let mut last_data: Option<Instant> = None;
            while !shared.stop.load(Ordering::Relaxed) {
                shared.resend_due();
                match rx.recv_timeout(&mut buf, READER_WAIT) {
                    Ok(Some(n)) => {
                        // As close to the read as this layer gets: clock
                        // samples use this instant, not the client's.
                        let at = clock.now();
                        let m = buf.get(..n).unwrap_or_default();
                        let relayed = shared.inspect(idx, m, at);
                        if let Some(l) = last_data.replace(at) {
                            let gap = at.saturating_duration_since(l);
                            raise(&watch_port.relay.arm_rx_gap, gap);
                            raise(&watch_port.relay.iv_rx_gap, gap);
                        }
                        // Counted after the stop relay has seen it (atomics:
                        // nothing in front of the relay).
                        watch_port.rx_messages.fetch_add(1, Ordering::Relaxed);
                        watch_port
                            .rx_bytes
                            .fetch_add(m.len() as u64, Ordering::Relaxed);
                        if relayed {
                            // The client may be gone; the relay keeps going.
                            inbox.push(m.to_vec(), at);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        _watch.port.fail(format!("{e:?}"));
                        return;
                    }
                }
            }
        });
        let shared = self.shared.clone();
        let p = port.clone();
        let watch = ThreadWatch {
            port: port.clone(),
            shared: shared.clone(),
            what: "priority writer",
        };
        self.spawn(format!("kiseki-tx{idx}"), move || {
            let _watch = watch;
            while !shared.stop.load(Ordering::Relaxed) {
                let ready = p.prio.wait_timeout(WRITER_WAIT, |q| {
                    (!q.is_empty() || shared.stop.load(Ordering::Relaxed)).then_some(!q.is_empty())
                });
                if ready != Some(true) {
                    continue;
                }
                // A poisoned send lock means a send panicked mid-write: the
                // link's state is unknown; end (the watch fails the link).
                let Ok(mut f) = p.tx.lock() else { return };
                p.drain(&mut f, &shared.log);
            }
        });
        Ok(HubLink {
            idx,
            mtu,
            port,
            shared: self.shared.clone(),
            last_at: None,
        })
    }

    /// Queue a stop of `group` for each link in `targets` on its priority
    /// path (no waiting on any link). Used on error paths to stop members
    /// before any blocking request. Uses the installed route's prebuilt
    /// stop (purging its alive) if there is one.
    pub fn post_stop(&self, group: GroupRef, targets: &[usize]) -> Result<(), HostError> {
        let route = self.shared.find_one(|r| r.group == group);
        let (stop, alive) = match &route {
            Some(r) => (r.stop_msg.clone(), Some(r.alive_msg.clone())),
            None => {
                let mut buf = [0u8; MIN_LINK_MESSAGE];
                let n = encode(&mut buf, GroupStopTopic::TOPIC_ID, 0, &group)
                    .map_err(HostError::Encode)?;
                (Arc::from(&buf[..n]), None)
            }
        };
        for &t in targets {
            if let Some(p) = self.shared.port(t) {
                p.post_stop(&stop, alive.as_ref(), None);
            }
        }
        Ok(())
    }

    /// Why link `idx` failed, if it did (link error or a link thread died).
    pub fn link_failed(&self, idx: usize) -> Option<String> {
        self.shared.port(idx).and_then(|p| p.failed())
    }

    /// Write-side counters of link `idx`.
    pub fn link_stats(&self, idx: usize) -> Option<LinkWriteStats> {
        self.shared.port(idx).map(|p| {
            let mut s = *lock(&p.stats);
            s.rx_messages = p.rx_messages.load(Ordering::Relaxed);
            s.rx_bytes = p.rx_bytes.load(Ordering::Relaxed);
            s
        })
    }

    /// Time spent inside link `idx`'s sends since the previous call
    /// (reset here).
    pub fn take_send_interval(&self, idx: usize) -> Option<SendInterval> {
        self.shared.port(idx).map(|p| {
            let mut i = lock(&p.timing.interval);
            let (total, max) = std::mem::take(&mut *i);
            SendInterval { total, max }
        })
    }

    /// Writes of link `idx` that timed out (`None`: the link does not
    /// count them, or nothing was sent yet).
    pub fn link_tx_timeouts(&self, idx: usize) -> Option<u64> {
        let n = self
            .shared
            .port(idx)?
            .timing
            .timeouts
            .load(Ordering::Relaxed);
        (n != u64::MAX).then_some(n)
    }

    /// Install a route (replacing one for the same source and group id).
    /// The arming maxima of the route's links ([`RouteTiming`]) restart.
    pub fn install(&self, route: Route) {
        for &i in route.targets.iter().chain([&route.source]) {
            if let Some(p) = self.shared.port(i) {
                p.relay.arm_rx_gap.store(0, Ordering::Relaxed);
                p.relay.arm_prio_write.store(0, Ordering::Relaxed);
            }
        }
        if let Ok(mut r) = self.shared.routes.lock() {
            r.retain(|x| !(x.source == route.source && x.group.group == route.group.group));
            r.push(Arc::new(route));
        }
    }

    /// Relay state of the route for `group`, if installed.
    pub fn route_status(&self, group: GroupRef) -> Option<RouteStatus> {
        let r = self.shared.find(|r| r.group == group).into_iter().next()?;
        let s = r.state.lock().ok()?;
        Some(RouteStatus {
            fired: s.fired,
            confirmed: r
                .targets
                .iter()
                .zip(&s.confirmed)
                .filter(|(_, c)| **c)
                .map(|(t, _)| *t)
                .collect(),
            stops_sent: s.stops_sent,
            alive_forwarded: s.alive_forwarded,
        })
    }

    /// Relay timing of the route for `group` now, if installed.
    pub fn route_timing(&self, group: GroupRef) -> Option<RouteTiming> {
        let r = self.shared.find_one(|r| r.group == group)?;
        Some(self.shared.timing(&r))
    }

    /// The route timing captured when target link `target` reported
    /// `KeepaliveLost` for `group` (taken: removed).
    pub fn take_keepalive_lost(&self, target: usize, group: GroupRef) -> Option<RouteTiming> {
        let mut l = lock(&self.shared.lost);
        let i = l
            .iter()
            .rposition(|(t, r)| *t == target && r.group == group)?;
        l.remove(i).map(|(_, r)| r)
    }

    /// Link `idx`'s relay timing maxima since the previous call (reset
    /// here).
    pub fn take_relay_interval(&self, idx: usize) -> Option<RelayInterval> {
        self.shared.port(idx).map(|p| {
            let t = &p.relay;
            RelayInterval {
                rx_gap_max: read_max(&t.iv_rx_gap, true),
                prio_write_max: read_max(&t.iv_prio_write, true),
                alive_in_gap_max: read_max(&t.iv_alive_in_gap, true),
                alive_write_gap_max: read_max(&t.iv_alive_write_gap, true),
                alive_latency_max: read_max(&t.iv_alive_latency, true),
            }
        })
    }

    /// Routes installed now (tests check that a triggered move left none).
    pub fn route_count(&self) -> usize {
        self.shared.routes.lock().map(|r| r.len()).unwrap_or(0)
    }

    /// Remove the route for `group` (any source).
    pub fn remove(&self, group: GroupRef) {
        if let Ok(mut r) = self.shared.routes.lock() {
            r.retain(|x| x.group != group);
        }
    }

    /// The most recent [`MAX_LOG`] stops forwarded.
    pub fn relay_log(&self) -> Vec<RelayRecord> {
        self.shared
            .log
            .lock()
            .map(|l| l.to_vec())
            .unwrap_or_default()
    }

    /// Stops forwarded so far (cumulative, not only the retained
    /// [`MAX_LOG`]).
    pub fn relay_count(&self) -> usize {
        self.shared.log.lock().map(|l| l.len()).unwrap_or(0)
    }

    /// The last stop forwarded, if any.
    pub fn last_relay(&self) -> Option<RelayRecord> {
        self.shared.log.lock().ok().and_then(|l| l.last())
    }

    /// Keepalives forwarded so far.
    pub fn alive_forwarded(&self) -> u64 {
        self.shared.alive_forwarded.load(Ordering::Relaxed)
    }

    /// Test hook: `false` stops all relaying (as if the host's print-time
    /// side died) while the links stay up.
    pub fn set_relay_enabled(&self, on: bool) {
        self.shared.enabled.store(on, Ordering::Relaxed);
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Ok(ports) = self.shared.ports.lock() {
            for p in ports.iter() {
                // Taking the queue lock orders this after a writer's check.
                drop(p.prio.lock());
                p.prio.notify_all();
            }
        }
        // Each thread ends within its wait, or its link's write timeout.
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// A device's link as seen through a [`Hub`].
pub struct HubLink {
    idx: usize,
    mtu: usize,
    port: Arc<Port>,
    shared: Arc<Shared>,
    last_at: Option<Instant>,
}

impl std::fmt::Debug for HubLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HubLink").field("idx", &self.idx).finish()
    }
}

impl HubLink {
    /// Device index of this link in its hub.
    pub fn index(&self) -> usize {
        self.idx
    }

    /// Datagrams dropped (oldest first) because the client did not read
    /// [`INBOX`] of them.
    pub fn dropped(&self) -> u64 {
        self.port.inbox.q.lock().dropped
    }

    /// Take the send lock, write queued priority messages, then `msg`;
    /// returns the instant right before `msg`'s own write.
    fn send_inner(&mut self, msg: &[u8]) -> Result<Instant, String> {
        if let Some(e) = self.port.failed() {
            return Err(format!("link failed: {e}"));
        }
        let mut f = self.port.tx.lock().map_err(|_| {
            self.port.fail("send panicked".into());
            "link failed: send panicked".to_string()
        })?;
        // Queued stops/alives go first.
        if self.port.has_prio() {
            self.port.drain(&mut f, &self.shared.log);
        }
        let at = self.shared.clock().now();
        f(msg)?;
        {
            let mut s = lock(&self.port.stats);
            s.normal_written += 1;
            s.normal_bytes += msg.len() as u64;
        }
        Ok(at)
    }

    fn pop(&mut self, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>, String> {
        let Some((m, at)) = self.port.inbox.pop(timeout)? else {
            return Ok(None);
        };
        self.last_at = Some(at);
        copy_out(buf, &m)
    }
}

impl Link for HubLink {
    type Error = String;
    fn mtu(&self) -> usize {
        self.mtu
    }
    fn send(&mut self, msg: &[u8]) -> Result<(), String> {
        self.send_inner(msg).map(|_| ())
    }
    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, String> {
        self.pop(buf, Duration::ZERO)
    }
}

impl BlockingLink for HubLink {
    fn clock(&self) -> Clock {
        self.shared.clock()
    }

    fn recv_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>, String> {
        self.pop(buf, timeout)
    }

    fn recv_timeout_at(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<(usize, Instant)>, String> {
        Ok(self.pop(buf, timeout)?.zip(self.last_at))
    }

    /// The instant is taken with the send lock held, after any queued
    /// priority messages were written, right before this message's write.
    fn send_at(&mut self, msg: &[u8]) -> Result<Instant, String> {
        self.send_inner(msg)
    }
}

fn copy_out(buf: &mut [u8], m: &[u8]) -> Result<Option<usize>, String> {
    let dst = buf
        .get_mut(..m.len())
        .ok_or_else(|| format!("buffer too small for {} bytes", m.len()))?;
    dst.copy_from_slice(m);
    Ok(Some(m.len()))
}

#[cfg(test)]
// Unit tests of the real-time relay paths (slow and gated real writers).
#[allow(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use kiseki_link::mem::{MemError, MemLink, MemRx, link_pair};
    use kiseki_link::vlink::{VirtualLink, VirtualRx, VirtualTx};

    /// Holds the writes of a [`Slow`] link while `closed`.
    #[derive(Default)]
    struct Gate {
        closed: AtomicBool,
        /// A write is being held: it has begun, nothing can go ahead of it.
        holding: AtomicBool,
    }
    impl Gate {
        fn close(&self) {
            self.closed.store(true, Ordering::Relaxed);
        }
        fn open(&self) {
            self.closed.store(false, Ordering::Relaxed);
        }
        fn wait_holding(&self) {
            until("write held at the gate", || {
                self.holding.load(Ordering::Relaxed)
            });
        }
    }

    /// Wait for a step of the threads under test. The bound is only for a
    /// failing test: how long a step takes is up to the machine's load.
    fn until(what: &str, done: impl Fn() -> bool) {
        let t0 = Instant::now();
        while !done() {
            assert!(t0.elapsed() < Duration::from_secs(10), "no {what}");
            std::thread::sleep(Duration::from_micros(100));
        }
    }

    /// Writes taking `delay` each, or blocking while `gate` is closed.
    struct Slow {
        delay: Duration,
        gate: Arc<Gate>,
        log: Log,
    }
    impl LinkTx for Slow {
        type Error = MemError;
        fn send(&mut self, m: &[u8]) -> Result<(), MemError> {
            let t0 = Instant::now();
            // Bounded, so that a failing test still joins this writer.
            while self.gate.closed.load(Ordering::Relaxed) && t0.elapsed() < Duration::from_secs(20)
            {
                self.gate.holding.store(true, Ordering::Relaxed);
                std::thread::sleep(Duration::from_micros(100));
            }
            self.gate.holding.store(false, Ordering::Relaxed);
            // Test marker: a 1 ns delay makes stop writes panic.
            if self.delay == Duration::from_nanos(1) && is_stop(m) {
                panic!("injected writer panic");
            }
            std::thread::sleep(self.delay);
            if let Ok(mut l) = self.log.lock() {
                l.push((Instant::now(), m.to_vec()));
            }
            Ok(())
        }
    }
    struct Fake {
        tx: Slow,
        rx: MemRx,
    }
    impl Link for Fake {
        type Error = MemError;
        fn mtu(&self) -> usize {
            255
        }
        fn send(&mut self, m: &[u8]) -> Result<(), MemError> {
            self.tx.send(m)
        }
        fn try_recv(&mut self, b: &mut [u8]) -> Result<Option<usize>, MemError> {
            self.rx.recv_timeout(b, Duration::ZERO)
        }
    }
    impl BlockingLink for Fake {
        fn recv_timeout(&mut self, b: &mut [u8], t: Duration) -> Result<Option<usize>, MemError> {
            self.rx.recv_timeout(b, t)
        }
    }
    impl SplitLink for Fake {
        type Tx = Slow;
        type Rx = MemRx;
        fn split(self) -> (Slow, MemRx) {
            (self.tx, self.rx)
        }
    }

    type Log = Arc<Mutex<Vec<(Instant, Vec<u8>)>>>;

    /// A hub link with the given write behaviour; returns the device end
    /// (to inject device -> host messages), the gate and the write log.
    fn fake(hub: &mut Hub, delay: Duration) -> (HubLink, MemLink, Arc<Gate>, Log) {
        let (h, d) = link_pair(255);
        let (_, rx) = h.split();
        let gate = Arc::new(Gate::default());
        let log: Log = Arc::default();
        let l = hub
            .attach(Fake {
                tx: Slow {
                    delay,
                    gate: gate.clone(),
                    log: log.clone(),
                },
                rx,
            })
            .unwrap();
        (l, d, gate, log)
    }

    fn is_stop(m: &[u8]) -> bool {
        split(m).is_ok_and(|(h, _)| h.key == GroupStopTopic::TOPIC_ID)
    }

    fn trigger(dev: &mut MemLink, group: GroupRef) -> Instant {
        let mut buf = [0u8; 64];
        let n = encode(
            &mut buf,
            TriggeredTopic::TOPIC_ID,
            0,
            &Triggered { group, tick: 1 },
        )
        .unwrap();
        let t = Instant::now();
        dev.send(&buf[..n]).unwrap();
        t
    }

    fn first_stop(log: &Log, wait: Duration) -> Option<Instant> {
        let t0 = Instant::now();
        while t0.elapsed() < wait {
            if let Some((t, _)) = log.lock().unwrap().iter().find(|(_, m)| is_stop(m)) {
                return Some(*t);
            }
            std::thread::sleep(Duration::from_micros(100));
        }
        None
    }

    #[test]
    fn attach_refuses_a_link_on_another_clock() {
        let a = kiseki_time::World::new(1);
        let b = kiseki_time::World::new(2);
        let (l1, _f1) = kiseki_link::vlink::link_pair(&a, 64, 1);
        let (l2, _f2) = kiseki_link::vlink::link_pair(&b, 64, 2);
        let mut hub = Hub::new();
        let _ok = hub.attach(l1).unwrap();
        assert!(matches!(hub.attach(l2), Err(HostError::ClockMismatch)));
        drop(hub);
    }

    /// Audit finding 9: the relay log keeps only the last [`MAX_LOG`]
    /// records while `relay_count` stays cumulative, and `last_relay`
    /// still finds the newest after older records are dropped.
    #[test]
    fn the_relay_log_is_bounded_and_counts_cumulatively() {
        let mut l = RelayLog::new();
        let rec = |tick: u32| RelayRecord {
            group: GroupRef { group: 0, seq: 1 },
            trigger_tick: tick,
            received: Instant::now(),
            queued: Instant::now(),
            written: vec![],
        };
        for tick in 0..(MAX_LOG as u32 + 10) {
            l.push(rec(tick));
        }
        assert_eq!(l.len(), MAX_LOG + 10, "cumulative count");
        let kept = l.to_vec();
        assert_eq!(kept.len(), MAX_LOG, "bounded");
        assert_eq!(kept[0].trigger_tick, 10, "the first 10 were dropped");
        assert_eq!(
            l.last().unwrap().trigger_tick,
            MAX_LOG as u32 + 9,
            "newest retained"
        );
        // An absolute id resolves through `get_mut` even after drops.
        let id = MAX_LOG + 9;
        assert_eq!(l.get_mut(id).unwrap().trigger_tick, MAX_LOG as u32 + 9);
        assert!(l.get_mut(5).is_none(), "id 5 was dropped");
    }

    /// Time inside `send` is summed and its longest kept per interval, and
    /// taking it resets it; a link without a timeout count reports none.
    #[test]
    fn send_time_is_kept_per_interval() {
        let mut hub = Hub::new();
        let (mut l0, _d0, _, _) = fake(&mut hub, Duration::from_millis(20));
        assert_eq!(hub.link_tx_timeouts(0), None);
        l0.send(&[1, 2, 3]).unwrap();
        l0.send(&[1, 2, 3]).unwrap();
        let i = hub.take_send_interval(0).unwrap();
        assert!(i.max >= Duration::from_millis(20), "{i:?}");
        // Each send sleeps at least 20 ms, so the sum covers both however
        // slow either was; the longest never exceeds the sum. (No upper
        // bound and no `total >= 2 * max`: one slow send breaks those.)
        assert!(i.total >= Duration::from_millis(40), "{i:?}");
        assert!(i.total >= i.max, "{i:?}");
        assert_eq!(hub.take_send_interval(0).unwrap(), SendInterval::default());
        assert_eq!(hub.link_tx_timeouts(0), None);
    }

    /// A virtual-time link whose writes block while `gate` is closed.
    struct Gated {
        link: VirtualLink,
        gate: Arc<Monitor<bool>>,
    }
    struct GatedTx {
        tx: VirtualTx,
        gate: Arc<Monitor<bool>>,
    }
    impl LinkTx for GatedTx {
        type Error = MemError;
        fn send(&mut self, m: &[u8]) -> Result<(), MemError> {
            // Bounded, so that a failing test still joins this writer.
            self.gate
                .wait_timeout(Duration::from_secs(10), |closed| (!*closed).then_some(()));
            self.tx.send(m)
        }
    }
    impl Link for Gated {
        type Error = MemError;
        fn mtu(&self) -> usize {
            self.link.mtu()
        }
        fn send(&mut self, m: &[u8]) -> Result<(), MemError> {
            self.link.send(m)
        }
        fn try_recv(&mut self, b: &mut [u8]) -> Result<Option<usize>, MemError> {
            self.link.try_recv(b)
        }
    }
    impl BlockingLink for Gated {
        fn clock(&self) -> Clock {
            self.link.clock()
        }
        fn recv_timeout(&mut self, b: &mut [u8], t: Duration) -> Result<Option<usize>, MemError> {
            self.link.recv_timeout(b, t)
        }
    }
    impl SplitLink for Gated {
        type Tx = GatedTx;
        type Rx = VirtualRx;
        fn split(self) -> (GatedTx, VirtualRx) {
            let (tx, rx) = self.link.split();
            let gate = self.gate;
            (GatedTx { tx, gate }, rx)
        }
    }

    /// In virtual time, so the latency is what the relay itself waits for,
    /// never what the machine's load adds.
    #[test]
    fn a_blocked_link_does_not_delay_the_stop_to_another() {
        let clock = kiseki_time::World::new(1);
        let mut hub = Hub::new();
        let mut attach = |seed| {
            let (link, dev) = kiseki_link::vlink::link_pair(&clock, 255, seed);
            let gate = Arc::new(Monitor::new(&clock, false));
            let l = hub
                .attach(Gated {
                    link,
                    gate: gate.clone(),
                })
                .unwrap();
            (l, dev, gate)
        };
        let (_l0, mut d0, _) = attach(1);
        let (_l1, mut d1, gate1) = attach(2);
        let (_l2, mut d2, _) = attach(3);
        let g = GroupRef { group: 1, seq: 1 };
        // Target 1 listed first: a sequential relay would wait on it.
        hub.install(Route::new(2, g, vec![1, 0]).unwrap());
        *gate1.lock() = true;

        let mut buf = [0u8; 64];
        let n = encode(
            &mut buf,
            TriggeredTopic::TOPIC_ID,
            0,
            &Triggered { group: g, tick: 1 },
        )
        .unwrap();
        let t = clock.now();
        d2.send(&buf[..n]).unwrap();
        let n = d0
            .recv_timeout(&mut buf, Duration::from_secs(1))
            .unwrap()
            .expect("no stop on link 0 while link 1 is blocked");
        let lat = clock.elapsed(t);
        assert!(is_stop(&buf[..n]));
        // Below STOP_RESEND: the first stop itself, not a resend after it.
        assert!(
            lat < Duration::from_millis(1),
            "healthy link waited {lat:?}"
        );
        // Link 1 is still blocked, and only its release lets its stop out.
        let blocked = d1.recv_timeout(&mut buf, Duration::from_millis(50));
        assert_eq!(blocked.unwrap(), None);
        let released = clock.now();
        *gate1.lock() = false;
        gate1.notify_all();
        let n = d1
            .recv_timeout(&mut buf, Duration::from_secs(1))
            .unwrap()
            .expect("no stop on link 1 after its release");
        assert!(is_stop(&buf[..n]));
        // The writer records the write after it; let it finish.
        clock.sleep(Duration::from_millis(1));
        // `written` is in the order of the route's targets: link 1, link 0.
        let rec = &hub.relay_log()[0];
        assert!(rec.written[0].is_some_and(|w| w >= released), "{rec:?}");
        assert!(rec.written[1].is_some_and(|w| w < released), "{rec:?}");
        assert!(hub.link_stats(1).unwrap().prio_max_wait >= Duration::from_millis(50));
    }

    /// The order of the writes, not their times: a stop queued while a bulk
    /// message is being written is the very next write, whether the client
    /// goes on streaming or falls silent (then only the priority writer can
    /// send it).
    #[test]
    fn a_stop_waits_behind_at_most_one_bulk_message() {
        for streaming in [true, false] {
            let mut hub = Hub::new();
            let (mut l0, _d0, gate0, log0) = fake(&mut hub, Duration::from_millis(1));
            let (_l1, mut d1, _, _) = fake(&mut hub, Duration::ZERO);
            let g = GroupRef { group: 2, seq: 1 };
            hub.install(Route::new(1, g, vec![0]).unwrap());
            gate0.close();
            let busy = Arc::new(AtomicBool::new(streaming));
            let b2 = busy.clone();
            // A client sending bulk messages back to back on link 0, or one.
            let bulk = std::thread::spawn(move || {
                loop {
                    l0.send(&[0xAA; 200]).unwrap();
                    if !b2.load(Ordering::Relaxed) {
                        break;
                    }
                }
            });
            gate0.wait_holding();
            trigger(&mut d1, g);
            // The bulk message holds the send lock: the stop stays queued.
            let port = hub.shared.port(0).unwrap();
            until("queued stop", || port.has_prio());
            gate0.open();
            assert!(first_stop(&log0, Duration::from_secs(10)).is_some());
            // Nothing confirms the stop here. End its resends: on a slow
            // machine they could keep the bulk send draining forever.
            hub.remove(g);
            busy.store(false, Ordering::Relaxed);
            bulk.join().unwrap();
            let k = log0.lock().unwrap().iter().position(|(_, m)| is_stop(m));
            // Only the message that was already being written is ahead.
            assert_eq!(k, Some(1), "messages ahead, streaming: {streaming}");
        }
    }

    #[test]
    fn realtime_request_degrades_gracefully() {
        let mut hub = Hub::with_config(HubConfig {
            rt_priority: Some(10),
        });
        let (_l0, _d0, _, log0) = fake(&mut hub, Duration::ZERO);
        let (_l1, mut d1, _, _) = fake(&mut hub, Duration::ZERO);
        let g = GroupRef { group: 3, seq: 1 };
        hub.install(Route::new(1, g, vec![0]).unwrap());
        trigger(&mut d1, g);
        assert!(first_stop(&log0, Duration::from_secs(1)).is_some());
        // Granted or refused (no privilege), but asked on all four threads
        // (each records its result when it starts).
        let t0 = Instant::now();
        while hub.rt_status().len() < 4 && t0.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let st = hub.rt_status();
        assert_eq!(st.len(), 4, "{st:?}");
        println!("{st:?}");
        assert!(Hub::new().rt_status().is_empty());
    }

    fn alive(dev: &mut MemLink, group: GroupRef) {
        let mut buf = [0u8; 64];
        let n = encode(&mut buf, TriggerAliveTopic::TOPIC_ID, 0, &group).unwrap();
        dev.send(&buf[..n]).unwrap();
    }

    /// Review scenario: a stalled link with 12 routes' alives waiting must
    /// still get a stop next (the old queue dropped the new stop when full
    /// and the stop reached the link only via a resend after 9 alives).
    #[test]
    fn a_stop_is_never_dropped_or_queued_behind_alives() {
        let mut hub = Hub::new();
        let (_l0, _d0, gate0, log0) = fake(&mut hub, Duration::ZERO);
        let (_l1, mut d1, _, _) = fake(&mut hub, Duration::ZERO);
        let groups: Vec<GroupRef> = (1..=12).map(|g| GroupRef { group: g, seq: 1 }).collect();
        for &g in &groups {
            hub.install(Route::new(1, g, vec![0]).unwrap());
        }
        gate0.close();
        // The first alive is in flight, blocked, before the others come.
        alive(&mut d1, groups[0]);
        gate0.wait_holding();
        for &g in &groups[1..] {
            alive(&mut d1, g);
        }
        trigger(&mut d1, groups[4]);
        // The relay takes them in order: the stop comes after all alives.
        let port = hub.shared.port(0).unwrap();
        until("queued stop", || port.prio.lock().iter().any(|p| p.stop));
        assert_eq!(hub.alive_forwarded(), 12);
        let st = hub.link_stats(0).unwrap();
        assert_eq!(st.stop_dropped, 0, "{st:?}");
        gate0.open();
        assert!(first_stop(&log0, Duration::from_secs(10)).is_some());
        let l = log0.lock().unwrap();
        let k = l.iter().position(|(_, m)| is_stop(m)).unwrap();
        // Only the alive that was already being written is ahead of it.
        assert_eq!(k, 1, "stop written after {k} messages");
        // The fired route's alive was purged; never written after the stop.
        let a5 = {
            let mut b = [0u8; 64];
            let n = encode(&mut b, GroupAliveTopic::TOPIC_ID, 0, &groups[4]).unwrap();
            b[..n].to_vec()
        };
        assert!(!l[k..].iter().any(|(_, m)| *m == a5));
        drop(l);
        let st = hub.link_stats(0).unwrap();
        assert!(st.alive_dropped >= 3, "{st:?}");
    }

    #[test]
    fn a_full_queue_of_stops_drops_only_further_stops() {
        let mut hub = Hub::new();
        let (_l0, _d0, gate0, _log0) = fake(&mut hub, Duration::ZERO);
        let (_l1, mut d1, _, _) = fake(&mut hub, Duration::ZERO);
        gate0.close();
        for g in 1..=(PRIO_QUEUE as u8 + 3) {
            let g = GroupRef { group: g, seq: 1 };
            hub.install(Route::new(1, g, vec![0]).unwrap());
            trigger(&mut d1, g);
        }
        // One in flight + PRIO_QUEUE queued; the rest dropped (and resent).
        until("dropped stops", || {
            hub.link_stats(0).unwrap().stop_dropped >= 2
        });
        gate0.open();
    }

    #[test]
    fn a_dead_writer_fails_the_link() {
        let mut hub = Hub::new();
        let (mut l0, _d0, _, _) = fake(&mut hub, Duration::from_nanos(1));
        let (_l1, mut d1, _, _) = fake(&mut hub, Duration::ZERO);
        let g = GroupRef { group: 7, seq: 1 };
        hub.install(Route::new(1, g, vec![0]).unwrap());
        trigger(&mut d1, g);
        let t0 = Instant::now();
        while hub.link_failed(0).is_none() {
            assert!(
                t0.elapsed() < Duration::from_secs(1),
                "failure not observed"
            );
            std::thread::sleep(Duration::from_micros(200));
        }
        println!("{:?}", hub.link_failed(0));
        let mut buf = [0u8; 64];
        assert!(
            l0.recv_timeout(&mut buf, Duration::from_millis(10))
                .is_err()
        );
        assert!(l0.send(&[1, 2, 3]).is_err());
        assert!(hub.link_failed(1).is_none());
    }

    /// A CAN link whose host interface vanishes (a USB CAN adapter or a
    /// mainboard's CAN bridge reset: its raw sockets fail): the hub counts
    /// it as link lost, the other links stay ("The daemon while `can0` is down or absent").
    #[test]
    fn a_vanished_can_interface_fails_the_link() {
        use kiseki_link::canlink::CanLink;
        use kiseki_link::membus::MemCanBus;
        let mut hub = Hub::new();
        let bus = MemCanBus::new(&kiseki_time::Clock::real(), 1);
        let _device = bus.endpoint();
        let l0 = hub
            .attach(CanLink::new(bus.host_endpoint(), 0x100, 0x101))
            .unwrap();
        let (_l1, _d1, _, _) = fake(&mut hub, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(5));
        assert!(hub.link_failed(0).is_none());
        bus.remove_interface();
        let t0 = Instant::now();
        while hub.link_failed(0).is_none() {
            assert!(
                t0.elapsed() < Duration::from_secs(2),
                "failure not observed"
            );
            std::thread::sleep(Duration::from_micros(500));
        }
        let why = hub.link_failed(0).unwrap();
        assert!(why.contains("Disconnected"), "{why}");
        assert!(hub.link_failed(1).is_none());
        drop(l0);
    }

    #[test]
    fn the_client_inbox_is_bounded() {
        let mut hub = Hub::new();
        let (mut l0, mut d0, _, _) = fake(&mut hub, Duration::ZERO);
        for i in 0..INBOX + 10 {
            d0.send(&(i as u32).to_le_bytes()).unwrap();
        }
        let t0 = Instant::now();
        while l0.dropped() < 10 {
            assert!(t0.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut buf = [0u8; 64];
        let n = l0.recv_timeout(&mut buf, Duration::ZERO).unwrap().unwrap();
        // Oldest dropped: the first one left is number 10.
        assert_eq!(&buf[..n], &10u32.to_le_bytes());
    }

    #[test]
    fn a_can_message_cut_off_mid_way_does_not_hold_the_reader() {
        use kiseki_link::can::{CanFrameIo, Fragmenter};
        use kiseki_link::canlink::CanLink;
        let (h, mut d) = kiseki_link::mem::can_pair();
        let mut hub = Hub::new();
        let _l = hub.attach(CanLink::new(h, 0x100, 0x101)).unwrap();
        let first = Fragmenter::new(0x101)
            .frames(&[1u8; 20])
            .unwrap()
            .next()
            .unwrap();
        d.try_send_frame(&first).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let t0 = Instant::now();
        drop(hub);
        assert!(
            t0.elapsed() < Duration::from_millis(200),
            "{:?}",
            t0.elapsed()
        );
    }
}
