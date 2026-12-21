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
//! one BSRR write per port ([`PortWords`], [`emit`]). A tick therefore costs
//! `max(|delta|)` slots, not `sum(|delta|)`. Pulses are not spread across
//! the tick: they leave back to back at slot spacing (about 1 us on the G0,
//! [`G0_BURST_COST`]'s `slot`) right after the tick's evaluation, so a
//! motor's step timing granularity is the motion tick (100 us on a G0 burst
//! image at 10 kHz, [`G0_BURST_PERIOD`]; design: `docs/motion.md`, "Step
//! output").
//!
//! A burst longer than the build's limit ([`max_steps_per_tick`]) is still emitted in full (so
//! the motor position stays equal to the evaluator's), but it is reported as
//! over the limit and the firmware faults (stops all motion) right after it.
//! The limit keeps the worst-case tick cost bounded and is the board's
//! maximum step rate: `motion_hz * limit`.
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

/// Most whole steps one motor may take in one motion tick on a board whose
/// STEP pins share one GPIO port, and the cap of every build (and of a
/// bench image's `steps-per-tick-limit`). PROPOSED 25: 250 000 steps/s per
/// motor at the G0 burst build's 10 kHz (500 000 on the H723 at 20 kHz). All motors step in parallel, so the burst costs
/// `max(count)` slots however many motors move. One slot is the two waits
/// (3 + 3 device ticks at 8 MHz, at least 250 ns each) plus the pin writes,
/// counter reads and loop: about 73 core cycles at 64 MHz by cycle count of
/// the single-port loop (`pulse_run_one`, 1.1 us; not measured; 78 before
/// ksk-kv0j; hardware test #73 fitted 8 device ticks = 1 us per slot), so
/// the slot loop alone is about 25-29 us.
///
/// This cap is the slot loop only; the whole interrupt also pays `emit`
/// setup and the evaluation of every motor. A G0 burst build advertises
/// [`G0_BURST_COST`]'s [`BurstCost::advertised`] for its driven motors
/// (hardware test #73 measured that four motors at 20 kHz cannot step on
/// every tick at all). A build's own limit is [`max_steps_per_tick`]
/// (`board::MAX_STEPS_PER_TICK`).
pub const MAX_STEPS_PER_TICK: u32 = 25;

/// Cost model of one step slot on a chip, for [`max_steps_per_tick`].
/// Every figure is an ESTIMATE (instruction counts from the release
/// build's disassembly, bus latencies from the bus structure, none
/// measured: docs/motion.md "Step output", hardware tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotCost {
    /// Core clock.
    pub core_hz: u32,
    /// Device tick (the wait counter).
    pub tick_hz: u32,
    /// One read of the tick counter (core cycles, bus latency included).
    pub timer_read: u32,
    /// One BSRR store (core cycles to issue it).
    pub port_write: u32,
    /// Making the edge's stores reach the pins before the counter read
    /// (`StepIo::settle`; core cycles, 0 where stores complete in order).
    pub settle: u32,
    /// Loop bookkeeping per edge (core cycles).
    pub loop_overhead: u32,
    /// Slot-loop budget of the motion tick (ns): the tick minus the rest of
    /// the interrupt (evaluation of every motor, fw-core, thermal) and a
    /// margin.
    pub budget_ns: u32,
}

/// STM32H723 at 400 MHz (ESTIMATES, upper end; docs/motion.md "Step
/// output"). Rule: the worst-case estimate of the slot loop must fit the
/// slot budget; the limits are lowered, never raised, until hardware test
/// 118 measures the loop. TIM2 on APB1 (100 MHz) behind AHB1: 40 core
/// cycles per read; per port and edge the release build's loop is 8
/// instructions with 3 loads from the stack in AXI SRAM (D-cache off:
/// 6-10 cycles each) and the posted BSRR store: 30 cycles; the settle is
/// one GPIO ODR read on AHB4 (30-50 cycles, taken as 40) and the DSB that
/// orders it before the next counter read (5): 45 cycles; 24 cycles of
/// other loop work per edge (about 10 instructions, 2 SRAM loads); budget
/// 35 us of the 50 us tick (8 motors' evaluation on the M7 estimated
/// <= 10 us, 5 us margin). Limits 20/19/17/16 for 1..4 STEP ports.
pub const H7_SLOT_COST: SlotCost = SlotCost {
    core_hz: 400_000_000,
    tick_hz: 8_000_000,
    timer_read: 40,
    port_write: 30,
    settle: 45,
    loop_overhead: 24,
    budget_ns: 35_000,
};

/// STM32F4 at 144 MHz (`chip/f4.rs`; the STM32F407, F446, F429 and the
/// GD32F425), burst output at 10 kHz ([`G0_BURST_PERIOD`]): ESTIMATES,
/// upper end, none measured (the F4 hardware tests measure the tick). TIM2
/// on APB1 (36 MHz) behind the AHB-APB1 bridge: 20 core cycles per read;
/// a BSRR store on AHB1 issues in about 2 cycles through the M4's write
/// buffer, taken as 4; the settle is an ODR read on AHB1 and a DSB, 10;
/// 24 cycles of other loop work per edge (about 10 instructions, SRAM
/// without wait states). Budget 60 us of the 100 us tick: the evaluation
/// of eight motors and the rest of the tick estimated at 30 us (the G0's
/// measured 14 us fixed part and 4 us per motor at 64 MHz on an M0+, at
/// least twice as fast here), 10 us margin. Every STEP port count up to
/// four reaches [`MAX_STEPS_PER_TICK`].
pub const F4_SLOT_COST: SlotCost = SlotCost {
    core_hz: 144_000_000,
    tick_hz: 8_000_000,
    timer_read: 20,
    port_write: 4,
    settle: 10,
    loop_overhead: 24,
    budget_ns: 60_000,
};

/// `units` periods of a `hz` clock in ns, rounded up and saturating
/// (`u32::MAX` for a zero clock).
const fn ns_of(units: u64, hz: u32) -> u32 {
    if hz == 0 {
        return u32::MAX;
    }
    let ns = units.saturating_mul(1_000_000_000).div_ceil(hz as u64);
    if ns > u32::MAX as u64 {
        u32::MAX
    } else {
        ns as u32
    }
}

impl SlotCost {
    /// Upper bound of one edge's overhead (ns) with `ports` stores: the
    /// stores, the settle, the counter read that starts the wait, the last
    /// poll read that ends it, and the loop.
    pub const fn edge_overhead_ns(&self, ports: u32) -> u32 {
        let cycles = (ports as u64)
            .saturating_mul(self.port_write as u64)
            .saturating_add(self.settle as u64)
            .saturating_add((self.timer_read as u64).saturating_mul(2))
            .saturating_add(self.loop_overhead as u64);
        ns_of(cycles, self.core_hz)
    }

    /// Upper bound of one slot (ns) with `ports` stores per edge: each
    /// wait of `n` ticks ends at most `n` ticks after its start read.
    pub const fn slot_ns(&self, ports: u32) -> u32 {
        let t = StepTiming::for_tick(self.tick_hz);
        let waits = ns_of(
            (t.high_ticks as u64).saturating_add(t.low_ticks as u64),
            self.tick_hz,
        );
        waits.saturating_add(self.edge_overhead_ns(ports).saturating_mul(2))
    }

    /// The DIR setup before the first slot (ns, upper bound).
    pub const fn dir_setup_ns(&self) -> u32 {
        let t = StepTiming::for_tick(self.tick_hz);
        ns_of(t.dir_setup_ticks as u64, self.tick_hz).saturating_add(self.edge_overhead_ns(0))
    }

    /// Slots that fit the budget after the DIR setup, capped at
    /// [`MAX_STEPS_PER_TICK`].
    pub const fn limit(&self, ports: u32) -> u32 {
        let slot = self.slot_ns(ports);
        if slot == 0 || ports == 0 {
            return MAX_STEPS_PER_TICK;
        }
        let n = match self
            .budget_ns
            .saturating_sub(self.dir_setup_ns())
            .checked_div(slot)
        {
            Some(n) => n,
            None => 0,
        };
        if n > MAX_STEPS_PER_TICK {
            MAX_STEPS_PER_TICK
        } else {
            n
        }
    }
}

/// Cost model of the whole burst motion tick on a chip (device ticks), for
/// [`BurstCost::limit`] and [`BurstCost::advertised`] (docs/motion.md
/// "Burst cost model"). A tick with `m` motors stepping, at most `n` steps
/// each, costs
///
/// * one sample per motor: `other + m * motor + emit + n * slot + est(m *
///   plan + (r - 1) * run + dir)`, with `r = min(m, n)` runs of slots
///   (motors with the same count share a run, and the counts are at most
///   `n`, so at most `n` differ);
/// * a catch-up tick (fw-core's `CATCH_UP` = 2 samples per motor, after an
///   entry a whole period late or more): `other + 2 m * motor + emit + 2 n *
///   slot + est(m * plan + (r - 1) * run + dir)` with `r = min(m, 2 n)`:
///   the burst `step` merges a motor's second sample into its pending count
///   when the direction is the same ([`StepBuffer::push`]), so it is one
///   `emit` with up to `2 n` slots;
/// * a reversal catch-up tick (two samples per motor, every motor reversing
///   between them, ksk-dphk): `other + 2 m * motor + m * segment +
///   2 (emit + n * slot + est(m * plan + (r - 1) * run + dir))` with
///   `r = min(m, n)`: the second samples that reverse go out as a second burst
///   ([`StepBuffer`], at most two per tick). Its counts need not be small: a
///   reversal at a segment boundary (hardware test #186's profile c, +N to
///   -N) is full speed on both sides, and there every motor also starts a
///   segment (`segment`).
///
/// `est(x)` = `x` plus [`BurstCost::margin_pct`] percent: the margin on the
/// ESTIMATED terms (`plan`, `run`, `dir`, `slot_port`). The MEASURED terms
/// (`other`, `motor`, `emit`, `slot`) carry none.
///
/// `slot` is one STEP port's slot; on `p` ports (`p` at least 2) a slot
/// costs `max(slot, slot_ports) + est(slot_port x (p - 1))`
/// ([`BurstCost::at_ports`], the model the limit of a `p`-port build comes
/// from): `slot_ports` is the several-port loop's own fixed part where it
/// costs more than the single-port loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurstCost {
    /// Per tick, once (also in a catch-up tick): SysTick entry and exit,
    /// fw-core's fast-path fixed part, the tick's chore, the statistics.
    /// A fit from a bench image's whole-body figure includes the
    /// statistics' own cost (the RP2040's, about 22 units, is in the bench
    /// image only): kept in, as a conservative margin, not subtracted.
    pub other: u32,
    /// Per moving motor and sample: evaluation of its sample and staging.
    pub motor: u32,
    /// One `emit_pending` call: the table copies, the slot words, one run's
    /// setup and the call of the slot loop (not per motor).
    pub emit: u32,
    /// Per motor with steps in an `emit`: `plan`, count, DIR decision.
    pub plan: u32,
    /// Per run of slots beyond the first (counts that differ: `next_count`,
    /// the word removal, another call of the slot loop).
    pub run: u32,
    /// The DIR writes and the setup wait before the first slot.
    pub dir: u32,
    /// One parallel step slot on one STEP port (high and low waits, pin
    /// writes, loop: the single-port loop).
    pub slot: u32,
    /// Per slot and STEP port beyond the first: the slot loop over several
    /// ports ([`BurstCost::at_ports`]). ESTIMATED: carries the margin.
    pub slot_port: u32,
    /// The several-port slot loop's slot before its per-port part (its
    /// intercept), where it is above `slot` (0: `slot`). Like `slot`, no
    /// margin.
    pub slot_ports: u32,
    /// Per motor in a reversal catch-up tick: its segment end and start
    /// (`segment_done`, `start_segment`, out of line in flash).
    pub segment: u32,
    /// Margin (percent) on the ESTIMATED terms (`plan`, `run`, `dir`).
    pub margin_pct: u32,
    /// Motion tick period (device ticks).
    pub period: u32,
}

/// Device ticks per motion tick of a G0 burst build: 10 kHz at the 8 MHz
/// device tick (user decision 2026-11-30, replacing 20 kHz: four motors
/// could not step on every tick at 400 device ticks, hardware test #73).
/// The firmware's `motion::MOTION_TICK_TICKS` equals it (compile-time
/// check); the H723 burst build keeps 20 kHz, a G0 timed build 5 kHz
/// ([`crate::step_interval::G0_RING_PERIOD`]).
pub const G0_BURST_PERIOD: u32 = 800;

/// The H723's burst motion tick in device ticks (8 MHz): 400, 20 kHz. The
/// firmware's `motion::MOTION_TICK_TICKS` and the simulator's
/// `firmware_burst_motion_tick_ticks` both derive from it.
pub const H7_BURST_PERIOD: u32 = 400;

/// STM32G0B1 at 64 MHz, burst output at 10 kHz ([`G0_BURST_PERIOD`], 800
/// device ticks of 125 ns, 8 core cycles each). Terms MEASURED by hardware
/// test #73 (SKR, 2026-11-30, at 20 kHz, drivers off: the burst sweep's
/// highest running-mean tick per motor count `k` and steps per tick `N`,
/// steady stepping on every tick; refit in the #73 results,
/// docs/hardware-test-queue.md) or ESTIMATED (counted from the code,
/// docs/motion.md "Burst cost model"):
///
/// * `other` 110: MEASURED (profile a's highest running mean 143, one
///   motor, less `motor`). Includes the chore and statistics averaged over
///   the rotation; per tick, so the same at 10 kHz.
/// * `motor` 33: MEASURED (slope over `k` of the N = 0 intercepts, 41.9,
///   less `plan`).
/// * `emit` 80: MEASURED (intercept over `k` at k = 0, 190, less `other`).
/// * `slot` 8: MEASURED (slope over N, one motor 8.08, two 7.71-8.04): 1 us
///   per parallel step slot.
/// * `plan` 9: ESTIMATED, the per-motor loop body on its path with steps
///   (about 50 instructions, 70 cycles); kept by the refit (inside the
///   measured `motor + plan` = 42).
/// * `run` 27: ESTIMATED, one more pass of the run loop (about 135
///   instructions, 215 cycles); not separable in #73 (every motor had the
///   same count).
/// * `dir` 10: ESTIMATED, the 250 ns setup plus the stores and reads; not
///   measured (reversing four motors tripped the guard at one step).
/// * `segment` 37: DERIVED from hardware test #186 (SKR, 2026-12-01, 10
///   kHz, drivers off): the longest tick of profile c at 14 steps, 1738,
///   less this model's cost of that tick as the firmware then ran it (five
///   `emit` calls of 14 slots, the single buffer before ksk-dphk: 1589),
///   over the four motors; it holds the four segment ends and starts and
///   whatever else that tick carried: the measured tick runs from entry
///   to the end of the body (no entry lateness) and includes its chore,
///   possibly the thermal one (about 186), so a reversal tick from this
///   model already holds up to one chore. An estimate from one
///   measurement, no margin (a residual, not counted code); refit by #189.
/// * `slot_port` 10: ESTIMATED ([`G0_SLOT_PORT`]); the one-port images
///   (every G0 board here) do not use it.
/// * `margin_pct` 25 on the ESTIMATED terms.
/// * budget: one sample per motor within the overrun guard's window rule,
///   7/8 of the period ([`crate::tick_guard::budget`]: 700); a catch-up
///   tick, merging or reversing, within 3/2 of the period (1200): the tick
///   after it is entered at most half a period late and plays one sample
///   per motor, so no SysTick trigger is lost (a tick over two periods
///   loses one).
///
/// Check against #73 at 400 (no margin): k = 4, N = 1 is 376 (the fit's
/// 366 plus the unmeasured `dir` 10; observed: a guard trip, last tick
/// 367); k = 1, N = 15 is 362 (352 + `dir`; trip at 351). The steady sweep
/// changed no DIR, so the model is that much pessimistic for it.
///
/// At 800 device ticks it predicts (margin included): one motor 247 + 8 N
/// (25 steps: 447), two 325 + 8 N (25: 525), three 403 + 8 N (24: 595),
/// four 481 + 8 N (14: 593; 25: 681 of the 700 budget). The reversal
/// catch-up tick of four motors costs 1000 + 16 N from N = 4 (14: 1224,
/// over 1200; 12: 1192); one motor 421 + 16 N. The advertised limit
/// ([`BurstCost::advertised`]) keeps the modelled tick at or below 3/4 of
/// the period (600) and both catch-up ticks within 1200: SKR (four motors)
/// 12 steps per tick (the reversal tick decides; 14 before ksk-dphk),
/// EBB36 (one) 25. PROPOSED; #186 measured the old single buffer (five
/// bursts, longest tick 1738 at 14, motion ticks lost); hardware tests
/// #188 and #189 check the two-burst tick.
pub const G0_BURST_COST: BurstCost = BurstCost {
    other: 110,
    motor: 33,
    emit: 80,
    plan: 9,
    run: 27,
    dir: 10,
    slot: 8,
    slot_port: G0_SLOT_PORT,
    slot_ports: 0,
    segment: 37,
    margin_pct: 25,
    period: G0_BURST_PERIOD,
};

/// [`G0_BURST_COST`]'s `slot_port`, 10 device ticks per slot and STEP
/// port beyond the first (13 with the margin): ESTIMATED, a line through
/// the one-port `slot` (8) and the count of the F103's first four-port
/// loop (37, before its one-load waits: (37 - 8) / 3 = 9.7, rounded up),
/// on the safe side for the G0. By count of a two-port G0 build (a
/// scratch board, slot loop inlined into
/// `emit_pending` in RAM): per edge and port about seven instructions (a
/// bounds check, the GPIO base and the word from the stack, the store on
/// the single-cycle IOPORT), about 13 cycles, and about 8 more per edge to
/// pick the ports; the counter read is one load. A second port adds about
/// 40 cycles per slot, 5 device ticks, against the model's 13. No G0 board
/// here has STEP on several ports.
const G0_SLOT_PORT: u32 = 10;

/// STM32F103 at 72 MHz (Cortex-M3, code from flash at two wait states),
/// burst output at 10 kHz ([`G0_BURST_PERIOD`], 8 MHz device tick: TIM2
/// cascaded into TIM3). ESTIMATES until a tick-bench sweep on an F103
/// measures them:
///
/// * `other`, `motor`, `emit`, `plan`, `run`, `dir`, `segment`:
///   [`G0_BURST_COST`]'s (an M3 at 72 MHz from flash does about as much
///   per cycle as the G0's M0+ at 64 MHz from RAM).
/// * `slot` 12: by count the F103's single-port slot (`pulse_run_one`, per
///   edge: the BSRR store on APB2, the ODR read and
///   DSB, one TIM2 load starting the wait and the polls of TIM2 until 3
///   ticks have passed, about 55 core cycles) is about 110 cycles, 12
///   device ticks: `slot` 12 ([`F1_SLOT`]), not the G0's 8. Like the G0's
///   `slot` it carries no margin.
/// * `slot_port` 2 ([`F1_SLOT_PORT`]): ESTIMATED from the count of the
///   several-port loop in the SV08 main image (four STEP ports, opt-level
///   2, every port stored on every edge by constant index,
///   `StepIo::EVERY_PORT`, the waits on TIM2's low 16 bits,
///   `StepIo::now_short`): per edge the four BSRR stores with their
///   addresses (about 19 cycles), the ODR read and DSB (6), the TIM2 load
///   starting the wait (6) and the wait, which ends at the first poll at
///   least 3 ticks (27 cycles) later (polls about 10 cycles apart: at most
///   about 37 cycles, plus 4 for the exit branch): about 72 cycles per
///   edge, a slot of about 145 cycles, 16 device ticks. By the same count
///   a slot on `p` ports is about 2 x (53 + 5 p) cycles: the one-port
///   loop's 12 to 13 ticks and about one more per port. A line through the
///   one-port `slot` (12) and 16 at four ports: (16 - 12) / 3 = 1.3,
///   rounded up to 2; with the margin a slot costs 15, 17 and 20 ticks on
///   two, three and four ports, at or above the count on each. No
///   intercept (`slot_ports` 0): the one-load loop's fixed part is the
///   single-port loop's.
///
/// Six motors on four ports (the SV08 main board): 2 steps per tick, the
/// reversal catch-up tick deciding: 1 196 of its 1 200 budget at 2 steps.
/// That leaves 4 device ticks on terms that are G0 measurements, estimates
/// on the F103 and without margin (`other`, `motor`, `emit`, `segment`:
/// 1 % more on them gives 1 step per tick); hwtest 489 checks it.
pub const F1_BURST_COST: BurstCost = BurstCost {
    slot: F1_SLOT,
    slot_port: F1_SLOT_PORT,
    ..G0_BURST_COST
};

/// [`F1_BURST_COST`]'s `slot`: ESTIMATED (see there).
const F1_SLOT: u32 = 12;

/// [`F1_BURST_COST`]'s `slot_port`: ESTIMATED (see there).
const F1_SLOT_PORT: u32 = 2;

/// The RP2040's burst motion tick in 125 ns units: 800, 10 kHz, as the
/// G0's ([`G0_BURST_PERIOD`]). The RP2040's device tick is 1 MHz; the cost
/// model is kept in 125 ns units so that a slot (about 0.75 us) resolves.
pub const RP2040_BURST_PERIOD: u32 = 800;

/// RP2040 at 125 MHz, burst output at 10 kHz ([`RP2040_BURST_PERIOD`],
/// 125 ns units). Terms MEASURED on the SKR Pico (tick-bench sweep of the
/// whole-body figure, highest running mean per run, 100 steady runs: one
/// to four motors, 1 to 25 steps per tick; docs/rp2040.md "Burst cost
/// model") or ESTIMATED:
///
/// * `other` 91: MEASURED (profile a's highest running mean, 13 us, less
///   `motor`). It includes the bench statistics' own 20 to 24 (counted:
///   a normal image does not spend them); kept in, as the G0's includes
///   its chore and statistics: conservative by about 3 % of the budget.
/// * `motor` 14: MEASURED (slope over `k` of the intercepts, 19.9, less
///   `plan`).
/// * `emit` 23: MEASURED (intercept over `k` at k = 0, less `other`; only
///   `other + emit` = 112 is well determined, the split rests on profile
///   a).
/// * `slot` 7: MEASURED (slope over N, 0.874 us in every series).
/// * `segment` 20: DERIVED from the segment-start ticks' fast path in the
///   reversing series (largest excess over the other moving ticks, 10 us
///   over four motors); from maxima, no margin.
/// * `plan` 6, `run` 18, `dir` 8: ESTIMATED, not separable in the sweep
///   (every steady motor has one count, the DIR change comes with the
///   segment starts); the G0's terms scaled by 64/125 plus the margin.
/// * `margin_pct` 25 on the ESTIMATED terms.
///
/// Four motors: typical tick 278 + 7 N (453 at 25; measured highest
/// running mean 368 = 46 us), catch-up 334 + 14 N, reversal catch-up
/// 545 + 14 N. [`BurstCost::advertised`] reaches [`MAX_STEPS_PER_TICK`]
/// for one to four motors (without that bound the model allows 64, 58, 52
/// and 46). The catch-up ticks themselves were not measured.
pub const RP2040_BURST_COST: BurstCost = BurstCost {
    other: 91,
    motor: 14,
    emit: 23,
    plan: 6,
    run: 18,
    dir: 8,
    slot: 7,
    // One store to the SIO bank per edge whatever pins step (`emit_sio`).
    slot_port: 0,
    slot_ports: 0,
    segment: 20,
    margin_pct: 25,
    period: RP2040_BURST_PERIOD,
};

/// Step limit of an RP2040 burst build driving `motors`:
/// [`RP2040_BURST_COST`]'s [`BurstCost::advertised`]. 0: not one step
/// fits.
pub const fn rp2040_max_steps_per_tick(motors: u32) -> u32 {
    RP2040_BURST_COST.advertised(motors)
}

/// Cost model of the RP2040's run-word PIO output (`step-output
/// "precise-pio"`, `crate::pio_run`), in the same 125 ns units and against
/// the same budgets as [`BurstCost`]. The tick writes a few words per
/// sample whatever its step count (the state machines play the steps), so
/// no term grows with the steps per tick: the model is flat in N.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PioCost {
    /// A tick with no motor moving (every machine still filled), with the
    /// chore and statistics averaged over the rotation.
    pub other: u32,
    /// Per moving motor, one sample (evaluation, encode, FIFO writes).
    pub motor: u32,
    /// Per motor, a second sample in the same tick (a catch-up tick: a
    /// lost trigger or a stream that arrived inside the lead).
    pub second: u32,
    /// Per motor whose segment starts in the tick (segment end and start,
    /// a reversal's DIR change).
    pub segment: u32,
    /// Margin (percent) on the ESTIMATED terms (`second`).
    pub margin_pct: u32,
    /// Motion tick period (125 ns units).
    pub period: u32,
}

/// RP2040 at 125 MHz, precise-pio at 10 kHz ([`RP2040_BURST_PERIOD`], 125
/// ns units). Terms MEASURED on the SKR Pico (tick-bench sweep of the
/// whole-body figure, bench image, limit 25, steady runs of one to four
/// motors at 1 to 25 steps per tick, three repeats of four, and the
/// reversing run of four; docs/proposals/rp2040-pio-step-redesign.md
/// section 15) or ESTIMATED. Fitted over the bench run of D2 part 2's
/// second cut; checked against the run after the tick cost pass, which
/// it over-predicts everywhere (below). Like the burst model, it
/// over-predicts the measured typical tick at every motor count:
///
/// * `other` 176 (22 us) and `motor` 60 (7.5 us): MEASURED (second-cut
///   run), a line over the highest running mean of every steady run at N
///   of 2 or more, taken at its largest per motor count: 29, 37, 44 and
///   51 us for one to four motors (the model: 29.5, 37, 44.5, 52); the
///   median was lower (27, 33, 38, 44), the idle tick 19 us typical.
///   Includes the bench statistics' own work, which a printer image does
///   not do (about 1.4 us at four motors by count). After the cost pass
///   the same sweep measured at most 27, 35, 42 and 49 us (medians 25,
///   31, 36, 41; idle 18): the model is 2 to 3.5 us above every run.
/// * `segment` 40 (5 us): MEASURED (second-cut run) from whole ticks: the
///   reversing run's longest tick, 70 us, a single tick in which every
///   motor's segment starts, over the four-motor typical tick (52 us):
///   18 us over four motors, rounded up to 5 us each (72 us). After the
///   cost pass the longest ticks were 33, 41, 48 and 56 us for one to
///   four motors (model 34.5, 47, 59.5, 72) and 60 to 70 us in the
///   reversing run (model 72: 2 us to spare).
/// * `second` 86 (10.75 us) plus the margin, 108: ESTIMATED, counted from
///   the code: a second sample's hand-over, encode and writes at most
///   about 960 cycles (7.7 us) and its evaluation about 3 us. Not
///   measured: no bench run makes a catch-up tick on purpose.
/// * `margin_pct` 25 on the ESTIMATED term.
///
/// Four motors: typical tick 416 (52 us) against the 3/4-period budget
/// (600), segment-start tick 576 (72 us), catch-up tick with every motor's
/// segment starting 1 008 (126 us) against the 3/2-period budget (1 200).
/// [`PioCost::advertised`] is [`MAX_STEPS_PER_TICK`] for one to four
/// motors: the steps cost nothing in the tick, so the cap of every build
/// decides. The pulse rules alone (a step period of at least 2 us) would
/// allow 50 steps per 100 us sample.
pub const RP2040_PIO_COST: PioCost = PioCost {
    other: 176,
    motor: 60,
    second: 86,
    segment: 40,
    margin_pct: 25,
    period: RP2040_BURST_PERIOD,
};

/// Step limit of an RP2040 precise-pio build driving `motors`:
/// [`RP2040_PIO_COST`]'s [`PioCost::advertised`]. 0: the tick does not fit.
pub const fn rp2040_pio_max_steps_per_tick(motors: u32) -> u32 {
    RP2040_PIO_COST.advertised(motors)
}

impl PioCost {
    /// `x` with the margin, rounded up.
    const fn est(&self, x: u32) -> u32 {
        let v = (x as u64).saturating_mul(100u64.saturating_add(self.margin_pct as u64));
        let v = v.div_ceil(100);
        if v > u32::MAX as u64 {
            u32::MAX
        } else {
            v as u32
        }
    }

    /// A tick with `motors` moving, one sample each (any step count).
    pub const fn tick_cost(&self, motors: u32) -> u32 {
        self.other.saturating_add(motors.saturating_mul(self.motor))
    }

    /// A tick in which every one of `motors` starts a segment (a reversal).
    pub const fn segment_cost(&self, motors: u32) -> u32 {
        self.tick_cost(motors)
            .saturating_add(motors.saturating_mul(self.segment))
    }

    /// The worst catch-up tick: two samples per motor, every motor's
    /// segment starting in it.
    pub const fn catch_up_cost(&self, motors: u32) -> u32 {
        self.segment_cost(motors)
            .saturating_add(motors.saturating_mul(self.est(self.second)))
    }

    /// [`BurstCost::advertised_budget`]'s rule: the typical tick within
    /// 3/4 of the period.
    pub const fn advertised_budget(&self) -> u32 {
        self.period - self.period / 4
    }

    /// [`BurstCost::catch_up_budget`]'s rule: 3/2 of the period.
    pub const fn catch_up_budget(&self) -> u32 {
        self.period.saturating_add(self.period / 2)
    }

    /// The advertised limit for `motors`: [`MAX_STEPS_PER_TICK`] when the
    /// typical tick fits 3/4 of the period and the segment-start and
    /// catch-up ticks fit 3/2 of it, else 0 (the step count does not enter
    /// the model).
    pub const fn advertised(&self, motors: u32) -> u32 {
        if motors == 0 {
            return 0;
        }
        if self.tick_cost(motors) <= self.advertised_budget()
            && self.segment_cost(motors) <= self.catch_up_budget()
            && self.catch_up_cost(motors) <= self.catch_up_budget()
        {
            MAX_STEPS_PER_TICK
        } else {
            0
        }
    }

    /// [`PioCost::advertised`] of a motor group image's grouping:
    /// `schedules` schedules (one evaluation, encode and sample each:
    /// `motor`, `segment`, `second` per schedule) driving `driven` motors,
    /// each joined member other than a leader adding
    /// [`PIO_MEMBER_COST`] (with the margin) per sample to every tick:
    /// its FIFO writes and the copy of the leader's encoder state. Every
    /// schedule moving (no credit for idle ones, user decision
    /// 2026-12-20). With `schedules == driven` it is
    /// [`PioCost::advertised`].
    pub const fn grouped_advertised(&self, schedules: u32, driven: u32) -> u32 {
        if schedules == 0 {
            return 0;
        }
        let members = driven.saturating_sub(schedules);
        let m1 = members.saturating_mul(self.est(PIO_MEMBER_COST));
        let tick = self.tick_cost(schedules).saturating_add(m1);
        let seg = self.segment_cost(schedules).saturating_add(m1);
        // A catch-up tick: two samples, so the members' writes twice.
        let catch = self
            .catch_up_cost(schedules)
            .saturating_add(m1.saturating_mul(2));
        if tick <= self.advertised_budget()
            && seg <= self.catch_up_budget()
            && catch <= self.catch_up_budget()
        {
            MAX_STEPS_PER_TICK
        } else {
            0
        }
    }
}

/// Per joined member other than the leader and per sample, in the
/// precise-pio output (125 ns units): the group's words written into the
/// member's own FIFO (`pio_group::FanOut::push`, a loop over the
/// followers per word, an R word's DIR bit flipped for an opposite
/// member) and the leader's encoder state copied to it twice per tick
/// (`pio_run::Encoder::mirror`, after the sample and after the tick end's
/// fill: the track and the whole sample queue, about 84 bytes, levels
/// flipped, and a loop over the new tags). An ESTIMATE, not measured: the
/// FIFO stores and copies alone come to about 250 cycles on the M0+; the
/// loops and flips are counted as up to three times that, 750 cycles
/// (6 us). With the margin a member then costs no more than a schedule's
/// `motor` term, so a join never makes a tick dearer than the split one.
pub const PIO_MEMBER_COST: u32 = 48;

const _: () = {
    // A joined member costs no more than a schedule: in the typical tick,
    // the segment-start tick and the catch-up tick (charged twice there).
    let c = RP2040_PIO_COST;
    assert!(c.est(PIO_MEMBER_COST) <= c.motor);
    let seg = c.motor.saturating_add(c.segment);
    assert!(c.est(PIO_MEMBER_COST) <= seg);
    assert!(c.est(PIO_MEMBER_COST).saturating_mul(2) <= seg.saturating_add(c.est(c.second)));
    let mut m = 1;
    while m <= 4 {
        assert!(RP2040_PIO_COST.grouped_advertised(m, m) == RP2040_PIO_COST.advertised(m));
        m += 1;
    }
};

impl BurstCost {
    /// `x` with the margin on ESTIMATE terms, rounded up.
    const fn est(&self, x: u32) -> u32 {
        let v = (x as u64).saturating_mul(100u64.saturating_add(self.margin_pct as u64));
        let v = v.div_ceil(100);
        if v > u32::MAX as u64 {
            u32::MAX
        } else {
            v as u32
        }
    }

    /// The model of a build whose STEP pins are on `ports` GPIO ports: a
    /// slot costs `max(slot, slot_ports) + est(slot_port x (ports - 1))`
    /// (0 and 1 port: `slot`). The result's `slot_port` and `slot_ports`
    /// are 0 (they are already in `slot`).
    pub const fn at_ports(&self, ports: u32) -> BurstCost {
        if ports <= 1 {
            return BurstCost {
                slot_port: 0,
                slot_ports: 0,
                ..*self
            };
        }
        let base = if self.slot_ports > self.slot {
            self.slot_ports
        } else {
            self.slot
        };
        let extra = self.est(self.slot_port.saturating_mul(ports.saturating_sub(1)));
        BurstCost {
            slot: base.saturating_add(extra),
            slot_port: 0,
            slot_ports: 0,
            ..*self
        }
    }

    /// The `emit` of one sample per schedule of `schedules` driving
    /// `driven` motors (at most `slots` slots), with the margin on its
    /// ESTIMATED part: `plan` per driven motor (a joined group's members
    /// each have their count, DIR and STEP bit in the burst), runs of
    /// slots the distinct counts, at most `min(schedules, slots)` (a joined
    /// group's members share the leader's count; counts are between 1 and
    /// `slots`).
    const fn emit_cost_of(&self, schedules: u32, driven: u32, slots: u32) -> u32 {
        let s = if schedules == 0 { 1 } else { schedules };
        let d = if driven < s { s } else { driven };
        let runs = if s < slots { s } else { slots };
        let runs = if runs == 0 { 1 } else { runs };
        let estimated = d
            .saturating_mul(self.plan)
            .saturating_add(runs.saturating_sub(1).saturating_mul(self.run))
            .saturating_add(self.dir);
        self.emit
            .saturating_add(slots.saturating_mul(self.slot))
            .saturating_add(self.est(estimated))
    }

    /// Modelled cost (device ticks, margin included) of a tick with
    /// `motors` stepping, at most `steps` each, with a DIR change and as
    /// many different counts as the step limit allows (`min(motors,
    /// steps)` runs): [`BurstCost::grouped_tick_cost`] with every motor its
    /// own schedule.
    pub const fn tick_cost(&self, motors: u32, steps: u32) -> u32 {
        self.grouped_tick_cost(motors, motors, steps)
    }

    /// [`BurstCost::tick_cost`] of `schedules` schedules driving `driven`
    /// motors (a joined motor group is one schedule: one evaluation, one
    /// count; each member its own `plan`): `other + s motor + emit + n slot
    /// + est(d plan + (r - 1) run + dir)`, `r = min(s, n)`.
    pub const fn grouped_tick_cost(&self, schedules: u32, driven: u32, steps: u32) -> u32 {
        let s = if schedules == 0 { 1 } else { schedules };
        self.other
            .saturating_add(s.saturating_mul(self.motor))
            .saturating_add(self.emit_cost_of(s, driven, steps))
    }

    /// Modelled cost (device ticks, margin included) of a catch-up tick:
    /// two samples per motor, each motor's merged into one burst of at
    /// most `2 * steps`.
    pub const fn catch_up_cost(&self, motors: u32, steps: u32) -> u32 {
        self.grouped_catch_up_cost(motors, motors, steps)
    }

    /// [`BurstCost::catch_up_cost`] of `schedules` schedules driving
    /// `driven` motors: two samples per schedule.
    pub const fn grouped_catch_up_cost(&self, schedules: u32, driven: u32, steps: u32) -> u32 {
        let s = if schedules == 0 { 1 } else { schedules };
        self.other
            .saturating_add(s.saturating_mul(self.motor).saturating_mul(2))
            .saturating_add(self.emit_cost_of(s, driven, steps.saturating_mul(2)))
    }

    /// Modelled cost (device ticks, margin included) of a reversal
    /// catch-up tick: two samples per motor, every motor reversing between
    /// them at a segment boundary, so two bursts of at most `steps` each
    /// ([`StepBuffer`]) and a segment end and start per motor.
    pub const fn reversal_cost(&self, motors: u32, steps: u32) -> u32 {
        self.grouped_reversal_cost(motors, motors, steps)
    }

    /// [`BurstCost::reversal_cost`] of `schedules` schedules driving
    /// `driven` motors: a segment end and start per schedule (a joined
    /// group is one segment stream), two bursts of every driven motor.
    pub const fn grouped_reversal_cost(&self, schedules: u32, driven: u32, steps: u32) -> u32 {
        let s = if schedules == 0 { 1 } else { schedules };
        self.other
            .saturating_add(s.saturating_mul(self.motor).saturating_mul(2))
            .saturating_add(s.saturating_mul(self.segment))
            .saturating_add(self.emit_cost_of(s, driven, steps).saturating_mul(2))
    }

    /// The costlier catch-up tick at `motors` x `steps`: merging
    /// ([`BurstCost::catch_up_cost`]) or reversing
    /// ([`BurstCost::reversal_cost`]).
    pub const fn worst_catch_up_cost(&self, motors: u32, steps: u32) -> u32 {
        self.grouped_worst_catch_up_cost(motors, motors, steps)
    }

    /// [`BurstCost::worst_catch_up_cost`] of `schedules` schedules driving
    /// `driven` motors.
    pub const fn grouped_worst_catch_up_cost(
        &self,
        schedules: u32,
        driven: u32,
        steps: u32,
    ) -> u32 {
        let a = self.grouped_catch_up_cost(schedules, driven, steps);
        let b = self.grouped_reversal_cost(schedules, driven, steps);
        if a > b { a } else { b }
    }

    /// Budget of a typical (running-mean) tick: the overrun guard's window rule, 7/8 of
    /// the period.
    pub const fn budget(&self) -> u32 {
        crate::tick_guard::budget(self.period)
    }

    /// Budget of a catch-up tick: 3/2 of the period (an entry up to one
    /// period late is worked off in at most two catch-up ticks).
    pub const fn catch_up_budget(&self) -> u32 {
        self.period.saturating_add(self.period / 2)
    }

    /// Both ticks within their budgets at `motors` x `steps`.
    pub const fn fits(&self, motors: u32, steps: u32) -> bool {
        self.tick_cost(motors, steps) <= self.budget()
            && self.worst_catch_up_cost(motors, steps) <= self.catch_up_budget()
    }

    /// Most steps per motor per tick that [`BurstCost::fits`] with every
    /// one of `motors` at the limit, capped at [`MAX_STEPS_PER_TICK`]. 0:
    /// not even one step fits.
    pub const fn limit(&self, motors: u32) -> u32 {
        let mut n = 0;
        while n < MAX_STEPS_PER_TICK && self.fits(motors, n.saturating_add(1)) {
            n = n.saturating_add(1);
        }
        n
    }

    /// The advertised limit of a build driving `motors`: the most steps per
    /// motor per tick (capped at [`MAX_STEPS_PER_TICK`]) whose typical tick
    /// costs at most [`BurstCost::advertised_budget`] (3/4 of the period:
    /// a margin of 1/8 of the period below the guard's window budget, on
    /// top of the margin on the ESTIMATED terms) and whose catch-up tick
    /// fits [`BurstCost::catch_up_budget`], merging or reversing.
    /// PROPOSED (beans ksk-afus, ksk-dphk).
    pub const fn advertised(&self, motors: u32) -> u32 {
        self.grouped_advertised(motors, motors)
    }

    /// [`BurstCost::advertised`] of `schedules` schedules driving `driven`
    /// motors: the limit of a motor group image's grouping, every schedule
    /// moving at it (no credit for idle schedules; user decision
    /// 2026-12-20). With every motor its own schedule it is
    /// [`BurstCost::advertised`].
    pub const fn grouped_advertised(&self, schedules: u32, driven: u32) -> u32 {
        let mut n = 0;
        while n < MAX_STEPS_PER_TICK
            && self.grouped_tick_cost(schedules, driven, n.saturating_add(1))
                <= self.advertised_budget()
            && self.grouped_worst_catch_up_cost(schedules, driven, n.saturating_add(1))
                <= self.catch_up_budget()
        {
            n = n.saturating_add(1);
        }
        n
    }

    /// Typical-tick budget of the advertised limit: 3/4 of the period.
    pub const fn advertised_budget(&self) -> u32 {
        self.period.saturating_sub(self.period / 4)
    }

    /// Rough sustained capacity: the percentage of ticks that may carry a
    /// `motors` x `steps` burst when the other ticks cost only
    /// `other + motors * motor` and the mean is held to the single-tick
    /// budget (the guard's window rule). 100 = every tick. An estimate, for
    /// sizing the bench sweep, not a limit.
    pub const fn sustained_pct(&self, motors: u32, steps: u32) -> u32 {
        let m = if motors == 0 { 1 } else { motors };
        let idle = self.other.saturating_add(m.saturating_mul(self.motor));
        let busy = self.tick_cost(m, steps);
        let budget = self.budget();
        if idle >= budget {
            0
        } else if busy <= budget {
            100
        } else {
            match budget
                .saturating_sub(idle)
                .saturating_mul(100)
                .checked_div(busy.saturating_sub(idle))
            {
                Some(p) => p,
                None => 0,
            }
        }
    }
}

/// Whether a motor's next sample (`steps`) joins its buffered `pending`
/// steps in the same burst: nothing buffered, or the same direction. A
/// sample in the other direction needs the buffered burst emitted first
/// (its DIR change comes between them). The decision of
/// [`StepBuffer::push`].
pub const fn merges(pending: i32, steps: i32) -> bool {
    pending == 0 || steps == 0 || (pending > 0) == (steps > 0)
}

/// The steps fw-core handed over this poll and the burst has not emitted
/// yet, per motor (sign = direction), in two banks: the first burst and
/// the second. The burst `step` of the firmware (`BoardHal::step`) and its
/// tests go through [`StepBuffer::push`] and [`StepBuffer::take`], so the
/// rule is the one that runs.
///
/// When fw-core catches up after a late tick it hands over two samples per
/// motor in one poll (motor 0's both, then motor 1's, ...). A second sample
/// in the same direction joins the motor's count in the first bank (one
/// `emit` with up to `2 x 128` = 256 slots, the cap of [`emit`]); in the
/// other direction it goes to the second bank, which is emitted after the
/// first. So a catch-up tick is at most two `emit` calls whatever number of
/// motors reverse in it (ksk-dphk: the earlier single buffer emitted the
/// whole buffer at each reversing motor, `k + 1` bursts for `k` motors).
/// Per motor the samples stay in order and every DIR change comes before
/// its steps (`emit` writes DIR and waits the setup time first). Counts are
/// conserved. Only a third direction for a motor in one poll (fw-core never
/// hands over more than `CATCH_UP` = 2 samples per motor) flushes: the first
/// bank is returned to be emitted at once, the second becomes the first.
///
/// `impl` (ksk-afus, ksk-dphk): it changes only when steps are emitted
/// inside a catch-up tick, not how many or in which order per motor; the
/// pulse timing is the `emit` loop's, unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepBuffer<const N: usize> {
    first: [i32; N],
    second: [i32; N],
}

impl<const N: usize> StepBuffer<N> {
    /// An empty buffer.
    pub const fn new() -> Self {
        Self {
            first: [0; N],
            second: [0; N],
        }
    }

    /// Buffer `steps` for `motor`. Joins the motor's first-bank count when
    /// the motor has nothing in the second bank and the direction is the
    /// same, else its second-bank count when that merges. Only when neither
    /// does (a third direction in one poll) the first bank is returned (and
    /// the second moved up) to be emitted before the sample is buffered. A
    /// `motor` beyond `N` is ignored.
    pub fn push(&mut self, motor: usize, steps: i32) -> Option<[i32; N]> {
        let a = *self.first.get(motor)?;
        let b = *self.second.get(motor)?;
        if b == 0 && merges(a, steps) {
            if let Some(c) = self.first.get_mut(motor) {
                // |sum| <= 2 x 128: the evaluator's bound per sample,
                // `CATCH_UP` samples; `emit` caps a burst at 256 slots.
                *c = c.saturating_add(steps);
            }
            return None;
        }
        let flushed = if merges(b, steps) {
            None
        } else {
            let out = core::mem::replace(&mut self.first, self.second);
            self.second = [0; N];
            Some(out)
        };
        if let Some(c) = self.second.get_mut(motor) {
            *c = c.saturating_add(steps);
        }
        flushed
    }

    /// The next burst, cleared: the first bank, then (on the next call)
    /// what was the second; `None` when nothing is buffered (every idle
    /// tick: no table copies, no `emit`). The caller emits until `None`:
    /// at most two bursts.
    pub fn take(&mut self) -> Option<[i32; N]> {
        if self.first.iter().any(|c| *c != 0) {
            let out = core::mem::replace(&mut self.first, self.second);
            self.second = [0; N];
            Some(out)
        } else if self.second.iter().any(|c| *c != 0) {
            Some(core::mem::replace(&mut self.second, [0; N]))
        } else {
            None
        }
    }
}

impl<const N: usize> Default for StepBuffer<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// The chip of a burst build whose limit [`max_steps_per_tick`] gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BurstChip {
    /// STM32G0B1 at 64 MHz: [`G0_BURST_COST`].
    G0,
    /// STM32F103 at 72 MHz: [`F1_BURST_COST`].
    F1,
    /// STM32H723 or H750 at 400 MHz: [`H7_SLOT_COST`].
    H7,
    /// STM32F407, F446, F429 or GD32F425 at 144 MHz: [`F4_SLOT_COST`].
    F4,
}

/// Step limit (whole steps per motor per motion tick) of a burst build on
/// `chip`; `ports` = GPIO ports carrying a STEP pin; `motors` = motors the
/// build drives. `None`: more ports than [`PORTS`], not built. G0 and F1:
/// [`BurstCost::advertised`] of the chip's model at `ports`
/// ([`BurstCost::at_ports`]) for `motors` (0 when not one step fits: the
/// build refuses that). H7 and F4: the chip's slot cost ([`H7_SLOT_COST`],
/// [`F4_SLOT_COST`]; ESTIMATES, not measured).
pub const fn max_steps_per_tick(chip: BurstChip, ports: u32, motors: u32) -> Option<u32> {
    if ports > PORTS as u32 {
        return None;
    }
    Some(match chip {
        BurstChip::H7 => H7_SLOT_COST.limit(if ports == 0 { 1 } else { ports }),
        BurstChip::F4 => F4_SLOT_COST.limit(if ports == 0 { 1 } else { ports }),
        BurstChip::G0 => G0_BURST_COST.at_ports(ports).advertised(motors),
        BurstChip::F1 => F1_BURST_COST.at_ports(ports).advertised(motors),
    })
}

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

/// Most GPIO ports a step output handles (A..K).
pub const PORTS: usize = 11;

/// One motor's STEP pin: its index in the board's list of STEP ports
/// (`board::STEP_PORTS`, not the GPIO port letter), a bit and its active
/// level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepPin {
    /// Index into the build's STEP port list (0..P).
    pub port: u8,
    /// Pin number in the port (0..15).
    pub pin: u8,
    /// STEP is active low.
    pub active_low: bool,
}

/// BSRR words per STEP port (index = position in the build's STEP port
/// list) for one STEP edge of a set of motors: bits 0..15 set a pin, bits
/// 16..31 reset it (STM32 GPIO BSRR layout). A zero word means "do not
/// write that port".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortWords<const P: usize>(pub [u32; P]);

impl<const P: usize> Default for PortWords<P> {
    fn default() -> Self {
        Self([0; P])
    }
}

impl<const P: usize> PortWords<P> {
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
pub fn slot_words<const P: usize>(
    pins: &[StepPin],
    counts: &[u32],
    slot: u32,
) -> (PortWords<P>, PortWords<P>) {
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

/// Pins in the RP2040's one GPIO bank (user bank 0: GPIO0..GPIO29).
pub const SIO_PINS: u8 = 30;

/// SIO words for one STEP edge of a set of motors on the RP2040's single
/// bank: `set` goes to `GPIO_OUT_SET`, `clr` to `GPIO_OUT_CLR` (RP2040
/// datasheet 2.3.1.2, Table 22 p. 29, printed). An active-high pin's
/// active edge is in `set`, its inactive edge in `clr`; an active-low
/// pin's the other way round. [`StepPin::port`] is ignored (one bank).
/// A zero mask is not stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SioWords {
    /// Pins driven high.
    pub set: u32,
    /// Pins driven low.
    pub clr: u32,
}

impl SioWords {
    /// Nothing to store.
    pub fn is_empty(&self) -> bool {
        self.set == 0 && self.clr == 0
    }
}

impl SioWords {
    /// Add `pin`'s edge to the active (`true`) or inactive level.
    pub fn add(&mut self, pin: StepPin, active: bool) {
        if pin.pin >= SIO_PINS {
            return;
        }
        let bit = 1u32 << pin.pin;
        if level(active, pin.active_low) {
            self.set |= bit;
        } else {
            self.clr |= bit;
        }
    }

    /// Drop `pin` (its motor is done).
    pub fn remove(&mut self, pin: StepPin) {
        if pin.pin >= SIO_PINS {
            return;
        }
        let bit = 1u32 << pin.pin;
        self.set &= !bit;
        self.clr &= !bit;
    }
}

/// The (active, inactive) edge words of step slot `slot` on the bank.
pub fn slot_words_sio(pins: &[StepPin], counts: &[u32], slot: u32) -> (SioWords, SioWords) {
    let mut on = SioWords::default();
    let mut off = SioWords::default();
    for (p, c) in pins.iter().zip(counts) {
        if *c > slot {
            on.add(*p, true);
            off.add(*p, false);
        }
    }
    (on, off)
}

/// What [`emit`] and [`emit_sio`] drive: the board's STEP ports, DIR pins and tick counter.
pub trait StepIo {
    /// The device tick counter (free running, wrapping).
    fn now(&self) -> u32;
    /// Store `word` into the BSRR of STEP port `index` (position in the
    /// build's STEP port list).
    fn write_port(&mut self, index: usize, word: u32);
    /// Make the stores so far reach the pins before the next counter read
    /// (`index` = the last port written). Nothing where stores complete in
    /// program order before a later read (G0 IOPORT); a read-back where
    /// they are posted (H7: AHB4 behind the AXI bus).
    fn settle(&mut self, index: usize);
    /// Drive motor `motor`'s DIR pin to the logical direction.
    fn set_dir(&mut self, motor: usize, forward: bool);
    /// Wait at least `units` counter units, timed from a counter read
    /// taken now (after the edge's stores and settle). The default is the
    /// counter loop; a board with a cycle-counted loop overrides it, and
    /// then `units` are that loop's units (`StepTiming` is computed for
    /// them).
    fn wait(&self, units: u32) {
        let from = self.now();
        while self.now().wrapping_sub(from) < units {}
    }
    /// The counter bits [`StepIo::now_short`] returns, `2^k - 1` (the
    /// default: the whole counter). [`emit`]'s waits (DIR setup, high and
    /// low times) are timed on these bits alone ([`short_wait_over`]).
    const SHORT_MASK: u32 = u32::MAX;
    /// The low [`StepIo::SHORT_MASK`] bits of the counter [`StepIo::now`]
    /// reads, for the short waits inside a burst: cheaper where the full
    /// counter takes several reads (the F103's cascaded TIM2/TIM3, one
    /// load of TIM2 instead of three loads and a retry rule). The default
    /// is [`StepIo::now`].
    #[inline(always)]
    fn now_short(&self) -> u32 {
        self.now()
    }
    /// The several-port slot loop stores every STEP port on every edge,
    /// by constant index (a port without a pulse in the run gets a zero
    /// word, which changes no pin: BSRR), instead of walking the list of
    /// ports with a pulse. `false` (the default): the list.
    const EVERY_PORT: bool = false;
    /// The board adds bits to the STEP edge words ([`StepIo::port_word`]);
    /// `false` (the default) leaves the emit code as without the hook.
    const PORT_WORD: bool = false;
    /// STEP port `index`'s edge word with bits the board adds to every
    /// edge of that port (analyser STEP mirrors following their STEP
    /// pins). Applied once per run of slots, before the pulse loop, so
    /// the loop stores fixed words; the default adds nothing.
    #[inline(always)]
    fn port_word(&self, index: usize, word: u32) -> u32 {
        let _ = index;
        word
    }
}

/// A [`StepIo`] whose STEP pins are all in one GPIO bank (the RP2040's
/// SIO), as [`emit_sio`] needs. A separate trait so that a board cannot
/// pair [`emit_sio`] with a `StepIo` that has no bank store: the method
/// has no default.
pub trait BankIo: StepIo {
    /// Store one edge of the bank ([`SioWords`]): `set` to its set
    /// register, `clr` to its clear register, each only when non-zero.
    fn write_bank(&mut self, set: u32, clr: u32);
}

/// Whether a wait of `ticks` counter units begun at reading `from` is over
/// at reading `now`, both readings the low bits `mask` (`2^k - 1`) of a
/// counter that counts up by one per unit and wraps at `2^32` (the
/// device tick; [`StepIo::now_short`]).
///
/// Never early: with `E` the units counted between the two reads,
/// `(now - from) mod 2^k = E mod 2^k <= E`, so "over" (`E mod 2^k >=
/// ticks`) implies `E >= ticks`, whatever `E` is, a wait interrupted for
/// longer than the `2^k` period included. Never later than the whole
/// counter's wait while `E < 2^k` (then `E mod 2^k = E`): it ends at the
/// first read with `E >= ticks`. Past `2^k` (on the F103's 16 bits at the
/// 8 MHz tick, an interruption of 8.19 ms inside a 375 ns wait) a read
/// with `E mod 2^k < ticks` keeps it waiting for at most `ticks` more
/// units. Needs `ticks <= mask` (else it never ends; [`wait_after_edge`]
/// takes the whole counter then).
#[inline(always)]
pub const fn short_wait_over(now: u32, from: u32, ticks: u32, mask: u32) -> bool {
    now.wrapping_sub(from) & mask >= ticks
}

fn wait_from<IO: StepIo>(io: &IO, from: u32, ticks: u32) {
    while !short_wait_over(io.now_short(), from, ticks, IO::SHORT_MASK) {}
}

/// Wait at least `ticks` device ticks from a counter read taken now (after
/// the edge's stores and settle), on [`StepIo::now_short`]; on the whole
/// counter for a wait the short bits cannot time (`ticks` above
/// [`StepIo::SHORT_MASK`]: none at the device tick, where a wait is 3
/// ticks).
#[inline(always)]
fn wait_after_edge<IO: StepIo>(io: &IO, ticks: u32) {
    if ticks > IO::SHORT_MASK {
        let from = io.now();
        while io.now().wrapping_sub(from) < ticks {}
        return;
    }
    let s = io.now_short();
    wait_from(io, s, ticks);
}

/// Emit one poll's buffered steps (`pending`, sign = direction; cleared):
/// every DIR that changes (any port), one setup wait timed after the last
/// DIR store, then parallel step slots. `forward` is each motor's DIR as
/// driven (`None` = never). Each wait is timed from a counter read after
/// the edge's stores (and settle), so every high time, low time and DIR
/// setup is at least its wait on every port; the low time after the last
/// pulse is also the DIR hold before a later DIR change. A burst is capped
/// at 256 slots (the evaluator bounds a sample to 128 steps; the cap only
/// keeps the interrupt bounded).
pub fn emit<const M: usize, const P: usize, IO: StepIo>(
    io: &mut IO,
    pins: &[StepPin; M],
    pending: &mut [i32; M],
    forward: &mut [Option<bool>; M],
    t: StepTiming,
) {
    if pending.iter().all(|p| *p == 0) {
        return;
    }
    let mut counts = [0u32; M];
    let mut dir_changed = false;
    let mut max = 0u32;
    for (i, ((p, f), c)) in pending
        .iter_mut()
        .zip(forward.iter_mut())
        .zip(counts.iter_mut())
        .enumerate()
    {
        // Over-limit is the board's decision (`StepOutput::step` against
        // its `board::MAX_STEPS_PER_TICK`); here only count and DIR count.
        let Some(b) = plan(core::mem::take(p), *f, u32::MAX) else {
            continue;
        };
        if b.dir_change {
            io.set_dir(i, b.forward);
            *f = Some(b.forward);
            dir_changed = true;
        }
        *c = b.count.min(256);
        max = max.max(*c);
    }
    let (mut on, mut off) = slot_words::<P>(pins, &counts, 0);
    if dir_changed {
        // DIR pins are plain outputs on any port; settle on a STEP port
        // orders nothing for them, so read back after them (H7) through
        // the first STEP port as well: same AHB4 bus, in order.
        io.settle(0);
        wait_after_edge(io, t.dir_setup_ticks);
    }
    // Runs of slots with the same set of motors: between two runs the
    // motors whose count is reached are dropped (inside a low time, which
    // only gets longer).
    let mut k = 0u32;
    while k < max {
        let next = next_count(&counts, k);
        pulse_run(io, &on, &off, next.saturating_sub(k), t);
        k = next;
        for (c, p) in counts.iter().zip(pins.iter()) {
            if *c == k {
                on.remove(*p);
                off.remove(*p);
            }
        }
    }
}

/// [`emit`] for a chip whose STEP pins are all in one GPIO bank (the
/// RP2040's SIO): the same steps, DIR setup and waits, with the edge words
/// of [`SioWords`] stored by [`BankIo::write_bank`]. Kept apart from
/// [`emit`] so that the STM32 images' tick code is the one it always was.
pub fn emit_sio<const M: usize, IO: BankIo>(
    io: &mut IO,
    pins: &[StepPin; M],
    pending: &mut [i32; M],
    forward: &mut [Option<bool>; M],
    t: StepTiming,
) {
    if pending.iter().all(|p| *p == 0) {
        return;
    }
    let mut counts = [0u32; M];
    let mut dir_changed = false;
    let mut max = 0u32;
    for (i, ((p, f), c)) in pending
        .iter_mut()
        .zip(forward.iter_mut())
        .zip(counts.iter_mut())
        .enumerate()
    {
        let Some(b) = plan(core::mem::take(p), *f, u32::MAX) else {
            continue;
        };
        if b.dir_change {
            io.set_dir(i, b.forward);
            *f = Some(b.forward);
            dir_changed = true;
        }
        *c = b.count.min(256);
        max = max.max(*c);
    }
    let (mut on, mut off) = slot_words_sio(pins, &counts, 0);
    if dir_changed {
        io.settle(0);
        io.wait(t.dir_setup_ticks);
    }
    let mut k = 0u32;
    while k < max {
        let next = next_count(&counts, k);
        let mut left = next.saturating_sub(k);
        while left != 0 {
            io.write_bank(on.set, on.clr);
            io.settle(0);
            io.wait(t.high_ticks);
            io.write_bank(off.set, off.clr);
            io.settle(0);
            io.wait(t.low_ticks);
            left = left.wrapping_sub(1);
        }
        k = next;
        for (c, p) in counts.iter().zip(pins.iter()) {
            if *c == k {
                on.remove(*p);
                off.remove(*p);
            }
        }
    }
}

/// The single-port slot loop, kept out of line so that its words, the
/// port and the counter stay in registers (inlined into `emit`, the G0's
/// eight low registers ran out and every edge reloaded the word from the
/// stack and the BSRR address from the literal pool).
#[inline(never)]
fn pulse_run_one<IO: StepIo>(io: &mut IO, w_on: u32, w_off: u32, n: u32, t: StepTiming) {
    let mut left = n;
    while left != 0 {
        io.write_port(0, w_on);
        io.settle(0);
        wait_after_edge(io, t.high_ticks);
        io.write_port(0, w_off);
        io.settle(0);
        wait_after_edge(io, t.low_ticks);
        left = left.wrapping_sub(1);
    }
}

/// The several-port slot loop of a board with [`StepIo::EVERY_PORT`]:
/// every edge stores all `P` ports' words by constant index (unrolled,
/// so each store's port is a constant address and the words stay in
/// registers or the frame), a zero word for a port without a pulse in this
/// run (no pin changes). The settle is on the last port, after every
/// store of the edge.
#[inline(always)]
fn pulse_run_every<const P: usize, IO: StepIo>(
    io: &mut IO,
    on: [u32; P],
    off: [u32; P],
    n: u32,
    t: StepTiming,
) {
    let last = P.saturating_sub(1);
    let mut left = n;
    while left != 0 {
        for (i, w) in on.iter().enumerate() {
            io.write_port(i, *w);
        }
        io.settle(last);
        wait_after_edge(io, t.high_ticks);
        for (i, w) in off.iter().enumerate() {
            io.write_port(i, *w);
        }
        io.settle(last);
        wait_after_edge(io, t.low_ticks);
        left = left.wrapping_sub(1);
    }
}

/// `n` step slots with fixed edge words. One port (P = 1: SKR Mini E3,
/// EBB36) is one store per edge; several ports are one store per port with
/// a pulse in this run (a port whose motors are all done is not written),
/// or every port by constant index with [`StepIo::EVERY_PORT`]
/// ([`pulse_run_every`]). Inlined into `emit` (and with it into the
/// board's `emit_pending`) by the compiler's choice:
/// `fw/check-tick-code.sh` fails a several-port image whose `emit_pending`
/// calls anything, and a `tick-in-ram` build places an out-of-line copy in
/// RAM too (`RAMTEXT_BURST_PORTS_OUT_OF_LINE` in the STM32 build script).
fn pulse_run<const P: usize, IO: StepIo>(
    io: &mut IO,
    on: &PortWords<P>,
    off: &PortWords<P>,
    n: u32,
    t: StepTiming,
) {
    // The board's extra bits, once per run (a port without a pulse stays
    // zero: its extra bits follow STEP bits).
    let folded: (PortWords<P>, PortWords<P>);
    let (on, off) = if IO::PORT_WORD {
        let mut f = (*on, *off);
        for (i, (a, b)) in f.0.0.iter_mut().zip(f.1.0.iter_mut()).enumerate() {
            *a = io.port_word(i, *a);
            *b = io.port_word(i, *b);
        }
        folded = f;
        (&folded.0, &folded.1)
    } else {
        (on, off)
    };
    if P == 1 {
        let w_on = on.0.first().copied().unwrap_or(0);
        let w_off = off.0.first().copied().unwrap_or(0);
        pulse_run_one(io, w_on, w_off, n, t);
        return;
    }
    if IO::EVERY_PORT {
        if on.is_empty() {
            return;
        }
        pulse_run_every::<P, IO>(io, on.0, off.0, n, t);
        return;
    }
    // The ports with a pulse in this run, and the last one (for settle).
    let mut used = [0u8; P];
    let mut n_used = 0usize;
    for (i, w) in on.0.iter().enumerate() {
        if *w != 0
            && let Some(u) = used.get_mut(n_used)
        {
            *u = i as u8;
            n_used = n_used.saturating_add(1);
        }
    }
    let used = used.get(..n_used).unwrap_or(&[]);
    let Some(&last) = used.last() else {
        return;
    };
    let last = usize::from(last);
    for _ in 0..n {
        for &i in used {
            let i = usize::from(i);
            io.write_port(i, on.0.get(i).copied().unwrap_or(0));
        }
        io.settle(last);
        wait_after_edge(io, t.high_ticks);
        for &i in used {
            let i = usize::from(i);
            io.write_port(i, off.0.get(i).copied().unwrap_or(0));
        }
        io.settle(last);
        wait_after_edge(io, t.low_ticks);
    }
}

/// Analyser STEP mirrors, burst output: STEP port word `w` (BSRR layout)
/// with each `(STEP pin, mirror pin)` pair's mirror set or reset as its
/// STEP pin is in `w` (`board::MIRROR_PAIRS` of that port).
#[inline(always)]
pub fn with_step_mirrors(w: u32, pairs: &[(u8, u8)]) -> u32 {
    let mut out = w;
    for &(sp, mp) in pairs {
        let (sp, mp) = (u32::from(sp & 15), u32::from(mp & 15));
        if w & (1 << sp) != 0 {
            out |= 1 << mp;
        }
        if w & (1 << sp.wrapping_add(16)) != 0 {
            out |= 1 << mp.wrapping_add(16);
        }
    }
    out
}

/// Analyser mirror, timed output: a STEP or DIR BSRR word (one pin set or
/// reset) with mirror pin `m - 1` of the same port set or reset alike
/// (`m` 0: no mirror; `board::MIRROR_BITS`, `board::DIR_MIRROR_BITS`).
/// A zero word stays zero.
pub const fn with_mirror_bit(w: u32, m: u8) -> u32 {
    if m == 0 || m > 16 || w == 0 {
        w
    } else if w & 0xFFFF != 0 {
        w | (1 << m.wrapping_sub(1))
    } else {
        w | (1 << m.wrapping_add(15))
    }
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

    /// Timing in iterations of the cycle-counted wait loop
    /// ([`cycle_loop_iterations`]) on a core clock of `core_hz` (the
    /// RP2040's burst output, `StepIo::wait` overridden).
    pub const fn for_cycle_loop(core_hz: u32) -> Self {
        Self {
            high_ticks: cycle_loop_iterations(STEP_HIGH_NS, core_hz),
            low_ticks: cycle_loop_iterations(STEP_LOW_NS, core_hz),
            dir_setup_ticks: cycle_loop_iterations(DIR_SETUP_NS, core_hz),
        }
    }
}

/// Core clock cycles that `iterations` passes of the two-instruction wait
/// loop take at least: `subs rN, #1` (1 cycle) and `bne` back to it (2
/// cycles taken, 1 not taken) on the Cortex-M0+ (RP2040 datasheet 2.4.3,
/// Table 82: ADDS/SUBS 1, B<cc> "1 or 2" with 2 when taken), so
/// `3 * iterations - 1`. A lower bound: the counts are for zero-wait
/// memory (the image runs from SRAM), and bus contention, alignment
/// padding before the loop and an interrupt only make it longer. 0
/// iterations count as 1 (the loop always runs once: `cortex_m::asm::delay`
/// adds one to its argument).
pub const fn cycle_loop_min_cycles(iterations: u32) -> u32 {
    let k = if iterations == 0 { 1 } else { iterations };
    k.saturating_mul(3).saturating_sub(1)
}

/// The fewest wait-loop iterations whose [`cycle_loop_min_cycles`] at a
/// core clock of `core_hz` last at least `ns` (at least 1).
pub const fn cycle_loop_iterations(ns: u32, core_hz: u32) -> u32 {
    // Cycles needed, rounded up.
    let need = (ns as u64)
        .saturating_mul(core_hz as u64)
        .div_ceil(1_000_000_000);
    // 3k - 1 >= need  <=>  k >= (need + 1) / 3, rounded up.
    let k = need.saturating_add(1).div_ceil(3);
    if k == 0 {
        1
    } else if k > u32::MAX as u64 {
        u32::MAX
    } else {
        k as u32
    }
}

/// Nanoseconds `cycles` core cycles take at least at `core_hz`, rounded
/// down (the guaranteed part of a wait).
pub const fn cycles_ns(cycles: u32, core_hz: u32) -> u32 {
    let Some(ns) = (cycles as u64)
        .saturating_mul(1_000_000_000)
        .checked_div(core_hz as u64)
    else {
        return 0;
    };
    if ns > u32::MAX as u64 {
        u32::MAX
    } else {
        ns as u32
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
    /// `count` exceeds the build's limit: emit, then fault.
    pub over_limit: bool,
}

/// Plan the burst for `steps` (sign = direction) given the DIR state
/// `last_forward` (`None` = never set since boot, so set it). `None` for
/// zero steps.
pub fn plan(steps: i32, last_forward: Option<bool>, limit: u32) -> Option<Burst> {
    if steps == 0 {
        return None;
    }
    let forward = steps > 0;
    let count = steps.unsigned_abs();
    Some(Burst {
        forward,
        dir_change: last_forward != Some(forward),
        count,
        over_limit: count > limit,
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

/// Highest step rate per motor (steps/s) at a motion tick rate and a
/// build's step limit.
pub const fn max_step_rate(motion_hz: u32, limit: u32) -> u32 {
    motion_hz.saturating_mul(limit)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]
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
        assert_eq!(plan(0, None, 25), None);
        let b = plan(3, None, 25).unwrap();
        assert!(b.forward && b.dir_change && b.count == 3 && !b.over_limit);
        let b = plan(3, Some(true), 25).unwrap();
        assert!(!b.dir_change);
        let b = plan(-1, Some(true), 25).unwrap();
        assert!(!b.forward && b.dir_change && b.count == 1);
        let b = plan(25, Some(true), 25).unwrap();
        assert!(!b.over_limit);
        let b = plan(-26, Some(false), 25).unwrap();
        assert!(b.over_limit && b.count == 26 && !b.dir_change);
        let b = plan(i32::MIN, None, 25).unwrap();
        assert_eq!(b.count, 1 << 31);
    }

    /// The limits of the images built today, pinned: the one-port limits
    /// for one to eight driven motors of the G0 (every G0 board here has
    /// one STEP port) and the F103 (its toolheads, the SV08 port D image),
    /// the H7 its slot estimate for one to eight ports and eight motors,
    /// the F4 its slot estimate, the RP2040 its fitted model. A change
    /// here changes images users have.
    #[test]
    fn todays_image_limits_are_pinned() {
        for ports in [0, 1] {
            let one_port = |chip| -> Vec<u32> {
                (0..=8)
                    .map(|m| max_steps_per_tick(chip, ports, m).unwrap())
                    .collect()
            };
            assert_eq!(one_port(BurstChip::G0), [25, 25, 25, 24, 12, 4, 2, 1, 0]);
            // The F103's one-port slot 12 (the count): the toolheads' one
            // motor 25, the SV08 port D image's three 16.
            assert_eq!(one_port(BurstChip::F1), [25, 25, 22, 16, 8, 3, 2, 1, 0]);
        }
        let h7: Vec<u32> = (1..=8)
            .map(|p| max_steps_per_tick(BurstChip::H7, p, 8).unwrap())
            .collect();
        assert_eq!(h7, [20, 19, 17, 16, 15, 14, 13, 12]);
        for p in 1..=4 {
            assert_eq!(F4_SLOT_COST.limit(p), 25);
        }
        // Through the build's own path: zero ports maps to one, the port
        // bound refuses.
        for p in 0..=4 {
            assert_eq!(max_steps_per_tick(BurstChip::F4, p, 8), Some(25));
        }
        assert_eq!(max_steps_per_tick(BurstChip::F4, PORTS as u32 + 1, 8), None);
        for m in 1..=4 {
            assert_eq!(rp2040_max_steps_per_tick(m), 25);
        }
    }

    /// Burst on several STEP ports (G0 and F103): the slot grows by the
    /// estimated per-port term with its margin; one port is the one-port
    /// model unchanged; the SV08 main board's six motors on four ports get
    /// 2 steps per tick, the reversal catch-up tick deciding.
    #[test]
    fn several_port_burst_model() {
        for c in [G0_BURST_COST, F1_BURST_COST] {
            let one = BurstCost {
                slot_port: 0,
                slot_ports: 0,
                ..c
            };
            assert_eq!(c.at_ports(0), one);
            assert_eq!(c.at_ports(1), one);
            // `at_ports` is idempotent on its result.
            assert_eq!(c.at_ports(4).at_ports(4), c.at_ports(4));
        }
        let slots = |c: BurstCost| -> Vec<u32> { (1..=5).map(|p| c.at_ports(p).slot).collect() };
        // The G0 keeps the line through the F103's first count.
        assert_eq!(G0_BURST_COST.slot_port, 10);
        assert_eq!(slots(G0_BURST_COST), [8, 21, 33, 46, 58]);
        let g0 = |p, m| max_steps_per_tick(BurstChip::G0, p, m).unwrap();
        let four: Vec<u32> = (1..=8).map(|m| g0(4, m)).collect();
        assert_eq!(four, [7, 5, 4, 2, 2, 1, 0, 0]);
        // The simulator's G0 mainboard: seven motors on three ports 0 (the
        // build refuses it), the CoreXY printer's six on two ports 2.
        assert_eq!(max_steps_per_tick(BurstChip::G0, 3, 7), Some(0));
        assert_eq!(max_steps_per_tick(BurstChip::G0, 2, 6), Some(2));
        // The G0 fixture board (fw/test-configs/boards/
        // stm32g0b1-burst-ports-check): eight motors on three ports 0
        // (refused), three 5.
        assert_eq!(max_steps_per_tick(BurstChip::G0, 3, 8), Some(0));
        assert_eq!(max_steps_per_tick(BurstChip::G0, 3, 3), Some(5));
        // The F103: one-load waits and every port by constant index;
        // `slot` (the count of its one-port loop, 110 cycles at 72 MHz) and
        // `slot_port` differ from the G0's terms.
        assert_eq!(
            F1_BURST_COST,
            BurstCost {
                slot: 12,
                slot_port: 2,
                ..G0_BURST_COST
            }
        );
        assert_eq!(slots(F1_BURST_COST), [12, 15, 17, 20, 22]);
        // At or above the count of the SV08 main image's several-port loop
        // (about 2 x (53 + 5 p) core cycles per slot at 72 MHz) on two to
        // four ports.
        for p in 2..=4u32 {
            let count = (2 * (53 + 5 * p) * 8).div_ceil(72);
            assert!(F1_BURST_COST.at_ports(p).slot >= count, "{p}");
        }
        let f1 = |p, m| max_steps_per_tick(BurstChip::F1, p, m).unwrap();
        let l = |p| (1..=8).map(|m| f1(p, m)).collect::<Vec<u32>>();
        assert_eq!(l(1), [25, 22, 16, 8, 3, 2, 1, 0]);
        assert_eq!(l(2), [23, 18, 13, 6, 3, 2, 0, 0]);
        assert_eq!(l(3), [20, 16, 11, 5, 3, 2, 0, 0]);
        assert_eq!(l(4), [17, 13, 9, 5, 3, 2, 0, 0]);
        // SV08 main, six motors on ports E, B, D, C: 2 steps per tick, the
        // reversal catch-up tick deciding.
        let c = F1_BURST_COST.at_ports(4);
        assert_eq!(c.advertised(6), 2);
        assert_eq!(c.reversal_cost(6, 2), 1196);
        assert!(c.reversal_cost(6, 2) <= c.catch_up_budget());
        assert!(c.reversal_cost(6, 3) > c.catch_up_budget());
        assert_eq!(c.tick_cost(6, 2), 542);
        assert!(c.tick_cost(6, 2) <= c.advertised_budget());
        assert!(c.catch_up_cost(6, 2) <= c.catch_up_budget());
        // 20 000 steps/s per motor: 250 mm/s at 80 steps/mm.
        assert_eq!(max_step_rate(10_000, 2), 20_000);
    }

    #[test]
    fn burst_fits_tick_at_limit() {
        // Slot waits: 6 ticks (750 ns); with the cycle-counted loop
        // overhead (73 cycles at 64 MHz per slot) 25 slots are about 29 us.
        let t = StepTiming::for_tick(8_000_000);
        assert_eq!(slot_ticks(8_000_000), 6);
        let ticks = slot_ticks(8_000_000) * MAX_STEPS_PER_TICK + t.dir_setup_ticks;
        assert_eq!(ticks.div_ceil(8), 20); // us, waits only
        let cycles = 73 * MAX_STEPS_PER_TICK + 8 * t.dir_setup_ticks;
        assert_eq!(cycles.div_ceil(64), 29); // us at 64 MHz
        // G0 burst: 10 kHz (100 us); H723: 20 kHz.
        assert_eq!(8_000_000 / G0_BURST_PERIOD, 10_000);
        assert_eq!(max_step_rate(10_000, MAX_STEPS_PER_TICK), 250_000);
        assert_eq!(max_step_rate(20_000, MAX_STEPS_PER_TICK), 500_000);
    }

    /// The RP2040's fitted model: four motors' typical, catch-up and
    /// reversal ticks; the limit is the model's maximum for one to four
    /// motors, and the tick budget holds at it.
    #[test]
    fn rp2040_burst_cost_model_and_limit() {
        let c = RP2040_BURST_COST;
        assert_eq!(c.period, 800);
        assert_eq!(c.advertised_budget(), 600);
        // est(4 plan + 3 run + dir) = est(86) = 108.
        assert_eq!(c.tick_cost(4, 10), 278 + 7 * 10);
        assert_eq!(c.catch_up_cost(4, 10), 334 + 14 * 10);
        assert_eq!(c.reversal_cost(4, 10), 545 + 14 * 10);
        // The fit's table (hardware test 431 part B) at 25 steps.
        assert_eq!(c.tick_cost(1, 25), 321);
        assert_eq!(c.tick_cost(4, 25), 453);
        assert_eq!(c.catch_up_cost(4, 25), 684);
        assert_eq!(c.reversal_cost(4, 25), 895);
        assert_eq!(c.reversal_cost(1, 25), 571);
        // Idle-ish tick of four motors: other + 4 motor = 147 (18.4 us).
        assert_eq!(c.other + 4 * c.motor, 147);
        for m in 1..=4 {
            assert_eq!(c.advertised(m), MAX_STEPS_PER_TICK, "{m} motors");
            assert_eq!(rp2040_max_steps_per_tick(m), 25);
            // The budgets hold at the limit by the model: the typical
            // tick within 3/4 of the period, both catch-up ticks within
            // 3/2 of it.
            let n = rp2040_max_steps_per_tick(m);
            assert!(c.tick_cost(m, n) <= c.advertised_budget(), "{m}");
            assert!(c.catch_up_cost(m, n) <= c.catch_up_budget(), "{m}");
            assert!(c.reversal_cost(m, n) <= c.catch_up_budget(), "{m}");
        }
        // The model alone reaches 46 for four motors (the typical tick
        // decides); the maximum of the wire caps it at 25.
        assert!(c.tick_cost(4, 46) <= 600);
        assert!(c.tick_cost(4, 47) > 600);
        // A slower slot lowers the limit below the maximum.
        let slow = BurstCost { slot: 80, ..c };
        assert!(slow.advertised(4) < MAX_STEPS_PER_TICK);
    }

    /// The precise-pio model: flat in N, the fit's figures, the budgets
    /// held for one to four motors, the cap advertised; the measured
    /// longest tick (70 us) inside the segment-start term.
    #[test]
    fn rp2040_pio_cost_model_and_limit() {
        let c = RP2040_PIO_COST;
        assert_eq!(c.period, 800);
        assert_eq!(c.advertised_budget(), 600);
        assert_eq!(c.catch_up_budget(), 1200);
        // Over the measured typical tick at every motor count: the highest
        // running mean, at its largest per motor count, 29, 37, 44, 51 us
        // (8 units per us), and the median 27, 33, 38, 44.
        for (m, high, med) in [(1, 29, 27), (2, 37, 33), (3, 44, 38), (4, 51, 44)] {
            assert!(c.tick_cost(m) >= high * 8, "{m} motors");
            assert!(c.tick_cost(m) >= med * 8, "{m} motors");
        }
        assert_eq!(c.tick_cost(4), 416);
        assert_eq!(c.est(c.second), 108);
        assert_eq!(c.segment_cost(4), 576);
        assert_eq!(c.catch_up_cost(4), 1008);
        // The longest tick measured (a reversing run's segment start, 70
        // us) at or below the segment-start term.
        assert!(70 * 8 <= c.segment_cost(4));
        assert!(c.catch_up_cost(4) <= c.catch_up_budget());
        for m in 1..=4 {
            assert_eq!(rp2040_pio_max_steps_per_tick(m), MAX_STEPS_PER_TICK);
            assert_eq!(c.advertised(m), rp2040_max_steps_per_tick(m), "{m}");
        }
        assert_eq!(c.advertised(0), 0);
        // A costlier motor term would refuse the motor count, not lower N.
        let slow = PioCost { motor: 120, ..c };
        assert_eq!(slow.advertised(4), 0);
        assert_eq!(slow.advertised(3), MAX_STEPS_PER_TICK);
        // The pulse rules alone: a step period of at least 2 us is 50 steps
        // per 100 us sample.
        let r = crate::pio_run::Rules::for_cycles_per_us(125).unwrap();
        assert_eq!(100 * 125 / r.min_period(), 50);
    }

    /// The RP2040's cycle-counted waits at 125 MHz: 250 ns is 31.25
    /// cycles, so 32 are needed; 11 iterations of `subs` + `bne` take at
    /// least 3 * 11 - 1 = 32 cycles = 256 ns, 10 iterations only 29.
    #[test]
    fn rp2040_cycle_wait_at_125_mhz() {
        let hz = 125_000_000;
        let t = StepTiming::for_cycle_loop(hz);
        assert_eq!(
            t,
            StepTiming {
                high_ticks: 11,
                low_ticks: 11,
                dir_setup_ticks: 11
            }
        );
        assert_eq!(cycle_loop_min_cycles(11), 32);
        assert_eq!(cycles_ns(32, hz), 256);
        assert_eq!(cycle_loop_min_cycles(10), 29);
        assert!(cycles_ns(29, hz) < STEP_HIGH_NS);
        // 0 and 1 iteration: the loop runs once (2 cycles).
        assert_eq!(cycle_loop_min_cycles(0), 2);
        assert_eq!(cycle_loop_min_cycles(1), 2);
    }

    /// For any duration and clock the iteration count is the fewest that
    /// reaches it.
    #[test]
    fn cycle_loop_iterations_is_the_fewest_enough() {
        for hz in [
            12_000_000u32,
            48_000_000,
            125_000_000,
            133_000_000,
            200_000_000,
        ] {
            for ns in [0u32, 1, 20, 100, 103, 250, 251, 1000, 10_000] {
                let k = cycle_loop_iterations(ns, hz);
                assert!(k >= 1);
                let need = (u64::from(ns) * u64::from(hz)).div_ceil(1_000_000_000);
                assert!(
                    u64::from(cycle_loop_min_cycles(k)) >= need,
                    "{ns} ns {hz} Hz"
                );
                if k > 1 {
                    assert!(
                        u64::from(cycle_loop_min_cycles(k - 1)) < need,
                        "{ns} ns {hz} Hz"
                    );
                }
            }
        }
    }

    /// The measured model (hardware test #73) at the G0 burst period of
    /// 800 device ticks, and the advertised limits it gives.
    #[test]
    fn g0_burst_cost_model_predictions() {
        let c = G0_BURST_COST;
        assert_eq!(c.period, 800);
        assert_eq!(c.budget(), 700);
        assert_eq!(c.catch_up_budget(), 1200);
        assert_eq!(c.advertised_budget(), 600);
        // #73 at 400 device ticks without the margin: the fit's four
        // motors at one step 366 (trip, last tick 367) and one motor at
        // 15 steps 352 (trip at 351), each plus the unmeasured `dir` 10.
        let raw = BurstCost {
            margin_pct: 0,
            period: 400,
            ..c
        };
        assert_eq!(raw.tick_cost(4, 1), 110 + 4 * 33 + 80 + 8 + 4 * 9 + 10);
        assert_eq!(raw.tick_cost(4, 1), 376);
        assert_eq!(raw.tick_cost(1, 15), 110 + 33 + 80 + 120 + 9 + 10);
        assert_eq!(raw.tick_cost(1, 15), 362);
        assert_eq!(raw.limit(4), 0);
        // At 800: one motor 247 + 8 N, two 325 + 8 N, three 403 + 8 N,
        // four 481 + 8 N (N >= motors: all runs).
        assert_eq!(c.tick_cost(1, 25), 247 + 200);
        assert_eq!(c.tick_cost(2, 25), 325 + 200);
        assert_eq!(c.tick_cost(3, 24), 403 + 192);
        assert_eq!(c.tick_cost(4, 14), 481 + 112);
        assert_eq!(c.tick_cost(4, 25), 681);
        // The guard's budget and the catch-up budgets: 25 for one and two
        // motors, three 24, four 12 (the reversal tick decides both).
        assert_eq!(
            [c.limit(1), c.limit(2), c.limit(3), c.limit(4)],
            [25, 25, 24, 12]
        );
        // The reversal catch-up tick (ksk-dphk): four motors 1000 + 16 N,
        // one 421 + 16 N.
        assert_eq!(c.reversal_cost(4, 14), 1224);
        assert_eq!(c.reversal_cost(4, 12), 1192);
        assert_eq!(c.reversal_cost(4, 13), 1208);
        assert_eq!(c.reversal_cost(1, 25), 421 + 400);
        assert!(c.reversal_cost(4, 14) > c.catch_up_cost(4, 14));
        // #186 basis of `segment`: the old single buffer ran that tick as
        // five bursts of 14 (motors 1, 2, 2, 2, 1): 1589 modelled, 1738
        // measured, (1738 - 1589) / 4 = 37.
        let old =
            c.other + 8 * c.motor + 2 * c.emit_cost_of(1, 1, 14) + 3 * c.emit_cost_of(2, 2, 14);
        assert_eq!(old, 1589);
        assert_eq!((1738 - old) / 4, c.segment);
        // Advertised (3/4 of the period, catch-up ticks within 1200): SKR
        // (4 motors) 12 (the reversal tick decides), EBB36 (1) 25.
        let a: Vec<u32> = (1..=4).map(|m| c.advertised(m)).collect();
        assert_eq!(a, [25, 25, 24, 12]);
        assert!(c.tick_cost(4, 15) > 600);
        assert!(c.catch_up_cost(4, 14) <= c.catch_up_budget());
        assert_eq!(c.catch_up_cost(4, 14), 110 + 8 * 33 + 80 + 28 * 8 + 159);
        assert!(c.worst_catch_up_cost(4, 12) <= c.catch_up_budget());
        assert!(c.worst_catch_up_cost(3, 24) <= c.catch_up_budget());
        assert_eq!(max_steps_per_tick(BurstChip::G0, 1, 4), Some(12));
        assert_eq!(max_steps_per_tick(BurstChip::G0, 1, 1), Some(25));
        // SKR: 120 000 steps/s per motor = 1500 mm/s at 80 steps/mm.
        assert_eq!(max_step_rate(10_000, 12), 120_000);
        assert_eq!(c.sustained_pct(4, 14), 100);
    }

    /// Run `samples` (motor, steps) through the shipped [`StepBuffer`] and
    /// the real [`emit`] on a simulated board, as the firmware's burst
    /// `step` and `flush_steps` do. Returns the number of `emit` bursts
    /// with steps, the pulses per motor, the DIR stores (motor, forward) in
    /// order, and the slots (longest count) over the bursts.
    fn catch_up_run(
        samples: &[(usize, i32)],
        forward: [Option<bool>; 4],
    ) -> (u32, [u32; 4], Vec<(usize, bool)>, u32) {
        let pins = octopus_pins();
        let pins: [StepPin; 4] = [pins[0], pins[1], pins[2], pins[3]];
        let mut io = Timed::<4> {
            sim: core::cell::RefCell::new(Sim::new()),
        };
        let mut f = forward;
        let mut buf = StepBuffer::<4>::new();
        let (mut bursts, mut slots) = (0u32, 0u32);
        let mut burst = |io: &mut Timed<4>, mut p: [i32; 4], f: &mut [Option<bool>; 4]| {
            bursts += 1;
            slots += p
                .iter()
                .map(|v| v.unsigned_abs().min(256))
                .max()
                .unwrap_or(0);
            emit::<4, 4, _>(io, &pins, &mut p, f, StepTiming::for_tick(8_000_000));
        };
        for &(m, s) in samples {
            if s == 0 {
                continue; // `BoardHal::step` returns early
            }
            if let Some(old) = buf.push(m, s) {
                burst(&mut io, old, &mut f);
            }
        }
        while let Some(rest) = buf.take() {
            burst(&mut io, rest, &mut f);
        }
        let s = io.sim.into_inner();
        let mut pulses = [0u32; 4];
        for (m, p) in pins.iter().enumerate() {
            pulses[m] = s
                .edges
                .iter()
                .filter(|(_, port, pin, up)| {
                    *port == usize::from(p.port) && *pin == p.pin && *up != p.active_low
                })
                .count() as u32;
        }
        let dirs = s.dirs.iter().map(|d| (d.1, d.2)).collect();
        (bursts, pulses, dirs, slots)
    }

    /// The catch-up tick on the shipped merge logic (`StepBuffer`, real
    /// `emit`): fw-core hands over both samples of motor 0, then of motor 1,
    /// ... Counts are conserved in every case, and the burst count is what
    /// the model charges: one `emit` for same-direction samples (the old
    /// code: five).
    #[test]
    fn catch_up_tick_merges_on_the_shipped_logic() {
        let fwd = [Some(true); 4];
        // Same direction: one burst of 10 slots, every step once, no DIR.
        let both: Vec<(usize, i32)> = (0..4).flat_map(|m| [(m, 5), (m, 5)]).collect();
        let (b, pulses, dirs, slots) = catch_up_run(&both, fwd);
        assert_eq!((b, pulses, slots), (1, [10; 4], 10));
        assert!(dirs.is_empty());
        // Direction change between a motor's samples: the second sample
        // goes to the second burst (motor 0 +2, then -1; motor 1 +3 twice
        // joins the first); one DIR store, before the -1 steps.
        let rev = [(0, 2), (0, -1), (1, 3), (1, 3)];
        let (b, pulses, dirs, _) = catch_up_run(&rev, fwd);
        assert_eq!((b, pulses), (2, [3, 6, 0, 0]));
        assert_eq!(dirs, vec![(0, false)]);
        // Both motors reversing: still two bursts, the order per motor
        // kept (motor 1 goes back first, then forward again).
        let rev2 = [(0, 2), (0, -1), (1, -3), (1, 2)];
        let (b, pulses, dirs, _) = catch_up_run(&rev2, fwd);
        assert_eq!(pulses, [3, 5, 0, 0]);
        assert_eq!(b, 2);
        assert_eq!(dirs, vec![(1, false), (0, false), (1, true)]);
        // A zero sample (skipped by the HAL) between two same-direction
        // ones changes nothing.
        let zero = [(2, 4), (2, 0), (2, 4)];
        let (b, pulses, _, slots) = catch_up_run(&zero, fwd);
        assert_eq!((b, pulses, slots), (1, [0, 0, 8, 0], 8));
        // The merge decision itself: zero or same direction joins.
        let mut buf = StepBuffer::<2>::new();
        assert_eq!(buf.push(0, 0), None);
        assert_eq!(buf.push(0, -3), None);
        assert_eq!(buf.push(0, 0), None);
        assert_eq!(buf.push(5, 1), None); // beyond the table: ignored
        assert_eq!(buf.push(0, 4), None); // second burst
        assert_eq!(buf.push(0, 1), None); // joins the second
        // A third direction (never from fw-core): the first burst goes
        // out at once, the second moves up.
        assert_eq!(buf.push(0, -2), Some([-3, 0]));
        assert_eq!(buf.take(), Some([5, 0]));
        assert_eq!(buf.take(), Some([-2, 0]));
        assert_eq!(buf.take(), None);
        assert!(merges(0, -3) && merges(4, 1) && merges(-4, -1) && !merges(4, -1));
    }

    /// ksk-dphk: four motors reversing at full count between the two
    /// samples of a catch-up tick (hardware test #186 profile c: +N then
    /// -N) are exactly two bursts of N slots, every motor's +N before its
    /// -N with its DIR store between them; nothing lost.
    #[test]
    fn four_motor_reversal_catch_up_is_two_bursts() {
        let fwd = [Some(true); 4];
        for n in [1, 14, 25, 128] {
            let samples: Vec<(usize, i32)> = (0..4).flat_map(|m| [(m, n), (m, -n)]).collect();
            let (b, pulses, dirs, slots) = catch_up_run(&samples, fwd);
            assert_eq!(b, 2, "n = {n}");
            assert_eq!(pulses, [2 * n as u32; 4]);
            assert_eq!(slots, 2 * n as u32);
            assert_eq!(dirs, vec![(0, false), (1, false), (2, false), (3, false)]);
        }
        // From the other direction: DIR forward stored in the second burst.
        let samples: Vec<(usize, i32)> = (0..4).flat_map(|m| [(m, -14), (m, 14)]).collect();
        let (b, pulses, dirs, _) = catch_up_run(&samples, fwd);
        assert_eq!((b, pulses), (2, [28; 4]));
        let back: Vec<(usize, bool)> = (0..4).map(|m| (m, false)).collect();
        let on: Vec<(usize, bool)> = (0..4).map(|m| (m, true)).collect();
        assert_eq!(dirs, [back, on].concat());
    }

    /// Mixed catch-up ticks: some motors reverse, some merge, some step
    /// once; the bursts never exceed two and the pulses per motor equal
    /// the sum of its samples' magnitudes, in sample order per motor.
    #[test]
    fn mixed_catch_up_ticks_stay_at_two_bursts() {
        let fwd = [Some(true); 4];
        // Motor 0 reverses, 1 merges, 2 one sample, 3 reverses back.
        let s = [(0, 5), (0, -3), (1, 4), (1, 4), (2, -2), (3, -6), (3, 1)];
        let (b, pulses, dirs, slots) = catch_up_run(&s, fwd);
        assert_eq!((b, pulses), (2, [8, 8, 2, 7]));
        // First burst: 0 +5, 1 +8, 2 -2, 3 -6 (slots 8); second: 0 -3,
        // 3 +1 (slots 3).
        assert_eq!(slots, 11);
        assert_eq!(dirs, vec![(2, false), (3, false), (0, false), (3, true)]);
        // Only one motor reversing among merging ones: two bursts.
        let s = [(0, 3), (0, 3), (1, 2), (1, -2), (2, 1), (2, 1)];
        let (b, pulses, _, _) = catch_up_run(&s, fwd);
        assert_eq!((b, pulses), (2, [6, 4, 2, 0]));
        // No reversal: one burst; single sample per motor: one burst.
        let (b, _, _, _) = catch_up_run(&[(0, 3), (1, -3), (2, 3), (3, -3)], fwd);
        assert_eq!(b, 1);
        // Exhaustive small check: every sign pattern of two samples for
        // four motors gives at most two bursts and conserves the steps.
        for pat in 0u32..256 {
            let mut s = Vec::new();
            let mut want = [0u32; 4];
            for m in 0..4 {
                let a = if pat >> (2 * m) & 1 == 1 { 3 } else { -3 };
                let b2 = if pat >> (2 * m + 1) & 1 == 1 { 2 } else { -2 };
                s.push((m, a));
                s.push((m, b2));
                want[m] = 5;
            }
            let (b, pulses, _, _) = catch_up_run(&s, fwd);
            assert!(b <= 2, "pattern {pat:08b}: {b} bursts");
            assert_eq!(pulses, want, "pattern {pat:08b}");
        }
    }

    /// Two samples at the evaluator's bound (128 each) merge to 256 slots,
    /// the cap of `emit`: no step is lost to the cap, in either direction.
    #[test]
    fn merged_count_at_the_emit_cap_is_conserved() {
        let fwd = [Some(true); 4];
        let (b, pulses, _, slots) = catch_up_run(&[(1, 128), (1, 128)], fwd);
        assert_eq!((b, pulses, slots), (1, [0, 256, 0, 0], 256));
        let (b, pulses, dirs, slots) = catch_up_run(&[(3, -128), (3, -128), (0, 1)], fwd);
        assert_eq!((b, pulses, slots), (1, [1, 0, 0, 256], 256));
        assert_eq!(dirs, vec![(3, false)]);
        // The merged sum cannot exceed the cap by construction (|sum| <=
        // 256), and a sum is saturating.
        let mut buf = StepBuffer::<1>::new();
        assert_eq!(buf.push(0, i32::MAX), None);
        assert_eq!(buf.push(0, 5), None);
        assert_eq!(buf.take(), Some([i32::MAX]));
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
        let (on, off) = slot_words::<3>(&pins, &[3, 1, 2, 0], 0);
        // Port B: 13 and 10 set, 0 (active low) reset; port C untouched.
        assert_eq!(on.0[1], (1 << 13) | (1 << 10) | (1 << 16));
        assert_eq!(off.0[1], (1 << 29) | (1 << 26) | 1);
        assert_eq!(on.0[2], 0);
        let (on, _) = slot_words::<3>(&pins, &[3, 1, 2, 0], 1);
        assert_eq!(on.0[1], (1 << 13) | (1 << 16));
        let (on, off) = slot_words::<3>(&pins, &[3, 1, 2, 0], 3);
        assert!(on.is_empty() && off.is_empty());
        // Removing a motor leaves the others on the port.
        let (mut on, mut off) = slot_words::<3>(&pins, &[3, 1, 2, 0], 0);
        on.remove(pins[1]);
        off.remove(pins[1]);
        assert_eq!(on, slot_words::<3>(&pins, &[3, 1, 2, 0], 1).0);
        assert_eq!(off, slot_words::<3>(&pins, &[3, 1, 2, 0], 1).1);
        // Out of range pins and ports are ignored, never a panic.
        let mut w = PortWords::<3>::default();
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
            let (on, _) = slot_words::<1>(&pins, &counts, k);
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

    /// A simulated board for [`emit`]: a nanosecond clock (each counter
    /// read costs `read_ns`, each store `write_ns`), P ports of 16 pins,
    /// and a log of every pin change and DIR store.
    struct Sim<const P: usize> {
        ns: u64,
        tick_hz: u64,
        read_ns: u64,
        write_ns: u64,
        odr: [u16; P],
        /// (time, port, pin, new level)
        edges: Vec<(u64, usize, u8, bool)>,
        /// (time, motor, forward)
        dirs: Vec<(u64, usize, bool)>,
        writes: Vec<(usize, u32)>,
        /// Analyser mirrors as (port index, STEP pin, mirror pin).
        mirrors: Vec<(usize, u8, u8)>,
    }

    impl<const P: usize> Sim<P> {
        fn new() -> Self {
            Self {
                ns: 1_000_003,
                tick_hz: 8_000_000,
                read_ns: 40,
                write_ns: 10,
                odr: [0; P],
                edges: Vec::new(),
                dirs: Vec::new(),
                writes: Vec::new(),
                mirrors: Vec::new(),
            }
        }
    }

    impl<const P: usize> StepIo for Sim<P> {
        fn now(&self) -> u32 {
            // A read samples the counter at its start, then takes read_ns.
            (self.ns * self.tick_hz / 1_000_000_000) as u32
        }
        fn write_port(&mut self, index: usize, word: u32) {
            assert!(index < P);
            assert_ne!(word, 0, "a port without a pulse is not written");
            self.writes.push((index, word));
            self.ns += self.write_ns;
            let old = self.odr[index];
            let set = (word & 0xFFFF) as u16;
            let reset = (word >> 16) as u16;
            let new = (old | set) & !reset;
            for pin in 0..16u8 {
                let b = 1u16 << pin;
                if (old ^ new) & b != 0 {
                    self.edges.push((self.ns, index, pin, new & b != 0));
                }
            }
            self.odr[index] = new;
        }
        fn settle(&mut self, _index: usize) {}
        fn set_dir(&mut self, motor: usize, forward: bool) {
            self.ns += self.write_ns;
            self.dirs.push((self.ns, motor, forward));
        }
        const PORT_WORD: bool = true;
        fn port_word(&self, index: usize, word: u32) -> u32 {
            let pairs: Vec<(u8, u8)> = self
                .mirrors
                .iter()
                .filter(|m| m.0 == index)
                .map(|m| (m.1, m.2))
                .collect();
            with_step_mirrors(word, &pairs)
        }
    }

    /// Wraps a Sim so that every counter read advances its clock (a
    /// `&self` method cannot, so the clock lives in a Cell).
    struct Timed<const P: usize> {
        sim: core::cell::RefCell<Sim<P>>,
    }

    impl<const P: usize> StepIo for Timed<P> {
        fn now(&self) -> u32 {
            let mut s = self.sim.borrow_mut();
            let v = s.now();
            s.ns += s.read_ns;
            v
        }
        fn write_port(&mut self, index: usize, word: u32) {
            self.sim.borrow_mut().write_port(index, word);
        }
        fn settle(&mut self, index: usize) {
            self.sim.borrow_mut().settle(index);
        }
        fn set_dir(&mut self, motor: usize, forward: bool) {
            self.sim.borrow_mut().set_dir(motor, forward);
        }
        const PORT_WORD: bool = true;
        fn port_word(&self, index: usize, word: u32) -> u32 {
            self.sim.borrow().port_word(index, word)
        }
    }

    /// The Octopus V1.1's STEP pins as indices into its STEP port list
    /// (C, E, F, G): PF13 PG0 PF11 PG4 PF9 PC13 PE2 PE6.
    fn octopus_pins() -> [StepPin; 8] {
        let p = |port: u8, pin: u8| StepPin {
            port,
            pin,
            active_low: false,
        };
        [
            p(2, 13),
            p(3, 0),
            p(2, 11),
            p(3, 4),
            p(2, 9),
            p(0, 13),
            p(1, 2),
            p(1, 6),
        ]
    }

    /// Check a log: per pin, count rising edges and every high and low
    /// time; DIR setup before the first edge after it.
    fn check<const P: usize>(s: &Sim<P>, pins: &[StepPin], counts: &[u32]) {
        let min_ns = |ticks: u32| u64::from(ticks - 1) * 1_000_000_000 / s.tick_hz;
        let t = StepTiming::for_tick(s.tick_hz as u32);
        for (m, (p, c)) in pins.iter().zip(counts).enumerate() {
            let e: Vec<_> = s
                .edges
                .iter()
                .filter(|(_, port, pin, _)| *port == usize::from(p.port) && *pin == p.pin)
                .collect();
            let rises = e.iter().filter(|x| x.3 != p.active_low).count() as u32;
            assert_eq!(rises, *c, "motor {m}: every step exactly once");
            assert_eq!(e.len() as u32, 2 * c, "motor {m}: ends inactive");
            for w in e.windows(2) {
                let dt = w[1].0 - w[0].0;
                let active = w[0].3 != p.active_low;
                let need = if active {
                    min_ns(t.high_ticks)
                } else {
                    min_ns(t.low_ticks)
                };
                assert!(
                    dt >= need.max(STEP_HIGH_NS.min(STEP_LOW_NS) as u64 - 125),
                    "motor {m}: {dt} ns"
                );
                assert!(
                    dt >= 250,
                    "motor {m}: {} {dt} ns < 250",
                    if active { "high" } else { "low" }
                );
            }
        }
        if let Some(last_dir) = s.dirs.iter().map(|d| d.0).max() {
            let first_edge = s.edges.iter().map(|e| e.0).min().unwrap();
            assert!(
                first_edge - last_dir >= DIR_SETUP_NS as u64,
                "DIR setup {}",
                first_edge - last_dir
            );
        }
    }

    /// Review of K-631, finding 2: analyser STEP mirrors come in through
    /// `StepIo::port_word`, folded into the run's words before the pulse
    /// loop. Each mirror has the same edges as its STEP pin, in the same
    /// store, and the stores are exactly those of the build without
    /// mirrors (one per port per edge), on one port and on several.
    #[test]
    fn mirrors_ride_the_step_stores() {
        fn run<const P: usize>(
            pins: &[StepPin; 8],
            pending: [i32; 8],
            mirrors: Vec<(usize, u8, u8)>,
        ) -> Sim<P> {
            let mut pending = pending;
            let mut fwd = [None; 8];
            let mut sim = Sim::new();
            sim.mirrors = mirrors;
            let mut io = Timed::<P> {
                sim: core::cell::RefCell::new(sim),
            };
            emit::<8, P, _>(
                &mut io,
                pins,
                &mut pending,
                &mut fwd,
                StepTiming::for_tick(8_000_000),
            );
            io.sim.into_inner()
        }
        fn same_edges<const P: usize>(s: &Sim<P>, port: usize, sp: u8, mp: u8) {
            let of = |pin: u8| -> Vec<(u64, bool)> {
                s.edges
                    .iter()
                    .filter(|e| e.1 == port && e.2 == pin)
                    .map(|e| (e.0, e.3))
                    .collect()
            };
            assert!(!of(sp).is_empty());
            assert_eq!(of(sp), of(mp), "mirror P{port}.{mp} follows P{port}.{sp}");
        }
        // Several ports: motor 0 (port 2 pin 13, 25 steps) mirrored on
        // pin 1, motor 7 (port 1 pin 6, 3 steps) on pin 7.
        let pins = octopus_pins();
        let pending = [25, 1, 1, -1, 1, 0, 1, -3];
        let plain = run::<4>(&pins, pending, Vec::new());
        let m = run::<4>(&pins, pending, vec![(2, 13, 1), (1, 6, 7)]);
        same_edges(&m, 2, 13, 1);
        same_edges(&m, 1, 6, 7);
        let ports = |s: &Sim<4>| s.writes.iter().map(|w| w.0).collect::<Vec<_>>();
        assert_eq!(ports(&m), ports(&plain), "the same stores");
        // One port: motor 0 (pin 13, 25 steps) on pin 8, motor 1 (pin 10,
        // 2 steps) on pin 9; the mirror of a motor that is done drops
        // out with its STEP bit.
        let one = core::array::from_fn(|i| StepPin {
            port: 0,
            pin: [13, 10, 4, 5, 6, 7, 11, 12][i],
            active_low: false,
        });
        let pending = [25, 2, 0, 0, 0, 0, 0, 0];
        let plain = run::<1>(&one, pending, Vec::new());
        let m = run::<1>(&one, pending, vec![(0, 13, 8), (0, 10, 9)]);
        same_edges(&m, 0, 13, 8);
        same_edges(&m, 0, 10, 9);
        assert_eq!(m.writes.len(), plain.writes.len(), "the same stores");
        assert_eq!(m.edges.iter().filter(|e| e.2 == 9).count(), 4);
    }

    /// Review of K-631, finding 3: the mirror words. STEP: each pair
    /// follows its STEP bit in both halves, others untouched. Timed (here
    /// DIR):
    /// the SKR's X DIR PB12 with its mirror on PB9 (`DIR_MIRROR_BITS` 10).
    #[test]
    fn mirror_words() {
        let pairs = [(13, 8), (10, 9)];
        assert_eq!(with_step_mirrors(1 << 13, &pairs), (1 << 13) | (1 << 8));
        assert_eq!(
            with_step_mirrors((1 << 13) << 16 | (1 << 10) << 16, &pairs),
            ((1 << 13) | (1 << 8) | (1 << 10) | (1 << 9)) << 16
        );
        assert_eq!(with_step_mirrors(1 << 3, &pairs), 1 << 3);
        assert_eq!(with_step_mirrors(0, &pairs), 0);
        assert_eq!(with_step_mirrors(1 << 13, &[]), 1 << 13);
        // Set and reset words of X DIR (PB12), mirror PB9.
        assert_eq!(with_mirror_bit(0x0000_1000, 10), 0x0000_1200);
        assert_eq!(with_mirror_bit(0x1000_0000, 10), 0x1200_0000);
        // No mirror, no DIR word, an out-of-range mirror: unchanged.
        assert_eq!(with_mirror_bit(0x0000_1000, 0), 0x0000_1000);
        assert_eq!(with_mirror_bit(0, 10), 0);
        assert_eq!(with_mirror_bit(0x0000_1000, 17), 0x0000_1000);
        // Y DIR PB2 with its mirror on PB5 (`DIR_MIRROR_BITS` 6).
        assert_eq!(with_mirror_bit(1 << 2, 6), (1 << 2) | (1 << 5));
        assert_eq!(with_mirror_bit(1 << 18, 6), (1 << 18) | (1 << 21));
    }

    #[test]
    fn multi_port_every_step_once_with_timing() {
        let pins = octopus_pins();
        // One motor at the limit, the others at 1, one idle, one backward.
        let mut pending = [25, 1, 1, -1, 1, 0, 1, -3];
        let counts: Vec<u32> = pending.iter().map(|p: &i32| p.unsigned_abs()).collect();
        let mut fwd = [None; 8];
        let mut io = Timed::<4> {
            sim: core::cell::RefCell::new(Sim::new()),
        };
        emit::<8, 4, _>(
            &mut io,
            &pins,
            &mut pending,
            &mut fwd,
            StepTiming::for_tick(8_000_000),
        );
        assert_eq!(pending, [0; 8]);
        assert_eq!(
            fwd,
            [
                Some(true),
                Some(true),
                Some(true),
                Some(false),
                Some(true),
                None,
                Some(true),
                Some(false)
            ]
        );
        let s = io.sim.into_inner();
        check(&s, &pins, &counts);
        // Seven DIR stores, all before any STEP edge.
        assert_eq!(s.dirs.len(), 7);
        // Slot 0 writes every port with a pulse: E, F, G (C idle), once on
        // and once off; per-port masks hold exactly that port's pins.
        assert_eq!(s.writes[0], (1, (1 << 2) | (1 << 6)));
        assert_eq!(s.writes[1], (2, (1 << 13) | (1 << 11) | (1 << 9)));
        assert_eq!(s.writes[2], (3, (1 << 0) | (1 << 4)));
        assert_eq!(s.writes[3], (1, ((1 << 2) | (1 << 6)) << 16));
        // After 3 slots only MOTOR0 (port F) is left: one store per edge.
        let tail = &s.writes[s.writes.len() - 4..];
        assert!(
            tail.iter()
                .all(|w| w.0 == 2 && (w.1 == 1 << 13 || w.1 == 1 << 29)),
            "{tail:?}"
        );
        // Slots: 3 slots x 3 ports x 2 + 2 x 1 x 2 (E's MOTOR7 to 3)? no:
        // slot 0: E F G; slots 1-2: E (MOTOR7) and F (MOTOR0); then F only.
        assert_eq!(s.writes.len(), 2 * 3 + 2 * 2 * 2 + 22 * 2);
    }

    /// A [`Timed`] board as the F103 drives it: the waits on the counter's
    /// low 16 bits (`SHORT_MASK`, `now_short`) and every STEP port stored
    /// on every edge (`EVERY_PORT`; a zero word changes no pin, as a BSRR
    /// store of 0, and is counted). `jump`: before the counter read with
    /// that number, the clock jumps by that many nanoseconds (an interrupt
    /// taken inside a wait).
    struct Short<const P: usize> {
        timed: Timed<P>,
        reads: core::cell::Cell<u32>,
        jump: Option<(u32, u64)>,
        zero_writes: u32,
        full_reads: core::cell::Cell<u32>,
    }

    impl<const P: usize> Short<P> {
        fn new(start_ns: u64, jump: Option<(u32, u64)>) -> Self {
            let mut sim = Sim::new();
            sim.ns = start_ns;
            Self {
                timed: Timed {
                    sim: core::cell::RefCell::new(sim),
                },
                reads: core::cell::Cell::new(0),
                jump,
                zero_writes: 0,
                full_reads: core::cell::Cell::new(0),
            }
        }
    }

    impl<const P: usize> StepIo for Short<P> {
        fn now(&self) -> u32 {
            self.full_reads.set(self.full_reads.get() + 1);
            self.timed.now()
        }
        const SHORT_MASK: u32 = 0xFFFF;
        fn now_short(&self) -> u32 {
            let n = self.reads.get() + 1;
            self.reads.set(n);
            if let Some((at, ns)) = self.jump
                && at == n
            {
                self.timed.sim.borrow_mut().ns += ns;
            }
            self.timed.now() & 0xFFFF
        }
        const EVERY_PORT: bool = true;
        fn write_port(&mut self, index: usize, word: u32) {
            assert!(index < P);
            if word == 0 {
                self.zero_writes += 1;
                self.timed.sim.borrow_mut().ns += 10;
            } else {
                self.timed.write_port(index, word);
            }
        }
        fn settle(&mut self, index: usize) {
            self.timed.settle(index);
        }
        fn set_dir(&mut self, motor: usize, forward: bool) {
            self.timed.set_dir(motor, forward);
        }
    }

    /// The wait arithmetic of [`short_wait_over`] on a 16-bit counter:
    /// never over before `ticks` have passed, whatever the elapsed count
    /// (an interrupted wait past the 2^16 wrap included), and over exactly
    /// when the whole counter's wait is while less than 2^16 have passed.
    #[test]
    fn short_wait_over_never_early() {
        let mask = 0xFFFF;
        for from in [0u32, 1, 0x7FFF, 0xFFFC, 0xFFFF, 0x1_FFFE, 0xFFFF_FFFD] {
            for ticks in [0u32, 1, 3, 4, 100, 0xFFFF] {
                for e in (0u32..0x1_0000)
                    .chain(0x1_0000..0x1_0010)
                    .chain(0x3_FFF0..0x4_0010)
                {
                    let now = from.wrapping_add(e);
                    let over = short_wait_over(now & mask, from & mask, ticks, mask);
                    if over {
                        assert!(e >= ticks, "from {from:#x} ticks {ticks} e {e}");
                    }
                    if e < 0x1_0000 {
                        assert_eq!(over, e >= ticks, "from {from:#x} ticks {ticks} e {e}");
                        // The same as the whole counter's test.
                        assert_eq!(over, now.wrapping_sub(from) >= ticks);
                    }
                }
            }
        }
        // The whole counter (mask `u32::MAX`) is today's test.
        for (now, from) in [(5u32, 2u32), (1, u32::MAX - 1), (2, 2)] {
            assert_eq!(
                short_wait_over(now, from, 3, u32::MAX),
                now.wrapping_sub(from) >= 3
            );
        }
    }

    /// The F103's loop: waits on 16 bits across a wrap of them and every
    /// port stored on every edge give the pulses, DIR setup and stores of
    /// the list loop, with every high time, low time and DIR setup at
    /// least its wait; an interrupt inside a wait past the 2^16 wrap only
    /// makes that wait longer.
    #[test]
    fn every_port_short_waits_keep_timing() {
        let pins = octopus_pins();
        let pending = [25, 1, 1, -1, 1, 0, 1, -3];
        let counts: Vec<u32> = pending.iter().map(|p: &i32| p.unsigned_abs()).collect();
        let t = StepTiming::for_tick(8_000_000);
        // 8 ticks before the 16-bit counter wraps (tick 0xFFF8).
        let start = 0xFFF8 * 125;
        let run = |jump| {
            let mut p = pending;
            let mut fwd = [None; 8];
            let mut io = Short::<4>::new(start, jump);
            emit::<8, 4, _>(&mut io, &pins, &mut p, &mut fwd, t);
            assert_eq!(p, [0; 8]);
            io
        };
        let io = run(None);
        let s = io.timed.sim.borrow();
        check(&s, &pins, &counts);
        // The burst crosses the 16-bit wrap.
        assert!(s.edges.last().unwrap().0 / 125 > 0x1_0000);
        // No whole-counter read: every wait on the short counter.
        assert_eq!(io.full_reads.get(), 0);
        // Four stores per edge, 25 slots; the non-zero ones are the list
        // loop's.
        assert_eq!(s.writes.len() as u32 + io.zero_writes, 2 * 25 * 4);
        let mut list = Timed::<4> {
            sim: core::cell::RefCell::new(Sim::new()),
        };
        let mut p = pending;
        emit::<8, 4, _>(&mut list, &pins, &mut p, &mut [None; 8], t);
        assert_eq!(s.writes, list.sim.borrow().writes);
        drop(s);
        // An interrupt of about 2^16 ticks (8.19 ms) inside the first high
        // wait: no DIR change, so counter read 1 starts that wait and the
        // clock jumps before read 2, its first poll.
        for jump_ns in [
            (0xFFFF - 1) * 125,
            0xFFFF * 125,
            0x1_0000 * 125,
            0x1_0001 * 125,
            0x1_0002 * 125 + 60,
        ] {
            let mut p = [25, 0, 0, 0, 0, 0, 0, 0];
            let mut io = Short::<4>::new(start, Some((2, jump_ns)));
            emit::<8, 4, _>(&mut io, &pins, &mut p, &mut [Some(true); 8], t);
            let s = io.timed.sim.borrow();
            check(&s, &pins[..1], &[25]);
            // The interrupted high time is at least the interruption, and
            // at most `high_ticks` longer.
            let e: Vec<_> = s.edges.iter().filter(|e| e.1 == 2 && e.2 == 13).collect();
            let high = e[1].0 - e[0].0;
            assert!(high >= jump_ns, "{jump_ns}: {high}");
            assert!(
                high <= jump_ns + u64::from(t.high_ticks + 2) * 125 + 200,
                "{jump_ns}: {high}"
            );
        }
    }

    #[test]
    fn dir_hold_across_bursts_and_ports() {
        let pins = octopus_pins();
        let mut fwd = [None; 8];
        let mut io = Timed::<4> {
            sim: core::cell::RefCell::new(Sim::new()),
        };
        let t = StepTiming::for_tick(8_000_000);
        let mut a = [2, 0, 0, 0, 0, 5, 0, 0];
        emit::<8, 4, _>(&mut io, &pins, &mut a, &mut fwd, t);
        let last_edge = io.sim.borrow().edges.last().unwrap().0;
        // The next burst reverses MOTOR5 (port C) and starts MOTOR0 again.
        let mut b = [1, 0, 0, 0, 0, -1, 0, 0];
        emit::<8, 4, _>(&mut io, &pins, &mut b, &mut fwd, t);
        let s = io.sim.into_inner();
        let dir = s.dirs.iter().find(|d| d.1 == 5 && !d.2).unwrap().0;
        assert!(
            dir - last_edge >= STEP_LOW_NS as u64,
            "DIR hold {}",
            dir - last_edge
        );
        assert_eq!(fwd[5], Some(false));
        let rises: usize = s.edges.iter().filter(|e| e.3).count();
        assert_eq!(rises, 2 + 5 + 1 + 1);
    }

    #[test]
    fn active_low_and_single_port() {
        let pins = [
            StepPin {
                port: 0,
                pin: 3,
                active_low: true,
            },
            StepPin {
                port: 0,
                pin: 4,
                active_low: false,
            },
        ];
        let mut io = Timed::<1> {
            sim: core::cell::RefCell::new(Sim::new()),
        };
        // Active-low STEP idles high.
        io.sim.borrow_mut().odr[0] = 1 << 3;
        let mut p = [4, -2];
        let mut f = [Some(true), Some(true)];
        emit::<2, 1, _>(
            &mut io,
            &pins,
            &mut p,
            &mut f,
            StepTiming::for_tick(8_000_000),
        );
        let s = io.sim.into_inner();
        check(&s, &pins, &[4, 2]);
        assert_eq!(s.dirs, vec![(s.dirs[0].0, 1, false)]);
        assert_eq!(s.odr[0], 1 << 3);
        // Single port: one store per edge, 4 slots.
        assert_eq!(s.writes.len(), 8);
    }

    #[test]
    fn nothing_pending_touches_nothing() {
        let pins = octopus_pins();
        let mut io = Timed::<4> {
            sim: core::cell::RefCell::new(Sim::new()),
        };
        emit::<8, 4, _>(
            &mut io,
            &pins,
            &mut [0; 8],
            &mut [None; 8],
            StepTiming::for_tick(8_000_000),
        );
        let s = io.sim.into_inner();
        assert!(s.writes.is_empty() && s.dirs.is_empty());
    }

    #[test]
    fn step_limits_per_chip_and_ports() {
        // G0 and F1: any port count up to `PORTS`.
        assert_eq!(max_steps_per_tick(BurstChip::G0, 1, 1), Some(25));
        assert_eq!(max_steps_per_tick(BurstChip::G0, 0, 1), Some(25));
        assert!(max_steps_per_tick(BurstChip::G0, 2, 1).is_some());
        assert!(max_steps_per_tick(BurstChip::F1, PORTS as u32, 1).is_some());
        assert_eq!(max_steps_per_tick(BurstChip::F1, PORTS as u32 + 1, 1), None);
        assert_eq!(max_steps_per_tick(BurstChip::G0, PORTS as u32 + 1, 1), None);
        // H7 estimates: slot = 750 ns waits + 2 edges of overhead.
        assert_eq!(H7_SLOT_COST.edge_overhead_ns(1), 448);
        assert_eq!(H7_SLOT_COST.edge_overhead_ns(4), 673);
        assert_eq!(H7_SLOT_COST.slot_ns(4), 750 + 1346);
        assert_eq!(H7_SLOT_COST.dir_setup_ns(), 375 + 373);
        let l: Vec<_> = (1..=8)
            .map(|p| max_steps_per_tick(BurstChip::H7, p, 8).unwrap())
            .collect();
        assert_eq!(l, [20, 19, 17, 16, 15, 14, 13, 12]);
        // The Octopus (4 STEP ports): 16 steps/tick = 320 000 steps/s.
        assert_eq!(max_step_rate(20_000, l[3]), 320_000);
        // Every limit's worst slot loop fits the budget.
        for (p, n) in (1..=8u32).zip(&l) {
            assert!(H7_SLOT_COST.dir_setup_ns() + n * H7_SLOT_COST.slot_ns(p) <= 35_000);
        }
        assert_eq!(max_steps_per_tick(BurstChip::H7, PORTS as u32 + 1, 8), None);
        // The F4's estimate: 25 (the cap) for one to four STEP ports (the
        // SV06 ACE has two, the Octopus V1.1 four); a slot within 3 us.
        for ports in 1..=4 {
            assert_eq!(F4_SLOT_COST.limit(ports), MAX_STEPS_PER_TICK, "{ports}");
            assert!(F4_SLOT_COST.slot_ns(ports) < 3_000, "{ports}");
        }
    }

    /// A simulated RP2040 bank for [`emit_sio`]: one
    /// 30-pin output register moved by set and clear stores, a nanosecond
    /// clock the stores advance, and a log of every pin change. `cycles`
    /// overrides [`StepIo::wait`] with a cycle-counted wait (one unit =
    /// `ns_per_unit`, no counter reads), as the RP2040 image does.
    struct SioSim {
        ns: core::cell::Cell<u64>,
        tick_hz: u64,
        /// `Some(ns per unit)`: wait is the cycle loop.
        cycles: Option<u64>,
        out: u32,
        /// (time, pin, new level)
        edges: Vec<(u64, u8, bool)>,
        dirs: Vec<(u64, usize, bool)>,
        /// (set, clr) per store pair, in order.
        stores: Vec<(u32, u32)>,
        reads: core::cell::Cell<u32>,
    }

    impl SioSim {
        fn new(tick_hz: u64, cycles: Option<u64>) -> Self {
            Self {
                ns: core::cell::Cell::new(1_000_003),
                tick_hz,
                cycles,
                out: 0,
                edges: Vec::new(),
                dirs: Vec::new(),
                stores: Vec::new(),
                reads: core::cell::Cell::new(0),
            }
        }
    }

    impl StepIo for SioSim {
        fn now(&self) -> u32 {
            self.reads.set(self.reads.get() + 1);
            let v = (self.ns.get() * self.tick_hz / 1_000_000_000) as u32;
            self.ns.set(self.ns.get() + 40); // a read takes 40 ns
            v
        }
        fn write_port(&mut self, _index: usize, _word: u32) {
            panic!("a bank is written through write_bank");
        }
        fn settle(&mut self, _index: usize) {}
        fn set_dir(&mut self, motor: usize, forward: bool) {
            self.ns.set(self.ns.get() + 10);
            self.dirs.push((self.ns.get(), motor, forward));
        }
        fn wait(&self, units: u32) {
            match self.cycles {
                Some(per) => self.ns.set(self.ns.get() + u64::from(units) * per),
                None => {
                    let s = self.now();
                    while self.now().wrapping_sub(s) < units {}
                }
            }
        }
    }

    impl BankIo for SioSim {
        fn write_bank(&mut self, set: u32, clr: u32) {
            assert_ne!(set | clr, 0, "an empty edge is not stored");
            assert_eq!((set | clr) >> 30, 0, "bank 0 has 30 pins");
            assert_eq!(set & clr, 0);
            self.stores.push((set, clr));
            // One store per non-zero register, 10 ns each.
            for (mask, level) in [(set, true), (clr, false)] {
                if mask == 0 {
                    continue;
                }
                self.ns.set(self.ns.get() + 10);
                let new = if level {
                    self.out | mask
                } else {
                    self.out & !mask
                };
                for pin in 0..30u8 {
                    if (self.out ^ new) & (1 << pin) != 0 {
                        self.edges.push((self.ns.get(), pin, new & (1 << pin) != 0));
                    }
                }
                self.out = new;
            }
        }
    }

    fn sio_pins() -> [StepPin; 4] {
        // The SKR Pico's STEP pins (GPIO6, 11, 14, 19), one active low.
        let p = |pin: u8, active_low: bool| StepPin {
            port: 0,
            pin,
            active_low,
        };
        [p(11, false), p(6, false), p(19, true), p(14, false)]
    }

    /// Every step once, every high and low time at least the pulse
    /// minimum, DIR setup before the first edge, ends inactive.
    fn check_sio(s: &SioSim, pins: &[StepPin], counts: &[u32], min_ns: u64) {
        for (m, (p, c)) in pins.iter().zip(counts).enumerate() {
            let e: Vec<_> = s.edges.iter().filter(|x| x.1 == p.pin).collect();
            let rises = e.iter().filter(|x| x.2 != p.active_low).count() as u32;
            assert_eq!(rises, *c, "motor {m}: every step exactly once");
            assert_eq!(e.len() as u32, 2 * c, "motor {m}: ends inactive");
            for w in e.windows(2) {
                let dt = w[1].0 - w[0].0;
                assert!(dt >= min_ns, "motor {m}: {dt} ns");
            }
        }
        if let Some(last_dir) = s.dirs.iter().map(|d| d.0).max() {
            let first = s.edges.iter().map(|e| e.0).min().unwrap();
            assert!(first - last_dir >= DIR_SETUP_NS as u64, "DIR setup");
        }
    }

    #[test]
    fn sio_words_edges() {
        let mut w = SioWords::default();
        assert!(w.is_empty());
        let hi = StepPin {
            port: 7,
            pin: 11,
            active_low: false,
        };
        let lo = StepPin {
            port: 0,
            pin: 19,
            active_low: true,
        };
        // The port index is ignored; an active edge is set for active-high
        // and clear for active-low.
        w.add(hi, true);
        w.add(lo, true);
        assert_eq!(
            w,
            SioWords {
                set: 1 << 11,
                clr: 1 << 19
            }
        );
        let mut off = SioWords::default();
        off.add(hi, false);
        off.add(lo, false);
        assert_eq!(
            off,
            SioWords {
                set: 1 << 19,
                clr: 1 << 11
            }
        );
        // Pins outside the bank are dropped.
        let mut w2 = SioWords::default();
        w2.add(
            StepPin {
                port: 0,
                pin: 30,
                active_low: false,
            },
            true,
        );
        w2.add(
            StepPin {
                port: 0,
                pin: 31,
                active_low: true,
            },
            true,
        );
        assert!(w2.is_empty());
        w.remove(hi);
        assert_eq!(
            w,
            SioWords {
                set: 0,
                clr: 1 << 19
            }
        );
        w.remove(lo);
        assert!(w.is_empty());
        let (on, off) = slot_words_sio(&sio_pins(), &[2, 0, 1, 3], 1);
        assert_eq!(
            on,
            SioWords {
                set: (1 << 11) | (1 << 14),
                clr: 0
            }
        );
        assert_eq!(
            off,
            SioWords {
                set: 0,
                clr: (1 << 11) | (1 << 14)
            }
        );
    }

    #[test]
    fn sio_every_step_once_with_default_wait() {
        let pins = sio_pins();
        let mut pending = [25, 1, -3, 0];
        let mut fwd = [None; 4];
        let mut io = SioSim::new(8_000_000, None);
        io.out = 1 << 19; // the active-low STEP idles high
        emit_sio::<4, _>(
            &mut io,
            &pins,
            &mut pending,
            &mut fwd,
            StepTiming::for_tick(8_000_000),
        );
        assert_eq!(pending, [0; 4]);
        assert_eq!(fwd, [Some(true), Some(true), Some(false), None]);
        check_sio(&io, &pins, &[25, 1, 3, 0], 250);
        assert_eq!(io.dirs.len(), 3);
        assert_eq!(io.out, 1 << 19);
        // First slot: GPIO11, GPIO6 set and GPIO19 cleared, in one store
        // pair; then its inverse.
        assert_eq!(io.stores[0], ((1 << 11) | (1 << 6), 1 << 19));
        assert_eq!(io.stores[1], (1 << 19, (1 << 11) | (1 << 6)));
        // Slots 1..2: GPIO11 and GPIO19 only; then GPIO11 alone: 25 slots.
        assert_eq!(io.stores.len(), 2 * 25);
        assert_eq!(io.stores[2], (1 << 11, 1 << 19));
        assert_eq!(io.stores[6], (1 << 11, 0));
    }

    /// The RP2040's wait: a cycle loop at 125 MHz (`StepTiming` for 125 MHz:
    /// 33 units of 8 ns), no counter reads in the pulse loop.
    #[test]
    fn sio_cycle_wait_override_times_the_pulses() {
        let t = StepTiming::for_tick(125_000_000);
        assert_eq!((t.high_ticks, t.low_ticks, t.dir_setup_ticks), (33, 33, 33));
        let pins = sio_pins();
        let mut pending = [4, -2, 0, 7];
        let mut fwd = [Some(true); 4];
        let mut io = SioSim::new(125_000_000, Some(8));
        emit_sio::<4, _>(&mut io, &pins, &mut pending, &mut fwd, t);
        check_sio(&io, &pins, &[4, 2, 0, 7], 250);
        assert_eq!(io.reads.get(), 0, "the cycle wait reads no counter");
    }

    /// The default wait is the counter loop: at least `units` elapse.
    #[test]
    fn default_wait_is_a_counter_loop() {
        let io = SioSim::new(8_000_000, None);
        let t0 = io.ns.get();
        StepIo::wait(&io, 10);
        assert!(io.ns.get() - t0 >= 9 * 125, "{}", io.ns.get() - t0);
        assert!(io.reads.get() >= 2);
    }

    /// Same pending counts and pins on one STM32 port and on the RP2040
    /// bank: the same stores (BSRR halves are SIO set and clear), the same
    /// DIR stores and the same final state, for a deterministic spread of
    /// counts, directions and polarities.
    #[test]
    fn sio_stores_equal_one_port_bsrr_stores() {
        let mut seed = 0x1234_5678u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed >> 8
        };
        for _ in 0..200 {
            let pins: [StepPin; 4] = core::array::from_fn(|i| StepPin {
                port: 0,
                pin: (i as u8) * 4 + (next() % 4) as u8, // distinct, < 16
                active_low: next() % 3 == 0,
            });
            let pending: [i32; 4] =
                core::array::from_fn(|_| (next() % 9) as i32 - (next() % 5) as i32);
            let fwd0: [Option<bool>; 4] = core::array::from_fn(|_| match next() % 3 {
                0 => None,
                1 => Some(true),
                _ => Some(false),
            });
            let t = StepTiming::for_tick(8_000_000);
            let (mut pa, mut fa) = (pending, fwd0);
            let mut port = Timed::<1> {
                sim: core::cell::RefCell::new(Sim::new()),
            };
            let port_idle = pins
                .iter()
                .filter(|p| p.active_low)
                .fold(0u16, |a, p| a | (1u16 << p.pin));
            port.sim.borrow_mut().odr[0] = port_idle;
            emit::<4, 1, _>(&mut port, &pins, &mut pa, &mut fa, t);
            let port = port.sim.into_inner();
            let (mut pb, mut fb) = (pending, fwd0);
            let mut bank = SioSim::new(8_000_000, None);
            bank.out = u32::from(port_idle);
            emit_sio::<4, _>(&mut bank, &pins, &mut pb, &mut fb, t);
            assert_eq!((pa, fa), (pb, fb));
            let mapped: Vec<(u32, u32)> = port
                .writes
                .iter()
                .map(|(_, w)| (w & 0xFFFF, w >> 16))
                .collect();
            assert_eq!(mapped, bank.stores, "{pins:?} {pending:?}");
            let dirs_a: Vec<_> = port.dirs.iter().map(|d| (d.1, d.2)).collect();
            let dirs_b: Vec<_> = bank.dirs.iter().map(|d| (d.1, d.2)).collect();
            assert_eq!(dirs_a, dirs_b);
            assert_eq!(u32::from(port.odr[0]), bank.out);
        }
    }

    /// The counts above the 256-slot cap, and other motor counts than 4
    /// (the EBB36 drives 1, the Manta 8): `emit_sio` still stores what
    /// `emit` stores.
    #[test]
    fn sio_matches_emit_above_the_slot_cap_and_for_other_motor_counts() {
        fn same<const M: usize>(pending: [i32; M]) {
            let pins: [StepPin; M] = core::array::from_fn(|i| StepPin {
                port: 0,
                pin: (i as u8) * 2,
                active_low: i % 2 == 1,
            });
            let fwd0: [Option<bool>; M] =
                core::array::from_fn(|i| (i % 3 != 0).then_some(i % 2 == 0));
            let t = StepTiming::for_tick(8_000_000);
            let idle = pins
                .iter()
                .filter(|p| p.active_low)
                .fold(0u16, |a, p| a | (1u16 << p.pin));
            let (mut pa, mut fa) = (pending, fwd0);
            let mut port = Timed::<1> {
                sim: core::cell::RefCell::new(Sim::new()),
            };
            port.sim.borrow_mut().odr[0] = idle;
            emit::<M, 1, _>(&mut port, &pins, &mut pa, &mut fa, t);
            let port = port.sim.into_inner();
            let (mut pb, mut fb) = (pending, fwd0);
            let mut bank = SioSim::new(8_000_000, None);
            bank.out = u32::from(idle);
            emit_sio::<M, _>(&mut bank, &pins, &mut pb, &mut fb, t);
            assert_eq!((pa, fa), (pb, fb));
            let mapped: Vec<(u32, u32)> = port
                .writes
                .iter()
                .map(|(_, w)| (w & 0xFFFF, w >> 16))
                .collect();
            assert_eq!(mapped, bank.stores);
            // 256 slots, two stores each, whatever the count.
            assert!(bank.stores.len() <= 512);
            let dirs_a: Vec<_> = port.dirs.iter().map(|d| (d.1, d.2)).collect();
            let dirs_b: Vec<_> = bank.dirs.iter().map(|d| (d.1, d.2)).collect();
            assert_eq!(dirs_a, dirs_b);
            assert_eq!(u32::from(port.odr[0]), bank.out);
        }
        same::<1>([300]);
        same::<1>([-300]);
        same::<8>([300, -5, 0, 7, 256, 1, -300, 2]);
    }
}
