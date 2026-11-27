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
//! ([`VirtualLink::delay_handle`], [`VirtualLink::jitter_handle`]).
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

impl VirtualLink {
    /// Base delay of datagrams sent from this end.
    pub fn delay_handle(&self) -> DelayHandle {
        self.tx.delay.clone()
    }
    /// Largest extra (uniform random) delay of datagrams sent from this end.
    pub fn jitter_handle(&self) -> DelayHandle {
        self.tx.jitter.clone()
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
            .saturating_add(extra)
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
}
