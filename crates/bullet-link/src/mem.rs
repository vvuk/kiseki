// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! In-memory transports for tests and the simulator.
use crate::can::{CanFrame, CanFrameIo, TrySendError};
use crate::{BlockingLink, Link};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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

/// One end of an in-memory datagram link.
#[derive(Debug)]
pub struct MemLink {
    tx: Sender<Vec<u8>>,
    rx: Receiver<Vec<u8>>,
    mtu: usize,
}

/// Create a connected pair of datagram links.
pub fn link_pair(mtu: usize) -> (MemLink, MemLink) {
    let (atx, brx) = channel();
    let (btx, arx) = channel();
    (
        MemLink {
            tx: atx,
            rx: arx,
            mtu,
        },
        MemLink {
            tx: btx,
            rx: brx,
            mtu,
        },
    )
}

impl Link for MemLink {
    type Error = MemError;
    fn mtu(&self) -> usize {
        self.mtu
    }
    fn send(&mut self, msg: &[u8]) -> Result<(), MemError> {
        if msg.len() > self.mtu {
            return Err(MemError::TooLong(msg.len()));
        }
        self.tx
            .send(msg.to_vec())
            .map_err(|_| MemError::Disconnected)
    }
    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, MemError> {
        self.recv_timeout(buf, Duration::ZERO)
    }
}

impl BlockingLink for MemLink {
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, MemError> {
        let m = if timeout.is_zero() {
            match self.rx.try_recv() {
                Ok(m) => m,
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => return Err(MemError::Disconnected),
            }
        } else {
            match self.rx.recv_timeout(timeout) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => return Err(MemError::Disconnected),
            }
        };
        let dst = buf
            .get_mut(..m.len())
            .ok_or(MemError::BufferTooSmall(m.len()))?;
        dst.copy_from_slice(&m);
        Ok(Some(m.len()))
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
    tx: Sender<CanFrame>,
    rx: Receiver<CanFrame>,
    injector: Arc<Mutex<Option<Injector>>>,
}

impl std::fmt::Debug for MemCan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemCan")
    }
}

/// Handle to install a fault injector on a [`MemCan`] after it was moved
/// into another thread.
#[derive(Clone)]
pub struct InjectorHandle(Arc<Mutex<Option<Injector>>>);

impl InjectorHandle {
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
    (
        MemCan {
            tx: atx,
            rx: arx,
            injector: Arc::default(),
        },
        MemCan {
            tx: btx,
            rx: brx,
            injector: Arc::default(),
        },
    )
}

impl MemCan {
    /// Handle for injecting faults into frames *sent* by this endpoint.
    pub fn injector(&self) -> InjectorHandle {
        InjectorHandle(self.injector.clone())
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
        self.send_inner(f).map_err(TrySendError::Io)
    }
    fn try_recv_frame(&mut self) -> Result<Option<CanFrame>, MemError> {
        self.recv_frame_timeout(Duration::ZERO)
    }
}

impl MemCan {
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

impl BlockingCanIo for MemCan {
    fn recv_frame_timeout(&mut self, timeout: Duration) -> Result<Option<CanFrame>, MemError> {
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
