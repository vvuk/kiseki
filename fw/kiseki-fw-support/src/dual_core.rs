// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the two cores of a dual-core chip (the RP2040) exchange besides
//! fw-core's shared state, lifted out of the firmware so it can be tested
//! on the host (`docs/rp2040.md`, "Two cores"):
//!
//! * [`Doorbell`]: the motion tick (core 1) wakes thread mode's link work
//!   (core 0) without a lock. The motion core may take no critical section
//!   (embassy-rp's takes a hardware spinlock both cores share), so it
//!   cannot signal an executor itself; it rings a doorbell (one word into
//!   the inter-core FIFO, whose interrupt on core 0 signals the executor)
//!   at most once until core 0 has taken the ring in.
//! * [`StopNote`]: a core that panicked or faulted (pins already forced)
//!   leaves its reason for the other.
//! * [`supervise`]: core 0's supervisor decision each period: feed the
//!   watchdog or not, force the outputs safe, report a stopped core.
//!
//! Only atomic `load` and `store` (the Cortex-M0+ has no read-modify-write),
//! no `unsafe`. The cross-core orderings are checked with two threads under
//! Miri (`scripts/check-miri.sh`).

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering, fence};

/// Rings while one is still pending are skipped, but not for longer than
/// this many [`Doorbell::ring`] calls: a ring the receiver never saw (it
/// cannot get lost in the FIFO, which signals while it holds a word, but
/// nothing else depends on that) is repeated at the next ring after this
/// many skipped ones. The count is of rings, not of ticks: the RP2040's
/// tick rings at most once per tick (10 kHz), and only when it has
/// something for the link work, so the repeat comes 10 ms or more after
/// the lost ring, with no upper bound while the tick has nothing to send.
pub const RE_RING_AFTER: u16 = 100;

/// A wake-up from the producing core to the consuming core, at most one
/// outstanding: the `pending` flag has two writers (the producer sets it,
/// the consumer clears it), each by a plain store.
///
/// No lost wake-up: the producer publishes its data, then
/// [`Doorbell::ring`] (a `SeqCst` fence, then the flag); the consumer
/// [`Doorbell::take`]s (the flag cleared, a `SeqCst` fence), then reads the
/// data. With both fences, a producer that still sees the flag set (and
/// does not ring) is ordered before the consumer's read, which then sees
/// the data. A ring skipped while the flag stays set (a lost FIFO word) is
/// repeated after [`RE_RING_AFTER`] calls.
pub struct Doorbell {
    pending: AtomicBool,
}

/// The producer's own count of skipped rings (kept by the producing
/// context, not shared).
#[derive(Debug, Default, Clone, Copy)]
pub struct RingCount(u16);

impl RingCount {
    /// Nothing skipped yet.
    pub const fn new() -> Self {
        Self(0)
    }
}

impl Default for Doorbell {
    fn default() -> Self {
        Self::new()
    }
}

impl Doorbell {
    /// Nothing pending.
    pub const fn new() -> Self {
        Self {
            pending: AtomicBool::new(false),
        }
    }

    /// Producer, after publishing what the consumer should take in: ring
    /// (call `send`, which pushes the doorbell word) unless a ring is still
    /// pending, and then at most every [`RE_RING_AFTER`] calls. `true`
    /// when `send` was called.
    pub fn ring(&self, n: &mut RingCount, send: impl FnOnce()) -> bool {
        // The data published before this call is ordered before the flag
        // load (see the type).
        fence(Ordering::SeqCst);
        if self.pending.load(Ordering::Relaxed) && n.0 < RE_RING_AFTER {
            n.0 = n.0.saturating_add(1);
            return false;
        }
        n.0 = 0;
        self.pending.store(true, Ordering::Relaxed);
        send();
        true
    }

    /// Consumer, woken by a ring and before it reads the published data:
    /// the ring is taken in (the next publication rings again).
    pub fn take(&self) {
        self.pending.store(false, Ordering::Relaxed);
        fence(Ordering::SeqCst);
    }

    /// A ring is outstanding (statistics, tests).
    pub fn pending(&self) -> bool {
        self.pending.load(Ordering::Relaxed)
    }
}

/// Why a core stopped ([`StopNote`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum StopKind {
    /// A panic; detail = its source line (0 if unknown).
    Panic,
    /// A HardFault; detail = the stacked return address, or the stack
    /// pointer when the stack had overflowed (no frame read).
    HardFault,
    /// An exception or interrupt without a handler; detail = its number.
    Unhandled,
}

/// A stopped core and why ([`StopNote::get`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Stopped {
    /// The core that stopped.
    pub core: u8,
    /// Why.
    pub kind: StopKind,
    /// See [`StopKind`].
    pub detail: u32,
}

/// The note a panicking or faulting core leaves (after it forced the pins
/// safe), read by the other core's supervisor. The first note stays: a
/// second fault (the same core faulting in its handler, or the other core
/// stopping too) does not overwrite it. Written only from fault handlers,
/// which run once per core and never return; two cores faulting at once
/// may race on the first store, and either note is then kept whole (the
/// detail is published by the Release store of the word naming the core).
pub struct StopNote {
    who: AtomicU32,
    detail: AtomicU32,
}

const KIND_PANIC: u32 = 1;
const KIND_FAULT: u32 = 2;
const KIND_UNHANDLED: u32 = 3;

impl Default for StopNote {
    fn default() -> Self {
        Self::new()
    }
}

impl StopNote {
    /// No core stopped.
    pub const fn new() -> Self {
        Self {
            who: AtomicU32::new(0),
            detail: AtomicU32::new(0),
        }
    }

    /// Core `core` stopped (its fault handler, after the pins are safe).
    /// `false` if a note was already there (it stays).
    pub fn note(&self, core: u8, kind: StopKind, detail: u32) -> bool {
        if self.who.load(Ordering::Acquire) != 0 {
            return false;
        }
        let k = match kind {
            StopKind::Panic => KIND_PANIC,
            StopKind::HardFault => KIND_FAULT,
            StopKind::Unhandled => KIND_UNHANDLED,
        };
        self.detail.store(detail, Ordering::Relaxed);
        self.who
            .store((u32::from(core) + 1) | (k << 8), Ordering::Release);
        true
    }

    /// The stopped core, if any.
    pub fn get(&self) -> Option<Stopped> {
        let w = self.who.load(Ordering::Acquire);
        if w == 0 {
            return None;
        }
        let kind = match w >> 8 {
            KIND_PANIC => StopKind::Panic,
            KIND_FAULT => StopKind::HardFault,
            _ => StopKind::Unhandled,
        };
        Some(Stopped {
            core: ((w & 0xFF) as u8).wrapping_sub(1),
            kind,
            detail: self.detail.load(Ordering::Relaxed),
        })
    }
}

/// What core 0's supervisor does in one period ([`supervise`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Supervise {
    /// Feed the hardware watchdog.
    pub feed: bool,
    /// Force the outputs to their safe levels (the recoverable force) and
    /// latch `MotionStalled`.
    pub force: bool,
}

/// Core 0's supervisor, once per period. `watchdog`: the watchdog is
/// armed; `ticks_moved`: the motion tick (core 1) ran since the last
/// period; `stalled`: the stall watch says the tick stopped
/// (`stall::StallWatch`); `stopped`: a core left a [`StopNote`].
///
/// The watchdog is fed only while the motion tick runs and no core has
/// stopped: a hung or stopped core 1 (no ticks) and a stopped core (its
/// note) each end the feeding, and a hung core 0 runs no supervisor at
/// all. So every one of them resets the chip within the watchdog timeout
/// of the last feed.
pub fn supervise(watchdog: bool, ticks_moved: bool, stalled: bool, stopped: bool) -> Supervise {
    Supervise {
        feed: watchdog && ticks_moved && !stopped,
        force: stalled || stopped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_is_sent_once_until_taken_then_again() {
        let d = Doorbell::new();
        let mut n = RingCount::new();
        let mut sent = 0;
        assert!(d.ring(&mut n, || sent += 1));
        assert!(d.pending());
        for _ in 0..10 {
            assert!(!d.ring(&mut n, || sent += 1));
        }
        assert_eq!(sent, 1);
        d.take();
        assert!(!d.pending());
        assert!(d.ring(&mut n, || sent += 1));
        assert_eq!(sent, 2);
    }

    #[test]
    fn a_ring_never_taken_is_repeated_after_the_bound() {
        let d = Doorbell::new();
        let mut n = RingCount::new();
        let mut sent = 0u32;
        let mut calls = 0u32;
        while sent < 3 {
            d.ring(&mut n, || sent += 1);
            calls += 1;
            assert!(calls < 1000);
        }
        // The first ring, then one each after RE_RING_AFTER skipped calls.
        assert_eq!(calls, 1 + 2 * (u32::from(RE_RING_AFTER) + 1));
    }

    #[test]
    fn the_first_stop_note_stays() {
        let s = StopNote::new();
        assert_eq!(s.get(), None);
        assert!(s.note(1, StopKind::Panic, 42));
        assert!(!s.note(0, StopKind::HardFault, 0x2000_1234));
        assert_eq!(
            s.get(),
            Some(Stopped {
                core: 1,
                kind: StopKind::Panic,
                detail: 42
            })
        );
        let s = StopNote::new();
        assert!(s.note(0, StopKind::Unhandled, 15));
        assert_eq!(
            s.get(),
            Some(Stopped {
                core: 0,
                kind: StopKind::Unhandled,
                detail: 15
            })
        );
        let s = StopNote::new();
        assert!(s.note(0, StopKind::HardFault, 0x2000_0100));
        assert_eq!(
            s.get().map(|x| (x.kind, x.detail)),
            Some((StopKind::HardFault, 0x2000_0100))
        );
    }

    /// Every combination of the supervisor's inputs.
    #[test]
    fn the_watchdog_is_fed_only_while_core_1_ticks_and_no_core_stopped() {
        for watchdog in [false, true] {
            for moved in [false, true] {
                for stalled in [false, true] {
                    for stopped in [false, true] {
                        let s = supervise(watchdog, moved, stalled, stopped);
                        assert_eq!(s.feed, watchdog && moved && !stopped);
                        assert_eq!(s.force, stalled || stopped);
                        // A stopped core is never fed, whatever the ticks say.
                        if stopped {
                            assert!(!s.feed && s.force);
                        }
                    }
                }
            }
        }
    }

    /// Fault propagation between the cores as a sequence of supervisor
    /// periods: core 1 panics after a few ticks; from the next period on
    /// the watchdog is never fed again and the outputs are forced, even if
    /// the tick count still moved within that period.
    #[test]
    fn a_core_1_panic_ends_the_feeding_in_the_next_period() {
        let note = StopNote::new();
        let mut ticks = 0u32;
        let mut last = 0u32;
        let mut fed = Vec::new();
        for period in 0..6 {
            if period < 3 {
                ticks += 1000;
            }
            if period == 2 {
                // Core 1, after a part of this period's ticks.
                assert!(note.note(1, StopKind::Panic, 7));
            }
            let s = supervise(true, ticks != last, false, note.get().is_some());
            last = ticks;
            fed.push(s.feed);
        }
        assert_eq!(fed, [true, true, false, false, false, false]);
    }

    /// Two threads as the two cores: the producer publishes a counter and
    /// rings; the consumer, on every ring it takes, reads the counter.
    /// Once the producer is done (and has rung after its last value), the
    /// consumer must end up having read the last value: a lost wake-up
    /// (a skipped ring the consumer's read did not cover) would leave it
    /// behind. Under Miri the fences' pairing is checked by its
    /// weak-memory emulation.
    #[test]
    fn two_cores_lose_no_wake_up() {
        use std::sync::atomic::AtomicU32 as Counter;
        const N: u32 = if cfg!(miri) { 30 } else { 3_000 };
        let d = Doorbell::new();
        let value = Counter::new(0);
        // The FIFO: rings sent and not yet seen (the interrupt's count).
        let fifo = Counter::new(0);
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let mut n = RingCount::new();
                for v in 1..=N {
                    value.store(v, Ordering::Relaxed);
                    d.ring(&mut n, || {
                        let f = fifo.load(Ordering::Relaxed);
                        fifo.store(f + 1, Ordering::Release);
                    });
                    std::thread::yield_now();
                }
                done.store(true, Ordering::Release);
            });
            s.spawn(|| {
                let mut seen_rings = 0u32;
                let mut last = 0u32;
                let mut spins = 0u32;
                loop {
                    // `done` first: once it reads true, the ring count
                    // loaded after it is the final one.
                    let finished = done.load(Ordering::Acquire);
                    let f = fifo.load(Ordering::Acquire);
                    if f != seen_rings {
                        seen_rings = f;
                        d.take();
                        last = value.load(Ordering::Relaxed);
                    } else if finished {
                        break;
                    }
                    spins += 1;
                    assert!(spins < 10_000_000, "consumer never finished");
                    std::thread::yield_now();
                }
                // Every ring was taken: the last read covered the last value.
                assert_eq!(last, N);
            });
        });
    }
}
