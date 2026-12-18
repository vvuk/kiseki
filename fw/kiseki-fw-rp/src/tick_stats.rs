// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The motion tick's statistics (`bench-stream` images only;
//! `docs/rp2040.md`, "Tick statistics and the bench image").
//!
//! Core 1 reads four points per tick: the body's start ([`entry`], in
//! the SysTick handler), the end of fw-core's fast path and of the chore
//! (fw-core's `Clock::mark` hook, [`mark`]) and the handler's end
//! ([`exit`], its last statement). A point is core 1's SysTick current
//! value (`SYST_CVR`, core cycles counting down from the reload: 8 ns at
//! 125 MHz; RP2040 datasheet 2.4.8, the M0PLUS register list) and the
//! device tick, kept in words only core 1 writes and reads.
//! [`Core1::tick`] (in the tick body, after the chore) turns them into
//! `kiseki_fw_support::tick_stats::TickStats` and serves a snapshot when
//! core 0 asked for one ([`STATS`], a `Mailbox`: core 1 writes the words
//! only while serving a new request and acknowledges after the last
//! store, so core 0 reads them whole once its request is answered; no
//! lock, no critical section). Core 0 ([`timing`], thread mode) folds
//! snapshots into the host's window and converts cycles to device ticks.
//!
//! The whole body is measured from [`entry`] to [`exit`]: everything the
//! handler runs between them, step output and any end-of-tick work
//! included; the exception entry before [`entry`] (in the entry
//! lateness) and the epilogue and return after [`exit`] (in no figure,
//! about 0.5 us together) are not.

use crate::hal::TickTimer;
use crate::motion::{MOTION_TICK_TICKS, MOTION_TICKS, SYSTICK_RELOAD};
use core::cell::RefCell;
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use kiseki_fw_support::mailbox::Mailbox;
#[cfg(step_precise_pio)]
use kiseki_fw_support::tick_guard::CostStats;
use kiseki_fw_support::tick_stats::{Cycles, HostWindow, Mark, TickMarks, TickStats, word};
#[cfg(step_precise_pio)]
use kiseki_fw_support::tick_stats::{StepCounters, put_step};

/// The clocks: SysTick's period in core cycles, core cycles per device
/// tick.
const CYCLES: Cycles = Cycles {
    period: SYSTICK_RELOAD + 1,
    per_tick: crate::board::SYSCLK_HZ / crate::hal::TICK_HZ,
};

// `Cycles::span` needs the device tick's error (one tick and the reads'
// skew) far below half a period.
const _: () = assert!(CYCLES.per_tick * 8 < CYCLES.period / 2);

/// One point (core 1 only: written and read by the motion tick).
struct Point {
    cycles: AtomicU32,
    tick: AtomicU32,
}

impl Point {
    const fn new() -> Self {
        Self {
            cycles: AtomicU32::new(0),
            tick: AtomicU32::new(0),
        }
    }
    #[inline(always)]
    fn store(&self, m: Mark) {
        self.cycles.store(m.cycles, Ordering::Relaxed);
        self.tick.store(m.tick, Ordering::Relaxed);
    }
    #[inline(always)]
    fn load(&self) -> Mark {
        Mark {
            cycles: self.cycles.load(Ordering::Relaxed),
            tick: self.tick.load(Ordering::Relaxed),
        }
    }
}

static ENTRY: Point = Point::new();
static FAST_END: Point = Point::new();
static CHORE_END: Point = Point::new();
static END: Point = Point::new();

/// The point now, the device tick `tick` read just before.
#[inline(always)]
fn here(tick: u32) -> Mark {
    Mark::new(
        SYSTICK_RELOAD,
        cortex_m::peripheral::SYST::get_current(),
        tick,
    )
}

/// Core 1, the SysTick handler's start: `start` is the device tick read
/// as the body's start.
#[inline(always)]
pub fn entry(start: u32) {
    ENTRY.store(here(start));
}

/// Core 1, the SysTick handler's last statement.
#[inline(always)]
pub fn exit() {
    END.store(here(TickTimer::now_raw()));
}

/// Core 1, fw-core's phase marks: the fast path's end and the chore's.
#[inline(always)]
pub fn mark(phase: kiseki_fw_core::TickPhase) {
    match phase {
        kiseki_fw_core::TickPhase::Reports => FAST_END.store(here(TickTimer::now_raw())),
        kiseki_fw_core::TickPhase::Chore => CHORE_END.store(here(TickTimer::now_raw())),
        _ => {}
    }
}

/// The snapshot handed from core 1 to core 0 (`word` layout, cycles).
static STATS: Mailbox<{ word::WORDS }> = Mailbox::new();

/// Core 1's statistics (in the motion state).
pub struct Core1 {
    stats: TickStats,
    /// A timed step output's own work per tick ([`Core1::note_step`]).
    #[cfg(step_precise_pio)]
    step: CostStats,
    /// The last request served (`Mailbox::serve`).
    seen: u32,
}

impl Core1 {
    /// Nothing seen.
    pub const fn new() -> Self {
        Self {
            stats: TickStats::new(),
            #[cfg(step_precise_pio)]
            step: CostStats::new(),
            seen: 0,
        }
    }

    /// Core 1, in the tick body after fw-core's tick: note this tick
    /// (`chore`, fw-core's segment start count, a motor moving) and the
    /// previous tick's whole body, then serve a snapshot if core 0 asked
    /// (`overruns`, `catch_up`: the counts since boot it carries;
    /// `step`: a timed step output's counters, called only when serving).
    #[inline(always)]
    pub fn tick(
        &mut self,
        chore: kiseki_fw_core::Chore,
        segment_starts: u32,
        moving: bool,
        overruns: u32,
        catch_up: u32,
        #[cfg(step_precise_pio)] step: impl FnOnce() -> Option<StepCounters>,
    ) {
        let m = TickMarks {
            seq: MOTION_TICKS.load(Ordering::Relaxed),
            entry: ENTRY.load(),
            fast_end: FAST_END.load(),
            chore_end: CHORE_END.load(),
            prev_end: END.load(),
        };
        let s = &mut self.stats;
        #[cfg(step_precise_pio)]
        let fill = &mut self.step;
        s.note(CYCLES, &m, chore.index(), segment_starts, moving);
        if STATS.serve(&mut self.seen, |w| {
            s.fill(w, overruns, catch_up);
            #[cfg(step_precise_pio)]
            if let Some(c) = step() {
                put_step(w, &c, fill);
            }
        }) {
            s.served();
        }
    }

    /// Core 1: a step output's own work this tick in core cycles
    /// (precise-pio: its begin, every sample's encode and FIFO writes and
    /// the end's fill), reported as the `StepDma` page's fill cost.
    #[cfg(step_precise_pio)]
    #[inline(always)]
    pub fn note_step(&mut self, cycles: u32) {
        self.step.note(cycles);
    }
}

/// Core 0's window for `kiseki/system/timing` (thread mode only).
static WINDOW: Mutex<ThreadModeRawMutex, RefCell<HostWindow>> =
    Mutex::new(RefCell::new(HostWindow::new()));

/// Core 0, thread mode (fw-core's request handling): page `page` of the
/// host's window; page 0 takes a fresh snapshot (a busy wait of at most
/// four motion ticks for core 1 to answer; unanswered, the window is
/// reported stale and the same request is waited for next time:
/// `HostWindow::take`), `reset` starts a new window after this reading.
pub fn timing(page: u8, reset: bool) -> Option<kiseki_proto::TickTiming> {
    if page == 0 {
        WINDOW.lock(|c| {
            if let Ok(mut h) = c.try_borrow_mut() {
                let t0 = TickTimer::now_raw();
                h.take(&STATS, || {
                    TickTimer::now_raw().wrapping_sub(t0) < 4 * MOTION_TICK_TICKS
                });
            }
        });
    }
    let now = MOTION_TICKS.load(Ordering::Relaxed);
    // Thread mode only and never nested: the borrow cannot fail; `try_`
    // keeps this panic-free regardless.
    WINDOW.lock(|c| {
        let mut h = c.try_borrow_mut().ok()?;
        let t = h.timing(
            CYCLES,
            MOTION_TICK_TICKS,
            now,
            crate::motion::tick_tripped(),
        );
        if reset {
            h.reset(now);
        }
        #[cfg(step_precise_pio)]
        let t = with_halt_test(t);
        Some(t)
    })
}

/// precise-pio: the halt's self-test and the halts whose count was
/// unknown, in the pages of the precise-interrupt output, which this image
/// does not have (`precise_interrupt` stays false; the `StepDma` page made
/// the same choice). `ks-device halt-test` reads them; the layout is
/// `pio_halt_test::word`:
///
/// | page field | holds |
/// |---|---|
/// | `StepEvents.entries` | `RAN` (`MAGIC` once the test ran) |
/// | `StepEvents.steps`, `busy` | `STEPS`, `HALTS` |
/// | `StepEvents.run_max`, `late_max` | `MISMATCH`, `UNKNOWN` (saturated to 16 bits) |
/// | `StepEvents.late_hist` | `SIDE`, `JOIN`, `Y_A`, `Y_B`, `ADDR`, `ADDR_HIGH`, `COUNTER_EMPTY` |
/// | `StepFill.pulses`, `dirs`, `capped`, `merged` | `PULSES`, `DROPPED`, `FIRST_BAD`, `HALT_US` |
/// | `StepFill.held` | halts of the motion whose count was unknown, since boot |
/// | `StepFill.lost`, `fill_ticks` | `BOOT`, `LEVEL_BAD` |
/// | `StepFill.fill` (16 bits each) | `PLANNED`, `DRAIN_BAD`, 0 |
#[cfg(step_precise_pio)]
fn with_halt_test(mut t: kiseki_proto::TickTiming) -> kiseki_proto::TickTiming {
    use crate::pio_step::halt_test::{result, word};
    let r = result();
    let w = |i: usize| r.get(i).copied().unwrap_or(0);
    t.step_entries = w(word::RAN);
    t.step_steps = w(word::STEPS);
    t.step_busy = w(word::HALTS);
    t.step_run_max = w(word::MISMATCH);
    t.step_late_max = w(word::UNKNOWN);
    t.step_late_hist = [
        w(word::SIDE),
        w(word::JOIN),
        w(word::Y_A),
        w(word::Y_B),
        w(word::ADDR),
        w(word::ADDR_HIGH),
        w(word::COUNTER_EMPTY),
    ];
    t.step_pulses = w(word::PULSES);
    t.step_dirs = w(word::DROPPED);
    t.step_capped = w(word::FIRST_BAD);
    t.step_merged = w(word::HALT_US);
    t.step_held = crate::pio_step::halt_unknown();
    t.step_lost = w(word::BOOT);
    t.step_fill_ticks = w(word::LEVEL_BAD);
    t.step_fill = [w(word::PLANNED), w(word::DRAIN_BAD).min(0xFFFF), 0];
    t
}
