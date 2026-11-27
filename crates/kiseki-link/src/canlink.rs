// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A [`Link`] over any [`CanFrameIo`] using the Kiseki CAN framing.
//!
//! [`CanLink`] over a [`SplitCanIo`] (SocketCAN, the in-memory bus) splits
//! ([`SplitLink`]) into a [`CanLinkTx`] and a [`CanLinkRx`].
// A real-time transport: reads the system clock, sleeps and blocks for
// real (see kiseki_time; virtual-time links are in `vlink`).
#![allow(clippy::disallowed_methods)]
use crate::can::{
    CanFrame, CanFrameIo, Fragmenter, FrameError, MAX_MESSAGE, Reassembler, TrySendError,
};
use crate::mem::BlockingCanIo;
use crate::{BlockingLink, Link, LinkRx, LinkTx, SplitLink};
use std::time::Duration;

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

/// Counters kept by [`CanLink`] (each half keeps its own).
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

/// Transmit side of a frame I/O (std host transports).
pub trait CanFrameTx {
    /// I/O error.
    type Error;
    /// Queue one frame without blocking.
    fn try_send_frame(&mut self, f: &CanFrame) -> Result<(), TrySendError<Self::Error>>;
}

/// Receive side of a frame I/O (std host transports).
pub trait CanFrameRx {
    /// I/O error.
    type Error;
    /// Receive one frame, waiting at most `timeout`. A zero timeout must
    /// never block: [`CanLink`] polls with it when a deadline expires in
    /// the middle of a message, and a hub reader relies on returning.
    fn recv_frame_timeout(&mut self, timeout: Duration) -> Result<Option<CanFrame>, Self::Error>;
}

impl<T: CanFrameIo> CanFrameTx for T {
    type Error = T::Error;
    fn try_send_frame(&mut self, f: &CanFrame) -> Result<(), TrySendError<T::Error>> {
        CanFrameIo::try_send_frame(self, f)
    }
}

impl<T: BlockingCanIo> CanFrameRx for T {
    type Error = T::Error;
    fn recv_frame_timeout(&mut self, timeout: Duration) -> Result<Option<CanFrame>, T::Error> {
        BlockingCanIo::recv_frame_timeout(self, timeout)
    }
}

/// Frame I/O that splits into independent transmit and receive halves.
pub trait SplitCanIo: BlockingCanIo {
    /// Transmit half.
    type Tx: CanFrameTx<Error = Self::Error> + Send + 'static;
    /// Receive half.
    type Rx: CanFrameRx<Error = Self::Error> + Send + 'static;
    /// Split.
    fn split(self) -> (Self::Tx, Self::Rx);
}

/// Datagram link over CAN: one id per direction (host-side, std).
#[derive(Debug)]
pub struct CanLink<IO> {
    io: IO,
    tx: TxState,
    rx: RxState,
}

#[derive(Debug)]
struct TxState {
    frag: Fragmenter,
    frames_tx: u64,
    send_timeout: Duration,
    clock: kiseki_time::Clock,
}

#[derive(Debug)]
struct RxState {
    rx_id: u32,
    reasm: Reassembler,
    stats: CanLinkStats,
    clock: kiseki_time::Clock,
}

/// Sending half of a [`CanLink`].
#[derive(Debug)]
pub struct CanLinkTx<T> {
    io: T,
    tx: TxState,
}

/// Receiving half of a [`CanLink`].
#[derive(Debug)]
pub struct CanLinkRx<R> {
    io: R,
    rx: RxState,
}

/// Default send timeout: how long a send retries a full transmit queue.
pub const SEND_TIMEOUT: Duration = Duration::from_millis(100);

/// Pause between retries of a full transmit queue.
pub const FULL_RETRY: Duration = Duration::from_micros(100);

impl<IO: CanFrameIo> CanLink<IO>
where
    IO::Error: std::fmt::Debug,
{
    /// Create a link sending on `tx_id` and receiving on `rx_id`, in real
    /// time.
    pub fn new(io: IO, tx_id: u32, rx_id: u32) -> Self {
        Self::with_clock(io, tx_id, rx_id, kiseki_time::Clock::real())
    }

    /// [`CanLink::new`] whose waits and timeouts use `clock` (a virtual
    /// clock for frame I/O in a virtual-time world, `vlink::VirtualCan`).
    pub fn with_clock(io: IO, tx_id: u32, rx_id: u32, clock: kiseki_time::Clock) -> Self {
        Self {
            io,
            tx: TxState {
                frag: Fragmenter::new(tx_id),
                frames_tx: 0,
                send_timeout: SEND_TIMEOUT,
                clock: clock.clone(),
            },
            rx: RxState {
                rx_id,
                reasm: Reassembler::new(),
                stats: CanLinkStats::default(),
                clock,
            },
        }
    }

    /// Statistics so far.
    pub fn stats(&self) -> CanLinkStats {
        CanLinkStats {
            frames_tx: self.tx.frames_tx,
            ..self.rx.stats
        }
    }

    /// Access the frame I/O.
    pub fn io(&self) -> &IO {
        &self.io
    }

    /// How long a send retries a full transmit queue (default
    /// [`SEND_TIMEOUT`]).
    pub fn set_send_timeout(&mut self, t: Duration) {
        self.tx.send_timeout = t;
    }
}

impl TxState {
    fn send<T: CanFrameTx>(&mut self, io: &mut T, msg: &[u8]) -> Result<(), CanLinkError<T::Error>>
    where
        T::Error: std::fmt::Debug,
    {
        let frames = self
            .frag
            .frames(msg)
            .map_err(|FrameError::TooLong| CanLinkError::TooLong)?;
        let deadline = self.clock.now() + self.send_timeout;
        for f in frames {
            loop {
                match io.try_send_frame(&f) {
                    Ok(()) => break,
                    Err(TrySendError::Io(e)) => return Err(CanLinkError::Io(e)),
                    // A full transmit queue drains at the bus rate (a
                    // frame is about 0.1 ms at 1 Mbit/s): wait a little
                    // instead of spinning (a spin would hog a core, worse
                    // under SCHED_FIFO).
                    Err(TrySendError::Full) if self.clock.now() < deadline => {
                        self.clock.sleep(FULL_RETRY)
                    }
                    Err(TrySendError::Full) => return Err(CanLinkError::TxTimeout),
                }
            }
            self.frames_tx += 1;
        }
        Ok(())
    }
}

impl RxState {
    fn take<E: std::fmt::Debug>(
        &mut self,
        f: &CanFrame,
        buf: &mut [u8],
    ) -> Result<Option<usize>, CanLinkError<E>> {
        if f.id != self.rx_id {
            self.stats.foreign += 1;
            return Ok(None);
        }
        self.stats.frames_rx += 1;
        let p = self.reasm.push(f);
        self.stats.loss_events += u64::from(p.lost);
        self.stats.duplicates += u64::from(p.duplicate);
        self.stats.malformed += u64::from(p.malformed);
        match p.complete {
            Some(n) => {
                let dst = buf.get_mut(..n).ok_or(CanLinkError::BufferTooSmall(n))?;
                dst.copy_from_slice(self.reasm.message());
                Ok(Some(n))
            }
            None => Ok(None),
        }
    }

    fn recv_timeout<R: CanFrameRx>(
        &mut self,
        io: &mut R,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, CanLinkError<R::Error>>
    where
        R::Error: std::fmt::Debug,
    {
        let deadline = self.clock.now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(self.clock.now());
            let Some(f) = io.recv_frame_timeout(left).map_err(CanLinkError::Io)? else {
                return Ok(None);
            };
            if let Some(n) = self.take(&f, buf)? {
                return Ok(Some(n));
            }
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
        self.tx.send(&mut self.io, msg)
    }

    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        while let Some(f) = self.io.try_recv_frame().map_err(CanLinkError::Io)? {
            if let Some(n) = self.rx.take(&f, buf)? {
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
    fn clock(&self) -> kiseki_time::Clock {
        self.rx.clock.clone()
    }

    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, Self::Error> {
        self.rx.recv_timeout(&mut self.io, buf, timeout)
    }
}

impl<IO: SplitCanIo> SplitLink for CanLink<IO>
where
    IO::Error: std::fmt::Debug,
{
    type Tx = CanLinkTx<IO::Tx>;
    type Rx = CanLinkRx<IO::Rx>;
    fn split(self) -> (Self::Tx, Self::Rx) {
        let (t, r) = self.io.split();
        (
            CanLinkTx { io: t, tx: self.tx },
            CanLinkRx { io: r, rx: self.rx },
        )
    }
}

impl<T: CanFrameTx> CanLinkTx<T> {
    /// Frames sent so far.
    pub fn frames_tx(&self) -> u64 {
        self.tx.frames_tx
    }
}

impl<R: CanFrameRx> CanLinkRx<R> {
    /// Receive statistics so far.
    pub fn stats(&self) -> CanLinkStats {
        self.rx.stats
    }
}

impl<T: CanFrameTx> LinkTx for CanLinkTx<T>
where
    T::Error: std::fmt::Debug,
{
    type Error = CanLinkError<T::Error>;
    fn send(&mut self, msg: &[u8]) -> Result<(), Self::Error> {
        self.tx.send(&mut self.io, msg)
    }
}

impl<R: CanFrameRx> LinkRx for CanLinkRx<R>
where
    R::Error: std::fmt::Debug,
{
    type Error = CanLinkError<R::Error>;
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, Self::Error> {
        self.rx.recv_timeout(&mut self.io, buf, timeout)
    }
}

impl<IO: crate::vlink::VirtualIo> crate::vlink::VirtualIo for CanLink<IO> {
    fn set_delivery_hook(&self, hook: crate::vlink::DeliveryHook) {
        self.io.set_delivery_hook(hook);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::can_pair;
    use std::time::Instant;

    #[test]
    fn split_halves_carry_datagrams_both_ways() {
        let (a, b) = can_pair();
        let la = CanLink::new(a, 0x100, 0x101);
        let mut lb = CanLink::new(b, 0x101, 0x100);
        let (mut tx, mut rx) = la.split();
        let msg: Vec<u8> = (0..200u8).collect();
        let reader = std::thread::spawn(move || {
            let mut buf = [0u8; MAX_MESSAGE];
            let n = rx
                .recv_timeout(&mut buf, Duration::from_secs(2))
                .unwrap()
                .unwrap();
            (buf[..n].to_vec(), rx.stats())
        });
        lb.send(&msg).unwrap();
        let (got, st) = reader.join().unwrap();
        assert_eq!(got, msg);
        assert_eq!(st.loss_events, 0);
        tx.send(b"hi").unwrap();
        let mut buf = [0u8; MAX_MESSAGE];
        let n = lb
            .recv_timeout(&mut buf, Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert_eq!(&buf[..n], b"hi");
        assert_eq!(tx.frames_tx(), 1);
    }

    /// Frame I/O with the semantics of a non-blocking socket polled with a
    /// timeout: frames become readable at their due time; a call waits at
    /// most its timeout, and a zero timeout never waits. Records the
    /// longest zero-timeout call.
    struct TimedIo {
        due: std::collections::VecDeque<(Instant, CanFrame)>,
        longest_zero: Duration,
    }
    impl CanFrameRx for TimedIo {
        type Error = ();
        fn recv_frame_timeout(&mut self, t: Duration) -> Result<Option<CanFrame>, ()> {
            let t0 = Instant::now();
            let r = match self.due.front() {
                Some((at, _)) if *at <= t0 + t => {
                    if *at > t0 {
                        std::thread::sleep(*at - t0);
                    }
                    self.due.pop_front().map(|(_, f)| f)
                }
                _ => {
                    std::thread::sleep(t);
                    None
                }
            };
            if t.is_zero() {
                self.longest_zero = self.longest_zero.max(t0.elapsed());
            }
            Ok(r)
        }
    }

    #[test]
    fn receive_deadline_holds_when_a_message_stops_mid_way() {
        // A 3-frame message whose first frame arrives at once and whose
        // rest never comes, then (much later) a complete small message.
        let mut frag = Fragmenter::new(0x101);
        let big: Vec<CanFrame> = frag.frames(&[7u8; 20]).unwrap().collect();
        let small: Vec<CanFrame> = frag.frames(b"x").unwrap().collect();
        let now = Instant::now();
        let mut due = std::collections::VecDeque::new();
        due.push_back((now, big[0]));
        due.push_back((now + Duration::from_millis(200), small[0]));
        let mut rx = CanLinkRx {
            io: TimedIo {
                due,
                longest_zero: Duration::ZERO,
            },
            rx: RxState {
                rx_id: 0x101,
                reasm: Reassembler::new(),
                stats: CanLinkStats::default(),
                clock: kiseki_time::Clock::real(),
            },
        };
        let mut buf = [0u8; MAX_MESSAGE];
        for _ in 0..5 {
            let t0 = Instant::now();
            assert_eq!(
                rx.recv_timeout(&mut buf, Duration::from_millis(2)).unwrap(),
                None
            );
            assert!(
                t0.elapsed() < Duration::from_millis(20),
                "{:?}",
                t0.elapsed()
            );
        }
        let t0 = Instant::now();
        assert_eq!(rx.recv_timeout(&mut buf, Duration::ZERO).unwrap(), None);
        assert!(t0.elapsed() < Duration::from_millis(5));
        assert!(rx.io.longest_zero < Duration::from_millis(5));
        let n = rx
            .recv_timeout(&mut buf, Duration::from_secs(1))
            .unwrap()
            .unwrap();
        assert_eq!(&buf[..n], b"x");
        assert_eq!(rx.stats().loss_events, 1);
    }
}
