// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A [`Link`] over a serial port (USB CDC-ACM, UART adapter) or a pty, using
//! the [`cobs`](crate::cobs) framing (host-side, std).
use crate::cobs::{self, Decoder, FrameError};
use crate::{BlockingLink, Link};
use serialport::SerialPort;
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

/// Largest message the host side of a serial link sends or accepts. A host
/// buffer size only: the effective limit is the smaller of this and the
/// device's `Capabilities::max_message`.
pub const SERIAL_MTU: usize = 4096;

/// Baud rate requested when opening a port. Ignored by USB CDC-ACM devices
/// (and by Bullet firmware), used by real UARTs. Never 1200: by convention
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
    /// Message longer than [`SERIAL_MTU`].
    #[error("message too long for the serial link")]
    TooLong,
    /// Receive buffer too small.
    #[error("receive buffer too small for {0} bytes")]
    BufferTooSmall(usize),
}

/// Counters kept by [`SerialLink`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SerialLinkStats {
    /// Frames sent.
    pub frames_tx: u64,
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

/// Datagram link over a byte stream.
pub struct SerialLink {
    port: Box<dyn SerialPort>,
    dec: Box<Decoder<DEC>>,
    rx: VecDeque<Vec<u8>>,
    tx: Vec<u8>,
    chunk: Vec<u8>,
    stats: SerialLinkStats,
}

impl std::fmt::Debug for SerialLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SerialLink")
            .field("port", &self.port.name())
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl SerialLink {
    /// Open the serial device at `path` (e.g. `/dev/ttyACM0`).
    pub fn open(path: &str) -> Result<Self, SerialLinkError> {
        let port = serialport::new(path, DEFAULT_BAUD)
            .timeout(Duration::from_millis(10))
            .open()?;
        Ok(Self::new(port))
    }

    /// Use an already open port (e.g. one side of a pty pair). Discards
    /// anything already buffered in the port.
    pub fn new(port: Box<dyn SerialPort>) -> Self {
        let _ = port.clear(serialport::ClearBuffer::All);
        Self {
            port,
            dec: Box::new(Decoder::new(SERIAL_MTU)),
            rx: VecDeque::new(),
            tx: vec![0; cobs::max_frame_len(SERIAL_MTU)],
            chunk: vec![0; 4096],
            stats: SerialLinkStats::default(),
        }
    }

    /// Statistics so far.
    pub fn stats(&self) -> SerialLinkStats {
        self.stats
    }

    /// Read what is available within `timeout` and decode it.
    fn fill(&mut self, timeout: Duration) -> Result<(), SerialLinkError> {
        // serialport treats a zero timeout as "poll once".
        self.port.set_timeout(timeout)?;
        let n = match self.port.read(&mut self.chunk) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => 0,
            Err(e) if e.kind() == ErrorKind::Interrupted => 0,
            Err(e) => return Err(e.into()),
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

impl Link for SerialLink {
    type Error = SerialLinkError;

    fn mtu(&self) -> usize {
        SERIAL_MTU
    }

    fn send(&mut self, msg: &[u8]) -> Result<(), SerialLinkError> {
        if msg.len() > SERIAL_MTU {
            return Err(SerialLinkError::TooLong);
        }
        let n = cobs::encode(msg, &mut self.tx).map_err(|_| SerialLinkError::TooLong)?;
        self.port.set_timeout(Duration::from_secs(1))?;
        self.port
            .write_all(self.tx.get(..n).unwrap_or(&[]))
            .and_then(|()| self.port.flush())?;
        self.stats.frames_tx += 1;
        Ok(())
    }

    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SerialLinkError> {
        if self.rx.is_empty() {
            self.fill(Duration::ZERO)?;
        }
        self.take(buf)
    }
}

impl BlockingLink for SerialLink {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (SerialLink, SerialLink) {
        let (m, s) = serialport::TTYPort::pair().unwrap();
        (SerialLink::new(Box::new(m)), SerialLink::new(Box::new(s)))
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
    fn garbage_before_a_frame_is_skipped() {
        let (m, s) = serialport::TTYPort::pair().unwrap();
        let mut raw: Box<dyn SerialPort> = Box::new(m);
        let mut b = SerialLink::new(Box::new(s));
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
}
