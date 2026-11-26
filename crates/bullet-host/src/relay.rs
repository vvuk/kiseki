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
//! ([`RelayRecord`]). Sends go straight to the link's send half (no queue),
//! so the relay costs one decode and one write per target.

use crate::HostError;
use bullet_link::{BlockingLink, Link, LinkRx, LinkTx, SplitLink};
use bullet_proto::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::sync::{Arc, Mutex};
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
    stop_msg: Vec<u8>,
    alive_msg: Vec<u8>,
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
            stop_msg,
            alive_msg: buf[..n].to_vec(),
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

/// A stop the relay forwarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayRecord {
    /// The arming.
    pub group: GroupRef,
    /// Trigger tick reported by the source device.
    pub trigger_tick: Tick,
    /// When the reader received the `Triggered`.
    pub received: Instant,
    /// When the last stop message was written.
    pub sent: Instant,
}

struct Shared {
    txs: Mutex<Vec<Arc<Mutex<TxFn>>>>,
    routes: Mutex<Vec<Arc<Route>>>,
    enabled: AtomicBool,
    stop: AtomicBool,
    log: Mutex<Vec<RelayRecord>>,
    alive_forwarded: AtomicU64,
}

impl Shared {
    fn tx(&self, i: usize) -> Option<Arc<Mutex<TxFn>>> {
        self.txs.lock().ok().and_then(|t| t.get(i).cloned())
    }

    fn write(&self, i: usize, msg: &[u8]) {
        if let Some(tx) = self.tx(i)
            && let Ok(mut f) = tx.lock()
        {
            // A lost or failed write is covered by the resend until the
            // target confirms, and by the device keepalive.
            let _ = f(msg);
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

    /// Send the stop to every unconfirmed target of `route` if the last
    /// send is older than [`STOP_RESEND`] (or `now` is forced).
    fn send_stop(&self, route: &Route, force: bool) {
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
            self.write(t, &route.stop_msg);
        }
    }

    /// Periodic work of every reader: repeat unconfirmed stops.
    fn resend_due(&self) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        for r in self.find(|r| r.state.lock().is_ok_and(|s| s.fired.is_some())) {
            self.send_stop(&r, false);
        }
    }

    /// Relay step. Returns whether the datagram is passed on to the client.
    fn inspect(&self, source: usize, msg: &[u8]) -> bool {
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
        let received = Instant::now();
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
                self.send_stop(&route, first);
                if first && let Ok(mut l) = self.log.lock() {
                    l.push(RelayRecord {
                        group,
                        trigger_tick,
                        received,
                        sent: Instant::now(),
                    });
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
                        self.write(t, &route.alive_msg);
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

/// Reader threads plus relay table for a set of device links. The index a
/// link gets from [`Hub::attach`] is the device index used in [`Route`]s
/// (and by [`crate::trigger`]).
pub struct Hub {
    shared: Arc<Shared>,
    readers: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub")
            .field("links", &self.readers.len())
            .finish()
    }
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

/// How long a reader blocks on its link before checking for shutdown.
const READER_WAIT: Duration = Duration::from_millis(2);

impl Hub {
    /// Empty hub.
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                txs: Mutex::new(Vec::new()),
                routes: Mutex::new(Vec::new()),
                enabled: AtomicBool::new(true),
                stop: AtomicBool::new(false),
                log: Mutex::new(Vec::new()),
                alive_forwarded: AtomicU64::new(0),
            }),
            readers: Vec::new(),
        }
    }

    /// Take over a device link: start its reader thread and return the link
    /// a [`crate::Client`] for that device uses. Its index is the number of
    /// links attached before it.
    pub fn attach<L: SplitLink>(&mut self, link: L) -> HubLink
    where
        L::Error: std::fmt::Debug,
    {
        let mtu = link.mtu();
        let (mut tx, mut rx) = link.split();
        let txf: TxFn = Box::new(move |m: &[u8]| tx.send(m).map_err(|e| format!("{e:?}")));
        let idx = match self.shared.txs.lock() {
            Ok(mut t) => {
                t.push(Arc::new(Mutex::new(txf)));
                t.len() - 1
            }
            Err(_) => 0,
        };
        let (to_client, from_reader) = channel::<Result<Vec<u8>, String>>();
        let shared = self.shared.clone();
        self.readers.push(std::thread::spawn(move || {
            let mut buf = vec![0u8; mtu];
            while !shared.stop.load(Ordering::Relaxed) {
                shared.resend_due();
                match rx.recv_timeout(&mut buf, READER_WAIT) {
                    Ok(Some(n)) => {
                        let m = buf.get(..n).unwrap_or_default();
                        if shared.inspect(idx, m) {
                            // The client may be gone; the relay keeps going.
                            let _ = to_client.send(Ok(m.to_vec()));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        let _ = to_client.send(Err(format!("{e:?}")));
                        return;
                    }
                }
            }
        }));
        HubLink {
            idx,
            mtu,
            shared: self.shared.clone(),
            rx: from_reader,
        }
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
        for r in self.readers.drain(..) {
            let _ = r.join();
        }
    }
}

/// A device's link as seen through a [`Hub`].
pub struct HubLink {
    idx: usize,
    mtu: usize,
    shared: Arc<Shared>,
    rx: Receiver<Result<Vec<u8>, String>>,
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
        let tx = self.shared.tx(self.idx).ok_or("link gone")?;
        let mut f = tx.lock().map_err(|_| "link poisoned".to_string())?;
        f(msg)
    }
    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, String> {
        let m = match self.rx.try_recv() {
            Ok(m) => m?,
            Err(TryRecvError::Empty) => return Ok(None),
            Err(TryRecvError::Disconnected) => return Err("reader gone".into()),
        };
        copy_out(buf, &m)
    }
}

impl BlockingLink for HubLink {
    fn recv_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>, String> {
        let m = match self.rx.recv_timeout(timeout) {
            Ok(m) => m?,
            Err(RecvTimeoutError::Timeout) => return Ok(None),
            Err(RecvTimeoutError::Disconnected) => return Err("reader gone".into()),
        };
        copy_out(buf, &m)
    }
}

fn copy_out(buf: &mut [u8], m: &[u8]) -> Result<Option<usize>, String> {
    let dst = buf
        .get_mut(..m.len())
        .ok_or_else(|| format!("buffer too small for {} bytes", m.len()))?;
    dst.copy_from_slice(m);
    Ok(Some(m.len()))
}
