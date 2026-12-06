// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! In-memory datagram links in a virtual-time world.
//!
//! Each direction delivers a datagram `base + jitter` after it was sent,
//! jitter uniform in `0..=max_jitter` from a generator seeded per link and
//! direction, order kept (a datagram is never delivered before the one
//! sent ahead of it). A delivery is an event of the link's
//! [`kiseki_time::World`]: no thread sleeps, virtual time jumps to it.
//! Both delay parts can be changed while the link runs
//! ([`VirtualLink::delay_handle`], [`VirtualLink::jitter_handle`]). A
//! direction can also deliver only on a frame grid
//! ([`VirtualLink::frame_handle`]): the delivery waits for the next multiple
//! of the frame period of virtual time, as a full-speed USB device's reply
//! waits for the host's next poll.
use crate::mem::{DelayHandle, MemError};
use crate::{BlockingLink, Link, LinkRx, LinkTx, SplitLink};
use kiseki_time::{Clock, Monitor, World};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Called (outside any lock) after a datagram arrived or the sender
/// closed: lets a simulated device that is not a thread react at once.
pub type DeliveryHook = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Queue {
    items: VecDeque<Vec<u8>>,
    closed: bool,
}

struct Inbox {
    q: Monitor<Queue>,
    hook: Mutex<Option<DeliveryHook>>,
}

impl Inbox {
    fn deliver(&self, m: Option<Vec<u8>>) {
        {
            let mut q = self.q.lock();
            match m {
                Some(m) => q.items.push_back(m),
                None => q.closed = true,
            }
        }
        self.q.notify_all();
        let h = self.hook.lock().ok().and_then(|h| h.clone());
        if let Some(h) = h {
            h();
        }
    }
}

/// One end of a virtual-time link.
pub struct VirtualLink {
    tx: VirtualTx,
    rx: VirtualRx,
}

impl std::fmt::Debug for VirtualLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VirtualLink")
    }
}

/// Sending half of a [`VirtualLink`].
pub struct VirtualTx {
    world: Arc<World>,
    peer: Arc<Inbox>,
    peer_alive: Arc<AtomicBool>,
    delay: DelayHandle,
    jitter: DelayHandle,
    frame: DelayHandle,
    rng: u64,
    last_due: u64,
    mtu: usize,
}

/// Receiving half of a [`VirtualLink`].
pub struct VirtualRx {
    clock: Clock,
    inbox: Arc<Inbox>,
    alive: Arc<AtomicBool>,
}

/// Create a connected pair of virtual-time links in `clock`'s world (which
/// must be virtual; panics otherwise). `seed` drives the jitter of both directions.
pub fn link_pair(clock: &Clock, mtu: usize, seed: u64) -> (VirtualLink, VirtualLink) {
    let world = clock.world().cloned().unwrap_or_else(not_virtual);
    let inbox = || {
        Arc::new(Inbox {
            q: Monitor::new(clock, Queue::default()),
            hook: Mutex::new(None),
        })
    };
    let (ia, ib) = (inbox(), inbox());
    let (aa, ab) = (
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(true)),
    );
    let end = |own: &Arc<Inbox>,
               own_alive: &Arc<AtomicBool>,
               peer: &Arc<Inbox>,
               peer_alive: &Arc<AtomicBool>,
               s: u64| {
        VirtualLink {
            tx: VirtualTx {
                world: world.clone(),
                peer: peer.clone(),
                peer_alive: peer_alive.clone(),
                delay: DelayHandle::default(),
                jitter: DelayHandle::default(),
                frame: DelayHandle::default(),
                rng: s,
                last_due: 0,
                mtu,
            },
            rx: VirtualRx {
                clock: clock.clone(),
                inbox: own.clone(),
                alive: own_alive.clone(),
            },
        }
    };
    let s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (
        end(&ia, &aa, &ib, &ab, s ^ 0xA),
        end(&ib, &ab, &ia, &aa, s ^ 0xB),
    )
}

#[allow(clippy::panic)]
fn not_virtual() -> Arc<World> {
    panic!("vlink::link_pair needs a virtual clock")
}

/// A transport whose deliveries are virtual-time events and that can
/// notify a simulated device of them (see `kiseki_sim::spawn_virtual`).
pub trait VirtualIo {
    /// Run `hook` after every datagram (or frame) delivered to this end,
    /// and when the peer closed.
    fn set_delivery_hook(&self, hook: DeliveryHook);
}

impl VirtualIo for VirtualLink {
    fn set_delivery_hook(&self, hook: DeliveryHook) {
        VirtualLink::set_delivery_hook(self, hook);
    }
}

impl VirtualLink {
    /// Base delay of datagrams sent from this end.
    pub fn delay_handle(&self) -> DelayHandle {
        self.tx.delay.clone()
    }
    /// Largest extra (uniform random) delay of datagrams sent from this end.
    pub fn jitter_handle(&self) -> DelayHandle {
        self.tx.jitter.clone()
    }
    /// Delivery grid of datagrams sent from this end: when non-zero, a
    /// datagram due at `t` (base delay plus jitter) is delivered at the
    /// next multiple of this period of virtual time at or after `t`.
    pub fn frame_handle(&self) -> DelayHandle {
        self.tx.frame.clone()
    }
    /// Run `hook` after every datagram delivered to this end (and when the
    /// peer closed). Used by simulated devices.
    pub fn set_delivery_hook(&self, hook: DeliveryHook) {
        if let Ok(mut h) = self.rx.inbox.hook.lock() {
            *h = Some(hook);
        }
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

impl LinkTx for VirtualTx {
    type Error = MemError;
    fn send(&mut self, msg: &[u8]) -> Result<(), MemError> {
        if msg.len() > self.mtu {
            return Err(MemError::TooLong(msg.len()));
        }
        if !self.peer_alive.load(Ordering::Relaxed) {
            return Err(MemError::Disconnected);
        }
        let j = ns(self.jitter.get());
        let extra = if j == 0 {
            0
        } else {
            splitmix(&mut self.rng) % (j + 1)
        };
        let due = self
            .world
            .now_ns()
            .saturating_add(ns(self.delay.get()))
            .saturating_add(extra);
        let f = ns(self.frame.get());
        let due = if f == 0 {
            due
        } else {
            due.div_ceil(f).saturating_mul(f)
        }
        .max(self.last_due);
        self.last_due = due;
        let peer = self.peer.clone();
        let m = msg.to_vec();
        self.world.schedule(due, move || peer.deliver(Some(m)));
        Ok(())
    }
}

impl Drop for VirtualTx {
    fn drop(&mut self) {
        let peer = self.peer.clone();
        self.world
            .schedule(self.last_due, move || peer.deliver(None));
    }
}

impl Drop for VirtualRx {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}

impl VirtualRx {
    fn take(q: &mut Queue, buf: &mut [u8]) -> Option<Result<usize, MemError>> {
        if let Some(m) = q.items.pop_front() {
            return Some(match buf.get_mut(..m.len()) {
                Some(d) => {
                    d.copy_from_slice(&m);
                    Ok(m.len())
                }
                None => Err(MemError::BufferTooSmall(m.len())),
            });
        }
        q.closed.then_some(Err(MemError::Disconnected))
    }
}

impl LinkRx for VirtualRx {
    type Error = MemError;
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, MemError> {
        let deadline = self.clock.now().checked_add(timeout);
        self.inbox
            .q
            .wait_until(deadline, |q| Self::take(q, buf))
            .transpose()
    }
}

impl Link for VirtualLink {
    type Error = MemError;
    fn mtu(&self) -> usize {
        self.tx.mtu
    }
    fn send(&mut self, msg: &[u8]) -> Result<(), MemError> {
        self.tx.send(msg)
    }
    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, MemError> {
        let mut q = self.rx.inbox.q.lock();
        VirtualRx::take(&mut q, buf).transpose()
    }
}

impl BlockingLink for VirtualLink {
    fn clock(&self) -> Clock {
        self.rx.clock.clone()
    }
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, MemError> {
        self.rx.recv_timeout(buf, timeout)
    }
}

impl SplitLink for VirtualLink {
    type Tx = VirtualTx;
    type Rx = VirtualRx;
    fn split(self) -> (VirtualTx, VirtualRx) {
        (self.tx, self.rx)
    }
}

// ------------------------------------------------------------ virtual CAN

/// One end of a point-to-point virtual-time "CAN bus": each frame is one
/// datagram of a [`VirtualLink`] (same delays and jitter), with the fault
/// injector of the real-time `mem::MemCan`. Use it under
/// `canlink::CanLink::with_clock`.
pub struct VirtualCan {
    link: VirtualLink,
    injector: Arc<Mutex<Option<crate::mem::Injector>>>,
}

/// Transmit half of a [`VirtualCan`].
pub struct VirtualCanTx {
    tx: VirtualTx,
    injector: Arc<Mutex<Option<crate::mem::Injector>>>,
}

/// Receive half of a [`VirtualCan`].
pub struct VirtualCanRx {
    rx: VirtualRx,
}

/// A connected pair of virtual CAN endpoints in `clock`'s world.
pub fn can_pair(clock: &Clock, seed: u64) -> (VirtualCan, VirtualCan) {
    let (a, b) = link_pair(clock, 16, seed);
    let end = |link| VirtualCan {
        link,
        injector: Arc::default(),
    };
    (end(a), end(b))
}

impl VirtualCan {
    /// Handle for injecting faults into frames *sent* by this endpoint.
    pub fn injector(&self) -> crate::mem::InjectorHandle {
        crate::mem::InjectorHandle::from_shared(self.injector.clone())
    }
    /// The datagram link carrying the frames (delay and jitter handles).
    pub fn link(&self) -> &VirtualLink {
        &self.link
    }
    /// This end's clock.
    pub fn clock(&self) -> Clock {
        self.link.rx.clock.clone()
    }
}

impl VirtualIo for VirtualCan {
    fn set_delivery_hook(&self, hook: DeliveryHook) {
        self.link.set_delivery_hook(hook);
    }
}

fn enc(f: &crate::can::CanFrame) -> [u8; 13] {
    let mut b = [0u8; 13];
    b[..4].copy_from_slice(&f.id.to_le_bytes());
    b[4] = f.len;
    b[5..].copy_from_slice(&f.data);
    b
}

fn dec(b: &[u8]) -> Option<crate::can::CanFrame> {
    let id = u32::from_le_bytes(b.get(..4)?.try_into().ok()?);
    let len = *b.get(4)?;
    let data: [u8; 8] = b.get(5..13)?.try_into().ok()?;
    Some(crate::can::CanFrame { id, len, data })
}

fn send_frame(
    tx: &mut VirtualTx,
    inj: &Mutex<Option<crate::mem::Injector>>,
    f: &crate::can::CanFrame,
) -> Result<(), MemError> {
    use crate::mem::Fate;
    let fate = match inj.lock() {
        Ok(mut g) => g.as_mut().map_or(Fate::Pass, |i| i(f)),
        Err(_) => Fate::Pass,
    };
    let n = match fate {
        Fate::Pass => 1,
        Fate::Drop => 0,
        Fate::Duplicate => 2,
    };
    for _ in 0..n {
        tx.send(&enc(f))?;
    }
    Ok(())
}

fn recv_frame(
    rx: &mut VirtualRx,
    timeout: Duration,
) -> Result<Option<crate::can::CanFrame>, MemError> {
    let mut b = [0u8; 16];
    Ok(rx.recv_timeout(&mut b, timeout)?.and_then(|n| dec(&b[..n])))
}

impl crate::can::CanFrameIo for VirtualCan {
    type Error = MemError;
    fn try_send_frame(
        &mut self,
        f: &crate::can::CanFrame,
    ) -> Result<(), crate::can::TrySendError<MemError>> {
        send_frame(&mut self.link.tx, &self.injector, f).map_err(crate::can::TrySendError::Io)
    }
    fn try_recv_frame(&mut self) -> Result<Option<crate::can::CanFrame>, MemError> {
        recv_frame(&mut self.link.rx, Duration::ZERO)
    }
}

impl crate::mem::BlockingCanIo for VirtualCan {
    fn recv_frame_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<crate::can::CanFrame>, MemError> {
        recv_frame(&mut self.link.rx, timeout)
    }
}

impl crate::canlink::CanFrameTx for VirtualCanTx {
    type Error = MemError;
    fn try_send_frame(
        &mut self,
        f: &crate::can::CanFrame,
    ) -> Result<(), crate::can::TrySendError<MemError>> {
        send_frame(&mut self.tx, &self.injector, f).map_err(crate::can::TrySendError::Io)
    }
}

impl crate::canlink::CanFrameRx for VirtualCanRx {
    type Error = MemError;
    fn recv_frame_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<crate::can::CanFrame>, MemError> {
        recv_frame(&mut self.rx, timeout)
    }
}

impl crate::canlink::SplitCanIo for VirtualCan {
    type Tx = VirtualCanTx;
    type Rx = VirtualCanRx;
    fn split(self) -> (VirtualCanTx, VirtualCanRx) {
        let (tx, rx) = self.link.split();
        (
            VirtualCanTx {
                tx,
                injector: self.injector,
            },
            VirtualCanRx { rx },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_jitter_order_and_close() {
        let c = World::new(1);
        let (mut a, mut b) = link_pair(&c, 64, 9);
        a.delay_handle().set(Duration::from_micros(100));
        a.jitter_handle().set(Duration::from_micros(50));
        let t0 = c.now();
        for i in 0..10u8 {
            a.send(&[i]).unwrap();
        }
        let mut buf = [0u8; 64];
        let mut last = Duration::ZERO;
        for i in 0..10u8 {
            assert_eq!(
                b.recv_timeout(&mut buf, Duration::from_secs(1)).unwrap(),
                Some(1)
            );
            assert_eq!(buf[0], i);
            let d = c.now() - t0;
            assert!(d >= Duration::from_micros(100) && d <= Duration::from_micros(150));
            assert!(d >= last);
            last = d;
        }
        assert_eq!(
            b.recv_timeout(&mut buf, Duration::from_millis(3)).unwrap(),
            None
        );
        assert_eq!(c.now() - t0, last + Duration::from_millis(3));
        drop(a);
        assert_eq!(
            b.recv_timeout(&mut buf, Duration::from_secs(1)),
            Err(MemError::Disconnected)
        );
    }

    #[test]
    fn frame_grid_delays_to_the_next_multiple() {
        let c = World::new(1);
        let w = c.world().cloned().unwrap();
        let (mut a, mut b) = link_pair(&c, 64, 9);
        a.delay_handle().set(Duration::from_micros(100));
        a.frame_handle().set(Duration::from_millis(1));
        let mut buf = [0u8; 64];
        for (k, off_us) in [0u64, 250, 900, 1950].into_iter().enumerate() {
            let start_us = 10_000 * (k as u64 + 1) + off_us;
            c.sleep_until(w.instant(start_us * 1000));
            a.send(&[1]).unwrap();
            assert_eq!(
                b.recv_timeout(&mut buf, Duration::from_secs(1)).unwrap(),
                Some(1)
            );
            // Due at start + 100 us, delivered on the next whole ms.
            let want_us = (start_us + 100).div_ceil(1000) * 1000;
            assert_eq!(w.ns_of(c.now()), want_us * 1000, "start {start_us}");
        }
    }
}
