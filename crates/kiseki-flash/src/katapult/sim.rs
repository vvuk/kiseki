// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated Katapult for tests: the bootloader's side of the flash
//! protocol as a byte-in/byte-out state machine ([`SimKatapult`]), and an
//! in-memory [`Port`] to it in virtual time with fault injection
//! ([`SimPort`]). The pty tests run the same machine behind a pty.
//!
//! Behaviour, from `docs/katapult-interface.md` (no Katapult code read):
//! the receiver resynchronises at the next `0x01` after any bad frame; the
//! first bad frame is answered with one NACK, further bad frames get no
//! reply until a valid frame has arrived; a corrupted length makes it wait
//! for that many bytes. Flash: the application area is never erased as a
//! whole; blocks are gathered into a page buffer, and a page is erased just
//! before it is written (when a block of another page arrives, or at EOF).
//! The first block must be at the application start.

use super::client::Port;
use super::proto::{self, ConnectInfo, Scan, Scanner};
use kiseki_time::Clock;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// The bootloader.
#[derive(Clone, Debug)]
pub struct SimKatapult {
    /// What CONNECT reports.
    pub info: ConnectInfo,
    /// Flash from `info.app_start`.
    pub flash: Vec<u8>,
    /// Page size (erase unit).
    pub page: usize,
    /// Fault: REQUEST_BLOCK at this address returns one byte flipped.
    pub wrong_read_back: Option<u32>,
    /// Fault: the next this many commands get BUSY.
    pub busy: u32,
    /// Reply layouts (the assumed ones by default; others to test what
    /// the client does when an assumption is wrong).
    pub layout: SimLayout,
    /// SEND_BLOCK of a block already written in this session gets the
    /// error reply (open question 5's unfavourable answer).
    pub refuse_rewrite: bool,
    /// REQUEST_BLOCK returns a RAM copy of the blocks received in this
    /// session (zeros elsewhere) instead of the flash (open question 4's
    /// unfavourable answer).
    pub read_buffer: bool,
    /// Every SEND_BLOCK address received well formed, in order.
    pub block_addrs: Vec<u32>,
    received: BTreeSet<u32>,
    ram: std::collections::BTreeMap<u32, Vec<u8>>,
    scanner: Scanner,
    nack_armed: bool,
    /// The page being gathered: (page index, its bytes).
    page_buf: Option<(usize, Vec<u8>)>,
    /// Pages erased (and written) in this session.
    pub erased: BTreeSet<usize>,
    /// Pages written in this session.
    pub pages_written: u32,
    started: bool,
    /// COMPLETE was acknowledged: the application starts.
    pub completed: bool,
    /// Commands received well formed (log).
    pub commands: Vec<u8>,
    /// Bad frames seen.
    pub bad_frames: u32,
    /// NACKs sent.
    pub nacks: u32,
    /// GET_CANBUS_ID's UUID (Katapult on CAN); `None`: the command gets
    /// the error reply (a USB build).
    pub canbus_id: Option<[u8; 6]>,
}

impl SimKatapult {
    /// A bootloader with `flash_len` bytes of application area holding
    /// `old` (the rest 0xFF).
    pub fn new(info: ConnectInfo, flash_len: usize, page: usize, old: &[u8]) -> Self {
        let mut flash = vec![0xFF; flash_len];
        flash[..old.len()].copy_from_slice(old);
        SimKatapult {
            info,
            flash,
            page,
            wrong_read_back: None,
            busy: 0,
            layout: SimLayout::default(),
            refuse_rewrite: false,
            read_buffer: false,
            block_addrs: Vec::new(),
            received: BTreeSet::new(),
            ram: std::collections::BTreeMap::new(),
            scanner: Scanner::new(),
            nack_armed: true,
            page_buf: None,
            erased: BTreeSet::new(),
            pages_written: 0,
            started: false,
            completed: false,
            commands: Vec::new(),
            bad_frames: 0,
            nacks: 0,
            canbus_id: None,
        }
    }

    /// The SKR's Katapult as assumed here: G0B1, application at
    /// `0x0800_2000`, 64-byte blocks, 2 KiB pages, 504 KiB of application.
    pub fn skr(old: &[u8]) -> Self {
        Self::new(
            ConnectInfo {
                protocol: 0x0001_0000,
                app_start: 0x0800_2000,
                block_size: 64,
                mcu: "stm32g0b1xx".into(),
                version: "sim".into(),
            },
            504 * 1024,
            2048,
            old,
        )
    }

    /// Resynchronise as the discarding reading of the rule does (see
    /// [`Scanner::discarding`]).
    pub fn discard_swallowed(&mut self) {
        self.scanner = Scanner::discarding();
    }

    fn flush(&mut self) {
        if let Some((p, data)) = self.page_buf.take() {
            // Erase just before writing, then program.
            let at = p * self.page;
            self.flash[at..at + self.page].fill(0xFF);
            self.erased.insert(p);
            self.flash[at..at + self.page].copy_from_slice(&data);
            self.pages_written += 1;
        }
    }

    fn ack(cmd: u8, results: &[u8]) -> Vec<u8> {
        let mut p = u32::from(cmd).to_le_bytes().to_vec();
        p.extend_from_slice(results);
        proto::encode(proto::ACK, &p).unwrap_or_default()
    }

    fn error() -> Vec<u8> {
        proto::encode(proto::ERROR, &[]).unwrap_or_default()
    }

    fn command(&mut self, f: &proto::Frame) -> Vec<u8> {
        self.commands.push(f.kind);
        if self.busy > 0 {
            self.busy -= 1;
            return proto::encode(proto::BUSY, &[]).unwrap_or_default();
        }
        let start = self.info.app_start;
        let bs = self.info.block_size as usize;
        let offset = |a: u32| -> Option<usize> {
            let o = a.checked_sub(start)? as usize;
            // A block past the flash, or one that crosses a page (this
            // simulation buffers one page at a time), gets the error reply.
            let page = self.page;
            (o.is_multiple_of(bs) && o + bs <= self.flash.len() && o % page + bs <= page)
                .then_some(o)
        };
        match f.kind {
            proto::CONNECT => Self::ack(proto::CONNECT, &self.info.encode()),
            proto::SEND_BLOCK => {
                let Some(addr) = proto::word(&f.payload, 0) else {
                    return Self::error();
                };
                let data = &f.payload[4..];
                let Some(o) = offset(addr) else {
                    return Self::error();
                };
                if data.len() != bs || (!self.started && addr != start) {
                    return Self::error();
                }
                self.block_addrs.push(addr);
                if !self.received.insert(addr) && self.refuse_rewrite {
                    return Self::error();
                }
                self.ram.insert(addr, data.to_vec());
                self.started = true;
                let p = o / self.page;
                if self.page_buf.as_ref().is_some_and(|(q, _)| *q != p) {
                    self.flush();
                }
                let page = self.page;
                let at = p * page;
                let (_, buf) = self.page_buf.get_or_insert_with(|| {
                    // A page written in this session keeps what it has;
                    // an untouched one starts erased.
                    let mut b = vec![0xFF; page];
                    if self.erased.contains(&p) {
                        b.copy_from_slice(&self.flash[at..at + page]);
                    }
                    (p, b)
                });
                buf[o - at..o - at + bs].copy_from_slice(data);
                if self.layout.send_ack_addr {
                    Self::ack(proto::SEND_BLOCK, &addr.to_le_bytes())
                } else {
                    Self::ack(proto::SEND_BLOCK, &[])
                }
            }
            proto::EOF => {
                self.flush();
                if self.layout.eof_count {
                    Self::ack(proto::EOF, &self.pages_written.to_le_bytes())
                } else {
                    Self::ack(proto::EOF, &[])
                }
            }
            proto::REQUEST_BLOCK => {
                let Some(addr) = proto::word(&f.payload, 0) else {
                    return Self::error();
                };
                let Some(o) = offset(addr) else {
                    return Self::error();
                };
                let mut r = if self.layout.request_ack_addr {
                    addr.to_le_bytes().to_vec()
                } else {
                    Vec::new()
                };
                let mut d = if self.read_buffer {
                    self.ram.get(&addr).cloned().unwrap_or_else(|| vec![0; bs])
                } else {
                    self.flash[o..o + bs].to_vec()
                };
                if self.wrong_read_back == Some(addr) {
                    d[0] ^= 0x5A;
                }
                r.extend_from_slice(&d);
                r.resize(r.len() + self.layout.request_extra, 0);
                Self::ack(proto::REQUEST_BLOCK, &r)
            }
            proto::GET_CANBUS_ID => match self.canbus_id {
                Some(u) => {
                    let mut r = u.to_vec();
                    r.extend([0, 0]);
                    Self::ack(proto::GET_CANBUS_ID, &r)
                }
                None => Self::error(),
            },
            proto::COMPLETE => {
                self.flush();
                self.completed = true;
                Self::ack(proto::COMPLETE, &[])
            }
            _ => Self::error(),
        }
    }

    /// Bytes from the host; the bytes it answers.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        if self.completed {
            // Gone into the application.
            return out;
        }
        self.scanner.push(bytes);
        while let Some(s) = self.scanner.next_frame() {
            match s {
                Scan::Bad => {
                    self.bad_frames += 1;
                    if self.nack_armed {
                        self.nack_armed = false;
                        self.nacks += 1;
                        out.extend(proto::encode(proto::NACK, &[]).unwrap_or_default());
                    }
                }
                Scan::Frame(f) => {
                    self.nack_armed = true;
                    out.extend(self.command(&f));
                    if self.completed {
                        break;
                    }
                }
            }
        }
        out
    }

    /// The application area's first `len` bytes.
    pub fn image(&self, len: usize) -> &[u8] {
        &self.flash[..len]
    }
}

/// Reply layouts of the simulated bootloader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimLayout {
    /// SEND_BLOCK's ACK carries the address after the echo.
    pub send_ack_addr: bool,
    /// REQUEST_BLOCK's ACK carries the address before the data.
    pub request_ack_addr: bool,
    /// Extra bytes after REQUEST_BLOCK's data (a multiple of 4).
    pub request_extra: usize,
    /// EOF's ACK carries the page count.
    pub eof_count: bool,
}

impl Default for SimLayout {
    fn default() -> Self {
        SimLayout {
            send_ack_addr: true,
            request_ack_addr: true,
            request_extra: 0,
            eof_count: true,
        }
    }
}

/// A fault on the link, keyed by the index of the host's frame (0-based:
/// every `send`, resends included) or of the bootloader's reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The host's frame `n` is lost.
    DropSend(u32),
    /// One payload/CRC byte of the host's frame `n` is flipped.
    CorruptSend(u32),
    /// The length byte of the host's frame `n` becomes 30 words (the
    /// bootloader then waits for 128 bytes).
    LongLength(u32),
    /// Only the first half of the host's frame `n` arrives.
    TruncateSend(u32),
    /// The reply to the host's frame `n` is lost.
    DropReply(u32),
    /// The reply to the host's frame `n` has a byte flipped.
    CorruptReply(u32),
    /// The reply to the host's frame `n` arrives after this delay.
    DelayReply(u32, Duration),
    /// The reply to the host's frame `n` arrives twice.
    DuplicateReply(u32),
    /// From the host's frame `n` on, nothing arrives either way (a cut
    /// cable).
    CutOff(u32),
}

/// An in-memory port to a [`SimKatapult`] in virtual time.
pub struct SimPort {
    /// The bootloader.
    pub dev: SimKatapult,
    clock: Clock,
    /// Faults to inject.
    pub faults: Vec<Fault>,
    sends: u32,
    /// Bytes on their way to the host: (arrival, bytes).
    inbox: Vec<(Instant, Vec<u8>)>,
    /// Latency of every reply.
    pub latency: Duration,
}

impl SimPort {
    /// A port to `dev`.
    pub fn new(dev: SimKatapult, clock: Clock) -> Self {
        SimPort {
            dev,
            clock,
            faults: Vec::new(),
            sends: 0,
            inbox: Vec::new(),
            latency: Duration::from_millis(1),
        }
    }

    /// Host frames sent so far.
    pub fn sends(&self) -> u32 {
        self.sends
    }

    fn has(&self, f: &Fault) -> bool {
        self.faults.contains(f)
    }
}

impl Port for SimPort {
    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        let n = self.sends;
        self.sends += 1;
        let cut = self
            .faults
            .iter()
            .any(|f| matches!(f, Fault::CutOff(k) if n >= *k));
        if cut || self.has(&Fault::DropSend(n)) {
            return Ok(());
        }
        let mut b = bytes.to_vec();
        if self.has(&Fault::CorruptSend(n)) && b.len() > 4 {
            let i = b.len() - 4;
            b[i] ^= 0xFF;
        }
        if self.has(&Fault::LongLength(n)) {
            b[3] = 30;
        }
        if self.has(&Fault::TruncateSend(n)) {
            b.truncate(b.len() / 2);
        }
        let mut reply = self.dev.feed(&b);
        if reply.is_empty() || self.has(&Fault::DropReply(n)) {
            return Ok(());
        }
        if self.has(&Fault::CorruptReply(n)) {
            let i = reply.len() - 4;
            reply[i] ^= 0xFF;
        }
        let delay = self
            .faults
            .iter()
            .find_map(|f| match f {
                Fault::DelayReply(k, d) if *k == n => Some(*d),
                _ => None,
            })
            .unwrap_or(Duration::ZERO);
        let at = self.clock.now() + self.latency + delay;
        if self.has(&Fault::DuplicateReply(n)) {
            self.inbox.push((at + self.latency, reply.clone()));
        }
        self.inbox.push((at, reply));
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String> {
        let end = self.clock.now() + wait;
        let first = self
            .inbox
            .iter()
            .enumerate()
            .min_by_key(|(_, (t, _))| *t)
            .map(|(i, (t, _))| (i, *t));
        match first {
            Some((i, t)) if t <= end => {
                self.clock.sleep_until(t);
                let (_, mut bytes) = self.inbox.remove(i);
                let n = bytes.len().min(buf.len());
                buf[..n].copy_from_slice(&bytes[..n]);
                if n < bytes.len() {
                    let rest = bytes.split_off(n);
                    self.inbox.push((t, rest));
                }
                Ok(n)
            }
            _ => {
                self.clock.sleep_until(end);
                Ok(0)
            }
        }
    }
}
