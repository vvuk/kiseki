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
//! whole; an erase unit is erased when its first block arrives and it is not
//! blank. The first block must be at the application start.
//!
//! Erase stalls (optional, [`SimKatapult::erase_stall`]): as Katapult on
//! STM32 does (`docs/katapult-interface.md` "Flash erase and resends"), the
//! first SEND_BLOCK of an erase unit whose flash is not blank (or one
//! arriving after later blocks of its unit were written) erases it and
//! makes the bootloader busy for the erase time; [`SimPort`] then holds or blocks
//! the host's bytes and delays the reply until the stall ends.

use super::client::{Port, SendError};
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
    /// The page the last block went to (a change counts a page written).
    last_page: Option<usize>,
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
    /// Erase stalls: (erase unit in bytes, aligned on absolute addresses;
    /// stall time). The first SEND_BLOCK at a unit's start whose unit is
    /// not blank stalls the bootloader that long (an H723: 128 KiB, up to
    /// 4 s). A resend of that block does not stall again.
    pub erase_stall: Option<(u32, Duration)>,
    /// Erase stalls taken.
    pub stalls: u32,
    /// Erases that destroyed blocks written earlier in this session (a
    /// unit's first block arriving after later blocks of the unit). A
    /// correct client keeps this at 0.
    pub reerased: u32,
    stall_owed: Duration,
    /// Every REQUEST_BLOCK address received well formed, in order.
    pub read_addrs: Vec<u32>,
    /// A REQUEST_BLOCK outside `[app_start, app_start + flash.len())`
    /// hangs the bootloader for good (assumption 11's failure: Katapult
    /// reads any address, and an unmapped one faults into a handler that
    /// loops); `false`: such a read gets the error reply.
    pub hang_outside: bool,
    /// The bootloader hangs: it reads nothing and answers nothing.
    pub hung: bool,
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
            last_page: None,
            erased: BTreeSet::new(),
            pages_written: 0,
            started: false,
            completed: false,
            commands: Vec::new(),
            bad_frames: 0,
            nacks: 0,
            canbus_id: None,
            erase_stall: None,
            stalls: 0,
            reerased: 0,
            stall_owed: Duration::ZERO,
            read_addrs: Vec::new(),
            hang_outside: false,
            hung: false,
        }
    }

    /// The Manta M8P V2.0's Katapult as assumed here: STM32H723,
    /// application at `0x0802_0000`, 64-byte blocks, 384 KiB of
    /// application, erase stalls of `stall` at every 128 KiB sector.
    pub fn h723(old: &[u8], stall: Duration) -> Self {
        let mut k = Self::new(
            ConnectInfo {
                protocol: 0x0001_0000,
                app_start: 0x0802_0000,
                block_size: 64,
                mcu: "stm32h723xx".into(),
                version: "sim".into(),
            },
            384 * 1024,
            2048,
            old,
        );
        k.erase_stall = Some((128 * 1024, stall));
        k
    }

    /// The stall the last [`SimKatapult::feed`] caused (taken once).
    pub fn take_stall(&mut self) -> Duration {
        std::mem::take(&mut self.stall_owed)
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
                // Katapult's rule (docs/katapult-interface.md "Flash erase
                // and resends"). A block at an erase unit's start: a blank
                // unit is written; a block identical to the flash with the
                // rest of the unit blank is acknowledged and ignored;
                // otherwise the unit is erased (the stall) and written. Any
                // other block: over blank flash it is written, identical it
                // is acknowledged, different it gets the error reply.
                let unit = match self.erase_stall {
                    Some((u, _)) if u > 0 => u as usize,
                    _ => self.page,
                };
                let at = o - o % unit;
                let end = (at + unit).min(self.flash.len());
                let blank = |f: &[u8]| f.iter().all(|&b| b == 0xFF);
                let same = self.flash[o..o + bs] == *data;
                let unit_start = o == at;
                if unit_start {
                    let rest_blank = blank(&self.flash[o + bs..end]);
                    let ignore = same && rest_blank;
                    if !ignore && !(blank(&self.flash[at..end])) {
                        let base = start + at as u32;
                        if self
                            .received
                            .range(base..base + (end - at) as u32)
                            .any(|&a| a != addr)
                        {
                            // Blocks of this session are lost: the client
                            // sent a unit start after later blocks of it.
                            self.reerased += 1;
                        }
                        self.flash[at..end].fill(0xFF);
                        if let Some((_, d)) = self.erase_stall {
                            self.stalls += 1;
                            self.stall_owed += d;
                        }
                    }
                } else if !same && !blank(&self.flash[o..o + bs]) {
                    return Self::error();
                }
                self.ram.insert(addr, data.to_vec());
                self.started = true;
                let p = o / self.page;
                if self.last_page != Some(p) {
                    self.last_page = Some(p);
                    self.pages_written += 1;
                }
                self.erased.insert(p);
                self.flash[o..o + bs].copy_from_slice(data);
                if self.layout.send_ack_addr {
                    Self::ack(proto::SEND_BLOCK, &addr.to_le_bytes())
                } else {
                    Self::ack(proto::SEND_BLOCK, &[])
                }
            }
            proto::EOF => {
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
                self.read_addrs.push(addr);
                let inside = addr
                    .checked_sub(start)
                    .is_some_and(|o| (o as usize) < self.flash.len());
                if !inside && self.hang_outside {
                    self.hung = true;
                    return Vec::new();
                }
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
                self.completed = true;
                Self::ack(proto::COMPLETE, &[])
            }
            _ => Self::error(),
        }
    }

    /// Bytes from the host; the bytes it answers.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        if self.completed || self.hung {
            // Gone into the application, or hanging in a fault handler.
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
                    if self.completed || self.hung {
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
    /// The bootloader is busy (erasing) until then and reads nothing.
    busy_until: Option<Instant>,
    /// Bytes sent while it was busy (frame index, bytes), read when it is
    /// free again.
    held: Vec<(u32, Vec<u8>)>,
    /// While the bootloader is busy a send blocks (a USB write the device
    /// NAKs) instead of being buffered: up to its wait, then
    /// [`SendError::Timeout`].
    pub blocking_writes: bool,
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
            busy_until: None,
            held: Vec::new(),
            blocking_writes: false,
        }
    }

    /// The bootloader reads `b` (the host's frame `n`) at `t`: its reply
    /// is scheduled, after any erase stall it causes.
    fn deliver(&mut self, n: u32, b: &[u8], t: Instant) {
        let mut reply = self.dev.feed(b);
        let stall = self.dev.take_stall();
        let t = if stall.is_zero() {
            t
        } else {
            self.busy_until = Some(t + stall);
            t + stall
        };
        if reply.is_empty() || self.has(&Fault::DropReply(n)) {
            return;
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
        let at = t + self.latency + delay;
        if self.has(&Fault::DuplicateReply(n)) {
            self.inbox.push((at + self.latency, reply.clone()));
        }
        self.inbox.push((at, reply));
    }

    /// Let the bootloader read what it held, for every stall over by `t`.
    fn catch_up(&mut self, t: Instant) {
        while let Some(free) = self.busy_until.filter(|&b| b <= t) {
            self.busy_until = None;
            let held = std::mem::take(&mut self.held);
            let mut it = held.into_iter();
            for (n, b) in it.by_ref() {
                self.deliver(n, &b, free);
                if self.busy_until.is_some() {
                    break;
                }
            }
            self.held.extend(it);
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
    fn send(&mut self, bytes: &[u8], wait: Duration) -> Result<(), SendError> {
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
        let now = self.clock.now();
        self.catch_up(now);
        if let Some(free) = self.busy_until {
            if !self.blocking_writes {
                self.held.push((n, b));
                return Ok(());
            }
            let until = free.min(now + wait);
            self.clock.sleep_until(until);
            if until < free {
                return Err(SendError::Timeout);
            }
            self.catch_up(until);
        }
        let now = self.clock.now();
        self.deliver(n, &b, now);
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8], wait: Duration) -> Result<usize, String> {
        let end = self.clock.now() + wait;
        loop {
            let first = self
                .inbox
                .iter()
                .enumerate()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(i, (t, _))| (i, *t));
            // A stall that ends before the next reply: the bootloader reads
            // what it held then.
            if let Some(free) = self.busy_until
                && free <= end
                && first.is_none_or(|(_, t)| free < t)
            {
                self.clock.sleep_until(free);
                self.catch_up(free);
                continue;
            }
            return match first {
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
            };
        }
    }
}
