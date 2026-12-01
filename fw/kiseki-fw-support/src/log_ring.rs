// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware's defmt logger, minus the hardware (ksk-z0tu).
//!
//! The firmware logs defmt frames into an RTT up-channel ring that a debug
//! eddy probe reads. The logger never masks interrupts for a frame: only the
//! few-instruction [`Gate`] operations run in a critical section; encoding
//! and copying run with interrupts enabled. This module holds every rule
//! that can be tested without a chip:
//!
//! * [`Ring`]: the RTT ring as the logger sees it (size, the host's read
//!   cursor, the published write cursor, one byte store).
//! * [`Stager`]: frame-atomic writes. Bytes of a frame go past the
//!   published write cursor and become visible only when the whole frame
//!   is in ([`Stager::commit`] stores the write cursor once). A frame that
//!   does not fit is dropped whole: the write cursor never moves, so the
//!   reader never sees a torn frame.
//! * [`Gate`]: who owns the frame state, and drop accounting. A context
//!   that finds the logger busy (an interrupt arriving while thread mode, or
//!   a lower-priority interrupt, is mid-frame) drops its line and counts it;
//!   it never waits. On a single core with strictly nested preemption a
//!   context that saw the gate free and took it cannot be overtaken: any
//!   preempting context sees it busy, or finishes completely before the
//!   owner resumes.
//!
//! Drop accounting (user decision 2026-11-28): `pending` counts lines dropped
//! since the last line written; after the next line that is written, the
//! logger emits one report line with that count (and the total since boot),
//! then the count restarts. A report line is itself a line: if it is
//! dropped, it is counted too. Every drop cause is counted: no room in the
//! ring (host not reading, or a frame larger than the ring), logger busy.
//!
//! Panic mode ([`Gate::enter_panic`]): with interrupts disabled for good,
//! the panic or fault handler takes the logger unconditionally, on a
//! separate frame state ([`Slot::Panic`]); a frame that was mid-way in the
//! normal slot is abandoned (its staged bytes were never published, so the
//! stream stays whole), and that context never resumes.

/// RTT ring access (device: the `_SEGGER_RTT` up-channel; tests: a vector).
pub trait Ring {
    /// Buffer size in bytes (the ring holds at most `size - 1`).
    fn size(&self) -> usize;
    /// The host's read cursor.
    fn read(&self) -> usize;
    /// Move the read cursor (panic mode only: discard unread frames).
    fn set_read(&self, r: usize);
    /// The published write cursor.
    fn write(&self) -> usize;
    /// Publish a new write cursor (one store).
    fn set_write(&self, w: usize);
    /// Store byte `b` at index `i` (`i < size`).
    fn put(&self, i: usize, b: u8);
    /// Byte at index `i` (0 when out of range).
    fn get(&self, i: usize) -> u8;
}

/// Free bytes in a ring of `size` between write cursor `w` and read cursor
/// `r` (RTT convention: one slot stays empty).
pub fn free(size: usize, r: usize, w: usize) -> usize {
    if size == 0 || r >= size || w >= size {
        return 0;
    }
    if r > w {
        r.saturating_sub(w).saturating_sub(1)
    } else {
        size.saturating_sub(w).saturating_sub(1).saturating_add(r)
    }
}

/// Panic mode: most wait steps per message. The device makes each step at
/// most 1 ms even at 6 cycles per `asm::delay` pass (see the logger's
/// `panic_wait`), so the whole wait is at most 100 ms, under the 500 ms
/// watchdog on every chip.
pub const PANIC_WAIT_STEPS: u32 = 100;

/// Panic mode: consecutive steps with the host's read cursor unmoved after
/// which the wait ends early (nobody is draining).
pub const PANIC_STALL_STEPS: u32 = 3;

/// Decision state of the panic wait: keep waiting only while the host's
/// read cursor still moves, and never more than [`PANIC_WAIT_STEPS`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PanicWait {
    left: u32,
    idle: u32,
    last_read: usize,
}

impl PanicWait {
    /// A fresh budget; `read` is the read cursor now.
    pub const fn new(read: usize) -> PanicWait {
        PanicWait {
            left: PANIC_WAIT_STEPS,
            idle: 0,
            last_read: read,
        }
    }

    /// No budget (normal frames).
    pub const fn none() -> PanicWait {
        PanicWait {
            left: 0,
            idle: 0,
            last_read: 0,
        }
    }

    /// Whether to do another wait step.
    pub const fn keep_waiting(&self) -> bool {
        self.left > 0 && self.idle < PANIC_STALL_STEPS
    }

    /// Account one finished step; `read` is the read cursor after it.
    pub fn stepped(&mut self, read: usize) {
        self.left = self.left.saturating_sub(1);
        if read == self.last_read {
            self.idle = self.idle.saturating_add(1);
        } else {
            self.idle = 0;
            self.last_read = read;
        }
    }
}

/// One frame being staged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stager {
    cursor: usize,
    staged: usize,
    overflow: bool,
    /// Panic frame: wait for room, then discard unread frames.
    panic: bool,
    wait: PanicWait,
}

impl Stager {
    /// No frame (placeholder before the first [`Stager::begin`]).
    pub const fn idle() -> Stager {
        Stager {
            cursor: 0,
            staged: 0,
            overflow: true,
            panic: false,
            wait: PanicWait::none(),
        }
    }

    /// Start a frame at the ring's published write cursor. `panic`: the
    /// panic slot's frame (see [`Stager::stage`]).
    pub fn begin<R: Ring>(ring: &R, panic: bool) -> Stager {
        Stager {
            cursor: ring.write(),
            staged: 0,
            overflow: false,
            panic,
            wait: if panic {
                PanicWait::new(ring.read())
            } else {
                PanicWait::none()
            },
        }
    }

    /// Stage `bytes`; on no room the whole frame is marked dropped. A
    /// panic frame first waits (`wait`, at most [`PANIC_WAIT_STEPS`] calls
    /// for the whole frame, and only while the host's read cursor keeps
    /// moving: see [`PanicWait`]) for the host to read; if room still lacks, it
    /// discards the oldest unread frames (whole, up to a 0 delimiter), so
    /// the panic message is the newest thing in the ring for an eddy probe that
    /// attaches later. Only a panic frame larger than the ring is dropped.
    pub fn stage<R: Ring>(&mut self, ring: &R, bytes: &[u8], wait: &mut impl FnMut()) {
        if self.overflow {
            return;
        }
        let size = ring.size();
        let after = self.staged.saturating_add(bytes.len());
        if self.cursor >= size {
            self.overflow = true;
            return;
        }
        let room = || free(size, ring.read(), ring.write());
        if self.panic {
            while after > room() && self.wait.keep_waiting() {
                wait();
                self.wait.stepped(ring.read());
            }
            if after > room() {
                self.discard_until(ring, after);
            }
        }
        if after > room() {
            self.overflow = true;
            return;
        }
        let mut c = self.cursor;
        for &b in bytes {
            ring.put(c, b);
            c = c.saturating_add(1);
            if c >= size {
                c = 0;
            }
        }
        self.cursor = c;
        self.staged = after;
    }

    /// Advance the read cursor over whole unread frames until `need` bytes
    /// are free or nothing unread is left.
    fn discard_until<R: Ring>(&self, ring: &R, need: usize) {
        let size = ring.size();
        let w = ring.write();
        let mut r = ring.read();
        if r >= size || w >= size {
            return;
        }
        while free(size, r, w) < need && r != w {
            // Skip to just after the next frame delimiter (or to w).
            loop {
                let b = ring.get(r);
                r = r.saturating_add(1);
                if r >= size {
                    r = 0;
                }
                if b == 0 || r == w {
                    break;
                }
            }
        }
        ring.set_read(r);
    }

    /// End the frame: publish it (true) or drop it whole (false).
    pub fn commit<R: Ring>(self, ring: &R) -> bool {
        if self.overflow {
            return false;
        }
        if self.staged > 0 {
            ring.set_write(self.cursor);
        }
        true
    }

    /// Whether the frame has been marked dropped.
    pub fn overflowed(&self) -> bool {
        self.overflow
    }
}

/// Which frame state a frame uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// Every context in normal operation.
    Normal,
    /// The panic or fault handler (interrupts disabled for good).
    Panic,
}

/// Result of [`Gate::acquire`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Acquire {
    /// The caller owns `slot`: write while [`Gate::owned`] says so, then
    /// [`Gate::finish`] and [`Gate::release`].
    Owner(Slot),
    /// Busy (another context, or the same one nested inside its own line):
    /// the line is dropped and counted; [`Gate::owned`] and
    /// [`Gate::finish`] return `None` for it.
    Dropped,
}

/// A report owed after a written line: `dropped` lines since the last
/// written one, `total` since boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    /// Lines dropped since the last line written.
    pub dropped: u32,
    /// Lines dropped since boot.
    pub total: u32,
}

/// Logger ownership and drop accounting. Every method is a few
/// instructions; the device runs each one in a critical section.
///
/// defmt calls acquire, write and release for every line, also when the
/// acquire dropped it, so `owned`/`finish` decide per call whether the
/// caller is the owner: the owner context with no nested line open.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gate {
    busy: bool,
    panic: bool,
    /// Context of the current owner (exception number on the device, 0 =
    /// thread mode).
    owner: u16,
    /// Lines the owner context opened inside its own line (a `Format`
    /// impl that logs): dropped, closed by `finish`.
    depth: u16,
    /// Lines dropped since the last written line.
    pending: u32,
    /// Lines dropped since boot.
    total: u32,
    /// Context asked to write a report as its next frame.
    report_ctx: Option<u16>,
    /// The current frame is that report; it covers `report_n` drops.
    frame_is_report: bool,
    report_n: u32,
}

impl Gate {
    /// A free gate, nothing dropped.
    pub const fn new() -> Gate {
        Gate {
            busy: false,
            panic: false,
            owner: 0,
            depth: 0,
            pending: 0,
            total: 0,
            report_ctx: None,
            frame_is_report: false,
            report_n: 0,
        }
    }

    fn slot(&self) -> Slot {
        if self.panic {
            Slot::Panic
        } else {
            Slot::Normal
        }
    }

    /// Context `ctx` starts a line.
    pub fn acquire(&mut self, ctx: u16) -> Acquire {
        if self.busy {
            if self.owner == ctx {
                self.depth = self.depth.saturating_add(1);
            }
            self.count_drop();
            return Acquire::Dropped;
        }
        self.busy = true;
        self.owner = ctx;
        self.depth = 0;
        self.frame_is_report = !self.panic && self.report_ctx == Some(ctx);
        if self.frame_is_report {
            self.report_ctx = None;
        }
        Acquire::Owner(self.slot())
    }

    /// The slot `ctx` may write now, if it owns the line in progress.
    pub fn owned(&self, ctx: u16) -> Option<Slot> {
        (self.busy && self.owner == ctx && self.depth == 0).then(|| self.slot())
    }

    /// `ctx` ends a line: `Some(slot)` if it is the owner's line (commit it,
    /// then [`Gate::release`]); `None` for a dropped line (a nested one
    /// closes here).
    pub fn finish(&mut self, ctx: u16) -> Option<Slot> {
        if !self.busy || self.owner != ctx {
            return None;
        }
        if self.depth > 0 {
            self.depth = self.depth.saturating_sub(1);
            return None;
        }
        Some(self.slot())
    }

    /// The owner's line is done; `written`: the stager committed it.
    /// Returns a report to emit now (as a fresh line, after this call)
    /// when lines were dropped before this one.
    pub fn release(&mut self, written: bool) -> Option<Report> {
        self.busy = false;
        if !written {
            self.count_drop();
            return None;
        }
        if self.panic {
            return None;
        }
        if self.frame_is_report {
            self.frame_is_report = false;
            self.pending = self.pending.saturating_sub(self.report_n);
            self.report_n = 0;
            return None;
        }
        if self.pending == 0 {
            return None;
        }
        self.report_ctx = Some(self.owner);
        self.report_n = self.pending;
        Some(Report {
            dropped: self.pending,
            total: self.total,
        })
    }

    /// Panic or fault handler, interrupts disabled for good: take the logger
    /// regardless of its owner; from now on every line uses the panic slot.
    /// Returns false if already in panic mode (a nested panic, or a fault
    /// after the panic: log nothing more).
    pub fn enter_panic(&mut self) -> bool {
        if self.panic {
            return false;
        }
        if self.busy {
            // The abandoned line is lost.
            self.count_drop();
        }
        self.busy = false;
        self.depth = 0;
        self.panic = true;
        true
    }

    /// Lines dropped since boot.
    pub fn total(&self) -> u32 {
        self.total
    }

    /// Lines dropped since the last written line.
    pub fn pending(&self) -> u32 {
        self.pending
    }

    /// Whether a line is in progress.
    pub fn busy(&self) -> bool {
        self.busy
    }

    fn count_drop(&mut self) {
        self.pending = self.pending.saturating_add(1);
        self.total = self.total.saturating_add(1);
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::vec::Vec;

    struct VecRing {
        buf: RefCell<Vec<u8>>,
        r: Cell<usize>,
        w: Cell<usize>,
    }

    impl VecRing {
        fn new(size: usize) -> VecRing {
            VecRing {
                buf: RefCell::new(vec![0; size]),
                r: Cell::new(0),
                w: Cell::new(0),
            }
        }
        /// Host reads everything published.
        fn drain(&self) -> Vec<u8> {
            let mut out = Vec::new();
            let size = self.size();
            while self.r.get() != self.w.get() {
                out.push(self.buf.borrow()[self.r.get()]);
                self.r.set((self.r.get() + 1) % size);
            }
            out
        }
    }

    impl Ring for VecRing {
        fn size(&self) -> usize {
            self.buf.borrow().len()
        }
        fn read(&self) -> usize {
            self.r.get()
        }
        fn write(&self) -> usize {
            self.w.get()
        }
        fn set_write(&self, w: usize) {
            self.w.set(w)
        }
        fn put(&self, i: usize, b: u8) {
            self.buf.borrow_mut()[i] = b;
        }
        fn set_read(&self, r: usize) {
            self.r.set(r)
        }
        fn get(&self, i: usize) -> u8 {
            self.buf.borrow().get(i).copied().unwrap_or(0)
        }
    }

    /// A logger exactly as the device glue (`logger.rs`) drives the gate
    /// and stagers, single-threaded: every defmt call (acquire, write,
    /// release) is made by a context `ctx`; frames are byte chunks ending in
    /// 0; a report frame is `[b'R', dropped, 0]`.
    struct Sim {
        ring: VecRing,
        gate: Gate,
        slot: [Stager; 2],
        /// Panic-mode waits: how many happened; host drains on the k-th.
        waits: u32,
        drain_on_wait: Option<u32>,
        drained: Vec<u8>,
    }

    impl Sim {
        fn new(size: usize) -> Sim {
            Sim {
                ring: VecRing::new(size),
                gate: Gate::new(),
                slot: [Stager::idle(); 2],
                waits: 0,
                drain_on_wait: None,
                drained: Vec::new(),
            }
        }
        fn idx(s: Slot) -> usize {
            match s {
                Slot::Normal => 0,
                Slot::Panic => 1,
            }
        }
        /// defmt `acquire`; true if `ctx` became the owner.
        fn acquire(&mut self, ctx: u16) -> bool {
            match self.gate.acquire(ctx) {
                Acquire::Owner(s) => {
                    self.slot[Self::idx(s)] = Stager::begin(&self.ring, s == Slot::Panic);
                    true
                }
                Acquire::Dropped => false,
            }
        }
        /// defmt `write` (a no-op unless `ctx` owns the line).
        fn write(&mut self, ctx: u16, bytes: &[u8]) {
            if let Some(s) = self.gate.owned(ctx) {
                let ring = &self.ring;
                let waits = &mut self.waits;
                let drain_on = self.drain_on_wait;
                let drained = &mut self.drained;
                let mut wait = || {
                    *waits += 1;
                    if drain_on == Some(*waits) {
                        drained.extend(ring.drain());
                    }
                };
                self.slot[Self::idx(s)].stage(ring, bytes, &mut wait);
            }
        }
        /// defmt `release`.
        fn release(&mut self, ctx: u16) {
            let Some(s) = self.gate.finish(ctx) else {
                return;
            };
            let st = core::mem::replace(&mut self.slot[Self::idx(s)], Stager::idle());
            let ok = st.commit(&self.ring);
            if let Some(rep) = self.gate.release(ok) {
                let d = rep.dropped as u8;
                self.line(ctx, &[b'R', d, 0]);
            }
        }
        fn line(&mut self, ctx: u16, bytes: &[u8]) {
            self.acquire(ctx);
            self.write(ctx, bytes);
            self.release(ctx);
        }
        /// Mark the gate busy for some other context (a drop source).
        fn busy_elsewhere(&mut self) {
            assert!(self.acquire(99));
        }
        fn free_elsewhere(&mut self) {
            let _ = self.gate.finish(99);
            let _ = self.gate.release(false);
            // That forced line counts as dropped too; undo for clarity.
            self.gate.pending -= 1;
            self.gate.total -= 1;
        }
    }

    fn frames(bytes: &[u8]) -> Vec<Vec<u8>> {
        bytes
            .split(|&b| b == 0)
            .filter(|f| !f.is_empty())
            .map(|f| f.to_vec())
            .collect()
    }

    #[test]
    fn free_matches_rtt_convention() {
        assert_eq!(free(8, 0, 0), 7);
        assert_eq!(free(8, 0, 7), 0);
        assert_eq!(free(8, 5, 4), 0);
        assert_eq!(free(8, 4, 1), 2);
        assert_eq!(free(8, 9, 1), 0);
        for r in 0..8 {
            for w in 0..8 {
                assert_eq!(free(8, r, w), 7 - (w + 8 - r) % 8);
            }
        }
    }

    #[test]
    fn staged_bytes_invisible_until_commit_and_wrap() {
        let ring = VecRing::new(8);
        ring.r.set(6);
        ring.w.set(6);
        let mut st = Stager::begin(&ring, false);
        st.stage(&ring, b"abc", &mut || {});
        st.stage(&ring, b"de", &mut || {});
        assert_eq!(ring.write(), 6);
        assert!(st.commit(&ring));
        assert_eq!(ring.write(), 3);
        assert_eq!(ring.drain(), b"abcde");
    }

    #[test]
    fn frame_too_large_is_dropped_whole() {
        let ring = VecRing::new(8);
        let mut st = Stager::begin(&ring, false);
        st.stage(&ring, b"abcd", &mut || {});
        st.stage(&ring, b"efgh", &mut || {});
        assert!(st.overflowed());
        assert!(!st.commit(&ring));
        assert_eq!(ring.write(), 0);
        assert!(ring.drain().is_empty());
        // Exactly size - 1 fits.
        let mut st = Stager::begin(&ring, false);
        st.stage(&ring, b"abcdefg", &mut || {});
        assert!(st.commit(&ring));
        assert_eq!(ring.drain(), b"abcdefg");
    }

    #[test]
    fn full_ring_drops_are_counted_and_reported_after_next_line() {
        let mut sim = Sim::new(16);
        sim.line(0, b"aaaaaa\0");
        sim.line(0, b"bbbbbb\0");
        // 14 used, 1 free: these two are dropped.
        sim.line(0, b"cc\0");
        sim.line(0, b"dd\0");
        assert_eq!(sim.gate.pending(), 2);
        assert_eq!(
            frames(&sim.ring.drain()),
            [b"aaaaaa".to_vec(), b"bbbbbb".to_vec()]
        );
        sim.line(0, b"ee\0");
        assert_eq!(frames(&sim.ring.drain()), [b"ee".to_vec(), vec![b'R', 2]]);
        assert_eq!(sim.gate.pending(), 0);
        assert_eq!(sim.gate.total(), 2);
        sim.line(0, b"ff\0");
        assert_eq!(frames(&sim.ring.drain()), [b"ff".to_vec()]);
    }

    #[test]
    fn a_dropped_report_is_counted_and_reported_later() {
        let mut sim = Sim::new(8);
        sim.line(0, b"12345678"); // larger than the ring: dropped
        sim.line(0, b"12345678"); // dropped
        assert_eq!(sim.gate.pending(), 2);
        // Fills the ring exactly, so the report does not fit.
        sim.line(0, b"abcdef\0");
        assert_eq!(sim.gate.pending(), 3);
        assert_eq!(sim.gate.total(), 3);
        assert_eq!(frames(&sim.ring.drain()), [b"abcdef".to_vec()]);
        sim.line(0, b"x\0");
        assert_eq!(frames(&sim.ring.drain()), [b"x".to_vec(), vec![b'R', 3]]);
        assert_eq!(sim.gate.pending(), 0);
    }

    /// An interrupt-context line arriving at every point of a thread-mode
    /// frame (before acquire, after acquire, between every write, before
    /// and after release, inside the report) is dropped whole while the
    /// thread owns the frame and written whole otherwise; the stream never
    /// holds a torn frame and every drop is reported once.
    #[test]
    fn interrupt_at_every_point_of_a_thread_frame() {
        let chunks: [&[u8]; 4] = [b"T1", b"T2", b"T3", b"\0"];
        // Points: 0 before acquire, 1 after acquire, 2..=5 after chunk k,
        // 6 after release (gate free again).
        for point in 0..=6 {
            let mut sim = Sim::new(64);
            // An earlier drop so the thread's line is followed by a report.
            sim.busy_elsewhere();
            sim.line(5, b"lost\0");
            sim.free_elsewhere();
            assert_eq!(sim.gate.pending(), 1);
            let isr = |sim: &mut Sim| sim.line(15, b"IRQ\0");
            if point == 0 {
                isr(&mut sim);
            }
            assert!(sim.acquire(0));
            if point == 1 {
                isr(&mut sim);
            }
            for (k, c) in chunks.iter().enumerate() {
                sim.write(0, c);
                if point == k + 2 {
                    isr(&mut sim);
                }
            }
            sim.release(0);
            if point == 6 {
                isr(&mut sim);
            }
            let got = frames(&sim.ring.drain());
            let thread_owned = (1..=5).contains(&point);
            let mut want: Vec<Vec<u8>> = Vec::new();
            if point == 0 {
                // ISR writes first and carries the report for "lost".
                want.push(b"IRQ".to_vec());
                want.push(vec![b'R', 1]);
                want.push(b"T1T2T3".to_vec());
            } else if thread_owned {
                want.push(b"T1T2T3".to_vec());
                want.push(vec![b'R', 2]);
            } else {
                want.push(b"T1T2T3".to_vec());
                want.push(vec![b'R', 1]);
                want.push(b"IRQ".to_vec());
            }
            assert_eq!(got, want, "point {point}");
            assert_eq!(sim.gate.pending(), 0, "point {point}");
            assert_eq!(
                sim.gate.total(),
                if thread_owned { 2 } else { 1 },
                "point {point}"
            );
            assert!(!sim.gate.busy());
        }
    }

    /// An interrupt between a line's release and its report: the interrupt
    /// writes its own line and, since the report is owed to the thread, the
    /// count is reported exactly once in total.
    #[test]
    fn interrupt_between_line_and_report() {
        let mut sim = Sim::new(64);
        sim.busy_elsewhere();
        sim.line(5, b"lost\0");
        sim.free_elsewhere();
        assert!(sim.acquire(0));
        sim.write(0, b"T\0");
        assert_eq!(sim.gate.finish(0), Some(Slot::Normal));
        let st = core::mem::replace(&mut sim.slot[0], Stager::idle());
        let ok = st.commit(&sim.ring);
        let rep = sim.gate.release(ok).unwrap();
        assert_eq!(rep.dropped, 1);
        // Interrupt lands here, before the thread's report line.
        sim.line(15, b"I\0");
        sim.line(0, &[b'R', rep.dropped as u8, 0]);
        let got = frames(&sim.ring.drain());
        assert_eq!(got[0], b"T".to_vec());
        assert_eq!(got[1], b"I".to_vec());
        // The interrupt's line was not the report, so it reports too; the
        // thread's line then is an ordinary line with the same numbers.
        assert!(got[2..].iter().all(|f| f == &vec![b'R', 1]));
        assert_eq!(sim.gate.pending(), 0);
        assert_eq!(sim.gate.total(), 1);
    }

    /// Panic while thread mode is mid-frame: the panic message is written
    /// whole on its own slot after the last published frame; the abandoned
    /// frame is not visible and counted.
    #[test]
    fn panic_takes_over_mid_frame() {
        for point in 0..3 {
            let mut sim = Sim::new(64);
            sim.line(0, b"before\0");
            assert!(sim.acquire(0));
            sim.write(0, b"half");
            if point > 0 {
                sim.write(0, b"more");
            }
            assert!(sim.gate.enter_panic());
            assert!(!sim.gate.enter_panic());
            sim.line(0, b"PANIC\0");
            assert_eq!(
                frames(&sim.ring.drain()),
                [b"before".to_vec(), b"PANIC".to_vec()]
            );
            assert_eq!(sim.gate.total(), 1);
        }
    }

    /// Panic raised in an interrupt (ctx 15) while thread mode is mid-line:
    /// the interrupt's own acquire/write/release use the panic slot; the
    /// thread's stale calls (it never resumes on hardware) would be no-ops.
    #[test]
    fn panic_from_an_interrupt_while_thread_is_mid_line() {
        let mut sim = Sim::new(64);
        assert!(sim.acquire(0));
        sim.write(0, b"thread");
        assert!(sim.gate.enter_panic());
        assert!(sim.acquire(15));
        assert_eq!(sim.gate.owned(15), Some(Slot::Panic));
        assert_eq!(sim.gate.owned(0), None);
        sim.write(15, b"PANIC\0");
        sim.write(0, b"junk");
        sim.release(15);
        sim.release(0);
        assert_eq!(frames(&sim.ring.drain()), [b"PANIC".to_vec()]);
    }

    /// A line logged inside a line by the same context (a `Format` impl
    /// that logs): dropped and counted; the outer line completes intact.
    #[test]
    fn nested_line_in_the_same_context_is_dropped() {
        for depth in 1..=3 {
            let mut sim = Sim::new(64);
            assert!(sim.acquire(0));
            sim.write(0, b"out");
            for _ in 0..depth {
                assert!(!sim.acquire(0));
                sim.write(0, b"IN");
            }
            for _ in 0..depth {
                sim.release(0);
                assert!(sim.gate.busy());
            }
            sim.write(0, b"er\0");
            sim.release(0);
            assert_eq!(
                frames(&sim.ring.drain()),
                [b"outer".to_vec(), vec![b'R', depth as u8]]
            );
            assert_eq!(sim.gate.total(), u32::from(depth as u8));
            assert!(!sim.gate.busy());
        }
        // Same in panic mode.
        let mut sim = Sim::new(64);
        assert!(sim.gate.enter_panic());
        assert!(sim.acquire(0));
        sim.write(0, b"p1");
        assert!(!sim.acquire(0));
        sim.write(0, b"IN");
        sim.release(0);
        sim.write(0, b"p2\0");
        sim.release(0);
        assert_eq!(frames(&sim.ring.drain()), [b"p1p2".to_vec()]);
    }

    /// A dropped context's write and release do nothing to the owner's
    /// line or the gate.
    #[test]
    fn dropped_context_write_and_release_are_no_ops() {
        let mut sim = Sim::new(64);
        assert!(sim.acquire(0));
        sim.write(0, b"A");
        assert!(!sim.acquire(15));
        let before = sim.gate;
        sim.write(15, b"X");
        sim.release(15);
        assert_eq!(sim.gate, before);
        sim.write(0, b"B\0");
        sim.release(0);
        assert_eq!(frames(&sim.ring.drain()), [b"AB".to_vec(), vec![b'R', 1]]);
    }

    /// The host reads while a frame is staged: room only grows; the frame
    /// lands whole; a frame ending exactly at the wrap point leaves the
    /// cursor at 0.
    #[test]
    fn read_cursor_moving_mid_frame_and_exact_wrap() {
        let mut sim = Sim::new(16);
        sim.line(0, b"0123456789\0"); // 11 used, 4 free
        assert!(sim.acquire(0));
        sim.write(0, b"ab"); // fits
        assert_eq!(frames(&sim.ring.drain()), [b"0123456789".to_vec()]);
        sim.write(0, b"cd\0"); // only fits after the read
        sim.release(0);
        assert_eq!(sim.ring.write(), 0);
        assert_eq!(frames(&sim.ring.drain()), [b"abcd".to_vec()]);
    }

    /// Panic message without room: waits; if the host reads during the
    /// wait the message goes after everything unread.
    #[test]
    fn panic_waits_for_the_host() {
        let mut sim = Sim::new(16);
        sim.line(0, b"0123456789\0");
        sim.drain_on_wait = Some(3);
        assert!(sim.gate.enter_panic());
        sim.line(0, b"PANIC!\0");
        assert_eq!(sim.waits, 3);
        let mut all = sim.drained.clone();
        all.extend(sim.ring.drain());
        assert_eq!(frames(&all), [b"0123456789".to_vec(), b"PANIC!".to_vec()]);
    }

    /// Nobody reads: after the bounded wait the oldest unread frames are
    /// discarded whole, so the panic message is the newest in the ring; a
    /// message larger than the ring is dropped (bounded, never loops).
    #[test]
    fn panic_without_a_reader_discards_oldest_frames_then_writes() {
        let mut sim = Sim::new(16);
        sim.line(0, b"aaaa\0");
        sim.line(0, b"bbbb\0");
        sim.line(0, b"cc\0"); // 13 used, 2 free
        assert!(sim.gate.enter_panic());
        sim.line(0, b"PAN\0"); // needs 4: discard "aaaa"
        assert_eq!(sim.waits, PANIC_STALL_STEPS);
        assert_eq!(
            frames(&sim.ring.drain()),
            [b"bbbb".to_vec(), b"cc".to_vec(), b"PAN".to_vec()]
        );
        // Larger than the ring: dropped after a bounded wait.
        let mut sim = Sim::new(8);
        assert!(sim.gate.enter_panic());
        sim.line(0, b"0123456789\0");
        assert!(sim.waits <= PANIC_WAIT_STEPS);
        assert!(sim.ring.drain().is_empty());
        assert_eq!(sim.gate.total(), 1);
    }

    /// The wait continues while the read cursor moves, stops after
    /// `PANIC_STALL_STEPS` unmoved steps, and never exceeds the budget.
    #[test]
    fn panic_wait_decision() {
        let mut w = PanicWait::new(5);
        assert!(w.keep_waiting());
        for _ in 0..PANIC_STALL_STEPS - 1 {
            w.stepped(5);
            assert!(w.keep_waiting());
        }
        w.stepped(6); // movement resets the stall count
        for _ in 0..PANIC_STALL_STEPS - 1 {
            w.stepped(6);
            assert!(w.keep_waiting());
        }
        w.stepped(6);
        assert!(!w.keep_waiting());
        // A reader that always moves still ends at the budget.
        let mut w = PanicWait::new(0);
        let mut n = 0;
        while w.keep_waiting() {
            n += 1;
            w.stepped(n as usize);
        }
        assert_eq!(n, PANIC_WAIT_STEPS);
        assert!(!PanicWait::none().keep_waiting());
    }

    #[test]
    fn nested_interrupts_drop_while_any_owner_is_mid_frame() {
        let mut sim = Sim::new(64);
        assert!(sim.acquire(20)); // low-priority interrupt
        sim.write(20, b"A");
        sim.line(15, b"B\0"); // SysTick preempts: dropped
        sim.line(0, b"C\0"); // (cannot happen on hardware, but also dropped)
        sim.write(20, b"\0");
        sim.release(20);
        assert_eq!(frames(&sim.ring.drain()), [b"A".to_vec(), vec![b'R', 2]]);
        assert_eq!(sim.gate.total(), 2);
    }
}
