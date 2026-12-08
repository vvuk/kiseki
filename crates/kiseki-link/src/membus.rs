// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An in-memory multi-node CAN bus: every frame one endpoint sends reaches
//! every other endpoint, as on a real bus (and as SocketCAN delivers a
//! frame to the host's other sockets). Endpoints can be added at any time
//! ([`MemCanBus::endpoint`]): a simulated device, the host's discovery
//! socket, one host link per node.
//!
//! In a virtual-time world ([`MemCanBus::new`] with a virtual clock) each
//! delivery is a world event `latency + jitter` after the send (jitter
//! seeded, order per receiver kept), and a simulated device is woken by a
//! delivery hook ([`crate::vlink::VirtualIo`]). With a real clock frames
//! are delivered at once.
//!
//! A host's network interface onto the bus can be taken away and given back
//! ([`MemCanBus::remove_interface`], [`MemCanBus::restore_interface`]), as
//! a USB CAN adapter's netdev vanishes when the adapter resets: every host
//! endpoint ([`MemCanBus::host_endpoint`]) made before the removal fails
//! from then on (as a raw socket bound to the old interface does), and a
//! new one made while the interface is gone fails at once. Device
//! endpoints keep the bus.
//!
//! Fault injection ([`MemCanBus::set_fault`]) decides per (frame, receiver)
//! whether it arrives: loss as seen by one receiver, as with a receive
//! overflow. Not modelled: arbitration order, bit timing, error frames.
//! Identical frames sent by two devices arrive twice here (on a real bus
//! they may merge into one); discovery accepts both.

use crate::can::{CanFrame, CanFrameIo, TrySendError};
use crate::mem::{BlockingCanIo, MemError};
use crate::vlink::{DeliveryHook, VirtualIo};
use kiseki_time::{Clock, Monitor};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Fault decision for one frame towards one receiver: `true` delivers it.
/// Arguments: the frame, the sender's endpoint number, the receiver's.
pub type BusFault = Box<dyn FnMut(&CanFrame, u64, u64) -> bool + Send>;

#[derive(Default)]
struct Queue {
    frames: VecDeque<CanFrame>,
    /// A host endpoint whose interface was removed: every read fails.
    dead: bool,
}

struct Inbox {
    id: u64,
    /// A host endpoint (fails when the interface is removed).
    host: bool,
    q: Monitor<Queue>,
    hook: Mutex<Option<DeliveryHook>>,
    /// Latest due time (ns) scheduled to this inbox: keeps order.
    last_due: Mutex<u64>,
}

impl Inbox {
    fn deliver(&self, f: CanFrame) {
        self.q.lock().frames.push_back(f);
        self.q.notify_all();
        let h = self.hook.lock().ok().and_then(|h| h.clone());
        if let Some(h) = h {
            h();
        }
    }
}

struct Bus {
    next: u64,
    ends: Vec<Arc<Inbox>>,
    frames: u64,
    latency: Duration,
    jitter: Duration,
    rng: u64,
    fault: Option<BusFault>,
    /// Generation of the host interface; bumped at every removal.
    iface_gen: u64,
    /// The host interface exists.
    iface_present: bool,
}

struct Shared {
    clock: Clock,
    bus: Mutex<Bus>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A shared in-memory CAN bus. Cheap to clone.
#[derive(Clone)]
pub struct MemCanBus(Arc<Shared>);

impl std::fmt::Debug for MemCanBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemCanBus")
    }
}

fn splitmix(s: &mut u64) -> u64 {
    *s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *s;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn ns(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

impl MemCanBus {
    /// A new, empty bus in `clock`'s time (virtual or real). `seed` drives
    /// the jitter.
    pub fn new(clock: &Clock, seed: u64) -> Self {
        Self(Arc::new(Shared {
            clock: clock.clone(),
            bus: Mutex::new(Bus {
                next: 0,
                ends: Vec::new(),
                frames: 0,
                latency: Duration::ZERO,
                jitter: Duration::ZERO,
                rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xCA4B,
                fault: None,
                iface_gen: 0,
                iface_present: true,
            }),
        }))
    }

    /// The bus's clock.
    pub fn clock(&self) -> &Clock {
        &self.0.clock
    }

    /// Delivery latency and largest extra random delay (virtual time only;
    /// a real-time bus delivers at once).
    pub fn set_latency(&self, latency: Duration, jitter: Duration) {
        let mut b = lock(&self.0.bus);
        b.latency = latency;
        b.jitter = jitter;
    }

    /// Install (or clear) a fault decision applied to every frame towards
    /// every receiver.
    pub fn set_fault(&self, f: Option<BusFault>) {
        lock(&self.0.bus).fault = f;
    }

    /// Attach a new endpoint. It receives every frame sent after this call
    /// by any other endpoint.
    pub fn endpoint(&self) -> MemBusEnd {
        self.attach(None)
    }

    /// Attach a new endpoint of the host's network interface: as
    /// [`endpoint`](Self::endpoint), but it fails (`MemError::Disconnected`)
    /// once the interface is removed, and at once if it is absent now.
    pub fn host_endpoint(&self) -> MemBusEnd {
        let g = {
            let b = lock(&self.0.bus);
            if b.iface_present {
                b.iface_gen
            } else {
                // A generation that never matches: an endpoint made while
                // the interface is gone never works.
                b.iface_gen.wrapping_sub(1)
            }
        };
        self.attach(Some(g))
    }

    /// The host's interface vanishes: every host endpoint fails from now
    /// on, until [`restore_interface`](Self::restore_interface); those made
    /// before stay failed (a new interface needs new sockets).
    pub fn remove_interface(&self) {
        let hosts: Vec<Arc<Inbox>> = {
            let mut b = lock(&self.0.bus);
            b.iface_present = false;
            b.iface_gen = b.iface_gen.wrapping_add(1);
            b.ends.iter().filter(|e| e.host).cloned().collect()
        };
        // Wake their readers now (a blocked read fails at once).
        for e in hosts {
            e.q.lock().dead = true;
            e.q.notify_all();
            let h = e.hook.lock().ok().and_then(|h| h.clone());
            if let Some(h) = h {
                h();
            }
        }
    }

    /// The host's interface is back (a new one): host endpoints made from
    /// now on work.
    pub fn restore_interface(&self) {
        lock(&self.0.bus).iface_present = true;
    }

    /// Whether the host's interface exists.
    pub fn interface_present(&self) -> bool {
        lock(&self.0.bus).iface_present
    }

    /// Whether a host endpoint of generation `g` still works.
    fn host_ok(&self, g: Option<u64>) -> bool {
        match g {
            None => true,
            Some(g) => {
                let b = lock(&self.0.bus);
                b.iface_present && b.iface_gen == g
            }
        }
    }

    fn attach(&self, host: Option<u64>) -> MemBusEnd {
        let mut b = lock(&self.0.bus);
        let id = b.next;
        b.next += 1;
        let inbox = Arc::new(Inbox {
            id,
            host: host.is_some(),
            q: Monitor::new(&self.0.clock, Queue::default()),
            hook: Mutex::new(None),
            last_due: Mutex::new(0),
        });
        b.ends.push(inbox.clone());
        MemBusEnd {
            tx: MemBusTx {
                bus: self.clone(),
                id,
                host,
            },
            rx: MemBusRx {
                bus: self.clone(),
                inbox,
                host,
            },
        }
    }

    /// Frames sent on the bus so far.
    pub fn frames(&self) -> u64 {
        lock(&self.0.bus).frames
    }

    fn send(&self, from: u64, f: &CanFrame) {
        let mut targets = Vec::new();
        let world = self.0.clock.world().cloned();
        {
            let mut b = lock(&self.0.bus);
            b.frames += 1;
            let base = world
                .as_ref()
                .map(|w| w.now_ns().saturating_add(ns(b.latency)));
            let j = ns(b.jitter);
            let ends: Vec<Arc<Inbox>> = b.ends.iter().filter(|e| e.id != from).cloned().collect();
            for e in ends {
                let pass = match b.fault.as_mut() {
                    Some(fault) => fault(f, from, e.id),
                    None => true,
                };
                if !pass {
                    continue;
                }
                let due = base.map(|t| {
                    let extra = if j == 0 {
                        0
                    } else {
                        splitmix(&mut b.rng) % (j + 1)
                    };
                    let mut last = lock(&e.last_due);
                    let d = t.saturating_add(extra).max(*last);
                    *last = d;
                    d
                });
                targets.push((e, due));
            }
        }
        for (e, due) in targets {
            match (&world, due) {
                (Some(w), Some(d)) => {
                    let frame = *f;
                    w.schedule(d, move || e.deliver(frame));
                }
                _ => e.deliver(*f),
            }
        }
    }

    fn leave(&self, id: u64) {
        lock(&self.0.bus).ends.retain(|e| e.id != id);
    }
}

/// One endpoint of a [`MemCanBus`].
#[derive(Debug)]
pub struct MemBusEnd {
    tx: MemBusTx,
    rx: MemBusRx,
}

/// Transmit half of a [`MemBusEnd`].
#[derive(Debug)]
pub struct MemBusTx {
    bus: MemCanBus,
    id: u64,
    /// Interface generation of a host endpoint.
    host: Option<u64>,
}

/// Receive half of a [`MemBusEnd`]. Dropping it leaves the bus.
pub struct MemBusRx {
    bus: MemCanBus,
    inbox: Arc<Inbox>,
    /// Interface generation of a host endpoint.
    host: Option<u64>,
}

impl std::fmt::Debug for MemBusRx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MemBusRx({})", self.inbox.id)
    }
}

impl Drop for MemBusRx {
    fn drop(&mut self) {
        self.bus.leave(self.inbox.id);
    }
}

impl MemBusRx {
    fn recv(&mut self, timeout: Duration) -> Result<Option<CanFrame>, MemError> {
        if !self.bus.host_ok(self.host) {
            return Err(MemError::Disconnected);
        }
        if timeout.is_zero() {
            return Ok(self.inbox.q.lock().frames.pop_front());
        }
        match self.inbox.q.wait_timeout(timeout, |q| {
            if q.dead {
                Some(None)
            } else {
                q.frames.pop_front().map(Some)
            }
        }) {
            Some(None) => Err(MemError::Disconnected),
            Some(Some(f)) => Ok(Some(f)),
            None if !self.bus.host_ok(self.host) => Err(MemError::Disconnected),
            None => Ok(None),
        }
    }
}

impl MemBusTx {
    fn send(&self, f: &CanFrame) -> Result<(), TrySendError<MemError>> {
        if !self.bus.host_ok(self.host) {
            return Err(TrySendError::Io(MemError::Disconnected));
        }
        self.bus.send(self.id, f);
        Ok(())
    }
}

impl MemBusEnd {
    /// The bus's clock (for `CanLink::with_clock`).
    pub fn clock(&self) -> Clock {
        self.tx.bus.0.clock.clone()
    }
}

impl VirtualIo for MemBusEnd {
    fn set_delivery_hook(&self, hook: DeliveryHook) {
        if let Ok(mut h) = self.rx.inbox.hook.lock() {
            *h = Some(hook);
        }
    }
}

impl CanFrameIo for MemBusEnd {
    type Error = MemError;
    fn try_send_frame(&mut self, f: &CanFrame) -> Result<(), TrySendError<MemError>> {
        self.tx.send(f)
    }
    fn try_recv_frame(&mut self) -> Result<Option<CanFrame>, MemError> {
        self.rx.recv(Duration::ZERO)
    }
}

impl BlockingCanIo for MemBusEnd {
    fn recv_frame_timeout(&mut self, timeout: Duration) -> Result<Option<CanFrame>, MemError> {
        self.rx.recv(timeout)
    }
}

impl crate::canlink::CanFrameTx for MemBusTx {
    type Error = MemError;
    fn try_send_frame(&mut self, f: &CanFrame) -> Result<(), TrySendError<MemError>> {
        self.send(f)
    }
}

impl crate::canlink::CanFrameRx for MemBusRx {
    type Error = MemError;
    fn recv_frame_timeout(&mut self, timeout: Duration) -> Result<Option<CanFrame>, MemError> {
        self.recv(timeout)
    }
}

impl crate::canlink::SplitCanIo for MemBusEnd {
    type Tx = MemBusTx;
    type Rx = MemBusRx;
    fn split(self) -> (MemBusTx, MemBusRx) {
        (self.tx, self.rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_time::World;

    #[test]
    fn frames_reach_every_other_endpoint_in_virtual_time() {
        let clock = World::new(3);
        let bus = MemCanBus::new(&clock, 1);
        bus.set_latency(Duration::from_micros(100), Duration::ZERO);
        let mut a = bus.endpoint();
        let mut b = bus.endpoint();
        let mut c = bus.endpoint();
        let f = CanFrame::new(0x123, &[1, 2]).unwrap();
        let t0 = clock.now();
        a.try_send_frame(&f).unwrap();
        assert_eq!(b.try_recv_frame().unwrap(), None); // not yet delivered
        assert_eq!(
            b.recv_frame_timeout(Duration::from_secs(1)).unwrap(),
            Some(f)
        );
        assert_eq!(clock.now() - t0, Duration::from_micros(100));
        // Same due time, delivered by the next event.
        assert_eq!(
            c.recv_frame_timeout(Duration::from_millis(1)).unwrap(),
            Some(f)
        );
        assert_eq!(clock.now() - t0, Duration::from_micros(100));
        assert_eq!(
            a.recv_frame_timeout(Duration::from_millis(1)).unwrap(),
            None
        );
        drop(c);
        // A fault that drops everything towards endpoint 0.
        bus.set_fault(Some(Box::new(|_, _, to| to != 0)));
        b.try_send_frame(&f).unwrap();
        assert_eq!(
            a.recv_frame_timeout(Duration::from_millis(1)).unwrap(),
            None
        );
        assert_eq!(bus.frames(), 2);
    }

    #[test]
    fn a_removed_interface_fails_its_host_endpoints_for_good() {
        let clock = World::new(3);
        let bus = MemCanBus::new(&clock, 1);
        let mut dev = bus.endpoint();
        let mut host = bus.host_endpoint();
        let f = CanFrame::new(0x10, &[1]).unwrap();
        host.try_send_frame(&f).unwrap();
        assert_eq!(
            dev.recv_frame_timeout(Duration::from_millis(1)).unwrap(),
            Some(f)
        );
        bus.remove_interface();
        assert!(!bus.interface_present());
        assert!(matches!(
            host.try_send_frame(&f),
            Err(TrySendError::Io(MemError::Disconnected))
        ));
        assert!(matches!(host.try_recv_frame(), Err(MemError::Disconnected)));
        assert!(matches!(
            host.recv_frame_timeout(Duration::from_millis(5)),
            Err(MemError::Disconnected)
        ));
        // A reader blocked when the interface goes is woken at once.
        let mut blocked = bus.host_endpoint();
        bus.restore_interface();
        let mut blocked2 = bus.host_endpoint();
        let b2 = bus.clone();
        let t0 = clock.now();
        let j = clock
            .spawn("remover", move || {
                kiseki_time::Clock::sleep(&b2.clock().clone(), Duration::from_millis(3));
                b2.remove_interface();
            })
            .unwrap();
        assert!(matches!(
            blocked2.recv_frame_timeout(Duration::from_secs(10)),
            Err(MemError::Disconnected)
        ));
        assert_eq!(clock.now() - t0, Duration::from_millis(3));
        j.join().unwrap();
        assert!(blocked.try_recv_frame().is_err());
        // Made while it is gone: fails too, also after it is back.
        let mut early = bus.host_endpoint();
        assert!(early.try_recv_frame().is_err());
        // Devices keep the bus.
        let mut dev2 = bus.endpoint();
        dev.try_send_frame(&f).unwrap();
        assert_eq!(
            dev2.recv_frame_timeout(Duration::from_millis(1)).unwrap(),
            Some(f)
        );
        bus.restore_interface();
        assert!(host.try_recv_frame().is_err(), "old sockets stay dead");
        assert!(early.try_recv_frame().is_err());
        let mut fresh = bus.host_endpoint();
        fresh.try_send_frame(&f).unwrap();
        assert_eq!(
            dev.recv_frame_timeout(Duration::from_millis(1)).unwrap(),
            Some(f)
        );
    }
}
