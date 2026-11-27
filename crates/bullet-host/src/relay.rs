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
use bullet_link::{BlockingLink, Link, LinkRx, LinkTx, SplitLink};
use bullet_proto::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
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
    /// Per target: a `group/ended` for this arming was seen.
    confirmed: Vec<bool>,
    last_stop: Option<Instant>,
    stops_sent: u32,
    alive_forwarded: u32,
}

/// Minimum spacing of repeated stop messages to one route's targets.
pub const STOP_RESEND: Duration = Duration::from_millis(5);

impl Route {
    /// Build a route with its stop and keepalive messages encoded now.
    pub fn new(source: usize, group: GroupRef, targets: Vec<usize>) -> Result<Self, HostError> {
        let mut buf = [0u8; MIN_LINK_MESSAGE];
        let n =
            encode(&mut buf, GroupStopTopic::TOPIC_KEY, 0, &group).map_err(HostError::Encode)?;
        let stop_msg = buf[..n].to_vec();
        let n =
            encode(&mut buf, GroupAliveTopic::TOPIC_KEY, 0, &group).map_err(HostError::Encode)?;
        let confirmed = vec![false; targets.len()];
        Ok(Self {
            source,
            group,
            targets,
            stop_msg: stop_msg.into(),
            alive_msg: buf[..n].to_vec().into(),
            state: Mutex::new(RouteState {
                confirmed,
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
    /// Targets that confirmed the stop (`group/ended`).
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
/// and alive messages go there (deduplicated), so this is never reached in
/// normal operation; a full queue drops the new message (counted).
pub const PRIO_QUEUE: usize = 8;

/// A prebuilt message waiting for a link's priority writer.
struct Prio {
    msg: Arc<[u8]>,
    posted: Instant,
    /// (relay log index, target position) to stamp when written.
    record: Option<(usize, usize)>,
}

/// Write-side counters of one hub link, from [`Hub::link_stats`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkWriteStats {
    /// Priority (stop/alive) messages written.
    pub prio_written: u64,
    /// Priority messages whose write failed.
    pub prio_failed: u64,
    /// Priority messages dropped because the queue was full.
    pub prio_dropped: u64,
    /// Longest time a priority message waited between queueing and the
    /// end of its write.
    pub prio_max_wait: Duration,
    /// Client (normal) messages written.
    pub normal_written: u64,
}

/// One device link's write side.
struct Port {
    tx: Mutex<TxFn>,
    prio: Mutex<VecDeque<Prio>>,
    wake: Condvar,
    stats: Mutex<LinkWriteStats>,
}

impl Port {
    /// Queue a prebuilt message for this link; never blocks on I/O.
    fn post(&self, msg: &Arc<[u8]>, record: Option<(usize, usize)>) {
        let Ok(mut q) = self.prio.lock() else {
            return;
        };
        if let Some(p) = q.iter_mut().find(|p| Arc::ptr_eq(&p.msg, msg)) {
            // Already waiting: one write serves both.
            if p.record.is_none() {
                p.record = record;
            }
            return;
        }
        if q.len() >= PRIO_QUEUE {
            drop(q);
            if let Ok(mut s) = self.stats.lock() {
                s.prio_dropped += 1;
            }
            return;
        }
        q.push_back(Prio {
            msg: msg.clone(),
            posted: Instant::now(),
            record,
        });
        drop(q);
        self.wake.notify_one();
    }

    /// Write everything queued, with the send lock (`f`) held.
    fn drain(&self, f: &mut TxFn, log: &Mutex<Vec<RelayRecord>>) {
        loop {
            let Some(p) = self.prio.lock().ok().and_then(|mut q| q.pop_front()) else {
                return;
            };
            // A lost or failed write is covered by the resend until the
            // target confirms, and by the device keepalive.
            let ok = f(&p.msg).is_ok();
            let done = Instant::now();
            if let Ok(mut s) = self.stats.lock() {
                if ok {
                    s.prio_written += 1;
                } else {
                    s.prio_failed += 1;
                }
                s.prio_max_wait = s.prio_max_wait.max(done.duration_since(p.posted));
            }
            if ok
                && let Some((i, t)) = p.record
                && let Ok(mut l) = log.lock()
                && let Some(w) = l.get_mut(i).and_then(|r| r.written.get_mut(t))
            {
                *w = Some(done);
            }
        }
    }

    fn has_prio(&self) -> bool {
        self.prio.lock().is_ok_and(|q| !q.is_empty())
    }
}

struct Shared {
    ports: Mutex<Vec<Arc<Port>>>,
    routes: Mutex<Vec<Arc<Route>>>,
    enabled: AtomicBool,
    stop: AtomicBool,
    log: Mutex<Vec<RelayRecord>>,
    alive_forwarded: AtomicU64,
}

impl Shared {
    fn port(&self, i: usize) -> Option<Arc<Port>> {
        self.ports.lock().ok().and_then(|t| t.get(i).cloned())
    }

    /// Queue a prebuilt message for link `i` (its priority writer sends it).
    fn post(&self, i: usize, msg: &Arc<[u8]>, record: Option<(usize, usize)>) {
        if let Some(p) = self.port(i) {
            p.post(msg, record);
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
            let now = Instant::now();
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
            self.post(t, &route.stop_msg, record.zip(pos));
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
        if key_matches(&hdr.key, GroupStoppedTopic::TOPIC_KEY) {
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
            }
            return true;
        }
        let is_trig = key_matches(&hdr.key, TriggeredTopic::TOPIC_KEY);
        let is_alive = key_matches(&hdr.key, TriggerAliveTopic::TOPIC_KEY);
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
                        });
                        l.len() - 1
                    })
                } else {
                    None
                };
                self.send_stop(&route, first, record);
                if let Some(i) = record
                    && let Ok(mut l) = self.log.lock()
                    && let Some(r) = l.get_mut(i)
                {
                    r.queued = Instant::now();
                }
                first
            }
            None => {
                // Never keep a fired group alive: once the trigger was seen
                // the motor devices only hear stops, and their keepalive
                // timeout is the backstop if every stop is lost.
                let fired = route.state.lock().map_or(true, |s| s.fired.is_some());
                if !fired {
                    for &t in &route.targets {
                        self.post(t, &route.alive_msg, None);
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

/// Hub options.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HubConfig {
    /// Ask for `SCHED_FIFO` at this priority (1..=99) for every reader and
    /// priority writer thread. Best effort: without the privilege
    /// (`CAP_SYS_NICE` or an `rtprio` limit) the threads run normally and
    /// [`Hub::rt_status`] says why. `None` (default): normal scheduling.
    pub rt_priority: Option<u8>,
}

/// Reader threads, per-link priority writers and relay table for a set of
/// device links. The index a link gets from [`Hub::attach`] is the device
/// index used in [`Route`]s (and by [`crate::trigger`]).
pub struct Hub {
    shared: Arc<Shared>,
    cfg: HubConfig,
    threads: Vec<JoinHandle<()>>,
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

/// Ask for `SCHED_FIFO` at `prio` for the calling thread.
fn request_realtime(prio: u8) -> Result<(), String> {
    use thread_priority::*;
    let p = ThreadPriorityValue::try_from(prio).map_err(|e| format!("priority {prio}: {e}"))?;
    set_thread_priority_and_policy(
        thread_native_id(),
        ThreadPriority::Crossplatform(p),
        ThreadSchedulePolicy::Realtime(RealtimeThreadSchedulePolicy::Fifo),
    )
    .map_err(|e| format!("{e:?}"))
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
                log: Mutex::new(Vec::new()),
                alive_forwarded: AtomicU64::new(0),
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

    fn spawn(&mut self, name: String, body: impl FnOnce() + Send + 'static) {
        let rt = self.cfg.rt_priority;
        let status = self.rt.clone();
        let n2 = name.clone();
        let h = std::thread::Builder::new().name(name).spawn(move || {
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
    pub fn attach<L: SplitLink>(&mut self, link: L) -> HubLink
    where
        L::Error: std::fmt::Debug,
    {
        let mtu = link.mtu();
        let (mut tx, mut rx) = link.split();
        let txf: TxFn = Box::new(move |m: &[u8]| tx.send(m).map_err(|e| format!("{e:?}")));
        let port = Arc::new(Port {
            tx: Mutex::new(txf),
            prio: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
            stats: Mutex::default(),
        });
        let idx = match self.shared.ports.lock() {
            Ok(mut t) => {
                t.push(port.clone());
                t.len() - 1
            }
            Err(_) => 0,
        };
        let (to_client, from_reader) = channel::<Result<(Vec<u8>, Instant), String>>();
        let shared = self.shared.clone();
        self.spawn(format!("bullet-rx{idx}"), move || {
            let mut buf = vec![0u8; mtu];
            while !shared.stop.load(Ordering::Relaxed) {
                shared.resend_due();
                match rx.recv_timeout(&mut buf, READER_WAIT) {
                    Ok(Some(n)) => {
                        // As close to the read as this layer gets: clock
                        // samples use this instant, not the client's.
                        let at = Instant::now();
                        let m = buf.get(..n).unwrap_or_default();
                        if shared.inspect(idx, m, at) {
                            // The client may be gone; the relay keeps going.
                            let _ = to_client.send(Ok((m.to_vec(), at)));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        let _ = to_client.send(Err(format!("{e:?}")));
                        return;
                    }
                }
            }
        });
        let shared = self.shared.clone();
        let p = port.clone();
        self.spawn(format!("bullet-tx{idx}"), move || {
            while !shared.stop.load(Ordering::Relaxed) {
                {
                    let Ok(q) = p.prio.lock() else { return };
                    let Ok((q, _)) = p.wake.wait_timeout_while(q, WRITER_WAIT, |q| {
                        q.is_empty() && !shared.stop.load(Ordering::Relaxed)
                    }) else {
                        return;
                    };
                    if q.is_empty() {
                        continue;
                    }
                }
                let Ok(mut f) = p.tx.lock() else { return };
                p.drain(&mut f, &shared.log);
            }
        });
        HubLink {
            idx,
            mtu,
            port,
            shared: self.shared.clone(),
            rx: from_reader,
            last_at: None,
        }
    }

    /// Write-side counters of link `idx`.
    pub fn link_stats(&self, idx: usize) -> Option<LinkWriteStats> {
        self.shared
            .port(idx)
            .and_then(|p| p.stats.lock().ok().map(|s| *s))
    }

    /// Install a route (replacing one for the same source and group id).
    pub fn install(&self, route: Route) {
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

    /// Remove the route for `group` (any source).
    pub fn remove(&self, group: GroupRef) {
        if let Ok(mut r) = self.shared.routes.lock() {
            r.retain(|x| x.group != group);
        }
    }

    /// Stops forwarded so far.
    pub fn relay_log(&self) -> Vec<RelayRecord> {
        self.shared
            .log
            .lock()
            .map(|l| l.clone())
            .unwrap_or_default()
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
                p.wake.notify_all();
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
    rx: Receiver<Result<(Vec<u8>, Instant), String>>,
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
}

impl Link for HubLink {
    type Error = String;
    fn mtu(&self) -> usize {
        self.mtu
    }
    fn send(&mut self, msg: &[u8]) -> Result<(), String> {
        let mut f = self
            .port
            .tx
            .lock()
            .map_err(|_| "link poisoned".to_string())?;
        // Queued stops/alives go first: they never wait behind more than
        // the write in progress when they were queued.
        if self.port.has_prio() {
            self.port.drain(&mut f, &self.shared.log);
        }
        let r = f(msg);
        if r.is_ok()
            && let Ok(mut s) = self.port.stats.lock()
        {
            s.normal_written += 1;
        }
        r
    }
    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, String> {
        let (m, at) = match self.rx.try_recv() {
            Ok(m) => m?,
            Err(TryRecvError::Empty) => return Ok(None),
            Err(TryRecvError::Disconnected) => return Err("reader gone".into()),
        };
        self.last_at = Some(at);
        copy_out(buf, &m)
    }
}

impl BlockingLink for HubLink {
    fn recv_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>, String> {
        let (m, at) = match self.rx.recv_timeout(timeout) {
            Ok(m) => m?,
            Err(RecvTimeoutError::Timeout) => return Ok(None),
            Err(RecvTimeoutError::Disconnected) => return Err("reader gone".into()),
        };
        self.last_at = Some(at);
        copy_out(buf, &m)
    }

    fn recv_timeout_at(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<(usize, Instant)>, String> {
        Ok(self.recv_timeout(buf, timeout)?.zip(self.last_at))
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
mod tests {
    use super::*;
    use bullet_link::mem::{MemError, MemLink, MemRx, link_pair};

    /// Writes taking `delay` each, or blocking while `gate` is closed.
    struct Slow {
        delay: Duration,
        gate: Arc<AtomicBool>,
        log: Log,
    }
    impl LinkTx for Slow {
        type Error = MemError;
        fn send(&mut self, m: &[u8]) -> Result<(), MemError> {
            let t0 = Instant::now();
            while self.gate.load(Ordering::Relaxed) && t0.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_micros(100));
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
    fn fake(hub: &mut Hub, delay: Duration) -> (HubLink, MemLink, Arc<AtomicBool>, Log) {
        let (h, d) = link_pair(255);
        let (_, rx) = h.split();
        let gate = Arc::new(AtomicBool::new(false));
        let log: Log = Arc::default();
        let l = hub.attach(Fake {
            tx: Slow {
                delay,
                gate: gate.clone(),
                log: log.clone(),
            },
            rx,
        });
        (l, d, gate, log)
    }

    fn is_stop(m: &[u8]) -> bool {
        split(m).is_ok_and(|(h, _)| key_matches(&h.key, GroupStopTopic::TOPIC_KEY))
    }

    fn trigger(dev: &mut MemLink, group: GroupRef) -> Instant {
        let mut buf = [0u8; 64];
        let n = encode(
            &mut buf,
            TriggeredTopic::TOPIC_KEY,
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
    fn a_blocked_link_does_not_delay_the_stop_to_another() {
        let mut hub = Hub::new();
        let (_l0, _d0, _, log0) = fake(&mut hub, Duration::ZERO);
        let (_l1, _d1, gate1, log1) = fake(&mut hub, Duration::ZERO);
        let (_l2, mut d2, _, _) = fake(&mut hub, Duration::ZERO);
        let g = GroupRef { group: 1, seq: 1 };
        // Target 1 listed first: a sequential relay would wait on it.
        hub.install(Route::new(2, g, vec![1, 0]).unwrap());
        gate1.store(true, Ordering::Relaxed);
        let t = trigger(&mut d2, g);
        let s0 = first_stop(&log0, Duration::from_secs(1)).expect("no stop on link 0");
        let lat = s0.duration_since(t);
        assert!(
            lat < Duration::from_millis(5),
            "healthy link waited {lat:?}"
        );
        assert!(first_stop(&log1, Duration::from_millis(50)).is_none());
        gate1.store(false, Ordering::Relaxed);
        assert!(first_stop(&log1, Duration::from_secs(1)).is_some());
        let rec = &hub.relay_log()[0];
        assert!(rec.written[1].is_some_and(|w| w >= s0));
        assert!(hub.link_stats(1).unwrap().prio_max_wait >= Duration::from_millis(50));
    }

    #[test]
    fn a_stop_waits_behind_at_most_one_bulk_message() {
        const MSG: Duration = Duration::from_millis(20);
        let mut hub = Hub::new();
        let (mut l0, _d0, _, log0) = fake(&mut hub, MSG);
        let (_l1, mut d1, _, _) = fake(&mut hub, Duration::ZERO);
        let g = GroupRef { group: 2, seq: 1 };
        hub.install(Route::new(1, g, vec![0]).unwrap());
        let busy = Arc::new(AtomicBool::new(true));
        let b2 = busy.clone();
        // A client streaming bulk messages back to back on link 0.
        let bulk = std::thread::spawn(move || {
            while b2.load(Ordering::Relaxed) {
                l0.send(&[0xAA; 200]).unwrap();
            }
        });
        let mut worst = Duration::ZERO;
        for i in 0..5 {
            std::thread::sleep(MSG / 3 + MSG * i / 7);
            let before = log0.lock().unwrap().len();
            let t = trigger(&mut d1, GroupRef { group: 2, seq: 1 });
            let s = loop {
                let l = log0.lock().unwrap();
                if let Some((k, (w, _))) = l
                    .iter()
                    .enumerate()
                    .skip(before)
                    .find(|(_, (_, m))| is_stop(m))
                {
                    // Bulk messages completed between the trigger and
                    // the stop: only the one in flight.
                    assert!(k - before <= 1, "stop behind {} messages", k - before);
                    break *w;
                }
                drop(l);
                assert!(t.elapsed() < Duration::from_secs(1));
                std::thread::sleep(Duration::from_micros(100));
            };
            worst = worst.max(s.duration_since(t));
            // Next round: a fresh arming (the route resends otherwise).
            hub.remove(GroupRef { group: 2, seq: 1 });
            hub.install(Route::new(1, g, vec![0]).unwrap());
        }
        busy.store(false, Ordering::Relaxed);
        bulk.join().unwrap();
        // One in-flight message (MSG) plus the stop's own write (MSG).
        assert!(
            worst <= MSG * 2 + Duration::from_millis(5),
            "worst {worst:?}"
        );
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
}
