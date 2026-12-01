// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motion-interrupt overrun guard (user requirement, DECIDED 2026-11-28:
//! background work must never keep USB from coming up).
//!
//! The motion interrupt (SysTick) preempts thread mode, where USB, the
//! supervisor and the driver bus run. A body that takes (nearly) its whole
//! period leaves thread mode (nearly) nothing: on hardware test 17 the
//! board never enumerated. The firmware's interrupt wrapper feeds every
//! tick's body to a [`TickGuard`] as the TIM2 reading at handler entry and
//! at its end. Two rules trip it; on a trip the wrapper makes every output
//! safe, latches `TickOverrun` and from then on runs only a liveness
//! counter, so thread mode gets the core.
//!
//! * **Per tick** (fast): [`TRIP_TICKS`] (8, DECIDED 2026-11-28) ticks in a
//!   row whose body costs at least [`budget`] = 7/8 of the period.
//! * **Window** (duty): over every [`WINDOW_TICKS`] (64) ticks, the bodies'
//!   total cost is at least 7/8 of the time from the first body's entry to
//!   the last body's end. This catches alternating long and short ticks
//!   that the per-tick rule misses.
//!
//! Together they guarantee thread mode about 1/8 of the core (less the
//! uncounted entry/exit, see below: about 11 %) averaged
//! over every 64-tick window (6.4 ms in a G0 burst image at 10 kHz: 0.8
//! ms, 51 200 cycles on the G0, far more than a USB control transfer
//! needs; 3.2 ms at the H723's 20 kHz); the per-tick rule ends a steady
//! overload after 8 ticks (0.8 ms at 10 kHz, 0.4 ms at 20 kHz). Both
//! fractions are PROPOSED.
//!
//! **Why 7/8, not 3/4.** A G0 streaming four motors at the step limit was
//! budgeted at up to 40 us = 320 device ticks = 80 % of the period (the
//! first estimate, `docs/motion.md`): a 3/4 budget would trip a legitimate
//! print at the step limit. The burst cost model (`step::G0_BURST_COST`,
//! fitted by hardware test #73) measures its ticks against this budget
//! (700 of the G0 burst image's 800 device ticks at 10 kHz; it was 350 of
//! 400 at 20 kHz). 7/8 sits above that
//! and below a body that leaves thread mode nearly nothing (the 443 of
//! hardware test 17, or 95 %).
//!
//! **Only the body counts.** Cost is measured from handler entry, so a
//! SysTick that entered late because thread mode held the lock
//! (`Device::handle`) costs nothing extra: late entry is thread mode using
//! the core, not starving. The window's elapsed time is wall time (TIM2),
//! so one long tick (missed periods collapse into one pending SysTick) is
//! weighed against the time it took, not against one period. "Next tick
//! already pending" is not a criterion: late entry explains it too often
//! (false trips while streaming), and a body that really overruns is
//! caught by its cost. TIM2 is frozen in a debug halt, so a halt inside
//! the body costs nothing either.
//!
//! **Why 8.** A single long tick is legitimate (an ADC sample with the
//! thermal checks, an eddy probe batch, a catch-up after the lock was held), and
//! so are a few in a row; 8 in a row above 7/8 is not.
//!
//! **One long tick near the budget.** A single tick of length `L` in a
//! window whose other 63 ticks cost `c` each trips the window when
//! `L + 63c >= 7/8 (L + 63P)`, i.e. `L >= (55.125 P - 63 c) / 0.125`:
//! at `c = 0.8 P` (four motors at the step limit) `L >= 38 P` (1.9 ms);
//! at the idle maximum before the split (`0.64 P`) `L >= 118 P`. That is
//! the rule working (thread mode did get less than 1/8 of that window),
//! but it means no tick-side action may take more than about 1.5 ms while
//! moving (the host-loss action is far below it since ksk-2v2n; test
//! `one_long_tick_in_a_busy_window`).
//!
//! **Uneven ticks by design.** Since ksk-2v2n the tick is the fast path
//! plus one housekeeping item of a fixed rotation, so cost varies from tick
//! to tick (the thermal slot every 4th tick, a report every 16th sample).
//! The per-tick rule needs 8 in a row: a rotation never makes 8 heavy
//! ticks in a row unless the fast path itself is over budget, which is
//! what the rule is for; the window averages the rotation out (test
//! `rotation_pattern_near_the_budget`).
//!
//! **Thread mode's real share.** `start` is read after exception entry and
//! `end` before the guard's own lock, verdict and exception return: about
//! 30-50 cycles (4-6 device ticks, 1-1.5 % of the period on the G0) per
//! tick are not counted. The floor thread mode keeps is therefore about
//! 11 %, not 12.5 %.
//!
//! **What it cannot catch.** A single tick that never returns (a loop in
//! fw-core): nothing runs the check, and no second interrupt watches the
//! first. The IWDG (when enabled) resets the chip then: the supervisor
//! cannot feed it from a starved thread mode.

/// Consecutive over-budget ticks that trip the guard (DECIDED 2026-11-28).
pub const TRIP_TICKS: u8 = 8;

/// Ticks per duty window. PROPOSED.
pub const WINDOW_TICKS: u8 = 64;

/// Budget: 7/8 of `period` (by shift, no divide), per tick and for the
/// window's elapsed time. PROPOSED.
pub const fn budget(period: u32) -> u32 {
    period.saturating_sub(period >> 3)
}

/// Verdict for one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Within budget, or not yet enough in a row.
    Ok,
    /// Trip now: make everything safe, latch the fault, stop the work.
    Trip,
    /// Already tripped: run nothing but the liveness counter.
    Tripped,
}

/// The guard's state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickGuard {
    run: u8,
    tripped: bool,
    window_n: u8,
    window_start: u32,
    window_cost: u32,
}

impl TickGuard {
    /// A guard that has seen nothing.
    pub const fn new() -> Self {
        Self {
            run: 0,
            tripped: false,
            window_n: 0,
            window_start: 0,
            window_cost: 0,
        }
    }

    /// Tripped (stays so until reset).
    pub const fn tripped(&self) -> bool {
        self.tripped
    }

    /// Record one tick body: `start` = TIM2 at handler entry, `end` = TIM2
    /// at its end (device ticks, wrapping), `period` = device ticks per
    /// motion tick. Moving or not makes no difference.
    pub fn tick(&mut self, start: u32, end: u32, period: u32) -> Verdict {
        self.tick_split(start, end, 0, period)
    }

    /// [`TickGuard::tick`] for a body that a higher-priority interrupt
    /// preempted for `preempted` device ticks (the timed step output's
    /// event interrupt, its own share bounded by construction): the
    /// per-tick rule judges the body's own work (`end - start -
    /// preempted`), the window rule the wall time as before (thread mode's
    /// share: the looser bound, averaged). PROPOSED.
    pub fn tick_split(&mut self, start: u32, end: u32, preempted: u32, period: u32) -> Verdict {
        if self.tripped {
            return Verdict::Tripped;
        }
        let cost = end.wrapping_sub(start);
        let own = cost.saturating_sub(preempted);
        let mut trip = false;
        if own >= budget(period) {
            self.run = self.run.saturating_add(1);
            trip |= self.run >= TRIP_TICKS;
        } else {
            self.run = 0;
        }
        if self.window_n == 0 {
            self.window_start = start;
            self.window_cost = 0;
        }
        self.window_cost = self.window_cost.saturating_add(cost);
        self.window_n = self.window_n.saturating_add(1);
        if self.window_n >= WINDOW_TICKS {
            self.window_n = 0;
            let elapsed = end.wrapping_sub(self.window_start);
            trip |= self.window_cost >= budget(elapsed);
        }
        if trip {
            self.tripped = true;
            Verdict::Trip
        } else {
            Verdict::Ok
        }
    }
}

/// Tick-cost statistics: largest cost since the last take and a running
/// mean (exponential, weight 1/16) with no division: `mean16` holds 16 x
/// the mean.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CostStats {
    max: u32,
    mean16: u32,
}

impl CostStats {
    /// Nothing seen.
    pub const fn new() -> Self {
        Self { max: 0, mean16: 0 }
    }

    /// Record one cost.
    pub fn note(&mut self, cost: u32) {
        self.max = self.max.max(cost);
        // mean16 += cost - mean16 / 16, saturating.
        self.mean16 = self
            .mean16
            .saturating_sub(self.mean16 >> 4)
            .saturating_add(cost);
    }

    /// The running mean (typical cost).
    pub const fn mean(&self) -> u32 {
        self.mean16 >> 4
    }

    /// Take the maximum since the last take (reset to 0); the mean stays.
    pub fn take_max(&mut self) -> u32 {
        core::mem::take(&mut self.max)
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod tests {
    use super::*;

    const P: u32 = 400;

    /// Feed ticks on the period grid (or right after the previous body
    /// when it ran past the next boundary: SysTick pending), entering
    /// `late(i)` after the grid point, with body costs `cost(i)`; returns
    /// the tick index of the trip.
    fn run(n: u32, cost: impl Fn(u32) -> u32, late: impl Fn(u32) -> u32) -> Option<u32> {
        let mut g = TickGuard::new();
        let mut grid = 1_000u32;
        let mut prev_end = 0u32;
        for i in 0..n {
            let start = grid.wrapping_add(late(i)).max(prev_end);
            let end = start.wrapping_add(cost(i));
            match g.tick(start, end, P) {
                Verdict::Trip => return Some(i),
                Verdict::Tripped => unreachable!(),
                Verdict::Ok => {}
            }
            prev_end = end;
            // Next grid point after the body (missed ticks collapse).
            grid = grid.wrapping_add(P);
            while grid < end {
                grid = grid.wrapping_add(P);
            }
        }
        None
    }

    #[test]
    fn steady_95_percent_trips_on_the_per_tick_rule() {
        assert_eq!(
            run(1000, |_| P * 95 / 100, |_| 0),
            Some(u32::from(TRIP_TICKS) - 1)
        );
    }

    #[test]
    fn steady_70_percent_never_trips() {
        assert_eq!(run(100_000, |_| P * 70 / 100, |_| 0), None);
        // Four motors at the step limit (hardware test 73: <= 320 = 80 %).
        assert_eq!(run(100_000, |_| 320, |_| 0), None);
        assert_eq!(run(100_000, |_| 340, |_| 0), None);
    }

    #[test]
    fn idle_30_percent_never_trips() {
        assert_eq!(run(100_000, |_| P * 30 / 100, |_| 0), None);
    }

    #[test]
    fn one_long_tick_plus_catch_up_does_not_trip() {
        // Idle 0.3 P; every 1000 ticks one of 10 P, then a 0.6 P catch-up.
        let cost = |i: u32| match i % 1000 {
            500 => 10 * P,
            501 => P * 6 / 10,
            _ => P * 3 / 10,
        };
        assert_eq!(run(100_000, cost, |_| 0), None);
        // A few long ticks in a row (fewer than TRIP_TICKS) as well.
        let cost = |i: u32| if i % 1000 < 5 { 2 * P } else { P * 3 / 10 };
        assert_eq!(run(100_000, cost, |_| 0), None);
    }

    #[test]
    fn alternating_long_short_trips_on_the_window() {
        // Per-tick rule never fires (every other tick is short) ...
        let cost = |i: u32| if i % 2 == 0 { P * 99 / 100 } else { P * 8 / 10 };
        let at = run(1000, cost, |_| 0).expect("must trip");
        // ... the window does, at its first end.
        assert_eq!(at, u32::from(WINDOW_TICKS) - 1);
        // 7 over budget, 1 short, repeated: also the window.
        let cost = |i: u32| if i % 8 == 7 { P / 5 } else { P * 98 / 100 };
        assert!(run(1000, cost, |_| 0).is_some());
        // Long ticks of 1.9 P back to back (each ends just before the
        // boundary after next): 95 % of the wall time.
        assert!(run(1000, |_| P * 19 / 10, |_| 0).is_some());
        // Alternating 0.99 / 0.6 (79.5 %) does not: thread mode keeps 1/5.
        let cost = |i: u32| if i % 2 == 0 { P * 99 / 100 } else { P * 6 / 10 };
        assert_eq!(run(100_000, cost, |_| 0), None);
    }

    #[test]
    fn late_entries_from_thread_mode_never_trip() {
        // Healthy device streaming four motors: body 0.4 P, and
        // `Device::handle` holding the lock so that every SysTick enters
        // late by a pseudo-random 0..0.95 P (the next one then often is
        // already pending when this body ends: not a criterion).
        let mut x = 12345u32;
        let lates: std::vec::Vec<u32> = (0..200_000)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (x >> 8) % (P * 95 / 100)
            })
            .collect();
        assert_eq!(run(200_000, |_| P * 4 / 10, |i| lates[i as usize]), None);
        // Catch-up after a late entry costs more: 0.6 P after each late one.
        assert_eq!(
            run(
                200_000,
                |i| if lates[i as usize] > P / 2 {
                    P * 6 / 10
                } else {
                    P * 4 / 10
                },
                |i| lates[i as usize]
            ),
            None
        );
    }

    #[test]
    fn one_long_tick_in_a_busy_window() {
        // Moving at the step limit (0.8 P) plus one host-loss-sized tick
        // (5.3 P, the pre-ksk-2v2n figure) per window: no trip.
        let cost = |i: u32| {
            if i % 64 == 10 {
                P * 53 / 10
            } else {
                P * 8 / 10
            }
        };
        assert_eq!(run(100_000, cost, |_| 0), None);
        // The documented bound: one tick of 38 P at 0.8 P trips a window.
        let cost = |i: u32| if i == 10 { 38 * P } else { P * 8 / 10 };
        assert!(run(1000, cost, |_| 0).is_some());
        // 30 P does not.
        let cost = |i: u32| if i % 64 == 10 { 30 * P } else { P * 8 / 10 };
        assert_eq!(run(100_000, cost, |_| 0), None);
    }

    #[test]
    fn rotation_pattern_near_the_budget() {
        // Fast path 0.7 P every tick, the thermal slot (every 4th tick)
        // 0.2 P more (over budget on that tick), a report every 64th: no
        // trip (never 8 in a row; window about 76 %).
        let cost = |i: u32| match i % 64 {
            0 => P * 13 / 10,
            n if n % 4 == 0 => P * 9 / 10,
            _ => P * 7 / 10,
        };
        assert_eq!(run(100_000, cost, |_| 0), None);
        // The same rotation over a fast path of 0.9 P trips.
        let cost = |i: u32| if i % 4 == 0 { P * 11 / 10 } else { P * 9 / 10 };
        assert!(run(1000, cost, |_| 0).is_some());
    }

    #[test]
    fn stays_tripped() {
        let mut g = TickGuard::new();
        let mut t = 0u32;
        while g.tick(t, t + P, P) != Verdict::Trip {
            t += P;
        }
        for _ in 0..100 {
            assert_eq!(g.tick(0, 0, P), Verdict::Tripped);
        }
        assert!(g.tripped());
    }

    #[test]
    fn budget_edges_and_wrap() {
        assert_eq!(budget(400), 350);
        assert_eq!(budget(0), 0);
        let mut g = TickGuard::new();
        for i in 0..u32::from(TRIP_TICKS) - 1 {
            // Across the TIM2 wrap.
            let s = (u32::MAX - 1000).wrapping_add(i * P);
            assert_eq!(g.tick(s, s.wrapping_add(350), P), Verdict::Ok);
        }
        assert_eq!(g.tick(5000, 5349, P), Verdict::Ok, "349 is in budget");
    }

    #[test]
    fn cost_stats_mean_and_max() {
        let mut s = CostStats::new();
        for _ in 0..200 {
            s.note(100);
        }
        assert!((99..=100).contains(&s.mean()), "{}", s.mean());
        s.note(1000);
        assert_eq!(s.take_max(), 1000);
        assert_eq!(s.take_max(), 0);
        assert!(s.mean() < 160);
        let mut s = CostStats::new();
        for _ in 0..1000 {
            s.note(u32::MAX);
        }
        assert_eq!(s.take_max(), u32::MAX);
        assert!(s.mean() > 0);
    }

    #[test]
    fn preemption_is_taken_out_of_the_per_tick_rule_only() {
        // Each body 700 of 800 wall, 300 of it the event interrupt: own
        // 400, no per-tick trip.
        let mut g = TickGuard::new();
        let mut t = 0u32;
        for _ in 0..TRIP_TICKS as u32 * 2 {
            assert_eq!(g.tick_split(t, t + 600, 300, 800), Verdict::Ok);
            t += 800;
        }
        // The same own work without the preemption taken out trips.
        let mut g = TickGuard::new();
        let mut v = Verdict::Ok;
        for i in 0..TRIP_TICKS as u32 {
            v = g.tick_split(i * 800, i * 800 + 700, 0, 800);
        }
        assert_eq!(v, Verdict::Trip);
        // The window still judges wall time: 64 bodies of 750 wall (own
        // 300) trip it.
        let mut g = TickGuard::new();
        let mut v = Verdict::Ok;
        for i in 0..WINDOW_TICKS as u32 {
            v = g.tick_split(i * 800, i * 800 + 750, 450, 800);
        }
        assert_eq!(v, Verdict::Trip);
    }
}
