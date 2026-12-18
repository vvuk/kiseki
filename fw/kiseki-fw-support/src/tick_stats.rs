// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motion tick statistics counted in core cycles, for a motion tick that
//! is its core's SysTick (the RP2040's core 1, `docs/rp2040.md` "Tick
//! statistics").
//!
//! The tick reads points ([`Mark`]) in its body: SysTick's current value
//! (core cycles, counting down from the reload; 8 ns at 125 MHz) and the
//! device tick (1 us on the RP2040). The cycles give the resolution, the
//! device tick the whole SysTick periods between two points ([`Cycles`]),
//! so a body that runs past a reload is still measured exactly, with no
//! division. [`TickStats`] (the tick's own, one writer) keeps per-tick
//! costs as maxima since the last snapshot and running means, entry
//! lateness and lost triggers, and fills the words of a snapshot
//! ([`word`]) that crosses to the other core through a
//! [`crate::mailbox::Mailbox`] (the request and acknowledge handshake:
//! the words are written only while a new request is served, so a reader
//! that saw its request answered reads one tick's snapshot). On the
//! reading side [`HostWindow`] folds snapshots into the window the host
//! reads (`kiseki/system/timing`) and converts cycles to device ticks
//! there, so the tick never divides.
//!
//! Pure, no `unsafe`, saturating or wrapping arithmetic only.

use crate::mailbox::Mailbox;
use crate::tick_guard::CostStats;
use kiseki_proto::{TIMING_CHORES, TickTiming};

/// A point in the tick body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    /// Core cycles since SysTick's last reload (0 ..= reload).
    pub cycles: u32,
    /// Device tick.
    pub tick: u32,
}

impl Mark {
    /// The point from SysTick's current value `current` (counting down
    /// from `reload`) and the device tick `tick`, read together.
    #[inline(always)]
    pub const fn new(reload: u32, current: u32, tick: u32) -> Self {
        Self {
            cycles: reload.saturating_sub(current),
            tick,
        }
    }
}

/// Most SysTick periods [`Cycles::span`] counts one by one; a longer span
/// (a body that stalled for 64 periods or more) is the coarse time.
pub const MAX_PERIODS: u32 = 64;

/// The clocks the marks are read in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cycles {
    /// Core cycles per SysTick period (reload + 1).
    pub period: u32,
    /// Core cycles per device tick.
    pub per_tick: u32,
}

impl Cycles {
    /// Cycles from `a` to `b` and the SysTick reloads between them (in
    /// `(a, b]`). The cycles within a period come from the SysTick
    /// values; the whole periods are the count that brings the span
    /// nearest to the device-tick time (`per_tick` cycles a tick; its
    /// error, one device tick and the few cycles between the two reads of
    /// a mark, must stay below half a period). Beyond [`MAX_PERIODS`]
    /// periods the device-tick time is returned.
    #[inline]
    pub fn span(&self, a: Mark, b: Mark) -> (u32, u32) {
        let p = self.period;
        let (fine, wrapped) = if b.cycles >= a.cycles {
            (b.cycles.wrapping_sub(a.cycles), 0)
        } else {
            (b.cycles.wrapping_add(p).wrapping_sub(a.cycles), 1)
        };
        // Saturating, by a compare and a 32-bit multiply (`saturating_mul`
        // is a 64-bit multiply call on the Cortex-M0+).
        let dt = b.tick.wrapping_sub(a.tick);
        let coarse = if dt > u32::MAX >> 1 {
            // `b` before `a` (a pair out of order): the cycles alone.
            0
        } else if dt > u32::MAX.checked_div(self.per_tick).unwrap_or(0) {
            u32::MAX
        } else {
            dt.wrapping_mul(self.per_tick)
        };
        let half = p >> 1;
        let mut d = fine;
        let mut k = 0u32;
        while d.saturating_add(half) < coarse {
            if k >= MAX_PERIODS {
                return (coarse.max(d), k.saturating_add(wrapped));
            }
            d = d.saturating_add(p);
            k = k.saturating_add(1);
        }
        (d, k.saturating_add(wrapped))
    }

    /// Cycles from `a` to `b` ([`Cycles::span`]).
    #[inline]
    pub fn between(&self, a: Mark, b: Mark) -> u32 {
        self.span(a, b).0
    }

    /// `cycles` in device ticks, rounded up (a maximum).
    pub fn ticks_up(&self, cycles: u32) -> u32 {
        cycles.div_ceil(self.per_tick.max(1))
    }

    /// `cycles` in device ticks, rounded to nearest (a mean).
    pub fn ticks_near(&self, cycles: u32) -> u32 {
        let t = self.per_tick.max(1);
        cycles.saturating_add(t >> 1).checked_div(t).unwrap_or(0)
    }
}

/// The points of one tick, as the tick reads them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickMarks {
    /// The tick's number (the liveness count, one per SysTick entry).
    pub seq: u32,
    /// The body's start.
    pub entry: Mark,
    /// The end of fw-core's fast path.
    pub fast_end: Mark,
    /// The end of the chore.
    pub chore_end: Mark,
    /// The end of the previous tick's body (its handler's last point).
    pub prev_end: Mark,
}

/// Word layout of a snapshot ([`TickStats::fill`]); costs in core cycles.
pub mod word {
    use kiseki_proto::TIMING_CHORES;
    /// Whole body: maximum, running mean.
    pub const TICK: usize = 0;
    /// Fast path: maximum, running mean.
    pub const FAST: usize = 2;
    /// Per chore: maxima (`TIMING_CHORES` words), then running means.
    pub const CHORES: usize = 4;
    /// Fast path of ticks in which a segment started: maximum, mean.
    pub const START: usize = CHORES + 2 * TIMING_CHORES;
    /// Fast path of the other moving ticks: maximum, mean.
    pub const PLAIN: usize = START + 2;
    /// Ticks in which a segment started, since the last snapshot.
    pub const START_TICKS: usize = PLAIN + 2;
    /// Longest entry lateness since the last snapshot, counted from the
    /// end of the previous tick's body (or from the trigger, when the
    /// body ended before it).
    pub const LATE: usize = START_TICKS + 1;
    /// Longest part of an entry's lateness spent while the previous
    /// tick's body still ran (the tick's own overrun), since the last
    /// snapshot.
    pub const LATE_OWN: usize = LATE + 1;
    /// SysTick triggers lost (merged into a later entry) since boot.
    pub const LOST: usize = LATE_OWN + 1;
    /// Overrunning ticks while moving since boot (the board's count).
    pub const OVERRUNS: usize = LOST + 1;
    /// Motor ticks still behind after the catch-up cap since boot
    /// (fw-core's count).
    pub const CATCH_UP: usize = OVERRUNS + 1;
    /// A timed step output's statistics ([`super::put_step`]): the
    /// counters of [`super::StepCounters`] in its field order, then the
    /// output's own work per tick (maximum, running mean). Left 0 by an
    /// image without one.
    pub const STEP: usize = CATCH_UP + 1;
    /// Counter words of [`STEP`].
    pub const STEP_COUNTERS: usize = 10;
    /// The step output's own work per tick: maximum, running mean.
    pub const STEP_FILL: usize = STEP + STEP_COUNTERS;
    /// 1 when [`STEP`] holds a step output's statistics.
    pub const STEP_ON: usize = STEP_FILL + 2;
    /// Words in all.
    pub const WORDS: usize = STEP_ON + 1;
}

/// A timed step output's counters since boot, in a snapshot
/// ([`word::STEP`]) and on the host's `StepDma` page (the fields of
/// `kiseki_proto::DmaTiming` of the same names). The page was made for
/// precise-dma; another output puts its own counters in the fields and
/// says which where it fills them (precise-pio: `kiseki-fw-rp`
/// `pio_step::Steps::counters`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepCounters {
    /// Steps placed.
    pub steps: u32,
    /// Steps a pulse rule moved.
    pub moved: u32,
    /// Steps placed late.
    pub late: u32,
    /// DIR changes written.
    pub dir_changes: u32,
    /// Steps not placed.
    pub lost: u32,
    /// Steps dropped by a stop.
    pub dropped: u32,
    /// Furthest write ahead (high-water, in the output's unit).
    pub ahead_max: u32,
    /// Stops of the playback with motion in flight.
    pub gate_trips: u32,
    /// Playback restarted.
    pub rearms: u32,
    /// Playback out of step or stalled.
    pub desyncs: u32,
}

impl StepCounters {
    fn words(&self) -> [u32; word::STEP_COUNTERS] {
        [
            self.steps,
            self.moved,
            self.late,
            self.dir_changes,
            self.lost,
            self.dropped,
            self.ahead_max,
            self.gate_trips,
            self.rearms,
            self.desyncs,
        ]
    }
}

/// A snapshot's step output words (after [`TickStats::fill`], when the
/// image has a timed step output): `c` and the maximum (reset) and mean of
/// `fill`, the cost in cycles of the output's own work per tick.
pub fn put_step(w: &mut [u32; word::WORDS], c: &StepCounters, fill: &mut CostStats) {
    for (x, v) in w.iter_mut().skip(word::STEP).zip(c.words()) {
        *x = v;
    }
    let mut put = |i: usize, v: u32| {
        if let Some(x) = w.get_mut(i) {
            *x = v;
        }
    };
    put(word::STEP_FILL, fill.take_max());
    put(word::STEP_FILL + 1, fill.mean());
    put(word::STEP_ON, 1);
}

/// The tick's statistics (one writer: the tick).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickStats {
    tick: CostStats,
    fast: CostStats,
    chores: [CostStats; TIMING_CHORES],
    start: CostStats,
    plain: CostStats,
    start_ticks: u32,
    late_max: u32,
    late_own: u32,
    lost: u32,
    /// The previous tick noted: its number, its entry, whether it served
    /// a snapshot (its own body then holds the copy).
    last: Option<(u32, Mark, bool)>,
    /// fw-core's segment start count at the last note.
    starts_seen: u32,
}

impl TickStats {
    /// Nothing seen.
    pub const fn new() -> Self {
        Self {
            tick: CostStats::new(),
            fast: CostStats::new(),
            chores: [CostStats::new(); TIMING_CHORES],
            start: CostStats::new(),
            plain: CostStats::new(),
            start_ticks: 0,
            late_max: 0,
            late_own: 0,
            lost: 0,
            last: None,
            starts_seen: 0,
        }
    }

    /// One tick, in its body after the chore: its fast path and chore
    /// (`chore`, fw-core's index), its entry lateness against the previous
    /// entry, and the previous tick's whole body (its end is known only
    /// now). `segment_starts`: fw-core's running count of segment starts;
    /// `moving`: a motor moves. The previous tick's body is noted only
    /// when it is the tick right before this one (no refused tick in
    /// between) and served no snapshot (the copy is not the tick's work).
    pub fn note(
        &mut self,
        c: Cycles,
        m: &TickMarks,
        chore: usize,
        segment_starts: u32,
        moving: bool,
    ) {
        let mut late = m.entry.cycles;
        let mut own = 0;
        if let Some((seq, entry, served)) = self.last
            && m.seq == seq.wrapping_add(1)
        {
            if !served {
                self.tick.note(c.between(entry, m.prev_end));
            }
            // The entry answers the first trigger after the previous
            // entry; every further reload before it was merged (lost).
            let (_, reloads) = c.span(entry, m.entry);
            if reloads >= 2 {
                let extra = reloads.wrapping_sub(1);
                self.lost = self.lost.wrapping_add(extra);
                late = late.saturating_add(extra.saturating_mul(c.period));
            }
            // The lateness is split where the previous body ended: what
            // came before it is the tick's own overrun (the trigger
            // arrived while the body still ran), what came after held the
            // entry off once the core was free. A body that ended before
            // the trigger leaves it all in the second part.
            let free = c.between(m.prev_end, m.entry);
            if free < late {
                own = late.saturating_sub(free);
                late = free;
            }
        }
        self.late_max = self.late_max.max(late);
        self.late_own = self.late_own.max(own);
        let fast = c.between(m.entry, m.fast_end);
        self.fast.note(fast);
        if let Some(s) = self.chores.get_mut(chore) {
            s.note(c.between(m.fast_end, m.chore_end));
        }
        let started = segment_starts != self.starts_seen;
        self.starts_seen = segment_starts;
        if started {
            self.start.note(fast);
            self.start_ticks = self.start_ticks.wrapping_add(1);
        } else if moving {
            self.plain.note(fast);
        }
        self.last = Some((m.seq, m.entry, false));
    }

    /// This tick served a snapshot: its whole body is left out.
    pub fn served(&mut self) {
        if let Some((_, _, s)) = &mut self.last {
            *s = true;
        }
    }

    /// A snapshot ([`word`] layout, cycles): maxima and the segment-start
    /// count reset, means kept. `overruns`, `catch_up`: the board's and
    /// fw-core's counts since boot.
    pub fn fill(&mut self, w: &mut [u32; word::WORDS], overruns: u32, catch_up: u32) {
        let mut put = |i: usize, v: u32| {
            if let Some(x) = w.get_mut(i) {
                *x = v;
            }
        };
        put(word::TICK, self.tick.take_max());
        put(word::TICK + 1, self.tick.mean());
        put(word::FAST, self.fast.take_max());
        put(word::FAST + 1, self.fast.mean());
        for (i, s) in self.chores.iter_mut().enumerate() {
            put(word::CHORES.saturating_add(i), s.take_max());
            put(
                word::CHORES.saturating_add(TIMING_CHORES).saturating_add(i),
                s.mean(),
            );
        }
        put(word::START, self.start.take_max());
        put(word::START + 1, self.start.mean());
        put(word::PLAIN, self.plain.take_max());
        put(word::PLAIN + 1, self.plain.mean());
        put(word::START_TICKS, core::mem::take(&mut self.start_ticks));
        put(word::LATE, core::mem::take(&mut self.late_max));
        put(word::LATE_OWN, core::mem::take(&mut self.late_own));
        put(word::LOST, self.lost);
        put(word::OVERRUNS, overruns);
        put(word::CATCH_UP, catch_up);
    }
}

/// The host's window (the reading side): maxima of every snapshot since
/// the host's last reset, the means and counters of the latest one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostWindow {
    max: [u32; word::WORDS],
    start_ticks: u32,
    last: [u32; word::WORDS],
    stale: bool,
    ticks0: u32,
    /// The request [`HostWindow::take`] is still waiting for.
    pending: Option<u32>,
}

impl Default for HostWindow {
    fn default() -> Self {
        Self::new()
    }
}

/// The words that are maxima since the last snapshot (merged by maximum).
fn is_max(i: usize) -> bool {
    matches!(
        i,
        word::TICK
            | word::FAST
            | word::START
            | word::PLAIN
            | word::LATE
            | word::LATE_OWN
            | word::STEP_FILL
    ) || (word::CHORES..word::CHORES + TIMING_CHORES).contains(&i)
}

impl HostWindow {
    /// An empty window from motion tick count 0.
    pub const fn new() -> Self {
        Self {
            max: [0; word::WORDS],
            start_ticks: 0,
            last: [0; word::WORDS],
            stale: false,
            ticks0: 0,
            pending: None,
        }
    }

    /// A snapshot read: merged when `fresh` (its request was answered);
    /// otherwise the window is marked stale (the tick did not serve it:
    /// tripped or not running) and keeps what it had.
    pub fn fold(&mut self, w: &[u32; word::WORDS], fresh: bool) {
        self.stale = !fresh;
        if !fresh {
            return;
        }
        for (i, (m, v)) in self.max.iter_mut().zip(w).enumerate() {
            if is_max(i) {
                *m = (*m).max(*v);
            }
        }
        let n = w.get(word::START_TICKS).copied().unwrap_or(0);
        self.start_ticks = self.start_ticks.wrapping_add(n);
        self.last = *w;
    }

    /// Take a snapshot from the tick through `mb` and fold it (core 0's
    /// side: request, wait, check, read). `may_wait` is called while the
    /// request is unanswered and says whether to go on waiting (a
    /// deadline). Returns whether the window is current.
    ///
    /// The words are read only after the request is seen answered, so a
    /// reading is one tick's snapshot. A request that is not answered in
    /// time marks the window `stale` and stays outstanding: the next call
    /// waits for the same request instead of making a new one, so a late
    /// answer is folded once, with the maxima the tick reset serving it,
    /// and the window stays stale until a request is answered.
    pub fn take(
        &mut self,
        mb: &Mailbox<{ word::WORDS }>,
        mut may_wait: impl FnMut() -> bool,
    ) -> bool {
        let g = match self.pending {
            Some(g) => g,
            None => mb.request(),
        };
        self.pending = Some(g);
        while !mb.answered(g) && may_wait() {}
        if mb.answered(g) {
            // Checked, then read: the tick writes no word until the next
            // request, which only this side makes.
            let w = mb.read();
            self.pending = None;
            self.fold(&w, true);
            true
        } else {
            self.fold(&[0; word::WORDS], false);
            false
        }
    }

    /// A new window from motion tick count `ticks`.
    pub fn reset(&mut self, ticks: u32) {
        *self = Self {
            last: self.last,
            stale: self.stale,
            pending: self.pending,
            ticks0: ticks,
            ..Self::new()
        };
    }

    /// The window as `kiseki/system/timing` reports it, in device ticks
    /// (maxima rounded up, means to nearest): `period` device ticks per
    /// motion tick, `ticks` the motion tick count now, `tripped` the
    /// overrun guard's state. A timed step output's words ([`put_step`])
    /// go to the `StepDma` page (`dma`). What this measure does not have
    /// (sites, lock holds, receive counters, the event pages) stays 0.
    pub fn timing(&self, c: Cycles, period: u32, ticks: u32, tripped: bool) -> TickTiming {
        let mx = |i: usize| c.ticks_up(self.max.get(i).copied().unwrap_or(0));
        let mean = |i: usize| c.ticks_near(self.last.get(i).copied().unwrap_or(0));
        let raw = |i: usize| self.last.get(i).copied().unwrap_or(0);
        TickTiming {
            period,
            ticks: ticks.wrapping_sub(self.ticks0),
            tick_max: mx(word::TICK),
            tick_typical: mean(word::TICK + 1),
            fast_max: mx(word::FAST),
            fast_typical: mean(word::FAST + 1),
            chore_max: core::array::from_fn(|i| mx(word::CHORES.saturating_add(i))),
            chore_typical: core::array::from_fn(|i| {
                mean(word::CHORES.saturating_add(TIMING_CHORES).saturating_add(i))
            }),
            late_max: mx(word::LATE),
            late_own: mx(word::LATE_OWN),
            lost: raw(word::LOST),
            overruns: raw(word::OVERRUNS),
            tripped,
            stale: self.stale,
            start_fast_max: mx(word::START),
            start_fast_typical: mean(word::START + 1),
            plain_fast_max: mx(word::PLAIN),
            plain_fast_typical: mean(word::PLAIN + 1),
            start_ticks: self.start_ticks,
            catch_up: raw(word::CATCH_UP),
            dma: if raw(word::STEP_ON) != 0 {
                let r = |i: usize| raw(word::STEP.saturating_add(i));
                kiseki_proto::DmaTiming {
                    on: true,
                    steps: r(0),
                    moved: r(1),
                    late: r(2),
                    dir_changes: r(3),
                    lost: r(4),
                    dropped: r(5),
                    ahead_max: r(6),
                    gate_trips: r(7),
                    rearms: r(8),
                    desyncs: r(9),
                    fill: [mx(word::STEP_FILL), mean(word::STEP_FILL + 1)],
                }
            } else {
                kiseki_proto::DmaTiming::default()
            },
            ..TickTiming::default()
        }
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// The RP2040's: 125 MHz core, 1 MHz device tick, 10 kHz motion tick.
    const C: Cycles = Cycles {
        period: 12_500,
        per_tick: 125,
    };
    const RELOAD: u32 = 12_499;

    /// A point `t` cycles after time 0, where SysTick reloaded (time 0 is
    /// a reload, and device tick 1000 + t / 125, plus `skew` cycles of
    /// read skew on the device tick).
    fn at(t: u64, skew: u64) -> Mark {
        let since = (t % 12_500) as u32;
        Mark::new(
            RELOAD,
            RELOAD - since,
            1_000u32.wrapping_add(((t + skew) / 125) as u32),
        )
    }

    #[test]
    fn mark_counts_cycles_since_the_reload() {
        assert_eq!(Mark::new(RELOAD, RELOAD, 7).cycles, 0);
        assert_eq!(Mark::new(RELOAD, 0, 7).cycles, RELOAD);
        // A value above the reload (cannot happen) saturates to 0.
        assert_eq!(Mark::new(RELOAD, RELOAD + 5, 7).cycles, 0);
    }

    #[test]
    fn span_within_a_period_is_exact_to_the_cycle() {
        for (a, b) in [(30u64, 31u64), (30, 9_000), (100, 12_499), (0, 0)] {
            assert_eq!(C.span(at(a, 0), at(b, 0)), ((b - a) as u32, 0), "{a}..{b}");
        }
    }

    #[test]
    fn span_across_reloads_counts_whole_periods() {
        // Across one reload, several, and an exact multiple of the period.
        for (a, b, reloads) in [
            (12_000u64, 12_600u64, 1u32),
            (40, 12_540, 1),
            (40, 12_499, 0),
            (40, 12_500, 1),
            (40, 25_041, 2),
            (5_000, 5_000 + 7 * 12_500 + 3, 7),
            (5_000, 5_000 + 3 * 12_500, 3),
        ] {
            for skew in [0, 3, 60, 124] {
                assert_eq!(
                    C.span(at(a, skew), at(b, 0)),
                    ((b - a) as u32, reloads),
                    "{a}..{b} skew {skew}"
                );
            }
        }
    }

    #[test]
    fn span_tolerates_the_device_tick_wrapping() {
        let a = Mark {
            cycles: 100,
            tick: u32::MAX - 10,
        };
        // 150 device ticks later = 18 750 cycles: one reload, 6 250 cycles on.
        let b = Mark {
            cycles: 6_350,
            tick: 139,
        };
        assert_eq!(C.span(a, b), (18_750, 1));
    }

    #[test]
    fn span_of_a_pair_out_of_order_is_not_a_huge_time() {
        // `b` read a device tick before `a`: the cycles within a period,
        // not a 34-second span.
        let a = Mark {
            cycles: 500,
            tick: 2_000,
        };
        let b = Mark {
            cycles: 300,
            tick: 1_999,
        };
        let (d, _) = C.span(a, b);
        assert!(d <= C.period, "{d}");
    }

    #[test]
    fn span_beyond_the_count_is_the_coarse_time() {
        let a = at(0, 0);
        let b = at(100 * 12_500 + 17, 0);
        let (d, k) = C.span(a, b);
        assert_eq!(k, MAX_PERIODS);
        // The device tick time (10 001 device ticks), not a wrong small span.
        assert_eq!(d, 100 * 12_500);
    }

    #[test]
    fn device_tick_conversion_rounds_maxima_up_and_means_to_nearest() {
        assert_eq!(C.ticks_up(0), 0);
        assert_eq!(C.ticks_up(1), 1);
        assert_eq!(C.ticks_up(125), 1);
        assert_eq!(C.ticks_up(126), 2);
        assert_eq!(C.ticks_near(62), 0);
        assert_eq!(C.ticks_near(63), 1);
        assert_eq!(C.ticks_near(187), 1);
        assert_eq!(C.ticks_near(188), 2);
    }

    /// The marks of a tick entering `late` cycles after reload `n`,
    /// fast path `fast`, chore `chore` cycles, the previous body having
    /// ended at `prev_end` (absolute cycles).
    fn tick(seq: u32, n: u64, late: u64, fast: u64, chore: u64, prev_end: u64) -> TickMarks {
        let t0 = n * 12_500 + late;
        TickMarks {
            seq,
            entry: at(t0, 0),
            fast_end: at(t0 + fast, 0),
            chore_end: at(t0 + fast + chore, 0),
            prev_end: at(prev_end, 0),
        }
    }

    fn words(s: &mut TickStats) -> [u32; word::WORDS] {
        let mut w = [0; word::WORDS];
        s.fill(&mut w, 0, 0);
        w
    }

    #[test]
    fn whole_body_is_noted_one_tick_later_from_entry_to_handler_end() {
        let mut s = TickStats::new();
        s.note(C, &tick(1, 1, 40, 3_000, 500, 0), 0, 0, true);
        // The first tick's end (8 000 cycles after its entry) comes with
        // the second.
        s.note(C, &tick(2, 2, 40, 3_000, 500, 12_540 + 8_000), 1, 0, true);
        let w = words(&mut s);
        assert_eq!(w[word::TICK], 8_000);
        assert_eq!(w[word::FAST], 3_000);
        assert_eq!(w[word::CHORES], 500);
        assert_eq!(w[word::CHORES + 1], 500);
        assert_eq!(w[word::LATE], 40);
        assert_eq!(w[word::LOST], 0);
        // Maxima restart, the means stay.
        let w2 = words(&mut s);
        assert_eq!((w2[word::TICK], w2[word::FAST]), (0, 0));
        assert_eq!(w2[word::FAST + 1], w[word::FAST + 1]);
    }

    #[test]
    fn a_body_longer_than_its_period_is_measured_whole() {
        let mut s = TickStats::new();
        s.note(C, &tick(1, 1, 0, 14_000, 400, 0), 0, 0, true);
        // It ended 15 000 cycles after its entry: the next entry
        // tail-chains (one trigger pending, none lost) 40 cycles after
        // the body ended, late by the overrun.
        let end = 12_500 + 15_000;
        s.note(C, &tick(2, 2, 2_540, 100, 100, end), 0, 0, true);
        let w = words(&mut s);
        assert_eq!(w[word::FAST], 14_000);
        assert_eq!(w[word::TICK], 15_000);
        assert_eq!(w[word::LOST], 0);
        // The overrun is the tick's own; only the 40 cycles after the
        // end are the entry's.
        assert_eq!(w[word::LATE], 40);
        assert_eq!(w[word::LATE_OWN], 2_500);
    }

    #[test]
    fn lateness_is_split_where_the_previous_body_ended() {
        let mut s = TickStats::new();
        s.note(C, &tick(1, 1, 40, 100, 100, 0), 0, 0, false);
        // The previous body ended 1 000 cycles after the trigger of the
        // next tick (reload 2 at 25 000); the entry came 1 800 after it:
        // 1 000 of the tick's own overrun, 800 held off once free.
        let end = 25_000 + 1_000;
        s.note(C, &tick(2, 2, 1_800, 100, 100, end), 0, 0, false);
        let w = words(&mut s);
        assert_eq!((w[word::LATE], w[word::LATE_OWN]), (800, 1_000));
        // A body that ended before the trigger: all of it is `late`,
        // nothing own. Maxima of each part are kept apart.
        s.note(C, &tick(3, 3, 300, 100, 100, 26_800 + 500), 0, 0, false);
        s.note(C, &tick(4, 4, 90, 100, 100, 37_800 + 100), 0, 0, false);
        let w = words(&mut s);
        assert_eq!((w[word::LATE], w[word::LATE_OWN]), (300, 0));
        // Not paired (a gap in the tick numbers): the whole entry time.
        s.note(C, &tick(9, 9, 60, 100, 100, 0), 0, 0, false);
        let w = words(&mut s);
        assert_eq!((w[word::LATE], w[word::LATE_OWN]), (60, 0));
    }

    #[test]
    fn merged_triggers_count_as_lost_and_lateness_runs_from_the_oldest() {
        let mut s = TickStats::new();
        s.note(C, &tick(1, 1, 50, 100, 100, 0), 0, 0, false);
        // The next entry 3 reloads on (two triggers merged), 70 cycles
        // after the last reload: late by two periods plus 70.
        s.note(C, &tick(2, 4, 70, 100, 100, 12_550 + 3_000), 0, 0, false);
        let w = words(&mut s);
        assert_eq!(w[word::LOST], 2);
        assert_eq!(w[word::LATE], 2 * 12_500 + 70);
        assert_eq!(w[word::LATE_OWN], 0);
        assert_eq!(w[word::TICK], 3_000);
        // Since boot: not reset by a snapshot.
        assert_eq!(words(&mut s)[word::LOST], 2);
    }

    #[test]
    fn a_gap_in_the_tick_numbers_skips_the_pairing() {
        let mut s = TickStats::new();
        s.note(C, &tick(1, 1, 50, 100, 100, 0), 0, 0, false);
        // Tick 2 refused (not noted); tick 3's previous end is tick 2's.
        s.note(C, &tick(3, 3, 60, 100, 100, 25_000 + 9_000), 0, 0, false);
        let w = words(&mut s);
        assert_eq!(w[word::TICK], 0);
        assert_eq!(w[word::LOST], 0);
        assert_eq!(w[word::LATE], 60);
    }

    #[test]
    fn a_tick_that_served_a_snapshot_is_left_out_of_the_whole_body() {
        let mut s = TickStats::new();
        s.note(C, &tick(1, 1, 40, 100, 100, 0), 0, 0, false);
        s.served();
        s.note(C, &tick(2, 2, 40, 100, 100, 12_540 + 9_000), 0, 0, false);
        s.note(C, &tick(3, 3, 40, 100, 100, 25_040 + 700), 0, 0, false);
        assert_eq!(words(&mut s)[word::TICK], 700);
    }

    #[test]
    fn fast_path_split_by_segment_start_and_motion() {
        let mut s = TickStats::new();
        // Idle (no motion, no start): neither.
        s.note(C, &tick(1, 1, 40, 900, 0, 0), 0, 0, false);
        // A segment started (count 0 -> 1).
        s.note(C, &tick(2, 2, 40, 5_000, 0, 0), 0, 1, true);
        // Moving, no start.
        s.note(C, &tick(3, 3, 40, 2_000, 0, 0), 0, 1, true);
        // Two starts in one tick count as one tick.
        s.note(C, &tick(4, 4, 40, 6_000, 0, 0), 0, 3, true);
        let w = words(&mut s);
        assert_eq!(w[word::START], 6_000);
        assert_eq!(w[word::PLAIN], 2_000);
        assert_eq!(w[word::START_TICKS], 2);
        assert_eq!(w[word::FAST], 6_000);
        assert_eq!(words(&mut s)[word::START_TICKS], 0);
    }

    #[test]
    fn an_unknown_chore_index_is_ignored() {
        let mut s = TickStats::new();
        s.note(C, &tick(1, 1, 40, 100, 300, 0), TIMING_CHORES, 0, false);
        let w = words(&mut s);
        assert!(w[word::CHORES..word::START].iter().all(|&x| x == 0));
        assert_eq!(w[word::FAST], 100);
    }

    #[test]
    fn host_window_merges_maxima_sums_starts_and_converts() {
        let mut h = HostWindow::new();
        let mut a = [0u32; word::WORDS];
        a[word::TICK] = 9_000; // 72 us
        a[word::TICK + 1] = 6_260; // replaced by the next snapshot's mean
        a[word::FAST] = 5_001; // 40.008 us -> 41 (up)
        a[word::START_TICKS] = 3;
        a[word::LATE] = 100;
        a[word::LOST] = 4;
        a[word::OVERRUNS] = 2;
        a[word::CATCH_UP] = 9;
        h.fold(&a, true);
        let mut b = [0u32; word::WORDS];
        b[word::TICK] = 1_250;
        b[word::TICK + 1] = 6_400; // 51.2 us -> 51
        b[word::START_TICKS] = 2;
        b[word::LOST] = 5;
        b[word::CHORES + 2] = 250;
        h.fold(&b, true);
        let t = h.timing(C, 100, 777, false);
        assert_eq!(t.period, 100);
        assert_eq!(t.ticks, 777);
        assert_eq!(t.tick_max, 72);
        assert_eq!(t.tick_typical, 51);
        assert_eq!(t.fast_max, 41);
        assert_eq!(t.late_max, 1);
        assert_eq!(t.chore_max[2], 2);
        assert_eq!(t.start_ticks, 5);
        // Counters since boot: the latest snapshot's.
        assert_eq!((t.lost, t.overruns, t.catch_up), (5, 0, 0));
        assert!(!t.stale && !t.tripped && !t.precise_interrupt && !t.dma.on);
        // A new window: maxima and the start count from zero, the motion
        // tick count from the reset, the means and counters kept.
        h.reset(700);
        let t = h.timing(C, 100, 777, true);
        assert_eq!((t.tick_max, t.start_ticks, t.ticks), (0, 0, 77));
        assert_eq!((t.tick_typical, t.lost), (51, 5));
        assert!(t.tripped);
    }

    #[test]
    fn step_output_words_go_to_the_dma_page() {
        let c = StepCounters {
            steps: 1,
            moved: 2,
            late: 3,
            dir_changes: 4,
            lost: 5,
            dropped: 6,
            ahead_max: 7,
            gate_trips: 8,
            rearms: 9,
            desyncs: 10,
        };
        let mut fill = CostStats::new();
        fill.note(2_000); // 16 us
        let mut h = HostWindow::new();
        let mut s = TickStats::new();
        let mut a = [0u32; word::WORDS];
        s.fill(&mut a, 0, 0);
        put_step(&mut a, &c, &mut fill);
        // Taken: the next snapshot's maximum starts from zero.
        assert_eq!(fill.take_max(), 0);
        h.fold(&a, true);
        let mut b = [0u32; word::WORDS];
        fill.note(1_001); // 8.008 us -> 9 (up)
        put_step(&mut b, &StepCounters { steps: 11, ..c }, &mut fill);
        h.fold(&b, true);
        let d = h.timing(C, 100, 0, false).dma;
        assert!(d.on);
        // Counters: the latest snapshot's; the fill maximum merged over
        // the window, its mean the latest.
        assert_eq!(
            [
                d.steps,
                d.moved,
                d.late,
                d.dir_changes,
                d.lost,
                d.dropped,
                d.ahead_max,
                d.gate_trips,
                d.rearms,
                d.desyncs
            ],
            [11, 2, 3, 4, 5, 6, 7, 8, 9, 10]
        );
        assert_eq!(d.fill[0], 16);
        assert_eq!(d.fill[1], C.ticks_near(b[word::STEP_FILL + 1]));
        // The other words are untouched by `put_step`.
        assert_eq!(b[word::TICK], 0);
        // Without the step words the page is off.
        let mut h = HostWindow::new();
        h.fold(&[0; word::WORDS], true);
        assert!(!h.timing(C, 100, 0, false).dma.on);
    }

    #[test]
    fn host_window_keeps_its_values_on_an_unanswered_request() {
        let mut h = HostWindow::new();
        let mut a = [0u32; word::WORDS];
        a[word::TICK] = 1_000;
        a[word::START_TICKS] = 3;
        h.fold(&a, true);
        // The same words again, unanswered: not counted twice.
        h.fold(&a, false);
        let t = h.timing(C, 100, 0, false);
        assert!(t.stale);
        assert_eq!((t.tick_max, t.start_ticks), (8, 3));
        h.fold(&a, true);
        assert!(!h.timing(C, 100, 0, false).stale);
    }

    /// The snapshot crosses cores through the mailbox: a tick thread notes
    /// ticks whose fast path and chore are both `n` cycles and serves
    /// requests; every snapshot the reader sees answered is one tick's
    /// (fast max equal to the chore max of the same snapshot).
    #[test]
    fn snapshots_through_the_mailbox_are_consistent() {
        use core::sync::atomic::{AtomicBool, Ordering};
        let mb: Mailbox<{ word::WORDS }> = Mailbox::new();
        let stop = AtomicBool::new(false);
        let rounds = if cfg!(miri) { 4 } else { 300 };
        /// Stops the tick thread however the reader ends (a failed
        /// assertion included).
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        std::thread::scope(|sc| {
            sc.spawn(|| {
                let mut s = TickStats::new();
                let mut seen = 0;
                let mut seq = 0u32;
                let mut left = rounds * 100_000;
                while !stop.load(Ordering::Acquire) && left > 0 {
                    left -= 1;
                    seq = seq.wrapping_add(1);
                    let n = u64::from(seq % 5_000) + 1;
                    let mut m = tick(seq, u64::from(seq), 40, n, n, 0);
                    m.prev_end = m.entry;
                    s.note(C, &m, 0, 0, true);
                    if mb.serve(&mut seen, |w| s.fill(w, seq, seq)) {
                        s.served();
                    }
                    std::thread::yield_now();
                }
            });
            let _stop = Stop(&stop);
            let mut h = HostWindow::new();
            for _ in 0..rounds {
                let mut spins = 0u32;
                let fresh = h.take(&mb, || {
                    spins += 1;
                    std::thread::yield_now();
                    spins < 1_000_000
                });
                assert!(fresh);
                // `take` folds the words; the last snapshot is one tick's.
                let w = h.last;
                assert_eq!(w[word::FAST], w[word::CHORES]);
                assert_eq!(w[word::OVERRUNS], w[word::CATCH_UP]);
            }
        });
    }

    /// Core 1 as a test sees it: serves a snapshot (the words `fill`
    /// writes) when asked.
    fn serve(
        mb: &Mailbox<{ word::WORDS }>,
        seen: &mut u32,
        fill: impl FnOnce(&mut [u32; word::WORDS]),
    ) -> bool {
        mb.serve(seen, fill)
    }

    #[test]
    fn take_on_the_normal_path_folds_the_answered_snapshot() {
        let mb: Mailbox<{ word::WORDS }> = Mailbox::new();
        let mut seen = 0;
        let mut h = HostWindow::new();
        let fresh = h.take(&mb, || {
            // Core 1 answers during the wait.
            serve(&mb, &mut seen, |w| {
                w[word::FAST] = 3_000;
                w[word::START_TICKS] = 2;
            });
            true
        });
        assert!(fresh);
        let t = h.timing(C, 100, 0, false);
        assert!(!t.stale);
        assert_eq!((t.fast_max, t.start_ticks), (24, 2));
        // Answered before the wait: it never waits.
        let fresh = h.take(&mb, || {
            serve(&mb, &mut seen, |w| w[word::START_TICKS] = 1);
            true
        });
        assert!(fresh);
        assert_eq!(h.timing(C, 100, 0, false).start_ticks, 3);
    }

    /// The reviewer's case: the wait gives up, core 1 answers late. The
    /// old snapshot is never folded as fresh, and the late one is folded
    /// once and whole.
    #[test]
    fn a_request_answered_late_is_folded_once_and_not_lost() {
        let mb: Mailbox<{ word::WORDS }> = Mailbox::new();
        let mut seen = 0;
        let mut h = HostWindow::new();
        // A first snapshot: 3 starts, a 40 us fast path.
        assert!(h.take(&mb, || {
            serve(&mb, &mut seen, |w| {
                w[word::FAST] = 5_000;
                w[word::START_TICKS] = 3;
            });
            true
        }));
        // The wait runs out: stale, the words (still the first
        // snapshot's) are not folded again.
        assert!(!h.take(&mb, || false));
        let t = h.timing(C, 100, 0, false);
        assert!(t.stale);
        assert_eq!((t.fast_max, t.start_ticks), (40, 3));
        // And again: still stale, still the same request.
        assert!(!h.take(&mb, || false));
        assert!(h.timing(C, 100, 0, false).stale);
        // Core 1 answers the request late, with the maxima of the slow
        // interval: 88 us, 5 starts.
        assert!(serve(&mb, &mut seen, |w| {
            w[word::TICK] = 11_000;
            w[word::START_TICKS] = 5;
        }));
        // The next call folds that snapshot (once) and is current.
        assert!(h.take(&mb, || false));
        let t = h.timing(C, 100, 0, false);
        assert!(!t.stale);
        assert_eq!((t.tick_max, t.start_ticks), (88, 8));
        // A call after it asks anew; nothing of the late snapshot again.
        assert!(h.take(&mb, || {
            serve(&mb, &mut seen, |w| w[word::START_TICKS] = 1);
            true
        }));
        assert_eq!(h.timing(C, 100, 0, false).start_ticks, 9);
    }

    #[test]
    fn two_requests_in_a_row_and_the_counter_wrapping() {
        // The request counter wraps from u32::MAX to 0 and on.
        let mb: Mailbox<{ word::WORDS }> = Mailbox::starting_at(u32::MAX - 1);
        let mut seen = u32::MAX - 1;
        let mut h = HostWindow::new();
        for i in 1..=5u32 {
            assert!(h.take(&mb, || {
                assert!(serve(&mb, &mut seen, |w| {
                    w[word::START_TICKS] = i;
                    w[word::TICK] = 1_250 * i;
                }));
                true
            }));
            let t = h.timing(C, 100, 0, false);
            assert!(!t.stale);
            assert_eq!(t.tick_max, 10 * i);
            assert_eq!(t.start_ticks, i * (i + 1) / 2);
        }
        // A timeout right after the wrap: stale, then the late answer.
        assert!(!h.take(&mb, || false));
        assert!(serve(&mb, &mut seen, |w| w[word::START_TICKS] = 100));
        assert!(h.take(&mb, || false));
        assert_eq!(h.timing(C, 100, 0, false).start_ticks, 115);
    }
}
