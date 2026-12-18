// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The motion tick's place on the SysTick grid (ksk-dphk fix round).
//!
//! The motion interrupt (SysTick) fires every `period` device ticks; its
//! entry comes some time after the trigger (interrupt-masked sections,
//! another exception, the previous body still running). fw-core decides
//! which samples are due against the tick's scheduled time
//! (`Clock::tick_time`), not its entry time, so that entry jitter never
//! makes one tick play no sample and the next play two.
//!
//! The grid is anchored once, on the first tick, at the trigger time
//! itself: the entry time minus the time SysTick has counted since its
//! reload (`first_trigger`, read by the firmware from the SysTick counter;
//! SysTick and the device-tick timer run from the same clock source, so the
//! grid never drifts). After that every scheduled time is the previous
//! one plus a period, or plus k + 1 periods when the entry came k whole
//! periods late (SysTick keeps one pending bit: the k triggers in between
//! are lost and counted). Entry jitter never moves the grid. An entry
//! before its expected time (at most one device tick, from rounding the
//! anchor to device ticks) keeps the grid and counts as zero lateness.
//!
//! Pure, no unsafe, wrapping 32-bit arithmetic only; the one division is
//! on the rare lost-tick branch.

/// The result of placing one tick entry on the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    /// Scheduled time of this tick (device ticks, on the grid).
    pub at: u32,
    /// Entry lateness versus the oldest pending trigger (device ticks,
    /// 0 for an entry at or before its expected time).
    pub late: u32,
    /// Triggers lost before this entry (whole periods of lateness).
    pub lost: u32,
}

/// The grid: the expected time of the next tick, `None` before the first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickGrid {
    expected: Option<u32>,
}

impl TickGrid {
    /// No tick seen yet.
    pub const fn new() -> Self {
        Self { expected: None }
    }

    /// Expected time of the next tick entry (`None` before the first).
    pub const fn expected(&self) -> Option<u32> {
        self.expected
    }

    /// Place a tick entering at `start` (device ticks, wrapping). On the
    /// first tick only, `first_trigger` gives the time of the trigger this
    /// entry answers (the anchor); it is not called afterwards. `period`
    /// is the motion period in device ticks (non-zero; zero places every
    /// tick at its entry).
    #[inline(always)]
    pub fn place(
        &mut self,
        start: u32,
        period: u32,
        first_trigger: impl FnOnce() -> u32,
    ) -> Placed {
        let expected = match self.expected {
            Some(e) => e,
            None => first_trigger(),
        };
        // Signed distance of this entry from the expectation.
        let d = start.wrapping_sub(expected) as i32;
        let late = if d > 0 { d as u32 } else { 0 };
        let mut at = expected;
        let mut lost = 0;
        if period == 0 {
            at = start;
        } else if late >= period {
            // Rare (a lost tick): the 32-bit division is fine here.
            lost = late.checked_div(period).unwrap_or(0);
            at = at.wrapping_add(lost.wrapping_mul(period));
        }
        self.expected = Some(at.wrapping_add(period));
        Placed { at, late, lost }
    }
}

/// The trigger time of the SysTick interrupt being run, in device ticks:
/// `now` (device-tick timer) minus the core cycles SysTick has counted
/// since it reloaded (`reload - current`, plus the cycle of the reload
/// itself) at `cycles_per_tick` core cycles per device tick. Read `now`
/// and `current` back to back. Assumes the entry is less than one SysTick
/// period after the trigger (the counter only knows the phase); a later
/// first entry anchors on the most recent trigger, which is still on the
/// grid.
#[inline]
pub fn systick_trigger(now: u32, reload: u32, current: u32, cycles_per_tick: u32) -> u32 {
    let elapsed = reload.saturating_sub(current).saturating_add(1);
    let ticks = elapsed.checked_div(cycles_per_tick).unwrap_or(0);
    now.wrapping_sub(ticks)
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, clippy::indexing_slicing)]
mod tests {
    use super::*;

    const P: u32 = 800;

    fn grid_at(anchor: u32) -> TickGrid {
        let mut g = TickGrid::new();
        let p = g.place(anchor, P, || anchor);
        assert_eq!(
            p,
            Placed {
                at: anchor,
                late: 0,
                lost: 0
            }
        );
        g
    }

    #[test]
    fn first_tick_anchors_on_the_trigger_not_the_entry() {
        let mut g = TickGrid::new();
        let p = g.place(1_000 + 40, P, || 1_000);
        assert_eq!(
            p,
            Placed {
                at: 1_000,
                late: 40,
                lost: 0
            }
        );
        assert_eq!(g.expected(), Some(1_800));
    }

    #[test]
    fn first_trigger_is_read_only_once() {
        let mut g = TickGrid::new();
        let mut calls = 0;
        g.place(5, P, || {
            calls += 1;
            5
        });
        g.place(805, P, || {
            calls += 1;
            0
        });
        assert_eq!(calls, 1);
    }

    #[test]
    fn on_time_entries_follow_the_grid() {
        let mut g = grid_at(100);
        for i in 1..50u32 {
            let p = g.place(100 + i * P, P, || unreachable!());
            assert_eq!(
                p,
                Placed {
                    at: 100 + i * P,
                    late: 0,
                    lost: 0
                }
            );
        }
    }

    #[test]
    fn jittered_entries_never_move_the_grid() {
        // Jitter up to 93 device ticks, with new minima along the way
        // (the case that used to re-anchor the grid).
        let jit = [40u32, 93, 12, 0, 77, 5, 0, 60, 93, 1, 30, 0];
        let mut g = grid_at(0);
        for (i, j) in jit.iter().enumerate() {
            let t = (i as u32 + 1) * P;
            let p = g.place(t + j, P, || unreachable!());
            assert_eq!(
                p,
                Placed {
                    at: t,
                    late: *j,
                    lost: 0
                },
                "tick {i}"
            );
        }
    }

    #[test]
    fn early_entry_keeps_the_grid() {
        // One device tick early (rounding of the anchor): no re-anchor.
        let mut g = grid_at(1_000);
        let p = g.place(1_000 + P - 1, P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: 1_000 + P,
                late: 0,
                lost: 0
            }
        );
        let p = g.place(1_000 + 2 * P, P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: 1_000 + 2 * P,
                late: 0,
                lost: 0
            }
        );
    }

    #[test]
    fn late_less_than_a_period_is_not_lost() {
        let mut g = grid_at(0);
        let p = g.place(P + P - 1, P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: P,
                late: P - 1,
                lost: 0
            }
        );
        // The next entry, on time, is the next grid point (one sample).
        let p = g.place(2 * P + 3, P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: 2 * P,
                late: 3,
                lost: 0
            }
        );
    }

    #[test]
    fn late_more_than_one_period_skips_the_lost_trigger() {
        let mut g = grid_at(0);
        let p = g.place(P + P + 50, P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: 2 * P,
                late: P + 50,
                lost: 1
            }
        );
        let p = g.place(3 * P + 10, P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: 3 * P,
                late: 10,
                lost: 0
            }
        );
    }

    #[test]
    fn late_more_than_two_periods_skips_both() {
        let mut g = grid_at(0);
        let p = g.place(P + 2 * P + 1, P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: 3 * P,
                late: 2 * P + 1,
                lost: 2
            }
        );
        let p = g.place(4 * P, P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: 4 * P,
                late: 0,
                lost: 0
            }
        );
        // Exactly three periods late.
        let p = g.place(5 * P + 3 * P, P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: 8 * P,
                late: 3 * P,
                lost: 3
            }
        );
    }

    #[test]
    fn clock_wrap() {
        let a = u32::MAX - P / 2;
        let mut g = grid_at(a);
        let p = g.place(a.wrapping_add(P).wrapping_add(7), P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: a.wrapping_add(P),
                late: 7,
                lost: 0
            }
        );
        // Late by two periods across the wrap.
        let p = g.place(a.wrapping_add(4 * P).wrapping_add(9), P, || unreachable!());
        assert_eq!(
            p,
            Placed {
                at: a.wrapping_add(4 * P),
                late: 2 * P + 9,
                lost: 2
            }
        );
        // Anchor right on the wrap.
        let mut g = TickGrid::new();
        let p = g.place(3, P, || u32::MAX - 2);
        assert_eq!(
            p,
            Placed {
                at: u32::MAX - 2,
                late: 6,
                lost: 0
            }
        );
        assert_eq!(g.expected(), Some((u32::MAX - 2).wrapping_add(P)));
    }

    #[test]
    fn samples_due_once_per_tick_under_jitter() {
        // The property fw-core relies on: with a sample every period at
        // any phase, the scheduled time crosses exactly one sample per
        // tick whatever the entry jitter (no 0-then-2 pattern).
        for phase in [0u32, 1, 5, 40, 92, 93, 94, 400, 799] {
            let mut g = grid_at(0);
            let mut prev = 0u32;
            let mut seed = phase.wrapping_mul(2_654_435_761) | 1;
            for i in 1..400u32 {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let jit = seed % 94;
                let at = g.place(i * P + jit, P, || unreachable!()).at;
                // Samples due at phase + n * P with prev < t <= at.
                let due = |t: u32| (t + P - phase) / P;
                assert_eq!(due(at) - due(prev), 1, "phase {phase} tick {i}");
                prev = at;
            }
        }
    }

    #[test]
    fn zero_period_places_at_entry() {
        let mut g = grid_at(0);
        let p = g.place(123, 0, || unreachable!());
        assert_eq!(p.at, 123);
        assert_eq!(p.lost, 0);
    }

    #[test]
    fn systick_trigger_from_the_counter() {
        // G0: 64 MHz core, 8 MHz device ticks, 10 kHz: reload 6399.
        // Just reloaded (current == reload): one cycle elapsed, 0 ticks.
        assert_eq!(systick_trigger(1_000, 6_399, 6_399, 8), 1_000);
        // 320 core cycles after the trigger: 40 device ticks.
        assert_eq!(systick_trigger(1_000, 6_399, 6_399 - 319, 8), 960);
        // Across the device-tick wrap.
        assert_eq!(systick_trigger(10, 6_399, 6_399 - 159, 8), u32::MAX - 9);
        // Defensive: a current above reload, a zero ratio.
        assert_eq!(systick_trigger(7, 10, 20, 8), 7);
        assert_eq!(systick_trigger(7, 10, 0, 0), 7);
    }
}
