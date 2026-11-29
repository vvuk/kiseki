// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The firmware's defmt logger, minus the hardware (ksk-z0tu).
//!
//! The firmware logs defmt frames into an RTT up-channel ring that a debug
//! probe reads. The logger never masks interrupts for a frame: only the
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
    /// The published write cursor.
    fn write(&self) -> usize;
    /// Publish a new write cursor (one store).
    fn set_write(&self, w: usize);
    /// Store byte `b` at index `i` (`i < size`).
    fn put(&self, i: usize, b: u8);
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

/// One frame being staged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stager {
    cursor: usize,
    staged: usize,
    overflow: bool,
}

impl Stager {
    /// No frame (placeholder before the first [`Stager::begin`]).
    pub const fn idle() -> Stager {
        Stager {
            cursor: 0,
            staged: 0,
            overflow: true,
        }
    }

    /// Start a frame at the ring's published write cursor.
    pub fn begin<R: Ring>(ring: &R) -> Stager {
        Stager {
            cursor: ring.write(),
            staged: 0,
            overflow: false,
        }
    }

    /// Stage `bytes`; on no room the whole frame is marked dropped.
    pub fn stage<R: Ring>(&mut self, ring: &R, bytes: &[u8]) {
        if self.overflow {
            return;
        }
        let size = ring.size();
        let room = free(size, ring.read(), ring.write());
        let after = self.staged.saturating_add(bytes.len());
        if after > room || self.cursor >= size {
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
    /// The caller owns `slot` until [`Gate::release`].
    Owner(Slot),
    /// Busy: the line is dropped and counted; the caller writes nothing and
    /// its release is a no-op for the gate (call [`Gate::release_dropped`]
    /// or nothing; see the device glue).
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gate {
    busy: bool,
    panic: bool,
    /// Context of the current owner (IPSR on the device, 0 = thread).
    owner: u16,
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
            pending: 0,
            total: 0,
            report_ctx: None,
            frame_is_report: false,
            report_n: 0,
        }
    }

    /// Context `ctx` starts a frame.
    pub fn acquire(&mut self, ctx: u16) -> Acquire {
        if self.panic {
            return Acquire::Owner(Slot::Panic);
        }
        if self.busy {
            self.count_drop();
            return Acquire::Dropped;
        }
        self.busy = true;
        self.owner = ctx;
        self.frame_is_report = self.report_ctx == Some(ctx);
        if self.frame_is_report {
            self.report_ctx = None;
        }
        Acquire::Owner(Slot::Normal)
    }

    /// The owner ends its frame; `written`: the stager committed it. Returns
    /// a report to emit now (as a fresh line, after this call) when lines
    /// were dropped before this one.
    pub fn release(&mut self, written: bool) -> Option<Report> {
        if self.panic {
            return None;
        }
        self.busy = false;
        if !written {
            self.count_drop();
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
    /// regardless of its owner. Returns false if already in panic mode (a
    /// nested panic: log nothing more).
    pub fn enter_panic(&mut self) -> bool {
        if self.panic {
            return false;
        }
        if self.busy {
            // The abandoned frame is lost.
            self.count_drop();
        }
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

    /// Whether a frame is in progress.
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
    }

    /// A logger as the device glue builds it, single-threaded: frames are
    /// byte chunks, a report frame is `[b'R', dropped]`, terminated by 0.
    struct Sim {
        ring: VecRing,
        gate: Gate,
        slot: [Option<Stager>; 2],
    }

    impl Sim {
        fn new(size: usize) -> Sim {
            Sim {
                ring: VecRing::new(size),
                gate: Gate::new(),
                slot: [None, None],
            }
        }
        fn idx(s: Slot) -> usize {
            match s {
                Slot::Normal => 0,
                Slot::Panic => 1,
            }
        }
        fn acquire(&mut self, ctx: u16) -> Option<Slot> {
            match self.gate.acquire(ctx) {
                Acquire::Owner(s) => {
                    self.slot[Self::idx(s)] = Some(Stager::begin(&self.ring));
                    Some(s)
                }
                Acquire::Dropped => None,
            }
        }
        fn write(&mut self, s: Slot, bytes: &[u8]) {
            if let Some(st) = self.slot[Self::idx(s)].as_mut() {
                st.stage(&self.ring, bytes);
            }
        }
        fn release(&mut self, ctx: u16, s: Option<Slot>) {
            let Some(s) = s else { return };
            let st = self.slot[Self::idx(s)].take().unwrap();
            let ok = st.commit(&self.ring);
            if let Some(rep) = self.gate.release(ok) {
                let d = rep.dropped as u8;
                self.line(ctx, &[b'R', d, 0]);
            }
        }
        fn line(&mut self, ctx: u16, bytes: &[u8]) {
            let s = self.acquire(ctx);
            if let Some(s) = s {
                self.write(s, bytes);
            }
            self.release(ctx, s);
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
        let mut st = Stager::begin(&ring);
        st.stage(&ring, b"abc");
        st.stage(&ring, b"de");
        assert_eq!(ring.write(), 6);
        assert!(st.commit(&ring));
        assert_eq!(ring.write(), 3);
        assert_eq!(ring.drain(), b"abcde");
    }

    #[test]
    fn frame_too_large_is_dropped_whole() {
        let ring = VecRing::new(8);
        let mut st = Stager::begin(&ring);
        st.stage(&ring, b"abcd");
        st.stage(&ring, b"efgh");
        assert!(st.overflowed());
        assert!(!st.commit(&ring));
        assert_eq!(ring.write(), 0);
        assert!(ring.drain().is_empty());
        // Exactly size - 1 fits.
        let mut st = Stager::begin(&ring);
        st.stage(&ring, b"abcdefg");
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
            sim.gate.busy = true;
            sim.line(5, b"lost\0");
            sim.gate.busy = false;
            assert_eq!(sim.gate.pending(), 1);
            let isr = |sim: &mut Sim| sim.line(15, b"IRQ\0");
            if point == 0 {
                isr(&mut sim);
            }
            let s = sim.acquire(0);
            assert!(s.is_some());
            if point == 1 {
                isr(&mut sim);
            }
            for (k, c) in chunks.iter().enumerate() {
                sim.write(s.unwrap(), c);
                if point == k + 2 {
                    isr(&mut sim);
                }
            }
            sim.release(0, s);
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
        sim.gate.busy = true;
        sim.line(5, b"lost\0");
        sim.gate.busy = false;
        let s = sim.acquire(0).unwrap();
        sim.write(s, b"T\0");
        let st = sim.slot[0].take().unwrap();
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
            let s = sim.acquire(0).unwrap();
            sim.write(s, b"half");
            if point > 0 {
                sim.write(s, b"more");
            }
            assert!(sim.gate.enter_panic());
            assert!(!sim.gate.enter_panic());
            let p = sim.acquire(0).unwrap();
            assert_eq!(p, Slot::Panic);
            sim.write(p, b"PANIC\0");
            sim.release(0, Some(p));
            assert_eq!(
                frames(&sim.ring.drain()),
                [b"before".to_vec(), b"PANIC".to_vec()]
            );
            assert_eq!(sim.gate.total(), 1);
        }
    }

    #[test]
    fn nested_interrupts_drop_while_any_owner_is_mid_frame() {
        let mut sim = Sim::new(64);
        let a = sim.acquire(20).unwrap(); // low-priority interrupt
        sim.write(a, b"A");
        sim.line(15, b"B\0"); // SysTick preempts: dropped
        sim.line(0, b"C\0"); // (cannot happen on hardware, but also dropped)
        sim.write(a, b"\0");
        sim.release(20, Some(a));
        assert_eq!(frames(&sim.ring.drain()), [b"A".to_vec(), vec![b'R', 2]]);
        assert_eq!(sim.gate.total(), 2);
    }
}
