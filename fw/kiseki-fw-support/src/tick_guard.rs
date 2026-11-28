// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motion-interrupt overrun guard (user requirement, DECIDED 2026-11-28:
//! background work must never keep USB from coming up).
//!
//! The motion interrupt (SysTick) preempts thread mode, where USB, the
//! supervisor and the driver bus run. A body that takes its whole period
//! (or longer: the next SysTick is already pending when it returns) leaves
//! thread mode nothing: on hardware test 17 the board never enumerated.
//! The firmware's interrupt wrapper feeds every tick's cost and the
//! "next tick already pending" flag to a [`TickGuard`]; after
//! [`TRIP_TICKS`] over-budget ticks in a row it trips: the wrapper makes
//! every output safe, latches `TickOverrun` and from then on runs only a
//! liveness counter, so thread mode gets the core.
//!
//! **Why [`TRIP_TICKS`] = 8.** A single long tick is legitimate (an ADC
//! sample with the thermal checks, a probe batch, a catch-up after
//! `Device::handle` held the lock), and so are two or three late ticks in a
//! row after it (each catches up and may still end past the next
//! period boundary). Eight in a row is never legitimate. Starvation of
//! thread mode before the trip is at most `TRIP_TICKS` x the tick cost:
//! 8 x 50 us = 0.4 ms at the period, 4 ms even at ten periods per tick.
//!
//! **What it cannot catch.** A single tick that never returns (a loop in
//! fw-core): nothing runs the check, and no second interrupt watches the
//! first. The IWDG (when enabled) resets the chip then: the supervisor
//! cannot feed it from a starved thread mode.

/// Consecutive over-budget ticks that trip the guard. PROPOSED.
pub const TRIP_TICKS: u8 = 8;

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

/// The guard's state: the current run of over-budget ticks, tripped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickGuard {
    run: u8,
    tripped: bool,
}

/// A tick's body was over budget: it cost at least the period, or the
/// next tick was already pending when it ended.
pub const fn over_budget(cost: u32, period: u32, next_pending: bool) -> bool {
    next_pending || cost >= period
}

impl TickGuard {
    /// A guard that has seen nothing.
    pub const fn new() -> Self {
        Self {
            run: 0,
            tripped: false,
        }
    }

    /// Tripped (stays so until reset).
    pub const fn tripped(&self) -> bool {
        self.tripped
    }

    /// Record one tick: `cost` in device ticks against `period`,
    /// `next_pending` = the next tick was already pending at the end of
    /// this one. Moving or not makes no difference.
    pub fn tick(&mut self, cost: u32, period: u32, next_pending: bool) -> Verdict {
        if self.tripped {
            return Verdict::Tripped;
        }
        if !over_budget(cost, period, next_pending) {
            self.run = 0;
            return Verdict::Ok;
        }
        self.run = self.run.saturating_add(1);
        if self.run >= TRIP_TICKS {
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

    #[test]
    fn trips_after_trip_ticks_in_a_row() {
        let mut g = TickGuard::new();
        for _ in 1..TRIP_TICKS {
            assert_eq!(g.tick(443, P, true), Verdict::Ok);
        }
        assert_eq!(g.tick(443, P, true), Verdict::Trip);
        assert!(g.tripped());
    }

    #[test]
    fn pending_alone_or_cost_alone_counts() {
        let mut g = TickGuard::new();
        for i in 0..TRIP_TICKS {
            // Alternate: a short body that ended with the next tick due
            // (entered late), a body as long as the period.
            let v = if i % 2 == 0 {
                g.tick(10, P, true)
            } else {
                g.tick(P, P, false)
            };
            assert_eq!(v == Verdict::Trip, i + 1 == TRIP_TICKS);
        }
    }

    #[test]
    fn a_single_long_tick_does_not_trip() {
        let mut g = TickGuard::new();
        for _ in 0..10_000 {
            assert_eq!(g.tick(200, P, false), Verdict::Ok);
            // One very long tick (many periods) now and then.
            assert_eq!(g.tick(40 * P, P, true), Verdict::Ok);
            assert_eq!(g.tick(200, P, false), Verdict::Ok);
        }
        assert!(!g.tripped());
    }

    #[test]
    fn a_good_tick_resets_the_run() {
        let mut g = TickGuard::new();
        for _ in 0..1000 {
            for _ in 1..TRIP_TICKS {
                assert_eq!(g.tick(500, P, true), Verdict::Ok);
            }
            assert_eq!(g.tick(P - 1, P, false), Verdict::Ok);
        }
        assert!(!g.tripped());
    }

    #[test]
    fn stays_tripped() {
        let mut g = TickGuard::new();
        while g.tick(900, P, true) != Verdict::Trip {}
        for _ in 0..100 {
            assert_eq!(g.tick(0, P, false), Verdict::Tripped);
        }
        assert!(g.tripped());
    }

    #[test]
    fn over_budget_edges() {
        assert!(!over_budget(P - 1, P, false));
        assert!(over_budget(P, P, false));
        assert!(over_budget(0, P, true));
        assert!(over_budget(u32::MAX, P, false));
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
}
