// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Step-pulse timing.
//!
//! The motion tick hands the step output a signed whole-step delta per motor
//! (`|delta| <= 128` by the evaluator's `D1_LIMIT`). The firmware emits it as
//! a burst of back-to-back pulses inside the tick: optional direction change,
//! direction setup time, then `|delta|` pulses of [`STEP_HIGH_NS`] high and
//! [`STEP_LOW_NS`] low. Pulses are not spread across the tick.
//!
//! A burst longer than [`MAX_STEPS_PER_TICK`] is still emitted in full (so
//! the motor position stays equal to the evaluator's), but it is reported as
//! over the limit and the firmware faults (stops all motion) right after it.
//! The limit keeps the worst-case tick cost bounded and is the board's
//! maximum step rate: `motion_hz * MAX_STEPS_PER_TICK`.
//!
//! Timing source: Trinamic TMC2209 datasheet, "STEP/DIR interface timing":
//! STEP high and low time each >= max(t_CLK + 20 ns, 100 ns); with the
//! internal ~12 MHz clock t_CLK is ~83 ns, so ~103 ns. DIR to STEP setup at
//! least 20 ns, DIR hold after STEP at least 20 ns. The values below are about 2.5x
//! those minima to leave room for the board's 100 R series resistors, input
//! capacitance, GPIO slew and clock tolerance. RECHECK against the
//! datasheet revision on hand and on the logic analyser
//! (docs/hardware-test-queue.md).

/// STEP pulse active time.
pub const STEP_HIGH_NS: u32 = 250;
/// STEP inactive time between pulses (and after the last pulse of a burst).
pub const STEP_LOW_NS: u32 = 250;
/// DIR change to the first STEP edge. Also covers DIR hold: DIR only changes
/// at the start of a burst, at least [`STEP_LOW_NS`] after the last edge.
pub const DIR_SETUP_NS: u32 = 250;

/// Most whole steps one motor may take in one motion tick. PROVISIONAL:
/// bounds the step burst to 8 x 750 ns = 6 us per motor per tick
/// (8 MHz tick: each 250 ns wait takes 250..375 ns).
pub const MAX_STEPS_PER_TICK: u32 = 8;

/// Busy-wait length in ticks of a `tick_hz` free-running counter that
/// guarantees at least `ns`: the wait starts at an unknown phase inside the
/// current tick, so one tick is added. `ns = 0` waits for nothing.
pub const fn wait_ticks(ns: u32, tick_hz: u32) -> u32 {
    if ns == 0 {
        return 0;
    }
    let t = (ns as u64)
        .saturating_mul(tick_hz as u64)
        .div_ceil(1_000_000_000)
        .saturating_add(1);
    if t > u32::MAX as u64 {
        u32::MAX
    } else {
        t as u32
    }
}

/// Pulse timing as busy-wait lengths on the device tick counter (the
/// firmware waits on the hardware counter, not on instruction counts, so the
/// timing does not depend on core, flash wait states or optimisation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepTiming {
    /// STEP active.
    pub high_ticks: u32,
    /// STEP inactive.
    pub low_ticks: u32,
    /// DIR setup before the first STEP edge.
    pub dir_setup_ticks: u32,
}

impl StepTiming {
    /// Timing for a device tick of `tick_hz`.
    pub const fn for_tick(tick_hz: u32) -> Self {
        Self {
            high_ticks: wait_ticks(STEP_HIGH_NS, tick_hz),
            low_ticks: wait_ticks(STEP_LOW_NS, tick_hz),
            dir_setup_ticks: wait_ticks(DIR_SETUP_NS, tick_hz),
        }
    }
}

/// One motor's step burst for one motion tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Burst {
    /// Logical direction: `true` for positive steps.
    pub forward: bool,
    /// DIR must change (and wait the setup time) before the first pulse.
    pub dir_change: bool,
    /// Number of pulses.
    pub count: u32,
    /// `count` exceeds [`MAX_STEPS_PER_TICK`]: emit, then fault.
    pub over_limit: bool,
}

/// Plan the burst for `steps` (sign = direction) given the DIR state
/// `last_forward` (`None` = never set since boot, so set it). `None` for
/// zero steps.
pub fn plan(steps: i32, last_forward: Option<bool>) -> Option<Burst> {
    if steps == 0 {
        return None;
    }
    let forward = steps > 0;
    let count = steps.unsigned_abs();
    Some(Burst {
        forward,
        dir_change: last_forward != Some(forward),
        count,
        over_limit: count > MAX_STEPS_PER_TICK,
    })
}

/// Electrical level for a logical (active) state on a pin with `active_low`.
pub const fn level(active: bool, active_low: bool) -> bool {
    active != active_low
}

/// Fault `detail` for an over-limit burst: the step count, sign dropped
/// (direction is not part of the report).
pub const fn overrun_detail(steps: i32) -> u32 {
    steps.unsigned_abs()
}

/// Highest step rate per motor (steps/s) at a motion tick rate.
pub const fn max_step_rate(motion_hz: u32) -> u32 {
    motion_hz.saturating_mul(MAX_STEPS_PER_TICK)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn wait_rounds_up_plus_phase() {
        assert_eq!(wait_ticks(250, 8_000_000), 3); // 2 ticks + phase
        assert_eq!(wait_ticks(100, 8_000_000), 2);
        assert_eq!(wait_ticks(0, 8_000_000), 0);
        assert_eq!(wait_ticks(u32::MAX, u32::MAX), u32::MAX);
    }

    #[test]
    fn timing_meets_tmc2209_minima() {
        // Datasheet minima: 103 ns high/low, 20 ns DIR setup. A wait of n
        // ticks lasts at least (n - 1) full ticks.
        for hz in [1_000_000, 8_000_000, 10_000_000, 170_000_000] {
            let t = StepTiming::for_tick(hz);
            let ns = |n: u32| u64::from(n - 1) * 1_000_000_000 / u64::from(hz);
            assert!(ns(t.high_ticks) >= 103, "{hz}");
            assert!(ns(t.low_ticks) >= 103, "{hz}");
            assert!(ns(t.dir_setup_ticks) >= 20, "{hz}");
        }
    }

    #[test]
    fn plan_direction_and_limit() {
        assert_eq!(plan(0, None), None);
        let b = plan(3, None).unwrap();
        assert!(b.forward && b.dir_change && b.count == 3 && !b.over_limit);
        let b = plan(3, Some(true)).unwrap();
        assert!(!b.dir_change);
        let b = plan(-1, Some(true)).unwrap();
        assert!(!b.forward && b.dir_change && b.count == 1);
        let b = plan(8, Some(true)).unwrap();
        assert!(!b.over_limit);
        let b = plan(-9, Some(false)).unwrap();
        assert!(b.over_limit && b.count == 9 && !b.dir_change);
        let b = plan(i32::MIN, None).unwrap();
        assert_eq!(b.count, 1 << 31);
    }

    #[test]
    fn burst_fits_tick_at_limit() {
        // 20 kHz motion tick = 50 us. Four motors at the limit, each with a
        // DIR change, must leave most of the tick for evaluation and USB.
        let t = StepTiming::for_tick(8_000_000);
        let b = plan(MAX_STEPS_PER_TICK as i32, Some(false)).unwrap();
        // Each wait ends at most one tick past its bound start; bound is
        // inclusive of that. 8 MHz: 8 ticks per us.
        let per_motor = (t.high_ticks + t.low_ticks) * b.count + t.dir_setup_ticks;
        let us = (per_motor * 4).div_ceil(8);
        assert_eq!(us, 26); // of a 50 us tick: the documented worst case
        assert_eq!(max_step_rate(20_000), 160_000);
    }

    #[test]
    fn overrun_detail_is_magnitude() {
        assert_eq!(overrun_detail(9), 9);
        assert_eq!(overrun_detail(-9), 9);
        assert_eq!(overrun_detail(i32::MIN), 1 << 31);
    }

    #[test]
    fn levels() {
        assert!(level(true, false));
        assert!(!level(true, true));
        assert!(level(false, true));
    }
}
