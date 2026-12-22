// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A [`Link`] over a serial port (USB CDC-ACM, UART adapter) or a pty, using
//! the [`cobs`](crate::cobs) framing (host-side, std).
//!
//! [`SerialLink`] splits ([`SplitLink`]) into a [`SerialTx`] and a
//! [`SerialRx`] on two descriptors of the same open port, so one thread can
//! block on receive while others send. The port is put in non-blocking mode,
//! so a write waits at most [`SerialTx::write_timeout`] even when the device
//! stops reading (a blocking tty write would wait for buffer space forever).
// A real-time transport: reads the system clock, sleeps and blocks for
// real (see kiseki_time; virtual-time links are in `vlink`).
#![allow(clippy::disallowed_methods)]
use crate::cobs::{self, Decoder, FrameError};
use crate::{BlockingLink, Link, LinkRx, LinkTx, SplitLink};
use serialport::{SerialPort, TTYPort};
use std::collections::VecDeque;
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// Largest message the host side of a serial link sends or accepts. A host
/// buffer size only: the effective limit is the smaller of this and the
/// device's `Capabilities::max_message`.
pub const SERIAL_MTU: usize = 4096;

/// Baud rate requested when opening a port. Ignored by USB CDC-ACM devices
/// (and by Kiseki firmware), used by real UARTs. Never 1200: by convention
/// opening a CDC-ACM port at 1200 baud asks the device to reboot into its
/// bootloader.
pub const DEFAULT_BAUD: u32 = 115_200;

/// Errors of [`SerialLink`].
#[derive(Debug, thiserror::Error)]
pub enum SerialLinkError {
    /// Opening or configuring the port failed.
    #[error("serial: {0}")]
    Serial(#[from] serialport::Error),
    /// Read or write failed.
    #[error("serial I/O: {0}")]
    Io(#[from] std::io::Error),
    /// Another process owns the device, or its lock cannot be taken
    /// (nothing was opened; [`crate::owner`]).
    #[error("{0}")]
    Owned(#[from] crate::owner::OwnershipError),
    /// Message longer than [`SERIAL_MTU`].
    #[error("message too long for the serial link")]
    TooLong,
    /// Receive buffer too small.
    #[error("receive buffer too small for {0} bytes")]
    BufferTooSmall(usize),
    /// The port took no more data within the write timeout; `written` bytes
    /// of the frame went out (the receiver drops the partial frame: every
    /// frame starts with a delimiter).
    #[error("serial write timed out after {written} bytes")]
    WriteTimeout {
        /// Bytes of the frame written.
        written: usize,
    },
}

/// Counters kept by [`SerialLink`] (each half keeps its own).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SerialLinkStats {
    /// Frames sent.
    pub frames_tx: u64,
    /// Writes that timed out.
    pub tx_timeouts: u64,
    /// Frames received intact.
    pub frames_rx: u64,
    /// Frames dropped: longer than the buffer.
    pub overflow: u64,
    /// Frames dropped: not valid COBS.
    pub malformed: u64,
    /// Frames dropped: CRC mismatch.
    pub crc: u64,
}

const DEC: usize = cobs::decoder_capacity(SERIAL_MTU);

/// Default [`SerialTx::write_timeout`].
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(1);

/// The byte stream under a [`SerialLink`].
enum Port {
    /// A serial port or a pty.
    Tty(TTYPort),
    /// One end of a stream socket pair (a device that is a process of this
    /// host, [`SerialLink::from_socket`]).
    Socket(UnixStream),
}

impl Port {
    fn name(&self) -> Option<String> {
        match self {
            Port::Tty(t) => t.name(),
            Port::Socket(_) => Some("socket".into()),
        }
    }

    fn try_clone(&self) -> Result<Port, SerialLinkError> {
        Ok(match self {
            Port::Tty(t) => Port::Tty(t.try_clone_native()?),
            Port::Socket(s) => Port::Socket(s.try_clone()?),
        })
    }

    /// Read what is there, waiting up to `timeout` for the first byte
    /// (a zero timeout: poll once). `TimedOut` when nothing came.
    fn read_within(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, SerialLinkError> {
        match self {
            Port::Tty(t) => {
                // serialport treats a zero timeout as "poll once".
                t.set_timeout(timeout)?;
                Ok(t.read(buf)?)
            }
            Port::Socket(s) => {
                let mut pfd = [nix::poll::PollFd::new(
                    s.as_raw_fd(),
                    nix::poll::PollFlags::POLLIN,
                )];
                // Whole ms, rounded up: never a spin on the last one.
                let ms = timeout.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32;
                match nix::poll::poll(&mut pfd, ms).map_err(std::io::Error::from)? {
                    0 => Err(std::io::Error::from(ErrorKind::TimedOut).into()),
                    _ => Ok(s.read(buf)?),
                }
            }
        }
    }
}

impl AsRawFd for Port {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        match self {
            Port::Tty(t) => t.as_raw_fd(),
            Port::Socket(s) => s.as_raw_fd(),
        }
    }
}

/// Datagram link over a byte stream.
pub struct SerialLink {
    tx: SerialTx,
    rx: SerialRx,
}

/// Sending half of a [`SerialLink`].
pub struct SerialTx {
    port: Port,
    buf: Vec<u8>,
    frames_tx: u64,
    tx_timeouts: u64,
    /// Longest a send waits for the port to take the frame.
    pub write_timeout: Duration,
    /// The device locks (node and USB identity), held while either half
    /// is alive.
    _owner: Vec<crate::owner::Ownership>,
}

/// Receiving half of a [`SerialLink`].
pub struct SerialRx {
    port: Port,
    dec: Box<Decoder<DEC>>,
    rx: VecDeque<Vec<u8>>,
    chunk: Vec<u8>,
    stats: SerialLinkStats,
    _owner: Vec<crate::owner::Ownership>,
}

impl std::fmt::Debug for SerialLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SerialLink")
            .field("port", &self.rx.port.name())
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SerialTx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SerialTx")
            .field("port", &self.port.name())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SerialRx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SerialRx")
            .field("port", &self.port.name())
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl SerialLink {
    /// Open the serial device at `path` (e.g. `/dev/ttyACM0`). Claims the
    /// device first ([`crate::owner::claim_serial`]: the node and the USB
    /// identity of the board behind it): if another process owns either,
    /// fails with [`SerialLinkError::Owned`] without opening it. After the
    /// open, the opened node must be the one claimed, with the same USB
    /// identity ([`crate::owner::claim_and_open`]: a board re-plugged in
    /// between is closed without a byte written and the claim retried).
    /// The link holds the claim until both halves are dropped.
    pub fn open(path: &str) -> Result<Self, SerialLinkError> {
        Self::open_at(path, DEFAULT_BAUD)
    }

    /// [`SerialLink::open`] at `baud`: a UART link runs at the rate its
    /// firmware was built with (the printer config's `baud=`); 8 data
    /// bits, no parity, one stop bit, no flow control. Never 1200 on a
    /// USB device (the bootloader touch, see [`DEFAULT_BAUD`]).
    pub fn open_at(path: &str, baud: u32) -> Result<Self, SerialLinkError> {
        let (owner, port) = crate::owner::claim_and_open(
            path,
            &crate::owner::lock_dir(),
            &crate::owner::identity_roots(),
            |p| -> Result<_, SerialLinkError> {
                let port = serialport::new(p, baud)
                    .data_bits(serialport::DataBits::Eight)
                    .parity(serialport::Parity::None)
                    .stop_bits(serialport::StopBits::One)
                    .flow_control(serialport::FlowControl::None)
                    .timeout(Duration::from_millis(10))
                    .open_native()?;
                let key = crate::owner::NodeKey::of_fd(port.as_raw_fd())?;
                Ok((port, key))
            },
        )?;
        let mut l = Self::new(port)?;
        l.tx._owner = owner.clone();
        l.rx._owner = owner;
        Ok(l)
    }

    /// The rate the port's driver reports it runs at (termios read back
    /// after the open: a UART driver that rounds its divisor may report
    /// the rate it set); `None` if it cannot be read.
    pub fn baud_rate(&self) -> Option<u32> {
        match &self.rx.port {
            Port::Tty(t) => t.baud_rate().ok(),
            Port::Socket(_) => None,
        }
    }

    /// Use an already open port (e.g. one side of a pty pair). Discards
    /// anything already buffered in the port and switches it to
    /// non-blocking mode.
    pub fn new(port: TTYPort) -> Result<Self, SerialLinkError> {
        let _ = port.clear(serialport::ClearBuffer::All);
        Self::over(Port::Tty(port))
    }

    /// The link over one end of a stream socket pair: a device that is a
    /// process of this host (`kiseki-linux`). The other end closing ends
    /// the link with an error, as an unplugged port does.
    pub fn from_socket(socket: UnixStream) -> Result<Self, SerialLinkError> {
        Self::over(Port::Socket(socket))
    }

    fn over(port: Port) -> Result<Self, SerialLinkError> {
        // O_NONBLOCK is a property of the open file, shared by both halves:
        // reads still wait in poll (serialport's timeout), and writes return
        // what fits instead of blocking.
        let fd = port.as_raw_fd();
        let fl =
            nix::fcntl::fcntl(fd, nix::fcntl::FcntlArg::F_GETFL).map_err(std::io::Error::from)?;
        let fl = nix::fcntl::OFlag::from_bits_truncate(fl) | nix::fcntl::OFlag::O_NONBLOCK;
        nix::fcntl::fcntl(fd, nix::fcntl::FcntlArg::F_SETFL(fl)).map_err(std::io::Error::from)?;
        let txp = port.try_clone()?;
        Ok(Self {
            tx: SerialTx {
                port: txp,
                buf: vec![0; cobs::max_frame_len(SERIAL_MTU)],
                frames_tx: 0,
                tx_timeouts: 0,
                write_timeout: WRITE_TIMEOUT,
                _owner: Vec::new(),
            },
            rx: SerialRx {
                port,
                dec: Box::new(Decoder::new(SERIAL_MTU)),
                rx: VecDeque::new(),
                chunk: vec![0; 4096],
                stats: SerialLinkStats::default(),
                _owner: Vec::new(),
            },
        })
    }

    /// Statistics so far.
    pub fn stats(&self) -> SerialLinkStats {
        SerialLinkStats {
            frames_tx: self.tx.frames_tx,
            tx_timeouts: self.tx.tx_timeouts,
            ..self.rx.stats
        }
    }

    /// Longest a send waits for the port (default [`WRITE_TIMEOUT`]).
    pub fn set_write_timeout(&mut self, t: Duration) {
        self.tx.write_timeout = t;
    }
}

impl SerialTx {
    /// Frames sent and writes timed out so far.
    pub fn stats(&self) -> SerialLinkStats {
        SerialLinkStats {
            frames_tx: self.frames_tx,
            tx_timeouts: self.tx_timeouts,
            ..SerialLinkStats::default()
        }
    }
}

impl LinkTx for SerialTx {
    type Error = SerialLinkError;

    fn tx_timeouts(&self) -> Option<u64> {
        Some(self.tx_timeouts)
    }

    fn send(&mut self, msg: &[u8]) -> Result<(), SerialLinkError> {
        if msg.len() > SERIAL_MTU {
            return Err(SerialLinkError::TooLong);
        }
        let n = cobs::encode(msg, &mut self.buf).map_err(|_| SerialLinkError::TooLong)?;
        let frame = self.buf.get(..n).unwrap_or(&[]);
        let deadline = Instant::now() + self.write_timeout;
        let fd = self.port.as_raw_fd();
        let mut done = 0;
        while let Some(rest) = frame.get(done..).filter(|r| !r.is_empty()) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.tx_timeouts += 1;
                return Err(SerialLinkError::WriteTimeout { written: done });
            }
            // Write first: serialport's `write` polls POLLOUT before every
            // write, and with cdc-acm that poll waits for the previous URB
            // to complete, serialising writes. The fd is non-blocking, so a
            // write takes what fits; only when it takes nothing is there
            // a wait for room, bounded by the deadline.
            match nix::unistd::write(fd, rest) {
                Ok(k) if k > 0 => done += k,
                Err(nix::errno::Errno::EINTR) => {}
                // `Ok(0)` for a non-empty buffer is treated like EAGAIN, so
                // it waits for room instead of spinning.
                Ok(_) | Err(nix::errno::Errno::EAGAIN) => {
                    let ms = left.as_millis().min(i32::MAX as u128) as i32;
                    let mut pfd = [nix::poll::PollFd::new(fd, nix::poll::PollFlags::POLLOUT)];
                    match nix::poll::poll(&mut pfd, ms.max(1)) {
                        Ok(_) | Err(nix::errno::Errno::EINTR) => {}
                        Err(e) => return Err(std::io::Error::from(e).into()),
                    }
                }
                Err(e) => return Err(std::io::Error::from(e).into()),
            }
        }
        // No flush: tcdrain would wait for the device to take the bytes,
        // unbounded on a stalled device, and the data is already queued.
        self.frames_tx += 1;
        Ok(())
    }
}

impl SerialRx {
    /// Receive statistics so far.
    pub fn stats(&self) -> SerialLinkStats {
        self.stats
    }

    /// Read what is available within `timeout` and decode it.
    fn fill(&mut self, timeout: Duration) -> Result<(), SerialLinkError> {
        let n = match self.port.read_within(&mut self.chunk, timeout) {
            Ok(0) => {
                return Err(std::io::Error::from(ErrorKind::UnexpectedEof).into());
            }
            Ok(n) => n,
            Err(SerialLinkError::Io(e))
                if matches!(
                    e.kind(),
                    ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
                ) =>
            {
                0
            }
            Err(e) => return Err(e),
        };
        for &b in self.chunk.get(..n).unwrap_or(&[]) {
            match self.dec.push(b) {
                Some(Ok(m)) => {
                    self.stats.frames_rx += 1;
                    self.rx.push_back(m.to_vec());
                }
                Some(Err(FrameError::Overflow)) => self.stats.overflow += 1,
                Some(Err(FrameError::Malformed)) => self.stats.malformed += 1,
                Some(Err(FrameError::Crc)) => self.stats.crc += 1,
                None => {}
            }
        }
        Ok(())
    }

    fn take(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SerialLinkError> {
        let Some(m) = self.rx.pop_front() else {
            return Ok(None);
        };
        let dst = buf
            .get_mut(..m.len())
            .ok_or(SerialLinkError::BufferTooSmall(m.len()))?;
        dst.copy_from_slice(&m);
        Ok(Some(m.len()))
    }
}

impl LinkRx for SerialRx {
    type Error = SerialLinkError;

    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, SerialLinkError> {
        let deadline = Instant::now() + timeout;
        loop {
            if !self.rx.is_empty() {
                return self.take(buf);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            self.fill(left)?;
            if self.rx.is_empty() && left.is_zero() {
                return Ok(None);
            }
        }
    }
}

impl Link for SerialLink {
    type Error = SerialLinkError;

    fn mtu(&self) -> usize {
        SERIAL_MTU
    }

    fn send(&mut self, msg: &[u8]) -> Result<(), SerialLinkError> {
        self.tx.send(msg)
    }

    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SerialLinkError> {
        self.rx.recv_timeout(buf, Duration::ZERO)
    }
}

impl BlockingLink for SerialLink {
    fn recv_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<Option<usize>, SerialLinkError> {
        self.rx.recv_timeout(buf, timeout)
    }
}

impl SplitLink for SerialLink {
    type Tx = SerialTx;
    type Rx = SerialRx;
    fn split(self) -> (SerialTx, SerialRx) {
        (self.tx, self.rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn pair() -> (SerialLink, SerialLink) {
        let (m, s) = serialport::TTYPort::pair().unwrap();
        (SerialLink::new(m).unwrap(), SerialLink::new(s).unwrap())
    }

    #[test]
    fn datagrams_cross_a_pty_both_ways() {
        let (mut a, mut b) = pair();
        let mut buf = vec![0u8; SERIAL_MTU];
        let big: Vec<u8> = (0..SERIAL_MTU).map(|i| (i % 7) as u8).collect();
        for m in [&b"hello"[..], &[0, 0, 0], &[], &big] {
            a.send(m).unwrap();
            let n = b
                .recv_timeout(&mut buf, Duration::from_secs(2))
                .unwrap()
                .unwrap();
            assert_eq!(&buf[..n], m);
        }
        b.send(b"back").unwrap();
        let n = a
            .recv_timeout(&mut buf, Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert_eq!(&buf[..n], b"back");
        assert_eq!(
            b.recv_timeout(&mut buf, Duration::from_millis(20)).unwrap(),
            None
        );
        assert!(a.send(&vec![1; SERIAL_MTU + 1]).is_err());
    }

    #[test]
    fn a_socket_pair_carries_datagrams_and_its_end_is_an_error() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut a = SerialLink::from_socket(a).unwrap();
        let mut b = SerialLink::from_socket(b).unwrap();
        let mut buf = vec![0u8; SERIAL_MTU];
        assert_eq!(
            b.recv_timeout(&mut buf, Duration::from_millis(5)).unwrap(),
            None
        );
        for m in [&b"hello"[..], &[0, 0, 0], &[7; SERIAL_MTU]] {
            a.send(m).unwrap();
            let n = b
                .recv_timeout(&mut buf, Duration::from_secs(2))
                .unwrap()
                .unwrap();
            assert_eq!(&buf[..n], m);
        }
        assert_eq!(a.baud_rate(), None);
        // The peer is gone: both directions say so, none waits.
        a.send(b"last").unwrap();
        drop(a);
        assert_eq!(
            b.recv_timeout(&mut buf, Duration::from_secs(2)).unwrap(),
            Some(4)
        );
        assert!(b.recv_timeout(&mut buf, Duration::from_secs(2)).is_err());
        assert!(b.send(b"x").is_err());
    }

    /// A child process inherits none of an open link's descriptors: the
    /// daemon starts plugins and `ks-fw` while it holds the port.
    #[test]
    fn an_open_port_is_not_inherited() {
        let inheritable = || {
            let all = std::fs::read_dir("/proc/self/fdinfo").unwrap();
            all.filter_map(|f| std::fs::read_to_string(f.unwrap().path()).ok())
                .filter(|t| {
                    let flags = t.lines().find_map(|l| l.strip_prefix("flags:")).unwrap();
                    u32::from_str_radix(flags.trim(), 8).unwrap() & 0o2_000_000 == 0
                })
                .count()
        };
        let (_m, s) = serialport::TTYPort::pair().unwrap();
        let name = serialport::SerialPort::name(&s).unwrap();
        drop(s);
        let before = inheritable();
        let link = SerialLink::open(&name).unwrap();
        assert_eq!(inheritable(), before);
        drop(link);
    }

    /// A UART device's port opens at the link's baud rate (a pty takes
    /// any rate; the line settings are read back from the open port).
    #[test]
    fn open_at_sets_the_baud_rate() {
        let (m, s) = serialport::TTYPort::pair().unwrap();
        let path = s.name().unwrap();
        drop(s);
        let mut a = SerialLink::new(m).unwrap();
        let mut b = SerialLink::open_at(&path, 250_000).unwrap();
        let Port::Tty(port) = &b.rx.port else {
            panic!("a tty");
        };
        assert_eq!(port.baud_rate().unwrap(), 250_000);
        assert_eq!(b.baud_rate(), Some(250_000));
        assert_eq!(port.parity().unwrap(), serialport::Parity::None);
        assert_eq!(port.flow_control().unwrap(), serialport::FlowControl::None);
        a.send(b"at 250000").unwrap();
        let mut buf = [0u8; 64];
        let n = b
            .recv_timeout(&mut buf, Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert_eq!(&buf[..n], b"at 250000");
    }

    #[test]
    fn garbage_before_a_frame_is_skipped() {
        let (m, s) = serialport::TTYPort::pair().unwrap();
        let mut raw: Box<dyn SerialPort> = Box::new(m);
        let mut b = SerialLink::new(s).unwrap();
        raw.write_all(&[1, 2, 3, 0, 9, 9, 9]).unwrap();
        let mut f = vec![0u8; 64];
        let n = cobs::encode(b"x", &mut f).unwrap();
        raw.write_all(&f[..n]).unwrap();
        let mut buf = [0u8; 64];
        let n = b
            .recv_timeout(&mut buf, Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert_eq!(&buf[..n], b"x");
        assert!(b.stats().malformed + b.stats().crc >= 1);
    }

    #[test]
    fn halves_work_from_two_threads() {
        let (a, mut b) = pair();
        let (mut tx, mut rx) = a.split();
        let reader = std::thread::spawn(move || {
            let mut buf = vec![0u8; SERIAL_MTU];
            let mut got = Vec::new();
            while got.len() < 50 {
                if let Some(n) = rx.recv_timeout(&mut buf, Duration::from_secs(2)).unwrap() {
                    got.push(buf[..n].to_vec());
                }
            }
            got
        });
        let mut buf = vec![0u8; 64];
        for i in 0..50u8 {
            b.send(&[i; 10]).unwrap();
            tx.send(&[i]).unwrap();
            let n = b
                .recv_timeout(&mut buf, Duration::from_secs(2))
                .unwrap()
                .unwrap();
            assert_eq!(&buf[..n], &[i]);
        }
        let got = reader.join().unwrap();
        assert!(got.iter().enumerate().all(|(i, m)| m == &[i as u8; 10]));
    }

    #[test]
    fn write_to_a_peer_that_stops_reading_times_out() {
        let (mut a, b) = pair();
        a.set_write_timeout(Duration::from_millis(50));
        let big = vec![7u8; SERIAL_MTU];
        let t0 = Instant::now();
        let mut err = None;
        for _ in 0..1000 {
            if let Err(e) = a.send(&big) {
                err = Some(e);
                break;
            }
        }
        let e = err.expect("the pty buffer never filled");
        assert!(matches!(e, SerialLinkError::WriteTimeout { .. }), "{e:?}");
        assert!(t0.elapsed() < Duration::from_secs(5));
        assert_eq!(a.stats().tx_timeouts, 1);
        let mut enc = vec![0u8; 2 * SERIAL_MTU];
        let frame_len = cobs::encode(&big, &mut enc).unwrap();
        assert!(
            matches!(e, SerialLinkError::WriteTimeout { written } if written < frame_len),
            "{e:?} (frame {frame_len} bytes)"
        );
        // The peer drains; a partial frame is dropped, the next one arrives.
        let (mut tx, _rx) = a.split();
        let mut b = b;
        let mut buf = vec![0u8; SERIAL_MTU];
        let drain = std::thread::spawn(move || {
            let mut last = Vec::new();
            while let Ok(Some(n)) = b.recv_timeout(&mut buf, Duration::from_millis(300)) {
                last = buf[..n].to_vec();
            }
            last
        });
        tx.write_timeout = Duration::from_secs(5);
        tx.send(b"after").unwrap();
        assert_eq!(drain.join().unwrap(), b"after");
    }

    /// Read everything the peer sent into frames, until quiet for `quiet`.
    fn drain_frames(b: &mut SerialLink, quiet: Duration) -> Vec<Vec<u8>> {
        let mut buf = vec![0u8; SERIAL_MTU];
        let mut got = Vec::new();
        while let Ok(Some(n)) = b.recv_timeout(&mut buf, quiet) {
            got.push(buf[..n].to_vec());
        }
        got
    }

    #[test]
    fn many_small_frames_go_out_back_to_back() {
        let (mut a, mut b) = pair();
        // Well under the pty buffer: no send may wait for the reader.
        let t0 = Instant::now();
        for i in 0..100u8 {
            a.send(&[i; 8]).unwrap();
        }
        assert!(t0.elapsed() < Duration::from_millis(500));
        assert_eq!(a.stats().frames_tx, 100);
        let got = drain_frames(&mut b, Duration::from_millis(1000));
        assert_eq!(got.len(), 100);
        assert!(got.iter().enumerate().all(|(i, m)| m == &[i as u8; 8]));
    }

    #[test]
    fn a_full_buffer_waits_then_completes_in_order() {
        let (mut a, mut b) = pair();
        a.set_write_timeout(Duration::from_secs(10));
        let total = 200usize;
        let reader = std::thread::spawn(move || {
            // Start late, so the writer meets a full buffer first.
            std::thread::sleep(Duration::from_millis(200));
            let mut got = Vec::new();
            let mut buf = vec![0u8; SERIAL_MTU];
            while got.len() < total {
                if let Some(n) = b.recv_timeout(&mut buf, Duration::from_secs(5)).unwrap() {
                    got.push(buf[..n].to_vec());
                } else {
                    break;
                }
            }
            got
        });
        for i in 0..total {
            let mut m = vec![(i % 251) as u8; 1000];
            m[0] = (i / 251) as u8 + 1;
            a.send(&m).unwrap();
        }
        let got = reader.join().unwrap();
        assert_eq!(got.len(), total);
        for (i, m) in got.iter().enumerate() {
            assert_eq!(m.len(), 1000);
            assert_eq!(m[1], (i % 251) as u8);
        }
        assert_eq!(a.stats().tx_timeouts, 0);
    }
}
