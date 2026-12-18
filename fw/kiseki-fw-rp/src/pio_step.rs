// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The run-word step output on PIO0 (`step-output "precise-pio"`), first
//! slice: built only into `bench-stream` images (`build.rs` refuses it
//! elsewhere), to measure its cost on the bare board
//! (`docs/proposals/rp2040-pio-step-redesign.md`, sections 6 and 9).
//!
//! Motor `m` is PIO0 state machine `m`, all four running
//! `kiseki_fw_support::pio_run::PROGRAM`: STEP is its side-set pin, DIR
//! its `out` pin. Every decision (which words, when, how many) is made by
//! `pio_run::Encoder` (host-tested on an interpreter of the PIO); this file
//! only reads and writes registers.
//!
//! * Boot ([`init`], core 0, before core 1 starts): the program loaded,
//!   the machines configured and stopped, their pin latches set to the
//!   pins' present SIO levels (STEP low, DIR as `stepper::init` drove it),
//!   then STEP and DIR moved to FUNCSEL PIO0: no edge. Core 0 writes no
//!   PIO0 or motor GPIO register after this.
//! * Arm (core 1, the first motion tick, and the tick after a halt): one
//!   run without steps per machine up to the evaluation horizon, then a
//!   spin (at most one device tick) for the system timer's next tick and
//!   one CTRL write that enables the machines and restarts their clock
//!   dividers together (RP2040 datasheet 3.7, Table 377, printed p. 356):
//!   every machine's cycle 0 is the same system cycle, `ARM_OFFSET`
//!   cycles after that device tick.
//! * Each tick (core 1): the tick placed on the SysTick grid (its
//!   scheduled time is fw-core's `tick_time`, so a tick evaluates at most
//!   one sample per motor unless a trigger was lost or a stream arrived
//!   less than the lead before its start, then at most fw-core's
//!   catch-up of two); FDEBUG's TXSTALL and
//!   TXOVER read and cleared (counted), FLEVEL read (the encoder's room);
//!   each sample fw-core hands over is encoded and its words stored into
//!   the machine's TX FIFO (plain stores: no DMA, no lock, no critical
//!   section, no log); after fw-core's tick every machine is filled up to
//!   its horizon: the newest window's start (the scheduled time plus the
//!   lead) for a motor with a stream running or queued, whose next
//!   window may start anywhere after it; the newest window's end, one
//!   period further, for a motor without one, whose next stream reaches
//!   fw-core through a later tick's intake.
//! * Halt (fw-core's `discard_steps`: a lock-out or a `Shutdown` fault):
//!   the machines disabled in one CTRL write, `jmp 0 side 0` executed on
//!   each (STEP low, program counter to `top`), the FIFOs emptied by
//!   toggling FJOIN_TX (3.5.3, printed p. 322), the machines restarted;
//!   the next tick arms again. The steps queued in the FIFOs then are not
//!   played and not counted (fw-core's position includes them): positions
//!   are exact only for runs without a halt. The exact halt is the next
//!   slice's.
//!
//! The entry points are out of line: inlined into the SysTick handler, the
//! compiler laid out a jump table whose target it spilled to the stack,
//! which `fw/check-rp-ram.sh` cannot follow (as `motion.rs`'s
//! `note_stats`).
//!
//! The dead-man is the FIFO drain: a machine whose words run out stalls at
//! a `pull` with STEP low. The motion tick fills each machine up to three
//! periods ahead, so once core 1 stops writing, each machine's last edge
//! is at most about 300 us after the last tick's entry (`pio_run` tests);
//! a motor without a stream holds only runs without steps (no edge).
//! ENABLE stays on SIO and is never driven active in a `bench-stream`
//! image (`stepper::set_enabled`).

use crate::board;
use crate::hal::{TICK_HZ, TickTimer};
use crate::motion::MOTION_TICK_TICKS;
use embassy_rp::pac;
use kiseki_fw_support::pio_run::{self as pr, Encoder, TxFifo};
use kiseki_fw_support::step::OverrunMonitor;
use kiseki_fw_support::step_interval::{Chord, Filler, LEAD_TICKS, PlayTiming};
use kiseki_fw_support::tick_grid::TickGrid;
use kiseki_fw_support::tick_stats::StepCounters;

/// Motors of this image (at most four: `build.rs`).
const N: usize = board::MOTOR_COUNT;
const _: () = assert!(N <= pr::MAX_MOTORS);

/// System cycles per device tick (125: both from the 12 MHz crystal, so
/// they never drift apart; a different `clk_sys` is a boot lock-out).
const CPT: u32 = board::SYSCLK_HZ / TICK_HZ;
const _: () = assert!(board::SYSCLK_HZ.is_multiple_of(TICK_HZ));

// The pulse rules in cycles: `Encoder::<N, CPT>::new` refuses the build
// for a system clock they do not support.

/// The filler of the precise outputs (ideal step times along the chord).
const FILLER: Filler<N> = match Filler::new(MOTION_TICK_TICKS, PlayTiming::for_tick(TICK_HZ)) {
    Some(f) => f,
    None => panic!("precise-pio: motion tick out of the filler's range"),
};

/// Cycles from the device tick the arm waits for to the machines' first
/// cycle: the spin's read of TIMERAWL, its compare and branch, and the
/// CTRL store (an estimate; the analyser test of the next slice measures
/// it). Common to every motor, so it shifts all steps alike.
const ARM_OFFSET: u32 = 6;

/// FUNCSEL of PIO0 (datasheet 2.19.2, Table 280: F6).
const FUNCSEL_PIO0: u8 = 6;

/// Bit per driven motor's state machine.
const SM_MASK: u8 = {
    let mut m = 0u8;
    let mut i = 0;
    while i < N {
        if board::MOTORS[i].available {
            m |= 1 << i;
        }
        i += 1;
    }
    m
};

/// Per motor: its DIR is active low (`board::MOTORS`, as a plain table).
const DIR_LOW: [bool; N] = {
    let mut d = [false; N];
    let mut i = 0;
    while i < N {
        d[i] = board::MOTORS[i].dir_low;
        i += 1;
    }
    d
};

/// Spins of the arm's wait for the next device tick (each at least a few
/// cycles: far more than one tick of 125 cycles).
const ARM_SPIN: u32 = 1_000;

/// Execute `instr` on state machine `sm` at once (3.5.7; also while it is
/// disabled, Table 377).
#[inline(always)]
fn exec(sm: usize, instr: u16) {
    pac::PIO0.sm(sm).instr().write(|w| w.set_instr(instr));
}

/// Boot, core 0, after `stepper::init` and before core 1 starts: load the
/// program, configure the machines (stopped), latch STEP low and DIR at
/// its SIO level, then move both pins to PIO0 (no edge). The token keeps
/// anything else from claiming PIO0.
pub fn init(_pio: embassy_rp::Peri<'static, embassy_rp::peripherals::PIO0>) {
    let pio = pac::PIO0;
    pio.ctrl().write(|_| {});
    for (i, w) in pr::PROGRAM.iter().enumerate() {
        pio.instr_mem(i).write(|r| r.set_instr_mem(*w));
    }
    let out = pac::SIO.gpio_out(0).value().read();
    for (m, d) in board::MOTORS.iter().enumerate() {
        if !d.available {
            continue;
        }
        let sm = pio.sm(m);
        sm.clkdiv().write(|w| {
            w.set_int(1);
            w.set_frac(0);
        });
        sm.execctrl().write(|w| {
            w.set_side_en(false);
            w.set_wrap_bottom(pr::WRAP_BOTTOM);
            w.set_wrap_top(pr::WRAP_TOP);
        });
        sm.shiftctrl().write(|w| {
            // Shift right, explicit `pull`s, the TX FIFO joined to 8 words.
            w.set_autopull(false);
            w.set_out_shiftdir(true);
            w.set_fjoin_tx(true);
        });
        sm.pinctrl().write(|w| {
            w.set_sideset_count(pr::SIDESET_COUNT);
            w.set_sideset_base(d.step);
            w.set_out_base(d.dir);
            w.set_out_count(1);
            w.set_set_base(d.step);
            w.set_set_count(1);
        });
        // STEP: an output of this machine, latch low (every executed
        // instruction carries `side 0`).
        exec(m, pr::EXEC_SET_PINDIRS_1);
        // DIR: latch at the level SIO drives, then an output.
        sm.pinctrl().modify(|w| w.set_set_base(d.dir));
        let high = out & (1u32 << d.dir) != 0;
        exec(
            m,
            if high {
                pr::EXEC_SET_PINS_1
            } else {
                pr::EXEC_SET_PINS_0
            },
        );
        exec(m, pr::EXEC_SET_PINDIRS_1);
        exec(m, pr::EXEC_JMP_TOP);
    }
    pio.ctrl().write(|w| {
        w.set_sm_restart(SM_MASK);
        w.set_clkdiv_restart(SM_MASK);
    });
    // The latches equal the SIO levels: the pins change hands without an
    // edge.
    for d in board::MOTORS.iter().filter(|d| d.available) {
        for pin in [d.step, d.dir] {
            pac::IO_BANK0
                .gpio(usize::from(pin))
                .ctrl()
                .write(|w| w.set_funcsel(FUNCSEL_PIO0));
        }
    }
}

/// The TX FIFOs of PIO0 as the encoder writes them.
struct Fifos;

impl TxFifo for Fifos {
    #[inline(always)]
    fn push(&mut self, m: usize, word: u32) {
        if m < pr::MAX_MOTORS {
            pac::PIO0.txf(m).write_value(word);
        }
    }
}

/// Core 1's SysTick current value (counts system cycles down from the
/// reload, one motion tick per period): the timing of this output's own
/// work for the bench statistics.
#[inline(always)]
fn cycles_now() -> u32 {
    cortex_m::peripheral::SYST::get_current()
}

/// Cycles from `a` to `b` (two [`cycles_now`] readings, less than one
/// period apart).
#[inline(always)]
fn cycles_between(a: u32, b: u32) -> u32 {
    let period = crate::motion::SYSTICK_RELOAD.wrapping_add(1);
    let d = a.wrapping_sub(b);
    if d as i32 >= 0 {
        d
    } else {
        d.wrapping_add(period)
    }
}

/// The output's state (the motion interrupt's half of the HAL).
/// `repr(C)`, the fields [`Steps::push`] reads first: they sit at small
/// offsets from `self`.
#[repr(C)]
pub struct Steps {
    /// The machines run (cycle 0 at device tick `t0`, plus `ARM_OFFSET`).
    t0: u32,
    /// Cycles of this output's own work in the current tick.
    work: u32,
    armed: bool,
    /// First sample above `MAX_STEPS_PER_TICK` since the last check
    /// (motor, steps), turned into a `Late` fault as the burst output's.
    overrun: Option<(u8, i32)>,
    filler: Filler<N>,
    enc: Encoder<N, CPT>,
    /// The motion tick's place on the SysTick grid, and this tick's
    /// scheduled time (fw-core's `tick_time`).
    grid: TickGrid,
    tick_at: u32,
    /// Overrunning ticks while moving (as the burst output's).
    pub overrun_mon: OverrunMonitor,
    /// TXSTALL flags seen (one per machine and tick).
    stalls: u32,
    /// TXOVER flags seen (never expected: the encoder counts room).
    txover: u32,
    /// Halts (lock-outs, `Shutdown` faults).
    halts: u32,
}

impl Steps {
    /// Not armed (the first motion tick arms).
    pub const fn new() -> Self {
        Self {
            enc: Encoder::new(),
            filler: FILLER,
            armed: false,
            t0: 0,
            grid: TickGrid::new(),
            tick_at: 0,
            overrun: None,
            overrun_mon: OverrunMonitor::new(),
            stalls: 0,
            txover: 0,
            halts: 0,
            work: 0,
        }
    }

    /// Device tick `t` as a cycle of the machines.
    #[inline(always)]
    fn cyc(&self, t: u32) -> u32 {
        t.wrapping_sub(self.t0)
            .wrapping_mul(CPT)
            .wrapping_sub(ARM_OFFSET)
    }

    /// This tick's scheduled time: its place on the SysTick grid
    /// ([`Steps::begin`]). fw-core decides against it which samples are
    /// due (`Clock::tick_time`).
    #[inline(always)]
    pub fn tick_at(&self) -> u32 {
        self.tick_at
    }

    /// The tick's start (core 1, before fw-core's tick; `start` the
    /// device tick the tick's body began at): the tick placed on the
    /// SysTick grid (`kiseki_fw_support::tick_grid`: anchored once on the
    /// first trigger, read from SysTick; then one period per tick, entry
    /// jitter never moves it); arm if not armed, else take the stall and
    /// overflow flags and the FIFO levels.
    #[inline(never)]
    pub fn begin(&mut self, start: u32) {
        let a = cycles_now();
        self.work = 0;
        // The period opaque: as a constant, the compiler executes the grid's
        // rare lost-tick division (a library call on the M0+) on every
        // tick, ahead of its branch.
        let period = core::hint::black_box(MOTION_TICK_TICKS);
        self.tick_at = self
            .grid
            .place(start, period, || {
                kiseki_fw_support::tick_grid::systick_trigger(
                    TickTimer::now_raw(),
                    crate::motion::SYSTICK_RELOAD,
                    cortex_m::peripheral::SYST::get_current(),
                    CPT,
                )
            })
            .at;
        if self.armed {
            let pio = pac::PIO0;
            let d = pio.fdebug().read().0;
            let stall = (d >> 24) as u8 & SM_MASK;
            let over = (d >> 16) as u8 & SM_MASK;
            if stall | over != 0 {
                pio.fdebug().write(|w| {
                    w.set_txstall(stall);
                    w.set_txover(over);
                });
                self.stalls = self.stalls.wrapping_add(stall.count_ones());
                self.txover = self.txover.wrapping_add(over.count_ones());
            }
            let lv = pio.flevel().read().0;
            self.enc
                .begin(core::array::from_fn(|m| (lv >> (8 * m)) & 0xF));
        } else {
            self.arm();
        }
        self.work = cycles_between(a, cycles_now());
    }

    /// The arm (module doc): the encoder's machines at cycle 0, a run
    /// without steps each up to the newest window's start (the tick's end
    /// fills the rest as on every tick), then the machines started
    /// together on the next device tick.
    #[inline(never)]
    fn arm(&mut self) {
        let pio = pac::PIO0;
        let pads = pac::SIO.gpio_in(0).read();
        self.enc.arm(core::array::from_fn(|m| {
            board::MOTORS
                .get(m)
                .is_some_and(|d| pads & (1u32 << d.dir) != 0)
        }));
        let now = TickTimer::now_raw();
        // At least one whole device tick to write the words.
        self.t0 = now.wrapping_add(2);
        let due = self.cyc(self.tick_at.wrapping_add(LEAD_TICKS * MOTION_TICK_TICKS));
        let now_c = self.cyc(now);
        for m in 0..N {
            if SM_MASK & (1 << m) != 0 {
                self.enc.fill(&mut Fifos, m, due, now_c);
            }
        }
        let mut n = 0;
        while (TickTimer::now_raw().wrapping_sub(self.t0) as i32) < 0 && n < ARM_SPIN {
            n += 1;
        }
        pio.ctrl().write(|w| {
            w.set_sm_enable(SM_MASK);
            w.set_clkdiv_restart(SM_MASK);
        });
        // Normally `t0` itself; a later tick (the spin cut short) moves
        // the origin with it: the words are lengths, so nothing else
        // changes.
        self.t0 = TickTimer::now_raw();
        self.armed = true;
    }

    /// A sample (fw-core's `step_timed`): its steps encoded and written.
    #[inline(never)]
    pub fn push(&mut self, motor: u8, steps: i32, at: u32, eval: &kiseki_motion_eval::Evaluator) {
        let a = cycles_now();
        self.push_inner(motor, steps, at, eval);
        self.work = self.work.wrapping_add(cycles_between(a, cycles_now()));
    }

    /// [`Steps::push`] without its timing.
    #[inline(always)]
    fn push_inner(&mut self, motor: u8, steps: i32, at: u32, eval: &kiseki_motion_eval::Evaluator) {
        let m = usize::from(motor);
        let bit = 1u8.checked_shl(u32::from(motor)).unwrap_or(0);
        if steps != 0 && m < N && SM_MASK & bit != 0 {
            let n = steps.unsigned_abs();
            if n > board::MAX_STEPS_PER_TICK && self.overrun.is_none() {
                self.overrun = Some((motor, steps));
            }
            let e = if self.armed {
                let (f, d1) = eval.chord_before_last();
                self.filler
                    .entry(m, steps, Chord::from_q55_in_limit(f, d1), at)
            } else {
                None
            };
            match e {
                Some(e) => {
                    let p = pr::place(&e, self.t0, ARM_OFFSET, CPT);
                    // `entry` keeps at most 0x7FFF steps: the rest
                    // cannot be played (far above any limit).
                    if n > p.n {
                        self.enc.not_written(n.wrapping_sub(p.n));
                    }
                    let level = (steps > 0) != DIR_LOW.get(m).copied().unwrap_or(false);
                    // The present cycle right before the encoder (the
                    // re-anchor's estimate counts from it).
                    let now = self.cyc(TickTimer::now_raw());
                    self.enc.sample(&mut Fifos, m, &p, level, now);
                }
                None => self.enc.not_written(n),
            }
        }
    }

    /// The tick's end (core 1, after fw-core's tick): every machine
    /// filled up to its horizon (module doc): `busy` has a bit per motor
    /// with a stream running or queued (fw-core's `motor_busy`), filled to
    /// the newest window's start; the others to its end.
    #[inline(never)]
    pub fn end(&mut self, busy: u8) {
        if !self.armed {
            return;
        }
        let a = cycles_now();
        let due = self.cyc(self.tick_at.wrapping_add(LEAD_TICKS * MOTION_TICK_TICKS));
        let due_idle = due.wrapping_add(MOTION_TICK_TICKS.wrapping_mul(CPT));
        for m in 0..N {
            if SM_MASK & (1 << m) != 0 {
                let to = if busy & (1 << m) != 0 { due } else { due_idle };
                // The present cycle per motor, right before its store.
                let now = self.cyc(TickTimer::now_raw());
                self.enc.fill(&mut Fifos, m, to, now);
            }
        }
        self.work = self.work.wrapping_add(cycles_between(a, cycles_now()));
    }

    /// Halt (module doc): machines stopped, STEP low, FIFOs emptied; the
    /// next tick arms again.
    #[inline(never)]
    pub fn halt(&mut self) {
        let pio = pac::PIO0;
        pio.ctrl().write(|_| {});
        for m in 0..N {
            if SM_MASK & (1 << m) != 0 {
                exec(m, pr::EXEC_JMP_TOP);
                let sm = pio.sm(m);
                sm.shiftctrl().modify(|w| w.set_fjoin_tx(false));
                sm.shiftctrl().modify(|w| w.set_fjoin_tx(true));
            }
        }
        pio.ctrl().write(|w| w.set_sm_restart(SM_MASK));
        pio.fdebug().write(|w| {
            w.set_txstall(SM_MASK);
            w.set_txover(SM_MASK);
        });
        if self.armed {
            self.halts = self.halts.wrapping_add(1);
        }
        self.armed = false;
    }

    /// Take the recorded step overrun.
    pub fn take_overrun(&mut self) -> Option<(u8, i32)> {
        self.overrun.take()
    }

    /// This tick's own work in cycles (0 when not armed).
    pub fn work(&self) -> Option<u32> {
        self.armed.then_some(self.work)
    }

    /// The counters for the `StepDma` page of the bench statistics (the
    /// page's fields, this output's meanings): `steps` written, `moved` by
    /// a pulse rule, `late` (counted per run), `dir_changes`, `lost` (not
    /// written: no FIFO room or not armed), `dropped` = TXOVER flags seen
    /// (never expected), `ahead_max` = most words one FIFO held,
    /// `gate_trips` = halts, `rearms` = stalled machines restarted by the
    /// encoder, `desyncs` = TXSTALL flags seen (one per machine and tick).
    pub fn counters(&self) -> StepCounters {
        let s = self.enc.stats();
        StepCounters {
            steps: s.steps,
            moved: s.moved,
            late: s.late,
            dir_changes: s.dir_changes,
            lost: s.lost,
            dropped: self.txover,
            ahead_max: s.fifo_max,
            gate_trips: self.halts,
            rearms: s.rearms,
            desyncs: self.stalls,
        }
    }
}
