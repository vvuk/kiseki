// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A [`Link`] over any [`CanFrameIo`] using the Bullet CAN framing.
use crate::can::{CanFrameIo, Fragmenter, FrameError, MAX_MESSAGE, Reassembler, TrySendError};
use crate::mem::BlockingCanIo;
use crate::{BlockingLink, Link};
use std::time::{Duration, Instant};

/// Errors of [`CanLink`].
#[derive(Debug, thiserror::Error)]
pub enum CanLinkError<E: std::fmt::Debug> {
    /// Underlying frame I/O failed.
    #[error("CAN I/O: {0:?}")]
    Io(E),
    /// Message too long for the framing.
    #[error("message too long for CAN framing")]
    TooLong,
    /// Receive buffer too small.
    #[error("receive buffer too small for {0} bytes")]
    BufferTooSmall(usize),
    /// Transmit queue stayed full past the send timeout.
    #[error("CAN transmit queue full")]
    TxTimeout,
}

/// Counters kept by [`CanLink`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CanLinkStats {
    /// Frames sent.
    pub frames_tx: u64,
    /// Frames received on our rx id.
    pub frames_rx: u64,
    /// Loss events detected.
    pub loss_events: u64,
    /// Duplicate frames dropped.
    pub duplicates: u64,
    /// Malformed frames dropped.
    pub malformed: u64,
    /// Frames ignored because of a foreign id.
    pub foreign: u64,
}

/// Datagram link over CAN: one id per direction (host-side, std).
#[derive(Debug)]
pub struct CanLink<IO> {
    io: IO,
    tx: Fragmenter,
    rx_id: u32,
    rx: Reassembler,
    stats: CanLinkStats,
    /// How long `send` retries a full transmit queue.
    pub send_timeout: Duration,
}

impl<IO: CanFrameIo> CanLink<IO>
where
    IO::Error: std::fmt::Debug,
{
    /// Create a link sending on `tx_id` and receiving on `rx_id`.
    pub fn new(io: IO, tx_id: u32, rx_id: u32) -> Self {
        Self {
            io,
            tx: Fragmenter::new(tx_id),
            rx_id,
            rx: Reassembler::new(),
            stats: CanLinkStats::default(),
            send_timeout: Duration::from_millis(100),
        }
    }

    /// Statistics so far.
    pub fn stats(&self) -> CanLinkStats {
        self.stats
    }

    /// Access the frame I/O.
    pub fn io(&self) -> &IO {
        &self.io
    }

    fn take(
        &mut self,
        f: &crate::can::CanFrame,
        buf: &mut [u8],
    ) -> Result<Option<usize>, CanLinkError<IO::Error>> {
        if f.id != self.rx_id {
            self.stats.foreign += 1;
            return Ok(None);
        }
        self.stats.frames_rx += 1;
        let p = self.rx.push(f);
        self.stats.loss_events += u64::from(p.lost);
        self.stats.duplicates += u64::from(p.duplicate);
        self.stats.malformed += u64::from(p.malformed);
        match p.complete {
            Some(n) => {
                let dst = buf.get_mut(..n).ok_or(CanLinkError::BufferTooSmall(n))?;
                dst.copy_from_slice(self.rx.message());
                Ok(Some(n))
            }
            None => Ok(None),
        }
    }
}

impl<IO: CanFrameIo> Link for CanLink<IO>
where
    IO::Error: std::fmt::Debug,
{
    type Error = CanLinkError<IO::Error>;

    fn mtu(&self) -> usize {
        MAX_MESSAGE
    }

    fn send(&mut self, msg: &[u8]) -> Result<(), Self::Error> {
        let frames = self
            .tx
            .frames(msg)
            .map_err(|FrameError::TooLong| CanLinkError::TooLong)?;
        let deadline = Instant::now() + self.send_timeout;
        for f in frames {
            loop {
                match self.io.try_send_frame(&f) {
                    Ok(()) => break,
                    Err(TrySendError::Io(e)) => return Err(CanLinkError::Io(e)),
                    Err(TrySendError::Full) if Instant::now() < deadline => {
                        std::thread::yield_now()
                    }
                    Err(TrySendError::Full) => return Err(CanLinkError::TxTimeout),
                }
            }
            self.stats.frames_tx += 1;
        }
        Ok(())
    }

    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        while let Some(f) = self.io.try_recv_frame().map_err(CanLinkError::Io)? {
            if let Some(n) = self.take(&f, buf)? {
                return Ok(Some(n));
            }
        }
        Ok(None)
    }
}

impl<IO: BlockingCanIo> BlockingLink for CanLink<IO>
where
    IO::Error: std::fmt::Debug,
{
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, Self::Error> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(f) = self.io.recv_frame_timeout(left).map_err(CanLinkError::Io)? else {
                return Ok(None);
            };
            if let Some(n) = self.take(&f, buf)? {
                return Ok(Some(n));
            }
        }
    }
}
