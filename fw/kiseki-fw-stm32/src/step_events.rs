// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Timed step output on the STM32G0 (`KISEKI_STEP_OUTPUT=timed`; bean
//! ksk-3kkc round B, `docs/step-timing-proposal.md` section 3(a)).
//!
//! The motion interrupt (SysTick, level 1 in this build) places each
//! sample's steps into the event frames of [`TABLE`] (`hal.rs`:
//! `StepOutput::step_timed`, `flush_steps`, `BoardHal::seal_steps`); the
//! **step event interrupt** (TIM2 capture/compare 1, level 0, the
//! highest) plays them: [`TIM2`] runs
//! `kiseki_fw_support::step_play::Events::service`, which at each event
//! writes the set word to the STEP port's BSRR, holds it, writes the
//! reset word, and programs CCR1 for the next event (or spins when it is
//! within 2 us). TIM2 is the device clock itself (32-bit, 8 MHz, `hal.rs`
//! `TickTimer`), so event times are device ticks.
//!
//! What it touches: its own state ([`EVENTS`], an `IrqCell` nothing else
//! takes while it can run), the table's atomics (the player side only:
//! `step_time` invariants), TIM2's CNT, CCR1 and SR, the BSRR of the STEP
//! port and the DIR ports, and [`PLAY_STATS`] (plain stores). Nothing a
//! thread-mode critical section protects: it never takes a lock, never
//! logs.
//!
//! What masks it: PRIMASK critical sections (every lock in the firmware;
//! the M0+ has no BASEPRI), and [`stop`] for good: the overrun guard's
//! trip, lock-outs through `force_safe_levels`, the panic and hard-fault
//! handlers, bootloader entry. `discard_steps` (lock-outs, `Shutdown`
//! faults) runs inside a critical section, so the interrupt is held off
//! while the table is cleared and goes on afterwards through the emptied
//! frames.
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
use kiseki_fw_support::step_play::{EventIo, Events, PlayTiming, SharedPlayStats};
use kiseki_fw_support::step_time::{Chord, Filler, Grid, Job, LEAD_TICKS, MotorBits, Stats, Table};

/// Frames in the ring (`step_time`: eight).
pub const RING: usize = 8;
/// Slots per frame (100 x 1 us at 10 kHz).
pub const SLOTS: usize = 100;
/// Burst-tail rounds per frame. The event budget sends a motor's steps
/// past it to the tail: at most `L + 2` per frame at a smooth speed and
/// `2L + 2` in a transient (a reversal at speed, a late fill), `L` the
/// advertised steps per tick (checked below; spare rounds for a stream
/// above the limit that the per-sample check stops).
pub const TAIL: usize = 64;
/// DIR ports of the board.
pub const DIR_PORTS: usize = board::DIR_PORTS.len();
/// The grid: G0 at 10 kHz.
pub const GRID: Grid = Grid::G0_10KHZ;

/// The event table this build plays.
pub type StepTable = Table<RING, SLOTS, TAIL, DIR_PORTS>;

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

/// What this build carries (`step_play::g0_timed`: event budget, tail
/// rounds and the advertised steps per tick from the handler's cost and
/// the whole tick's cost with every motor at the limit).
pub const LIMITS: kiseki_fw_support::step_play::TimedLimits =
    kiseki_fw_support::step_play::g0_timed(MOVING_MOTORS);

const _: () = {
    assert!(GRID.slots as usize == SLOTS);
    assert!(GRID.motion_ticks() == crate::motion::MOTION_TICK_TICKS);
    assert!(LIMITS.share == crate::motion::MOTION_TICK_TICKS / 8 * 3);
    // The capability is the derived limit, the fill's budget is the one
    // the derivation assumed, and the handler's runs are its chunks.
    assert!(board::MAX_STEPS_PER_TICK == LIMITS.steps_per_tick);
    assert!(GRID.budget as u32 == LIMITS.events);
    assert!(TIMING.max_pulses == LIMITS.chunk);
    assert!(LIMITS.frame_cost <= LIMITS.share);
    assert!(LIMITS.steps_per_tick >= 1);
    assert!(LIMITS.tick_cost <= crate::motion::MOTION_TICK_TICKS);
    // The tail holds a transient frame of one motor (2L + 2); the bound
    // holds for any motor count (the tail's rounds are shared), the
    // filler for at most `step_time::MAX_MOTORS`.
    assert!(
        2 * LIMITS.steps_per_tick as usize + 2 <= TAIL,
        "burst tail shorter than a transient frame at the limit: a legal stream could lose steps"
    );
    assert!(board::MOTOR_COUNT <= kiseki_fw_support::step_time::MAX_MOTORS);
    assert!(board::STEP_PORTS.len() == 1);
};

/// The event frames (filled by the motion interrupt, played here).
pub static TABLE: StepTable = StepTable::new();

/// The event interrupt's state (installed by [`start`]).
static EVENTS: IrqCell<Events> = IrqCell::new();

/// The handler's statistics and its waiting flag.
pub static PLAY_STATS: SharedPlayStats = SharedPlayStats::new();

/// Pulse rules at the device tick (the same widths as `step::emit`).
pub const TIMING: PlayTiming = PlayTiming::for_tick(crate::hal::TICK_HZ);

/// The STEP port and DIR ports.
const STEP_GPIO: pac::gpio::Gpio = match crate::chip::gpio_block(board::STEP_PORTS[0]) {
    Some(g) => g,
    None => panic!("STEP port not handled by this chip family"),
};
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

impl EventIo for Io {
    #[inline(always)]
    fn now(&self) -> u32 {
        pac::TIM2.cnt().read()
    }
    #[inline(always)]
    fn arm(&mut self, at: u32) {
        // CCR1 first: the old instant cannot match after this write; the
        // new one is more than `near` ahead, so clearing the flag after
        // it loses nothing.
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
    #[cfg(step_mirror)]
    #[inline(always)]
    fn frame_marker(&mut self) {
        crate::hal::mirror_marker_toggle();
    }
    /// Analyser builds: the marker shows the frame grid (every frame begun
    /// at its start, one entry per frame).
    #[cfg(step_mirror)]
    const MARKS_FRAMES: bool = true;
}

/// TIM2 (capture/compare 1 only): the step event interrupt.
#[interrupt]
fn TIM2() {
    // Never refused: nothing else takes the cell while this interrupt can
    // run (`discard` takes it inside a critical section). Refused anyway:
    // the flag is cleared so the line does not storm.
    let r = EVENTS.with(|e| {
        e.service::<{ cfg!(feature = "bench-stream") }, RING, SLOTS, TAIL, DIR_PORTS, Io>(
            &TABLE,
            &mut Io,
            &PLAY_STATS,
        )
    });
    if r.is_none() {
        Io.disarm();
    }
}

/// Boot, before the motion interrupt starts: install the handler's state,
/// enable the CC1 interrupt in TIM2 and unmask the line (its priority was
/// set with the others, `chip::set_interrupt_priorities`), then pend it
/// once: frame 0 is not sealed yet, so it waits for the first kick
/// ([`kick_if_needed`]).
pub fn start() {
    if !EVENTS.install_with(|| Events::new(GRID.slot_ticks, GRID.motion_ticks(), TIMING)) {
        return;
    }
    pac::TIM2.dier().modify(|w| w.set_ccie(0, true));
    // SAFETY: unmasking an NVIC line is `unsafe` in cortex-m 0.7.10
    // (`src/peripheral/nvic.rs`) because it can break a critical section
    // that relies on the line being masked; none does here: every lock is
    // a PRIMASK critical section, which masks this line too. The handler
    // owns its state alone (`IrqCell`), shares the table with the motion
    // interrupt only through the `step_time` atomics (one writer per
    // word) and writes only TIM2's CCR1/SR and the STEP/DIR BSRRs.
    #[allow(unsafe_code)]
    unsafe {
        cortex_m::peripheral::NVIC::unmask(interrupt::TIM2)
    };
    cortex_m::peripheral::NVIC::pend(interrupt::TIM2);
}

/// The motion interrupt sealed frames: pend the handler if it waits (it
/// armed nothing) and a sealed frame has something to play, or idle
/// frames fill half the ring (`step_play::kick_needed`).
#[inline(always)]
fn kick_if_needed(sealed: kiseki_fw_support::step_time::Sealed, backlog: u32) {
    let waiting = PLAY_STATS
        .waiting
        .load(core::sync::atomic::Ordering::Relaxed);
    if kiseki_fw_support::step_play::kick_needed(waiting, sealed, backlog, RING) {
        cortex_m::peripheral::NVIC::pend(interrupt::TIM2);
    }
}

/// Lock-out (the firmware no longer trusts itself): with every interrupt
/// masked, forget the handler's armed event and run `clear` (the filler's
/// `clear`). The compare stays armed: its entry finds the frame empty and
/// the handler goes on through the emptied frames (`step_time`).
pub fn discard(clear: impl FnOnce() -> u32) -> u32 {
    cortex_m::interrupt::free(|_| {
        let a = EVENTS.with(Events::drop_pending).unwrap_or(0);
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

/// The motion interrupt's side of the timed output (owned by `BoardHal`):
/// the filler, this tick's samples, the lost-step latch, the bench's
/// placement cost.
pub struct TimedOut {
    filler: Option<Filler<{ board::MOTOR_COUNT }>>,
    jobs: [Job; JOBS],
    n: usize,
    /// `Stats::lost` already reported as a fault.
    lost_seen: u32,
    #[cfg(feature = "bench-stream")]
    cost: FillCost,
}

/// Samples held per tick before a fill (fw-core catching up after a late
/// tick hands two per motor).
const JOBS: usize = 2 * board::MOTOR_COUNT;

/// Evaluation lead: two motion ticks (`step_time::LEAD_TICKS`).
pub const LEAD: u32 = LEAD_TICKS * crate::motion::MOTION_TICK_TICKS;

const _: () = assert!(GRID.valid());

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

impl TimedOut {
    /// Frame 0 starts at device tick `start` (the player starts there).
    pub fn new(start: u32) -> Self {
        let mut b = [MotorBits::default(); board::MOTOR_COUNT];
        let mut i = 0;
        while i < board::MOTOR_COUNT {
            if let Some(x) = b.get_mut(i) {
                *x = bits(i);
            }
            i += 1;
        }
        Self {
            filler: Filler::new(GRID, b, start),
            jobs: [Job::default(); JOBS],
            n: 0,
            lost_seen: 0,
            #[cfg(feature = "bench-stream")]
            cost: FillCost::new(),
        }
    }

    /// One sample's steps (`StepOutput::step_timed`).
    #[inline(always)]
    pub fn push(&mut self, motor: u8, steps: i32, at: u32, eval: &kiseki_motion_eval::Evaluator) {
        if self.n >= JOBS {
            self.fill();
        }
        let (f, d) = eval.chord_before_last();
        if let Some(j) = self.jobs.get_mut(self.n) {
            *j = Job {
                motor,
                steps,
                chord: Chord::from_q55(f, d),
                at,
            };
            self.n = self.n.wrapping_add(1);
        }
    }

    /// Place the held samples (`StepOutput::flush_steps`).
    #[inline(always)]
    pub fn fill(&mut self) {
        if self.n == 0 {
            return;
        }
        #[cfg(feature = "bench-stream")]
        let (t0, b0) = bench_pair();
        #[cfg(not(feature = "bench-stream"))]
        let t0 = crate::hal::TickTimer::now_raw();
        if let (Some(f), Some(jobs)) = (self.filler.as_mut(), self.jobs.get(..self.n)) {
            f.fill(&TABLE, jobs, t0);
        }
        self.n = 0;
        #[cfg(feature = "bench-stream")]
        {
            let (t1, b1) = bench_pair();
            let own = t1.wrapping_sub(t0).saturating_sub(b1.wrapping_sub(b0));
            self.cost.acc = self.cost.acc.wrapping_add(own);
            self.cost.had = true;
        }
    }

    /// Every tick, after the fast path, with the `now` fw-core evaluated
    /// against: seal what no sample can reach any more and kick a waiting
    /// handler. `Some(lost)`: steps newly lost (the caller latches
    /// `InternalError`).
    #[inline(always)]
    pub fn seal(&mut self, now: u32) -> Option<u32> {
        let f = self.filler.as_mut()?;
        #[cfg(feature = "bench-stream")]
        let (t0, b0) = bench_pair();
        let sealed = f.seal(&TABLE, now.wrapping_add(LEAD), now);
        if sealed.frames > 0 {
            kick_if_needed(sealed, f.backlog(&TABLE));
        }
        #[cfg(feature = "bench-stream")]
        {
            let (t1, b1) = bench_pair();
            let own = t1.wrapping_sub(t0).saturating_sub(b1.wrapping_sub(b0));
            self.cost.end_tick(own);
        }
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
        self.n = 0;
        let f = &mut self.filler;
        let _ = discard(|| f.as_mut().map_or(0, |f| f.clear(&TABLE)));
    }

    /// The filler's statistics.
    #[cfg_attr(not(feature = "bench-stream"), allow(dead_code))]
    pub fn stats(&self) -> Stats {
        self.filler.as_ref().map(|f| f.stats).unwrap_or_default()
    }

    /// Bench: the placement cost since the last take (minimum, median,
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

/// Bench: placement cost per tick with steps (fill and seal, the event
/// interrupt's preemptions taken out): minimum, maximum and a histogram in
/// 1 us bins for the median.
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
    fn end_tick(&mut self, seal: u32) {
        if !self.had {
            return;
        }
        let c = self.acc.wrapping_add(seal);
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
