// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Step-pulse timing.
//!
//! The motion tick hands the step output a signed whole-step delta per motor
//! (`|delta| <= 128` by the evaluator's `D1_LIMIT`). The firmware collects
//! the deltas of every motor for the tick and emits them **in parallel**:
//! every DIR that changes, one direction setup time, then step slots of
//! [`STEP_HIGH_NS`] high and [`STEP_LOW_NS`] low. In slot `k` every motor
//! with more than `k` steps pulses; the STEP pins of one GPIO port switch in
//! one BSRR write ([`PortWords`]). A tick therefore costs
//! `max(|delta|)` slots, not `sum(|delta|)`. Pulses are not spread across
//! the tick (design: `docs/motion.md`, "Step output").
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

/// Most whole steps one motor may take in one motion tick. PROPOSED 25:
/// 500 000 steps/s per motor at 20 kHz. All motors step in parallel, so
/// the burst costs `max(count)` slots however many motors move. One slot
/// is the two waits (3 + 3 device ticks at 8 MHz, at least 250 ns each)
/// plus the pin writes, counter reads and loop: about 78 core cycles at
/// 64 MHz by cycle count of the single-port loop (1.2 us; not measured),
/// so the slot loop alone is about 30 us of the 50 us tick. That is the
/// slot loop only: the whole interrupt also pays `emit_pending` setup and
/// the evaluation of every motor (estimates in `docs/motion.md`), so the
/// limit stands or falls with hardware test #73 (worst motion-interrupt
/// time at 4 motors x 25 steps must be <= 40 us; otherwise lower this).
/// Only boards whose STEP pins share one GPIO port are built (the
/// multi-port slot loop is slower and unmeasured; `build.rs` refuses it).
pub const MAX_STEPS_PER_TICK: u32 = 25;

/// Device ticks of one step slot (high + low waits) at `tick_hz`, not
/// counting the pin writes and counter reads between the waits (measured
/// on hardware: docs/hardware-test-queue.md).
pub const fn slot_ticks(tick_hz: u32) -> u32 {
    let t = StepTiming::for_tick(tick_hz);
    t.high_ticks.saturating_add(t.low_ticks)
}

/// The smallest count above `k` (`k` itself if none): where the set of
/// motors still pulsing next changes.
pub fn next_count(counts: &[u32], k: u32) -> u32 {
    counts.iter().copied().filter(|c| *c > k).min().unwrap_or(k)
}

/// GPIO ports a step output handles (A..F on the STM32G0).
pub const PORTS: usize = 6;

/// One motor's STEP pin as a GPIO port, a bit and its active level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepPin {
    /// Port index (A = 0).
    pub port: u8,
    /// Pin number in the port (0..15).
    pub pin: u8,
    /// STEP is active low.
    pub active_low: bool,
}

/// BSRR words per port for one STEP edge of a set of motors: bits 0..15
/// set a pin, bits 16..31 reset it (STM32 GPIO BSRR layout). A zero word
/// means "do not write that port".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortWords(pub [u32; PORTS]);

impl PortWords {
    /// Add `pin`'s edge to the active (`true`) or inactive level.
    pub fn add(&mut self, pin: StepPin, active: bool) {
        if pin.pin > 15 {
            return;
        }
        let high = level(active, pin.active_low);
        let set = 1u32 << pin.pin;
        let bit = if high { set } else { set << 16 };
        if let Some(w) = self.0.get_mut(usize::from(pin.port)) {
            *w |= bit;
        }
    }

    /// Drop `pin` from both of its bit positions (its motor is done).
    pub fn remove(&mut self, pin: StepPin) {
        if pin.pin > 15 {
            return;
        }
        let set = 1u32 << pin.pin;
        let mask = set | (set << 16);
        if let Some(w) = self.0.get_mut(usize::from(pin.port)) {
            *w &= !mask;
        }
    }

    /// No port to write.
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }
}

/// The (active, inactive) edge words of step slot `slot`: every motor with
/// more than `slot` steps pending pulses in it.
pub fn slot_words(pins: &[StepPin], counts: &[u32], slot: u32) -> (PortWords, PortWords) {
    let mut on = PortWords::default();
    let mut off = PortWords::default();
    for (p, c) in pins.iter().zip(counts) {
        if *c > slot {
            on.add(*p, true);
            off.add(*p, false);
        }
    }
    (on, off)
}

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

/// The motion interrupt's body (`cost` device ticks) took longer than its
/// period (`period` device ticks): the next tick has already pended.
pub const fn tick_overran(cost: u32, period: u32) -> bool {
    cost > period
}

/// Consecutive overrunning ticks while a motor is moving that raise the
/// `Late` fault. A single long tick (thermal sample, Credit message, a
/// catch-up double burst) only delays the next tick and keeps positions
/// exact, so it is counted, not faulted.
pub const OVERRUN_FAULT_TICKS: u8 = 3;

/// Tick-overrun bookkeeping: [`OVERRUN_FAULT_TICKS`] consecutive overruns
/// with a motor moving are a fault; every overrun is also counted
/// (saturating) in `singles`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OverrunMonitor {
    consecutive: u8,
    /// Overrunning ticks seen while moving, saturating.
    pub singles: u32,
}

impl OverrunMonitor {
    /// A new monitor with nothing seen.
    pub const fn new() -> Self {
        Self {
            consecutive: 0,
            singles: 0,
        }
    }

    /// Record one tick (`cost` device ticks against `period`, `moving` =
    /// a motor was busy). Returns true when the fault must be raised.
    pub fn tick(&mut self, cost: u32, period: u32, moving: bool) -> bool {
        if moving && tick_overran(cost, period) {
            self.singles = self.singles.saturating_add(1);
            self.consecutive = self.consecutive.saturating_add(1);
            self.consecutive >= OVERRUN_FAULT_TICKS
        } else {
            self.consecutive = 0;
            false
        }
    }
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
        let b = plan(25, Some(true)).unwrap();
        assert!(!b.over_limit);
        let b = plan(-26, Some(false)).unwrap();
        assert!(b.over_limit && b.count == 26 && !b.dir_change);
        let b = plan(i32::MIN, None).unwrap();
        assert_eq!(b.count, 1 << 31);
    }

    #[test]
    fn burst_fits_tick_at_limit() {
        // 20 kHz motion tick = 50 us. All motors at the limit in parallel
        // with a DIR change cost max(count) slots plus one setup. Waits
        // alone: 6 ticks (750 ns) per slot; with the cycle-counted loop
        // overhead (78 cycles at 64 MHz per slot) about 30 us, leaving
        // 20 us for evaluation, thermal and USB.
        let t = StepTiming::for_tick(8_000_000);
        assert_eq!(slot_ticks(8_000_000), 6);
        let ticks = slot_ticks(8_000_000) * MAX_STEPS_PER_TICK + t.dir_setup_ticks;
        assert_eq!(ticks.div_ceil(8), 20); // us, waits only
        let cycles = 78 * MAX_STEPS_PER_TICK + 8 * t.dir_setup_ticks;
        assert_eq!(cycles.div_ceil(64), 31); // us at 64 MHz, of 50
        assert_eq!(max_step_rate(20_000), 500_000);
    }

    #[test]
    fn port_words_group_by_port() {
        let pins = [
            StepPin {
                port: 1,
                pin: 13,
                active_low: false,
            },
            StepPin {
                port: 1,
                pin: 10,
                active_low: false,
            },
            StepPin {
                port: 1,
                pin: 0,
                active_low: true,
            },
            StepPin {
                port: 2,
                pin: 3,
                active_low: false,
            },
        ];
        let (on, off) = slot_words(&pins, &[3, 1, 2, 0], 0);
        // Port B: 13 and 10 set, 0 (active low) reset; port C untouched.
        assert_eq!(on.0[1], (1 << 13) | (1 << 10) | (1 << 16));
        assert_eq!(off.0[1], (1 << 29) | (1 << 26) | 1);
        assert_eq!(on.0[2], 0);
        let (on, _) = slot_words(&pins, &[3, 1, 2, 0], 1);
        assert_eq!(on.0[1], (1 << 13) | (1 << 16));
        let (on, off) = slot_words(&pins, &[3, 1, 2, 0], 3);
        assert!(on.is_empty() && off.is_empty());
        // Removing a motor leaves the others on the port.
        let (mut on, mut off) = slot_words(&pins, &[3, 1, 2, 0], 0);
        on.remove(pins[1]);
        off.remove(pins[1]);
        assert_eq!(on, slot_words(&pins, &[3, 1, 2, 0], 1).0);
        assert_eq!(off, slot_words(&pins, &[3, 1, 2, 0], 1).1);
        // Out of range pins and ports are ignored, never a panic.
        let mut w = PortWords::default();
        w.add(
            StepPin {
                port: 9,
                pin: 1,
                active_low: false,
            },
            true,
        );
        w.add(
            StepPin {
                port: 0,
                pin: 16,
                active_low: false,
            },
            true,
        );
        w.remove(StepPin {
            port: 9,
            pin: 1,
            active_low: false,
        });
        w.remove(StepPin {
            port: 0,
            pin: 16,
            active_low: false,
        });
        assert!(w.is_empty());
    }

    #[test]
    fn every_motor_gets_exactly_its_count() {
        let pins = [
            StepPin {
                port: 0,
                pin: 1,
                active_low: false,
            },
            StepPin {
                port: 0,
                pin: 2,
                active_low: false,
            },
        ];
        let counts = [25u32, 5];
        let mut seen = [0u32; 2];
        for k in 0..25 {
            let (on, _) = slot_words(&pins, &counts, k);
            for (i, p) in pins.iter().enumerate() {
                if on.0[0] & (1 << p.pin) != 0 {
                    seen[i] += 1;
                }
            }
        }
        assert_eq!(seen, counts);
    }

    #[test]
    fn runs_cover_each_count() {
        let counts = [7u32, 0, 3, 7];
        assert_eq!(next_count(&counts, 0), 3);
        assert_eq!(next_count(&counts, 3), 7);
        assert_eq!(next_count(&counts, 7), 7);
        assert_eq!(next_count(&[], 0), 0);
    }

    #[test]
    fn tick_overrun_threshold() {
        assert!(!tick_overran(400, 400));
        assert!(tick_overran(401, 400));
    }

    #[test]
    fn single_or_double_overrun_does_not_fault() {
        let mut m = OverrunMonitor::new();
        assert!(!m.tick(500, 400, true));
        assert!(!m.tick(500, 400, true));
        assert!(!m.tick(300, 400, true)); // a good tick resets the run
        assert!(!m.tick(500, 400, true));
        assert!(!m.tick(500, 400, true));
        assert_eq!(m.singles, 4);
    }

    #[test]
    fn three_consecutive_overruns_fault_only_while_moving() {
        let mut m = OverrunMonitor::new();
        assert!(!m.tick(500, 400, true));
        assert!(!m.tick(500, 400, true));
        assert!(m.tick(500, 400, true));
        let mut idle = OverrunMonitor::new();
        for _ in 0..10 {
            assert!(!idle.tick(900, 400, false));
        }
        assert_eq!(idle.singles, 0);
        // Idle ticks also break a run.
        let mut m = OverrunMonitor::new();
        assert!(!m.tick(500, 400, true));
        assert!(!m.tick(500, 400, true));
        assert!(!m.tick(500, 400, false));
        assert!(!m.tick(500, 400, true));
    }

    #[test]
    fn overrun_counter_saturates() {
        let mut m = OverrunMonitor {
            consecutive: u8::MAX,
            singles: u32::MAX,
        };
        assert!(m.tick(500, 400, true));
        assert_eq!(m.singles, u32::MAX);
        assert_eq!(m.consecutive, u8::MAX);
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
