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
//! the tick (design: `docs/motion.md`, "Step output").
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

/// Cap of every build's step limit (whole steps per motor per motion
/// tick); a G0 burst build's own limit comes from [`G0_BURST_COST`] and is
/// lower (SKR: 5). The text below is the original estimate of 25 on a
/// one-port G0, kept for the slot arithmetic; the bench (#164,
/// 2026-11-30) showed four motors at 25 do not fit. All motors step in parallel, so
/// the burst costs `max(count)` slots however many motors move. One slot
/// is the two waits (3 + 3 device ticks at 8 MHz, at least 250 ns each)
/// plus the pin writes, counter reads and loop: about 73 core cycles at
/// 64 MHz by cycle count of the single-port loop (`pulse_run_one`, 1.1
/// us; not measured; 78 before ksk-kv0j), so the slot loop alone is about
/// 29 us of the 50 us tick. That is the
/// slot loop only: the whole interrupt also pays `emit` setup and
/// the evaluation of every motor (estimates in `docs/motion.md`), so the
/// limit stands or falls with hardware test #73 (worst motion-interrupt
/// time at 4 motors x 25 steps must be <= 40 us; otherwise lower this).
/// A build's own limit is [`max_steps_per_tick`] of its chip and STEP
/// port count (`board::MAX_STEPS_PER_TICK`).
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

/// Cost model of the whole burst motion tick on a chip (device ticks),
/// for [`BurstCost::limit`]: a tick with `m` moving motors and at most
/// `n` steps per motor costs `other + m * motor + dir + n * slot` (the
/// slots are parallel: `max(count)`, not the sum).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurstCost {
    /// Everything that does not scale with the motors: SysTick entry and
    /// exit, fw-core's tick, the tick's chore, the statistics.
    pub other: u32,
    /// Per moving motor: evaluation of its sample, staging, `emit` setup.
    pub motor: u32,
    /// The DIR setup wait before the first slot (a reversal).
    pub dir: u32,
    /// One parallel step slot (high and low waits, pin writes, loop).
    pub slot: u32,
    /// Motion tick period (device ticks).
    pub period: u32,
}

/// STM32G0B1 at 64 MHz, burst output at 20 kHz (400 device ticks of
/// 125 ns). PROPOSED (bean ksk-afus); sources:
///
/// * `other` 92 and `motor` 48: MEASURED on the SKR, burst bench image,
///   2026-11-30 (main 5f031b8, hardware tests #73/#164): the typical
///   (running-mean) tick at its highest over the window was 140 with one
///   motor moving (profile a; profile d 138) and 284 with four (profile
///   b); `other + motor = 140`, `other + 4 * motor = 284`. Those profiles
///   step at most about 0.2 steps per tick, so the slots are nearly
///   absent from these figures.
/// * `slot` 10: ESTIMATE, the cycle-counted single-port loop (73 cycles
///   at 64 MHz = 9.1 device ticks) rounded up; the analyser saw STEP high
///   417-542 ns (#164 profile a), consistent with about 4-5 device ticks
///   per half-slot.
/// * `dir` 10: ESTIMATE, the 250 ns setup (2 device ticks) plus the DIR
///   writes and one slot's loop overhead, rounded up.
/// * budget: the overrun guard's window rule, 7/8 of the period
///   ([`crate::tick_guard::budget`]: 350), so 1/8 (50 device ticks,
///   6.25 us per tick) stays for USB, the link and thread mode.
pub const G0_BURST_COST: BurstCost = BurstCost {
    other: 92,
    motor: 48,
    dir: 10,
    slot: 10,
    period: 400,
};

impl BurstCost {
    /// Modelled cost (device ticks) of a tick with `motors` moving, at
    /// most `steps` each, with a DIR change.
    pub const fn tick_cost(&self, motors: u32, steps: u32) -> u32 {
        self.other
            .saturating_add(motors.saturating_mul(self.motor))
            .saturating_add(self.dir)
            .saturating_add(steps.saturating_mul(self.slot))
    }

    /// Most steps per motor per tick so that a tick with every one of
    /// `motors` at the limit fits the guard's budget, capped at
    /// [`MAX_STEPS_PER_TICK`]. 0: not even the evaluation fits.
    pub const fn limit(&self, motors: u32) -> u32 {
        let budget = crate::tick_guard::budget(self.period);
        let fixed = self.tick_cost(if motors == 0 { 1 } else { motors }, 0);
        if fixed > budget || self.slot == 0 {
            return 0;
        }
        let n = (budget - fixed) / self.slot;
        if n > MAX_STEPS_PER_TICK {
            MAX_STEPS_PER_TICK
        } else {
            n
        }
    }
}

// A G0 burst build with 1..=4 motors gets at least one step per tick (more
// motors: the build script refuses a limit of 0), and the modelled tick at
// any nonzero limit is within the guard's budget.
const _: () = {
    let mut m = 1;
    while m <= 8 {
        let l = G0_BURST_COST.limit(m);
        assert!(l >= 1 || m > 4);
        assert!(
            l == 0
                || G0_BURST_COST.tick_cost(m, l) <= crate::tick_guard::budget(G0_BURST_COST.period)
        );
        m += 1;
    }
};

/// Step limit (whole steps per motor per motion tick) of a burst build:
/// `h7` = STM32H723 at 400 MHz, else STM32G0B1 at 64 MHz; `ports` = GPIO
/// ports carrying a STEP pin; `motors` = motors the build drives (not
/// unused). `None`: not built. G0: one port only (the counted 73-cycle
/// loop; no G0 board here spans ports, so a multi-port G0 loop would be
/// unmeasured and unused: refused), limit from [`G0_BURST_COST`] with
/// every motor at the limit (the slots run in parallel, so a per-motor
/// cap derived for all motors at once bounds the whole tick). H7:
/// [`H7_SLOT_COST`] (ESTIMATE, independent of the motor count, not
/// measured).
pub const fn max_steps_per_tick(h7: bool, ports: u32, motors: u32) -> Option<u32> {
    if ports > PORTS as u32 {
        return None;
    }
    if h7 {
        Some(H7_SLOT_COST.limit(if ports == 0 { 1 } else { ports }))
    } else if ports <= 1 {
        Some(G0_BURST_COST.limit(motors))
    } else {
        None
    }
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

/// What [`emit`] drives: the board's STEP ports, DIR pins and tick counter.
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
}

fn wait_from<IO: StepIo>(io: &IO, from: u32, ticks: u32) {
    while io.now().wrapping_sub(from) < ticks {}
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
        let s = io.now();
        wait_from(io, s, t.dir_setup_ticks);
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
        let s = io.now();
        wait_from(io, s, t.high_ticks);
        io.write_port(0, w_off);
        io.settle(0);
        let s = io.now();
        wait_from(io, s, t.low_ticks);
        left = left.wrapping_sub(1);
    }
}

/// `n` step slots with fixed edge words. One port (P = 1: SKR Mini E3,
/// EBB36) is one store per edge; several ports are one store per port with
/// a pulse in this run (a port whose motors are all done is not written).
fn pulse_run<const P: usize, IO: StepIo>(
    io: &mut IO,
    on: &PortWords<P>,
    off: &PortWords<P>,
    n: u32,
    t: StepTiming,
) {
    if P == 1 {
        let w_on = on.0.first().copied().unwrap_or(0);
        let w_off = off.0.first().copied().unwrap_or(0);
        pulse_run_one(io, w_on, w_off, n, t);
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
        let s = io.now();
        wait_from(io, s, t.high_ticks);
        for &i in used {
            let i = usize::from(i);
            io.write_port(i, off.0.get(i).copied().unwrap_or(0));
        }
        io.settle(last);
        let s = io.now();
        wait_from(io, s, t.low_ticks);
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

    #[test]
    fn burst_fits_tick_at_limit() {
        // 20 kHz motion tick = 50 us. All motors at the limit in parallel
        // with a DIR change cost max(count) slots plus one setup. Waits
        // alone: 6 ticks (750 ns) per slot; with the cycle-counted loop
        // overhead (73 cycles at 64 MHz per slot) about 29 us, leaving
        // 21 us for evaluation, thermal and USB.
        let t = StepTiming::for_tick(8_000_000);
        assert_eq!(slot_ticks(8_000_000), 6);
        let ticks = slot_ticks(8_000_000) * MAX_STEPS_PER_TICK + t.dir_setup_ticks;
        assert_eq!(ticks.div_ceil(8), 20); // us, waits only
        let cycles = 73 * MAX_STEPS_PER_TICK + 8 * t.dir_setup_ticks;
        assert_eq!(cycles.div_ceil(64), 29); // us at 64 MHz, of 50
        assert_eq!(max_step_rate(20_000, MAX_STEPS_PER_TICK), 500_000);
    }

    #[test]
    fn g0_burst_limit_from_the_cost_model() {
        // SKR Mini E3 V3.0: four motors -> 5 steps/tick (modelled 344 of
        // the 350 budget); EBB36: one motor -> 20.
        assert_eq!(max_steps_per_tick(false, 1, 4), Some(5));
        assert_eq!(G0_BURST_COST.tick_cost(4, 5), 344);
        assert!(G0_BURST_COST.tick_cost(4, 6) > crate::tick_guard::budget(400));
        assert_eq!(max_steps_per_tick(false, 1, 1), Some(20));
        assert_eq!(G0_BURST_COST.tick_cost(1, 20), 350);
        assert_eq!(max_steps_per_tick(false, 1, 2), Some(15));
        assert_eq!(max_steps_per_tick(false, 1, 3), Some(10));
        // The measured points the model was fitted to.
        assert_eq!(G0_BURST_COST.other + G0_BURST_COST.motor, 140);
        assert_eq!(G0_BURST_COST.other + 4 * G0_BURST_COST.motor, 284);
        assert_eq!(max_step_rate(20_000, 5), 100_000);
        // H7 unchanged by the motor count.
        assert_eq!(
            max_steps_per_tick(true, 4, 8),
            max_steps_per_tick(true, 4, 1)
        );
        assert_eq!(max_steps_per_tick(false, 2, 4), None);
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
        // G0: one port only; the limit from the burst cost model.
        assert_eq!(max_steps_per_tick(false, 1, 4), Some(5));
        assert_eq!(max_steps_per_tick(false, 0, 1), Some(20));
        assert_eq!(max_steps_per_tick(false, 2, 1), None);
        // H7 estimates: slot = 750 ns waits + 2 edges of overhead.
        assert_eq!(H7_SLOT_COST.edge_overhead_ns(1), 448);
        assert_eq!(H7_SLOT_COST.edge_overhead_ns(4), 673);
        assert_eq!(H7_SLOT_COST.slot_ns(4), 750 + 1346);
        assert_eq!(H7_SLOT_COST.dir_setup_ns(), 375 + 373);
        let l: Vec<_> = (1..=8)
            .map(|p| max_steps_per_tick(true, p, 8).unwrap())
            .collect();
        assert_eq!(l, [20, 19, 17, 16, 15, 14, 13, 12]);
        // The Octopus (4 STEP ports): 16 steps/tick = 320 000 steps/s.
        assert_eq!(max_step_rate(20_000, l[3]), 320_000);
        // Every limit's worst slot loop fits the budget.
        for (p, n) in (1..=8u32).zip(&l) {
            assert!(H7_SLOT_COST.dir_setup_ns() + n * H7_SLOT_COST.slot_ns(p) <= 35_000);
        }
        assert_eq!(max_steps_per_tick(true, PORTS as u32 + 1, 1), None);
    }
}
