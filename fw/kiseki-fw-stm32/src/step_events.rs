// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Timed step output on the STM32G0 (`KISEKI_STEP_OUTPUT=timed`; bean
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
//! What it touches: its own state ([`PLAYER`], an `IrqCell` nothing else
//! takes while it can run), the queues' consumer side and idle word,
//! TIM2's CNT, CCR1 and SR, the BSRR of the STEP port and the DIR ports,
//! and [`PLAY_STATS`] (plain stores). Never a lock, never a log.
//!
//! Arming: the fill pends TIM2 when it queued for a motor the handler has
//! idle (`step_interval` "Arming race": TIM2 outranks SysTick, so each
//! handler run is atomic as the fill sees it; no masking).
//!
//! What masks it: PRIMASK critical sections (every lock in the firmware;
//! the M0+ has no BASEPRI), and [`stop`] for good: the overrun guard's
//! trip, lock-outs through `force_safe_levels`, the panic and hard-fault
//! handlers, bootloader entry. `discard` (lock-outs, `Shutdown` faults)
//! runs inside a critical section.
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
use kiseki_fw_support::irq_cell::IrqCell;
use kiseki_fw_support::step_interval::{
    Chord, FillStats, Filler, LEAD_TICKS, Limits, MotorBits, PlayTiming, Player, Queues,
    SharedPlayStats, StepIo,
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
    // The capability is the derived limit.
    assert!(board::MAX_STEPS_PER_TICK == LIMITS.steps_per_tick);
    assert!(LIMITS.steps_per_tick >= 1);
    assert!(LIMITS.handler <= LIMITS.share);
    assert!(LIMITS.tick_cost <= LIMITS.budget);
    assert!(LIMITS.budget <= crate::motion::MOTION_TICK_TICKS);
    assert!(TIMING.valid());
    // The graceful burst (least period) is above the limit.
    assert!(LIMITS.steps_per_tick * TIMING.min_period <= crate::motion::MOTION_TICK_TICKS);
    assert!(board::MOTOR_COUNT <= kiseki_fw_support::step_interval::MAX_MOTORS);
    assert!(board::STEP_PORTS.len() == 1);
};

/// The per-motor entry queues (filled by the motion interrupt, played
/// here).
pub static QUEUES: Queues<M> = Queues::new();

/// The event interrupt's state (installed by [`start`]).
static PLAYER: IrqCell<Player<M>> = IrqCell::new();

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
    // Never refused: nothing else takes the cell while this interrupt can
    // run (`discard` takes it inside a critical section). Refused anyway:
    // the flag is cleared so the line does not storm.
    let r = PLAYER.with(|p| {
        p.service::<{ cfg!(feature = "bench-stream") }, M, Io>(&QUEUES, &mut Io, &PLAY_STATS)
    });
    if r.is_none() {
        Io.disarm();
    }
}

/// Motor `i`'s BSRR words from the board tables (and the bench mirror
/// bit, set and reset in the same write as STEP).
const fn bits(i: usize) -> MotorBits {
    let (step, dir_port, dir_fwd, dir_rev) = board::TIMED_BITS[i];
    #[cfg(step_mirror)]
    let step = {
        let m = board::MIRROR_BITS[i];
        if m == 0 || step == 0 {
            step
        } else if step & 0xFFFF != 0 {
            step | (1 << (m - 1))
        } else {
            step | (1 << (m - 1 + 16))
        }
    };
    MotorBits {
        step,
        dir_port,
        dir_fwd,
        dir_rev,
    }
}

/// Boot, before the motion interrupt starts: install the handler's state,
/// enable the CC1 interrupt in TIM2 and unmask the line (its priority was
/// set with the others, `chip::set_interrupt_priorities`). Nothing is
/// armed: every motor is idle until the first fill pends the line.
pub fn start() {
    let b: [MotorBits; M] = core::array::from_fn(bits);
    if !PLAYER.install_with(|| Player::new(b, TIMING)) {
        return;
    }
    pac::TIM2.dier().modify(|w| w.set_ccie(0, true));
    // SAFETY: unmasking an NVIC line is `unsafe` in cortex-m 0.7.10
    // (`src/peripheral/nvic.rs`) because it can break a critical section
    // that relies on the line being masked; none does here: every lock is
    // a PRIMASK critical section, which masks this line too. The handler
    // owns its state alone (`IrqCell`), shares the queues with the motion
    // interrupt only through the `step_interval` atomics (one writer per
    // word) and writes only TIM2's CCR1/SR and the STEP/DIR BSRRs.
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
        let a = PLAYER.with(|p| p.drop_all(&QUEUES)).unwrap_or(0);
        Io.disarm();
        a.wrapping_add(clear())
    })
}

/// No step event from now on (until reset): CC1IE off and the line
/// masked. Register writes only (the panic and fault handlers call it);
/// safe in any context. A pulse in progress has completed: the handler
/// never returns with STEP active, and nothing below it runs while it
/// does (a hard fault inside it never returns to it).
pub fn stop() {
    pac::TIM2.dier().modify(|w| w.set_ccie(0, false));
    cortex_m::peripheral::NVIC::mask(interrupt::TIM2);
}

/// Evaluation lead: two motion ticks (`step_interval::LEAD_TICKS`).
pub const LEAD: u32 = LEAD_TICKS * crate::motion::MOTION_TICK_TICKS;

/// The motion interrupt's side of the timed output (owned by `BoardHal`):
/// the filler, the pend owed this tick, the lost-step latch, the bench's
/// fill cost.
pub struct TimedOut {
    filler: Option<Filler<M>>,
    pend: bool,
    /// `FillStats::lost` already reported as a fault.
    lost_seen: u32,
    #[cfg(feature = "bench-stream")]
    cost: FillCost,
}

impl TimedOut {
    /// Nothing queued.
    pub fn new() -> Self {
        Self {
            filler: Filler::new(crate::motion::MOTION_TICK_TICKS),
            pend: false,
            lost_seen: 0,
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
        if let Some(fl) = self.filler.as_mut() {
            self.pend |= fl.push(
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

    /// Every tick, after the fast path: held entries out, the pend owed
    /// (once per tick). `Some(lost)`: steps newly lost (the caller latches
    /// `InternalError`).
    #[inline(always)]
    pub fn tick_end(&mut self) -> Option<u32> {
        let f = self.filler.as_mut()?;
        let pend = core::mem::take(&mut self.pend) | f.tick_end(&QUEUES);
        if pend {
            cortex_m::peripheral::NVIC::pend(interrupt::TIM2);
        }
        #[cfg(feature = "bench-stream")]
        self.cost.end_tick();
        let lost = f.stats.lost;
        if lost != self.lost_seen {
            let new = lost.wrapping_sub(self.lost_seen);
            self.lost_seen = lost;
            return Some(new);
        }
        None
    }

    /// Lock-out or `Shutdown` fault: drop every step not yet on the pins
    /// (interrupts masked meanwhile, [`discard`]).
    pub fn discard(&mut self) {
        self.pend = false;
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
