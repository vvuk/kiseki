// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! In-memory transports for tests and the simulator.
// A real-time transport: reads the system clock, sleeps and blocks for
// real (see kiseki_time; virtual-time links are in `vlink`).
#![allow(clippy::disallowed_methods)]
use crate::can::{CanFrame, CanFrameIo, TrySendError};
use crate::{BlockingLink, Link, LinkRx, LinkTx, SplitLink};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Errors of the in-memory transports.
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone, Copy)]
pub enum MemError {
    /// The other side was dropped.
    #[error("peer disconnected")]
    Disconnected,
    /// Datagram larger than the MTU.
    #[error("datagram of {0} bytes exceeds MTU")]
    TooLong(usize),
    /// Receive buffer too small for the datagram (it is dropped).
    #[error("receive buffer too small for {0} bytes")]
    BufferTooSmall(usize),
}

/// One end of an in-memory datagram link. Datagrams sent from this end can
/// be delayed ([`MemLink::delay_handle`]) to model a real link's latency.
#[derive(Debug)]
pub struct MemLink {
    tx: MemTx,
    rx: MemRx,
}

/// Sending half of a [`MemLink`] (see [`SplitLink`]).
#[derive(Debug)]
pub struct MemTx {
    tx: Sender<(Instant, Vec<u8>)>,
    delay: DelayHandle,
    mtu: usize,
}

/// Receiving half of a [`MemLink`] (see [`SplitLink`]).
#[derive(Debug)]
pub struct MemRx {
    rx: Receiver<(Instant, Vec<u8>)>,
    /// A received datagram that is not due yet.
    pending: Option<(Instant, Vec<u8>)>,
}

/// Sets the delivery delay of datagrams sent from one end of a [`MemLink`]
/// (cloneable, usable after the link moved to another thread). Each datagram
/// is delivered `delay` after it was sent; order is kept.
#[derive(Debug, Clone, Default)]
pub struct DelayHandle(Arc<AtomicU64>);

impl DelayHandle {
    /// Set the delay.
    pub fn set(&self, d: Duration) {
        self.0.store(
            u64::try_from(d.as_nanos()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }
    /// Current delay.
    pub fn get(&self) -> Duration {
        Duration::from_nanos(self.0.load(Ordering::Relaxed))
    }
}

/// Create a connected pair of datagram links.
pub fn link_pair(mtu: usize) -> (MemLink, MemLink) {
    let (atx, brx) = channel();
    let (btx, arx) = channel();
    let end = |tx, rx| MemLink {
        tx: MemTx {
            tx,
            delay: DelayHandle::default(),
            mtu,
        },
        rx: MemRx { rx, pending: None },
    };
    (end(atx, arx), end(btx, brx))
}

impl MemLink {
    /// Handle setting the delay of datagrams sent from this end.
    pub fn delay_handle(&self) -> DelayHandle {
        self.tx.delay.clone()
    }
}

impl LinkTx for MemTx {
    type Error = MemError;
    fn send(&mut self, msg: &[u8]) -> Result<(), MemError> {
        if msg.len() > self.mtu {
            return Err(MemError::TooLong(msg.len()));
        }
        let due = Instant::now() + self.delay.get();
        self.tx
            .send((due, msg.to_vec()))
            .map_err(|_| MemError::Disconnected)
    }
}

impl LinkRx for MemRx {
    type Error = MemError;
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, MemError> {
        let deadline = Instant::now() + timeout;
        let (due, m) = match self.pending.take() {
            Some(p) => p,
            None => {
                if timeout.is_zero() {
                    match self.rx.try_recv() {
                        Ok(m) => m,
                        Err(TryRecvError::Empty) => return Ok(None),
                        Err(TryRecvError::Disconnected) => return Err(MemError::Disconnected),
                    }
                } else {
                    match self.rx.recv_timeout(timeout) {
                        Ok(m) => m,
                        Err(RecvTimeoutError::Timeout) => return Ok(None),
                        Err(RecvTimeoutError::Disconnected) => {
                            return Err(MemError::Disconnected);
                        }
                    }
                }
            }
        };
        let now = Instant::now();
        if due > now {
            if due > deadline {
                self.pending = Some((due, m));
                if deadline > now {
                    std::thread::sleep(deadline - now);
                }
                return Ok(None);
            }
            wait_until(due);
        }
        let dst = buf
            .get_mut(..m.len())
            .ok_or(MemError::BufferTooSmall(m.len()))?;
        dst.copy_from_slice(&m);
        Ok(Some(m.len()))
    }
}

/// Sleep until shortly before `due`, then yield-spin: plain `sleep`
/// overshoots by tens of microseconds on a loaded machine, which would add
/// delivery jitter the tests do not intend.
fn wait_until(due: Instant) {
    const SPIN: Duration = Duration::from_micros(300);
    let now = Instant::now();
    if due > now + SPIN {
        std::thread::sleep(due - now - SPIN);
    }
    while Instant::now() < due {
        std::thread::yield_now();
    }
}

impl Link for MemLink {
    type Error = MemError;
    fn mtu(&self) -> usize {
        self.tx.mtu
    }
    fn send(&mut self, msg: &[u8]) -> Result<(), MemError> {
        self.tx.send(msg)
    }
    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, MemError> {
        self.rx.recv_timeout(buf, Duration::ZERO)
    }
}

impl BlockingLink for MemLink {
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, MemError> {
        self.rx.recv_timeout(buf, timeout)
    }
}

impl SplitLink for MemLink {
    type Tx = MemTx;
    type Rx = MemRx;
    fn split(self) -> (MemTx, MemRx) {
        (self.tx, self.rx)
    }
}

/// What a fault injector does with a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// Deliver normally.
    Pass,
    /// Drop it (simulates RX overflow).
    Drop,
    /// Deliver twice.
    Duplicate,
}

/// Fault injector applied to frames sent from one bus endpoint.
pub type Injector = Box<dyn FnMut(&CanFrame) -> Fate + Send>;

/// One end of an in-memory CAN "bus" (point-to-point, both directions).
pub struct MemCan {
    tx: MemCanTx,
    rx: MemCanRx,
}

/// Transmit half of a [`MemCan`].
pub struct MemCanTx {
    tx: Sender<CanFrame>,
    injector: Arc<Mutex<Option<Injector>>>,
}

/// Receive half of a [`MemCan`].
#[derive(Debug)]
pub struct MemCanRx {
    rx: Receiver<CanFrame>,
}

impl std::fmt::Debug for MemCan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemCan")
    }
}

impl std::fmt::Debug for MemCanTx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemCanTx")
    }
}

/// Handle to install a fault injector on a [`MemCan`] after it was moved
/// into another thread.
#[derive(Clone)]
pub struct InjectorHandle(Arc<Mutex<Option<Injector>>>);

impl InjectorHandle {
    pub(crate) fn from_shared(s: Arc<Mutex<Option<Injector>>>) -> Self {
        Self(s)
    }

    /// Install (or clear with `None`) the injector.
    pub fn set(&self, inj: Option<Injector>) {
        if let Ok(mut g) = self.0.lock() {
            *g = inj;
        }
    }
}

/// Create a connected pair of CAN bus endpoints.
pub fn can_pair() -> (MemCan, MemCan) {
    let (atx, brx) = channel();
    let (btx, arx) = channel();
    let end = |tx, rx| MemCan {
        tx: MemCanTx {
            tx,
            injector: Arc::default(),
        },
        rx: MemCanRx { rx },
    };
    (end(atx, arx), end(btx, brx))
}

impl MemCan {
    /// Handle for injecting faults into frames *sent* by this endpoint.
    pub fn injector(&self) -> InjectorHandle {
        InjectorHandle(self.tx.injector.clone())
    }
}

/// Blocking extension of [`CanFrameIo`] for std host transports.
pub trait BlockingCanIo: CanFrameIo {
    /// Receive one frame, waiting at most `timeout`.
    fn recv_frame_timeout(&mut self, timeout: Duration) -> Result<Option<CanFrame>, Self::Error>;
}

impl CanFrameIo for MemCan {
    type Error = MemError;
    fn try_send_frame(&mut self, f: &CanFrame) -> Result<(), TrySendError<MemError>> {
        self.tx.send_inner(f).map_err(TrySendError::Io)
    }
    fn try_recv_frame(&mut self) -> Result<Option<CanFrame>, MemError> {
        self.rx.recv(Duration::ZERO)
    }
}

impl MemCanTx {
    fn send_inner(&mut self, f: &CanFrame) -> Result<(), MemError> {
        let fate = match self.injector.lock() {
            Ok(mut g) => g.as_mut().map_or(Fate::Pass, |i| i(f)),
            Err(_) => Fate::Pass,
        };
        let n = match fate {
            Fate::Pass => 1,
            Fate::Drop => 0,
            Fate::Duplicate => 2,
        };
        for _ in 0..n {
            self.tx.send(*f).map_err(|_| MemError::Disconnected)?;
        }
        Ok(())
    }
}

impl MemCanRx {
    fn recv(&mut self, timeout: Duration) -> Result<Option<CanFrame>, MemError> {
        if timeout.is_zero() {
            return match self.rx.try_recv() {
                Ok(f) => Ok(Some(f)),
                Err(TryRecvError::Empty) => Ok(None),
                Err(TryRecvError::Disconnected) => Err(MemError::Disconnected),
            };
        }
        match self.rx.recv_timeout(timeout) {
            Ok(f) => Ok(Some(f)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(MemError::Disconnected),
        }
    }
}

impl BlockingCanIo for MemCan {
    fn recv_frame_timeout(&mut self, timeout: Duration) -> Result<Option<CanFrame>, MemError> {
        self.rx.recv(timeout)
    }
}

impl crate::canlink::CanFrameTx for MemCanTx {
    type Error = MemError;
    fn try_send_frame(&mut self, f: &CanFrame) -> Result<(), TrySendError<MemError>> {
        self.send_inner(f).map_err(TrySendError::Io)
    }
}

impl crate::canlink::CanFrameRx for MemCanRx {
    type Error = MemError;
    fn recv_frame_timeout(&mut self, timeout: Duration) -> Result<Option<CanFrame>, MemError> {
        self.recv(timeout)
    }
}

impl crate::canlink::SplitCanIo for MemCan {
    type Tx = MemCanTx;
    type Rx = MemCanRx;
    fn split(self) -> (MemCanTx, MemCanRx) {
        (self.tx, self.rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_is_applied_in_order() {
        let (mut a, mut b) = link_pair(64);
        a.delay_handle().set(Duration::from_millis(20));
        let t0 = Instant::now();
        a.send(&[1]).unwrap();
        a.send(&[2]).unwrap();
        let mut buf = [0u8; 64];
        // Not due within 5 ms: kept, not lost.
        assert_eq!(
            b.recv_timeout(&mut buf, Duration::from_millis(5)).unwrap(),
            None
        );
        assert_eq!(
            b.recv_timeout(&mut buf, Duration::from_millis(100))
                .unwrap(),
            Some(1)
        );
        assert!(t0.elapsed() >= Duration::from_millis(20));
        assert_eq!(buf[0], 1);
        assert_eq!(
            b.recv_timeout(&mut buf, Duration::from_millis(100))
                .unwrap(),
            Some(1)
        );
        assert_eq!(buf[0], 2);
    }
}
