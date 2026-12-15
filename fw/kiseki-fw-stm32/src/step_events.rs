// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Timed step output on the STM32G0 (`step-output "precise-interrupt"`; bean
//! ksk-3kkc, `docs/step-timing-proposal.md` section 3(a): per-motor step
//! intervals, user decision 2026-11-29).
//!
//! The motion interrupt (SysTick, level 1 in this build) turns each sample
//! with steps into one entry (first step time, interval, count, direction)
//! of that motor's queue in [`QUEUES`] (`hal.rs`: `StepOutput::step_timed`;
//! `kiseki_fw_support::step_interval::Filler::push`, O(1) per motor); the
//! **step event interrupt** (TIM2 capture/compare 1, level 0, the highest)
//! emits them: [`TIM2`] runs `step_interval::Player::service`, which at
//! each event writes the STEP bits of every due motor to the STEP port's
//! BSRR in one write, holds it, writes the reset word, advances each motor
//! by its interval and arms CCR1 for the earliest motor (or spins when it
//! is within 2 us). TIM2 is the device clock itself (32-bit, 8 MHz, `hal.rs`
//! `TickTimer`), so step times are device ticks.
//!
//! What it touches: its own state ([`PLAYER`], owned by it: no lock and no
//! claim word on the hot path), the queues' consumer side, idle word and
//! armed instant, TIM2's CNT, CCR1 and SR, the BSRR of the STEP port and
//! the DIR ports, and [`PLAY_STATS`] (plain stores). Never a lock, never a
//! log.
//!
//! Arming (`step_interval` "Arming"): one handler entry per step event.
//! When the fill queued for a motor the handler has idle, the motion tick
//! arms CCR1 itself at the tick's end ([`TimedOut::tick_end`]:
//! `Queues::arm_idle` inside a PRIMASK section of about 20 instructions,
//! so no handler run can interleave with it), instead of pending an entry
//! that would only take the queue entry.
//!
//! What masks it: PRIMASK critical sections (every lock in the
//! firmware; the M0+ has no BASEPRI), and [`stop`] for good (until
//! reset): every `force_safe_levels` (the stall supervisor, the overrun
//! guard's trip, a refused tick, the panic and hard-fault handlers,
//! bootloader entry) and `all_off` (the guard's trip, bootloader entry
//! through `all_off_masked`). The boot's `safe_outputs_early` also
//! calls `force_safe_levels` before [`start`]: that stop leaves the
//! interrupt startable ([`STOPPED`], `step_interval::EventIrqStop`'s
//! boot order). `discard` (lock-outs, `Shutdown` faults) runs inside a
//! critical section; lock-outs do not stop the interrupt (fw-core
//! refuses motion afterwards).
//!
//! **After a stop** nothing plays again, but the stall supervisor's
//! `MotionStalled` is cleared by `ClearFault`, so motion could resume:
//! [`TimedOut::tick_end`] then finds it not running ([`STOPPED`]) with steps
//! handed over or queued, drops them and reports them lost, and the board
//! latches `InternalError` at once (K-736 review finding 1, the same in
//! `precise_ring.rs`).
//!
//! RM0444 Rev 6: TIM2 is NVIC position 15 (table 61, p. 313); CC1IF is set
//! when CNT matches CCR1 (22.3.8, p. 639; 22.4.5 TIMx_SR, p. 671), raises
//! the interrupt when CC1IE is set (22.4.4 TIMx_DIER, p. 668), and is
//! cleared by writing 0 (rc_w0, 22.4.5); CCR1 is taken at once with
//! OC1PE = 0, the reset value (22.4.8 TIMx_CCMR1, p. 676); the channel
//! stays in frozen output mode (OC1M = 000 at reset: the pin is not
//! driven, only the flag is used).

use crate::board;
use embassy_stm32::interrupt;
use embassy_stm32::pac;
use kiseki_fw_support::step_interval::{
    Chord, EventIrqStop, FillStats, Filler, LEAD_TICKS, Limits, MotorBits, PlayTiming, Player,
    Queues, STATS_BUSY, STATS_FULL, STATS_LEAN, SharedPlayStats, StepIo,
};

const M: usize = board::MOTOR_COUNT;

/// Motors that can step (inert slots never do).
const MOVING_MOTORS: u32 = {
    let mut n = 0;
    let mut i = 0;
    while i < board::MOTOR_COUNT {
        if board::MOTOR_AVAILABLE[i] {
            n += 1;
        }
        i += 1;
    }
    n
};

/// What this build carries (`step_interval::g0_timed`: the handler's
/// share and the whole tick with every available motor at the limit).
pub const LIMITS: Limits = kiseki_fw_support::step_interval::g0_timed(MOVING_MOTORS);

/// Pulse, DIR and spacing rules at the device tick (the same widths as
/// `step::emit`).
pub const TIMING: PlayTiming = PlayTiming::for_tick(crate::hal::TICK_HZ);

const _: () = {
    // The capability is the derived limit; a bench image's
    // `steps-per-tick-limit` (K-697) may set any 1..=25.
    assert!(cfg!(feature = "bench-stream") || board::MAX_STEPS_PER_TICK == LIMITS.steps_per_tick);
    assert!(LIMITS.steps_per_tick >= 1);
    assert!(LIMITS.handler <= LIMITS.share);
    assert!(LIMITS.tick_cost <= LIMITS.budget);
    // Wall time at the limit (handler preemptions included) within the
    // overrun guard's window budget, the rule as the guard applies it.
    assert!(
        LIMITS.tick_cost <= kiseki_fw_support::tick_guard::budget(crate::motion::MOTION_TICK_TICKS)
    );
    assert!(LIMITS.budget <= crate::motion::MOTION_TICK_TICKS);
    // The limits are derived for the motion tick this build runs.
    assert!(crate::motion::MOTION_TICK_TICKS == kiseki_fw_support::step_interval::G0_TIMED_PERIOD);
    assert!(TIMING.valid());
    // The graceful burst (least period) is above the advertised limit (the
    // fitted one, or a bench image's `steps-per-tick-limit`).
    assert!(board::MAX_STEPS_PER_TICK * TIMING.min_period <= crate::motion::MOTION_TICK_TICKS);
    assert!(board::MOTOR_COUNT <= kiseki_fw_support::step_interval::MAX_MOTORS);
    assert!(board::STEP_PORTS.len() == 1);
};

/// The per-motor entry queues (filled by the motion interrupt, played
/// here).
pub static QUEUES: Queues<M> = Queues::new();

/// The event interrupt's state, owned by it.
static PLAYER: Owned = Owned(core::cell::UnsafeCell::new(Player::new(BITS, TIMING)));

/// [`PLAYER`]'s cell: no claim word, no `dmb` on the hot path (an
/// `IrqCell` costs both per entry).
struct Owned(core::cell::UnsafeCell<Player<M>>);

// SAFETY: needed because a `static` must be `Sync` and the handler's state
// must be mutable without a lock on the hot path. Sound because the chip
// has one core and exactly two places form a `&mut` to the value
// ([`player`]'s callers): the TIM2 handler (the highest priority, level 0:
// nothing that touches the value can preempt it, and it never re-enters)
// and [`discard`], which does so only inside `cortex_m::interrupt::free`
// (PRIMASK set: TIM2 cannot run until the reference is gone). So the two
// references never coexist.
#[allow(unsafe_code)]
unsafe impl Sync for Owned {}

/// The handler's state.
///
/// # Safety
/// Only from the TIM2 handler, or with interrupts masked for as long as
/// the reference lives (see [`Owned`]).
#[allow(unsafe_code)]
#[inline(always)]
unsafe fn player() -> &'static mut Player<M> {
    // SAFETY: the caller is TIM2 or holds PRIMASK (contract above), so
    // this is the only live reference.
    unsafe { &mut *PLAYER.0.get() }
}

/// The handler's statistics level: everything in the bench, the three
/// cost counters in the lean precise-interrupt bench, the busy total otherwise.
const STATS: u8 = if cfg!(feature = "bench-precise-interrupt") {
    STATS_LEAN
} else if cfg!(feature = "bench-stream") {
    STATS_FULL
} else {
    STATS_BUSY
};

/// The handler's statistics.
pub static PLAY_STATS: SharedPlayStats = SharedPlayStats::new();

/// The STEP port and DIR ports.
const STEP_GPIO: pac::gpio::Gpio = match crate::chip::gpio_block(board::STEP_PORTS[0]) {
    Some(g) => g,
    None => panic!("STEP port not handled by this chip family"),
};
const DIR_PORTS: usize = board::DIR_PORTS.len();
const DIR_GPIO: [pac::gpio::Gpio; DIR_PORTS] = {
    let mut g = [pac::GPIOA; DIR_PORTS];
    let mut i = 0;
    while i < DIR_PORTS {
        g[i] = match crate::chip::gpio_block(board::DIR_PORTS[i]) {
            Some(b) => b,
            None => panic!("DIR port not handled by this chip family"),
        };
        i += 1;
    }
    g
};

/// TIM2 SR bits that exist (UIF, CC1IF..CC4IF, TIF, CC1OF..CC4OF;
/// RM0444 Rev 6 22.4.5, p. 669): written as 1 (no effect, rc_w0) except
/// the one cleared.
const SR_BITS: u32 = 0x1E5F;
const CC1IF: u32 = 1 << 1;

struct Io;

impl StepIo for Io {
    #[inline(always)]
    fn now(&self) -> u32 {
        pac::TIM2.cnt().read()
    }
    #[inline(always)]
    fn arm(&mut self, at: u32) {
        // CCR1 first: the old instant cannot match after this write; the
        // handler re-reads the counter after the flag clear, so a match
        // the clear erased is caught there.
        pac::TIM2.ccr(0).write_value(at);
        self.disarm();
    }
    #[inline(always)]
    fn disarm(&mut self) {
        pac::TIM2
            .sr()
            .write_value(pac::timer::regs::SrGp16(SR_BITS & !CC1IF));
    }
    #[inline(always)]
    fn pend(&mut self) {
        cortex_m::peripheral::NVIC::pend(interrupt::TIM2);
    }
    #[inline(always)]
    fn step_word(&mut self, w: u32) {
        STEP_GPIO.bsrr().write_value(pac::gpio::regs::Bsrr(w));
    }
    #[inline(always)]
    fn dir_word(&mut self, port: usize, w: u32) {
        if let Some(g) = DIR_GPIO.get(port) {
            g.bsrr().write_value(pac::gpio::regs::Bsrr(w));
        }
    }
}

/// TIM2 (capture/compare 1 only): the step event interrupt.
#[interrupt]
fn TIM2() {
    // SAFETY: this is the TIM2 handler ([`player`]'s contract).
    #[allow(unsafe_code)]
    let p = unsafe { player() };
    p.service::<STATS, M, Io>(&QUEUES, &mut Io, &PLAY_STATS);
}

/// Every motor's BSRR words.
const BITS: [MotorBits; M] = {
    let mut b = [MotorBits {
        step: 0,
        dir_port: 0,
        dir_fwd: 0,
        dir_rev: 0,
    }; M];
    let mut i = 0;
    while i < M {
        b[i] = bits(i);
        i += 1;
    }
    b
};

/// Motor `i`'s BSRR words from the board tables (and the analyser mirror
/// bits, set and reset in the same write as STEP and DIR).
const fn bits(i: usize) -> MotorBits {
    let (step, dir_port, dir_fwd, dir_rev) = board::TIMED_BITS[i];
    #[cfg(step_mirror)]
    let step = kiseki_fw_support::step::with_mirror_bit(step, board::MIRROR_BITS[i]);
    // The DIR mirror (same port as DIR) follows DIR in the same write.
    #[cfg(step_mirror)]
    let (dir_fwd, dir_rev) = {
        let m = board::DIR_MIRROR_BITS[i];
        (
            kiseki_fw_support::step::with_mirror_bit(dir_fwd, m),
            kiseki_fw_support::step::with_mirror_bit(dir_rev, m),
        )
    };
    MotorBits {
        step,
        dir_port,
        dir_fwd,
        dir_rev,
    }
}

/// Boot, before the motion interrupt starts: enable the CC1 interrupt in
/// TIM2 and unmask the line (its priority was set with the others,
/// `chip::set_interrupt_priorities`; the handler's state is a `const`
/// initialiser). Nothing is armed: every motor is idle until the first
/// fill arms the compare.
pub fn start() {
    // The event interrupt's boot order: running from here, unless
    // started before or stopped after a start (then it stays off and every
    // step latches `InternalError`, `TimedOut::tick_end`).
    if !STOPPED.start() {
        defmt::error!("step event interrupt: start refused (started before or stopped)");
        return;
    }
    pac::TIM2.dier().modify(|w| w.set_ccie(0, true));
    // SAFETY: unmasking an NVIC line is `unsafe` in cortex-m 0.7.10
    // (`src/peripheral/nvic.rs`) because it can break a critical section
    // that relies on the line being masked; none does here: every lock is
    // a PRIMASK critical section, which masks this line too. The handler
    // owns its state ([`PLAYER`]), shares the queues with the motion
    // interrupt only through the `step_interval` atomics and writes only
    // TIM2's CCR1/SR and the STEP/DIR BSRRs.
    #[allow(unsafe_code)]
    unsafe {
        cortex_m::peripheral::NVIC::unmask(interrupt::TIM2)
    };
}

/// Lock-out (the firmware no longer trusts itself): with every interrupt
/// masked, drop every step not yet on the pins (the handler's taken
/// entries and the queues, then the filler's held ones via `clear`).
pub fn discard(clear: impl FnOnce() -> u32) -> u32 {
    cortex_m::interrupt::free(|_| {
        // SAFETY: interrupts are masked for the reference's whole life
        // ([`player`]'s contract).
        #[allow(unsafe_code)]
        let a = unsafe { player() }.drop_all(&QUEUES);
        Io.disarm();
        a.wrapping_add(clear())
    })
}

/// The event interrupt's boot order (`step_interval::EventIrqStop`):
/// running from [`start`], stopped for good by a [`stop`] after it; the
/// boot's stop before [`start`] (`hal::safe_outputs_early`) leaves it
/// startable.
static STOPPED: EventIrqStop = EventIrqStop::new();

/// No step event from now on (until reset): CC1IE off and the line
/// masked, [`STOPPED`] stopped first (after [`start`]). A load, a store
/// and register writes only (the panic and fault handlers call it); safe
/// in any context. A pulse in
/// progress has completed: the handler never returns with STEP active,
/// and nothing below it runs while it does (a hard fault inside it never
/// returns to it). Steps handed over afterwards latch `InternalError`
/// ([`TimedOut::tick_end`]).
pub fn stop() {
    STOPPED.stop();
    pac::TIM2.dier().modify(|w| w.set_ccie(0, false));
    cortex_m::peripheral::NVIC::mask(interrupt::TIM2);
}

/// Evaluation lead: two motion ticks (`step_interval::LEAD_TICKS`).
pub const LEAD: u32 = LEAD_TICKS * crate::motion::MOTION_TICK_TICKS;

/// The motion interrupt's side of the timed output (owned by `BoardHal`):
/// the filler, the lost-step latch, the bench's fill cost.
pub struct TimedOut {
    filler: Option<Filler<M>>,
    /// `FillStats::lost` already reported as a fault.
    lost_seen: u32,
    /// A sample with steps was handed over this tick.
    handed: bool,
    #[cfg(feature = "bench-stream")]
    cost: FillCost,
}

impl TimedOut {
    /// Nothing queued.
    pub fn new() -> Self {
        Self {
            filler: Filler::new(crate::motion::MOTION_TICK_TICKS, TIMING),
            lost_seen: 0,
            handed: false,
            #[cfg(feature = "bench-stream")]
            cost: FillCost::new(),
        }
    }

    /// One sample's steps (`StepOutput::step_timed`): its entry, O(1).
    #[inline(always)]
    pub fn push(&mut self, motor: u8, steps: i32, at: u32, eval: &kiseki_motion_eval::Evaluator) {
        #[cfg(feature = "bench-stream")]
        let (t0, b0) = bench_pair();
        let (f, d) = eval.chord_before_last();
        self.handed = true;
        if let Some(fl) = self.filler.as_mut() {
            let _ = fl.push(
                &QUEUES,
                usize::from(motor),
                steps,
                Chord::from_q55(f, d),
                at,
            );
        }
        #[cfg(feature = "bench-stream")]
        {
            let (t1, b1) = bench_pair();
            let own = t1.wrapping_sub(t0).saturating_sub(b1.wrapping_sub(b0));
            self.cost.acc = self.cost.acc.wrapping_add(own);
            self.cost.had = true;
        }
    }

    /// Every tick, after the fast path: held entries out, the compare owed
    /// for motors queued while idle (armed here, the handler held off for
    /// the few instructions), and the quiet accounting that ages the
    /// handler's remembered last step (`step_interval` "Remembered
    /// instants and idle time": it must run on idle ticks too, K-808).
    /// `Some(lost)`: steps newly lost (the caller
    /// latches `InternalError`): steps the filler could not queue, and,
    /// once the event interrupt is stopped ([`stop`]), every step handed
    /// over or queued (dropped here; at least 1 is reported).
    #[inline(always)]
    pub fn tick_end(&mut self) -> Option<u32> {
        let f = self.filler.as_mut()?;
        if let Some(a) = f.tick_end(&QUEUES, crate::hal::TickTimer::now_raw()) {
            cortex_m::interrupt::free(|_| QUEUES.arm_idle(&mut Io, a));
        }
        #[cfg(feature = "bench-stream")]
        self.cost.end_tick();
        let lost = f.stats.lost;
        let mut new = lost.wrapping_sub(self.lost_seen);
        self.lost_seen = lost;
        let handed = core::mem::take(&mut self.handed);
        if STOPPED.unplayable(handed, || (0..M).any(|i| !QUEUES.is_empty(i))) {
            new = new.wrapping_add(self.drop_unplayable());
        }
        (new != 0).then_some(new)
    }

    /// The event interrupt is stopped and steps wait: drop them all and
    /// return their count, at least 1.
    #[cold]
    #[inline(never)]
    fn drop_unplayable(&mut self) -> u32 {
        let f = &mut self.filler;
        discard(|| f.as_mut().map_or(0, Filler::clear)).max(1)
    }

    /// Lock-out or `Shutdown` fault: drop every step not yet on the pins
    /// (interrupts masked meanwhile, [`discard`]).
    pub fn discard(&mut self) {
        let f = &mut self.filler;
        let _ = discard(|| f.as_mut().map_or(0, Filler::clear));
    }

    /// The filler's statistics.
    #[cfg_attr(not(feature = "bench-stream"), allow(dead_code))]
    pub fn stats(&self) -> FillStats {
        self.filler.as_ref().map(|f| f.stats).unwrap_or_default()
    }

    /// Bench: the fill cost since the last take (minimum, median,
    /// maximum, ticks), restarted.
    #[cfg(feature = "bench-stream")]
    pub fn take_cost(&mut self) -> [u32; 4] {
        self.cost.take()
    }
}

/// Bench: the device tick and the event interrupt's busy total as a pair
/// (`SharedPlayStats::busy_at`), out of line: the measured paths stay as
/// in the normal image.
#[cfg(feature = "bench-stream")]
#[inline(never)]
fn bench_pair() -> (u32, u32) {
    PLAY_STATS.busy_at(crate::hal::TickTimer::now_raw)
}

/// Bench: fill cost per tick with steps (every push of the tick, the event
/// interrupt's preemptions and the evaluation taken out): minimum, maximum
/// and a histogram in 1 us bins for the median.
#[cfg(feature = "bench-stream")]
struct FillCost {
    acc: u32,
    had: bool,
    min: u32,
    max: u32,
    n: u32,
    hist: [u16; FILL_BINS],
}

#[cfg(feature = "bench-stream")]
const FILL_BINS: usize = 128;

#[cfg(feature = "bench-stream")]
impl FillCost {
    const fn new() -> Self {
        Self {
            acc: 0,
            had: false,
            min: u32::MAX,
            max: 0,
            n: 0,
            hist: [0; FILL_BINS],
        }
    }

    #[inline(always)]
    fn end_tick(&mut self) {
        if !self.had {
            return;
        }
        let c = self.acc;
        self.acc = 0;
        self.had = false;
        self.min = self.min.min(c);
        self.max = self.max.max(c);
        self.n = self.n.wrapping_add(1);
        let tpu = crate::hal::TICK_HZ / 1_000_000;
        let bin = ((c / tpu) as usize).min(FILL_BINS - 1);
        if let Some(h) = self.hist.get_mut(bin) {
            *h = h.saturating_add(1);
        }
    }

    fn take(&mut self) -> [u32; 4] {
        let half = self.n.div_ceil(2);
        let mut seen = 0u32;
        let mut med = 0u32;
        for (i, h) in self.hist.iter().enumerate() {
            seen = seen.saturating_add(u32::from(*h));
            if seen >= half && self.n > 0 {
                // The bin's upper edge.
                med = (i as u32 + 1).saturating_mul(crate::hal::TICK_HZ / 1_000_000);
                break;
            }
        }
        let r = [
            if self.n == 0 { 0 } else { self.min },
            med,
            self.max,
            self.n,
        ];
        let (acc, had) = (self.acc, self.had);
        *self = Self::new();
        self.acc = acc;
        self.had = had;
        r
    }
}
