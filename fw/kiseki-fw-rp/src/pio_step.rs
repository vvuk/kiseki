// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The run-word step output on PIO0 (`step-output "precise-pio"`, at most
//! four motors; `docs/rp2040.md` "Precise step output",
//! `docs/proposals/rp2040-pio-step-redesign.md`).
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
//!   then STEP and DIR moved to FUNCSEL PIO0: no edge. After this core
//!   0 writes no motor GPIO register, and on PIO0 only the driver line's
//!   own state machine (an image with a CAN link: `pio_line.rs`, its
//!   program and pin set up before [`init`]).
//! * `CTRL` holds the enable bits of both cores' machines: outside the
//!   terminal force this file changes its own machines' only, through
//!   `pio_ctrl` (atomic set and clear, no read and write back). The other
//!   registers it writes are its machines' own, or take a write per
//!   machine (`FDEBUG`: write 1 to clear); `FSTAT`, `FLEVEL` and
//!   `DBG_PADOUT` are read, and masked.
//! * When the output may run is `kiseki_fw_support::pio_gate`'s state
//!   machine (`Gate`: idle, armed, off; the force note), host-tested
//!   through boot, moves, lock-outs, both forces and a force racing the
//!   arm; this file does the register work it names ([`Machines`]).
//! * Arm (core 1, the first motion tick after boot or after a halt
//!   without a force): every TX FIFO drained by forced `pull noblock` and
//!   read back empty ([`drain`]), one run without steps per machine up to
//!   the evaluation horizon, then a spin (at most one device tick) for the
//!   system timer's next tick, the force note read again, and one CTRL
//!   write that enables the machines and restarts their clock dividers
//!   together (RP2040 datasheet 3.7, Table 377, printed p. 356): every
//!   machine's cycle 0 is the same system cycle, `ARM_OFFSET` cycles after
//!   that device tick.
//! * Each tick (core 1): the tick placed on the SysTick grid (its
//!   scheduled time is fw-core's `tick_time`, so a tick evaluates at most
//!   one sample per motor unless a trigger was lost or a stream arrived
//!   less than the lead before its start, then at most fw-core's
//!   catch-up of two); FDEBUG's TXSTALL and
//!   TXOVER read and cleared (counted), FLEVEL read (the encoder's room);
//!   each sample fw-core hands over is encoded and its words stored into
//!   the machine's TX FIFO (plain stores: no DMA, no lock, no critical
//!   section, no log), or, without room for all its words, waits in its
//!   motor's queue in RAM (`pio_run`, "Queue") until a later tick's first
//!   write to that motor; after fw-core's tick every machine is filled up to
//!   its horizon (`pio_run::Encoder::horizon`): for a motor with a stream
//!   (running, or queued: fw-core's `next_sample` gives a queued stream's
//!   start) its next sample's instant less one DIR setup, so samples
//!   without steps keep the whole margin, but never past the newest
//!   window's end (the scheduled time plus the lead plus one period),
//!   which is where a motor without one is filled to: its next stream
//!   reaches fw-core through a later tick's intake.
//! * Halt (fw-core's `discard_steps`: a lock-out or a `Shutdown` fault;
//!   and the first tick after a force; only while armed): exact
//!   ([`Steps::halt`]): the machines stopped in one CTRL write, after a
//!   settle each machine's address, FIFO level, STEP level and Y read,
//!   the steps written and not emitted counted from them and dropped
//!   (`dropped`), a pulse in progress held to its full width, then STEP
//!   low and the machines restarted; the next tick arms again unless a
//!   force is noted.
//! * Forces (`safe.rs`, either core): both note the force (`FORCE`);
//!   core 1 then halts exactly at its next tick and never arms again, so
//!   a step handed over afterwards is lost and latches `InternalError`
//!   (`motion.rs`). The terminal force's pad overrides drive STEP low
//!   whatever PIO0 does, and it stops the machines; the recoverable force
//!   leaves STEP on PIO0 ([`force_recoverable`]). The boot's safe levels
//!   (`safe::after_init`) are not a force and leave the output armable.
//!
//! **Motor groups** (`cfg(motor_groups)`, an image built with
//! `motor-groups`; `kiseki_fw_support::pio_group`): a joined group's
//! sample (the leader's, fw-core hands no other) is placed and encoded
//! once on the leader's track and every word goes into each member's TX
//! FIFO too (an R word's DIR bit flipped for a member whose DIR level is
//! the leader's opposite); the members' tracks then mirror the leader's,
//! so each member's machine plays the leader's runs at the same cycles,
//! its dead-man is the leader's and the exact halt counts it from its own
//! record. A join (fw-core's intake on core 1, every motor idle) first
//! pads every member onto one cursor with runs without steps at the
//! group's DIR levels (refused `Busy` if a FIFO has no room or a sample
//! waits); not armed, the next arm pads them before its first fill. A
//! split writes nothing. Only core 1 runs any of it: no lock.
//!
//! The entry points are out of line: inlined into the SysTick handler, the
//! compiler laid out a jump table whose target it spilled to the stack,
//! which `fw/check-rp-ram.sh` cannot follow (as `motion.rs`'s
//! `note_stats`).
//!
//! The dead-man is the FIFO drain: a machine whose words run out stalls at
//! a `pull` with STEP low. A tick's newest window ends three periods
//! (300 us) after its scheduled time, which is at or before its entry.
//! Runs without steps end [`pr::FIRST_EDGE`] cycles before their horizon,
//! which is never past that instant (`Encoder::horizon`: a motor without
//! a stream and one whose stream is queued for later are filled to it, a
//! running stream to its next sample less a DIR setup, no later). A run
//! with steps has its last rising edge within its sample's window (plus
//! the rounding, 13 cycles) unless a rule moved it: a stall's re-anchor,
//! a late store or a stream that reached fw-core inside the lead moves a
//! run whole, and the delay carries into the following runs of a dense
//! stream until a gap. The encoder writes no run whose last step would
//! come more than `pio_run::LATE_LIMIT_US` (500 us) after the tick's
//! newest window's end (`Encoder::deadline`; counted lost:
//! `InternalError`). So once core 1 stops writing, every machine's last
//! rising edge comes at most 300 + 500 = 800 us plus a few us (rounding,
//! a DIR setup, the re-anchor's estimate) after the last tick's
//! scheduled time, STEP falls 512 ns later and the machine stalls there;
//! with ticks on time and streams with their full lead it is 300 us plus
//! about 3 us (`pio_run` tests `dead_man_last_edge_bound` and
//! `dead_man_bound_with_late_ticks_and_streams_inside_the_lead`). Words
//! the encoder never writes (16-bit `S` and `I`) could hold a machine up
//! to 2 132 039 cycles (17 ms) per run, about 85 ms for the OSR and the
//! FIFO's 8 words.
//! ENABLE stays on SIO: written only by `stepper::set_enabled` on the
//! host's request (never active in a `bench-stream` image) and driven
//! inactive by the forces' safe levels. A lock-out or a `Shutdown` fault
//! halts the output exactly (fw-core's `discard_steps`) before it releases
//! the drivers; an ordinary stop lets the FIFOs play out (at most the
//! dead-man's bound) with the drivers holding.

use crate::board;
use crate::hal::{TICK_HZ, TickTimer};
use crate::motion::MOTION_TICK_TICKS;
use crate::pio_ctrl;
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_rp::pac;
use kiseki_fw_support::pio_gate::{ForceNote, Gate, LostWatch, Machines, ctrl};
use kiseki_fw_support::pio_run::{self as pr, Encoder, TxFifo};
use kiseki_fw_support::step::OverrunMonitor;
use kiseki_fw_support::step_interval::{Chord, Filler, LEAD_TICKS};
use kiseki_fw_support::tick_grid::TickGrid;
#[cfg(feature = "bench-stream")]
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
const FILLER: Filler<N> = match Filler::new(MOTION_TICK_TICKS) {
    Some(f) => f,
    None => panic!("precise-pio: motion tick out of the filler's range"),
};

/// Cycles from the device tick the arm waits for to the machines' first
/// cycle (an estimate; the analyser test of the next slice measures it).
/// The spin's read of TIMERAWL, its compare and branch, the force note's
/// second read and its branch, and the CTRL store come to about 20 to 28
/// cycles in the bench image, not this 6: a common shift of every motor's
/// steps by a fraction of a microsecond, not a safety matter.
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

// The driver line's machine is not a motor's, on either block.
const _: () = assert!(
    !cfg!(all(driver_line, link_can)) || SM_MASK & (1 << kiseki_fw_support::pio_line::SM) == 0
);

/// The driver line's pin when it is on PIO0 too (`pio_line.rs`), as a mask.
const LINE_PIN: u32 = {
    #[cfg(all(driver_line, link_can))]
    {
        1 << board::DRIVER_LINE
    }
    #[cfg(not(all(driver_line, link_can)))]
    {
        0
    }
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

/// Bit per motor whose DIR is active low (a motor group image's flips).
#[cfg(motor_groups)]
const DIR_LOW_MASK: u8 = {
    let mut d = 0u8;
    let mut i = 0;
    while i < N {
        if DIR_LOW[i] {
            d |= 1 << i;
        }
        i += 1;
    }
    d
};

/// STEP pins of the driven motors (bit per GPIO).
#[cfg(feature = "bench-stream")]
const STEP_PINS: u32 = {
    let mut m = 0u32;
    let mut i = 0;
    while i < N {
        if board::MOTORS[i].available {
            m |= 1 << board::MOTORS[i].step;
        }
        i += 1;
    }
    m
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
///
/// The boot check (`kiseki_fw_support::pio_gate::boot`, the decisions
/// host-tested there; `kiseki_proto::boot_check::STEP_OUTPUT`): before the
/// set-up, no fault force noted (the boot's safe levels are not one) and
/// every driven STEP pin low on its pad, else the set-up does not run;
/// after it, every driven STEP pin low on its pad and in PIO0's latch
/// (`DBG_PADOUT`), exactly the driven STEP and DIR pins and the driver
/// line's, where it is on PIO0, on PIO0 (`FUNCSEL`), and every driver ENABLE pin still on SIO with its output
/// and output enable as before. `Err` locks the device out with its link
/// up, and the caller then keeps the gate `Off` ([`Steps::refuse`]): the
/// machines are never armed.
pub fn init(
    pio: embassy_rp::Peri<'static, embassy_rp::peripherals::PIO0>,
) -> Result<(), kiseki_fw_support::boot_check::Fail> {
    use kiseki_fw_support::boot_check::Fail;
    use kiseki_fw_support::pio_gate::{BootAfter, BootBefore, check_after, check_before};
    use kiseki_proto::boot_check::STEP_OUTPUT;
    let fail = |v: u32| {
        use kiseki_fw_support::pio_gate::boot;
        let why = match v & 0xFF {
            boot::FORCE => "precise-pio: a fault force noted before the step output was set up",
            boot::STEP_HIGH_BEFORE => "precise-pio: a STEP pin high before its hand-over to PIO0",
            boot::STEP_HIGH_AFTER => "precise-pio: a STEP pin high after its hand-over to PIO0",
            boot::PIO0_PINS => {
                "precise-pio: PIO0 does not own exactly the STEP, DIR and driver line pins"
            }
            _ => "precise-pio: a driver ENABLE pin off SIO or changed by the set-up",
        };
        Fail::new(STEP_OUTPUT, v, why)
    };
    let bit = |pin: u8| 1u32.checked_shl(u32::from(pin)).unwrap_or(0);
    let driven = || board::MOTORS.iter().filter(|d| d.available);
    let step_pins = driven().fold(0u32, |m, d| m | bit(d.step));
    let step_dir = driven().fold(0u32, |m, d| m | bit(d.step) | bit(d.dir));
    let enable_pins = driven().fold(0u32, |m, d| m | bit(d.enable)) & 0x3FFF_FFFF;
    let enables = || {
        let out = pac::SIO.gpio_out(0).value().read();
        let oe = pac::SIO.gpio_oe(0).value().read();
        (out & enable_pins, oe & enable_pins)
    };
    check_before(&BootBefore {
        force_noted: FORCE.noted(),
        step_high: pac::SIO.gpio_in(0).read() & step_pins,
    })
    .map_err(fail)?;
    let before = enables();
    setup(pio);
    cortex_m::asm::delay(pr::HALT_SETTLE);
    let funcsel = |f: u8| {
        (0..30usize).fold(0u32, |m, n| {
            let on = pac::IO_BANK0.gpio(n).ctrl().read().funcsel() == f;
            m | u32::from(on) << n
        })
    };
    let after = enables();
    check_after(
        &BootAfter {
            step_high: (pac::PIO0.dbg_padout().read() | pac::SIO.gpio_in(0).read()) & step_pins,
            pio0: funcsel(FUNCSEL_PIO0),
            enable_not_sio: enable_pins & !funcsel(crate::safe::FUNCSEL_SIO),
            enable_changed: (after.0 ^ before.0) | (after.1 ^ before.1),
        },
        step_dir | LINE_PIN,
    )
    .map_err(fail)
}

/// [`init`]'s register work.
fn setup(_pio: embassy_rp::Peri<'static, embassy_rp::peripherals::PIO0>) {
    let pio = pac::PIO0;
    pio_ctrl::clear(pio, ctrl::enable(SM_MASK));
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
    pio_ctrl::set(pio, ctrl::restart(SM_MASK) | ctrl::clkdiv_restart(SM_MASK));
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
    #[cfg(step_mirror)]
    mirrors();
}

/// FUNCSEL of PIO1 (datasheet 2.19.2, Table 280: F7).
#[cfg(step_mirror)]
const FUNCSEL_PIO1: u8 = 7;

/// PIO1's first mirror state machine: SM0 is the LED chain's.
#[cfg(step_mirror)]
const MIRROR_SM0: usize = 1;

/// The analyser mirrors (`step-mirror`, core 0, boot, after the pins
/// moved to PIO0): each (pad, mirror pin) pair on its own PIO1 state
/// machine from [`MIRROR_SM0`] on, running `pio_run::MIRROR` (`mov pins,
/// pins`, `IN_BASE` the pad, `OUT_BASE` the mirror pin), so the mirror
/// follows the pad 3 to 4 cycles late with no CPU (`build.rs` refuses
/// more pairs than free state machines). The mirror pin's PIO1 latch is
/// set to its SIO level before it moves to PIO1: no edge. The motion-tick
/// marker stays on SIO (`stepper::toggle_marker`).
#[cfg(step_mirror)]
fn mirrors() {
    let p1 = pac::PIO1;
    p1.instr_mem(usize::from(pr::MIRROR_AT))
        .write(|r| r.set_instr_mem(pr::MIRROR));
    let out = pac::SIO.gpio_out(0).value().read();
    let mut sm = MIRROR_SM0;
    let mut mask = 0u8;
    let dirs = board::MOTORS
        .iter()
        .zip(board::DIR_MIRROR.iter())
        .filter(|(_, b)| **b != 0)
        .map(|(d, b)| (d.dir, b.trailing_zeros() as u8));
    for (pad, pin) in board::MIRROR_PAIRS.iter().copied().chain(dirs) {
        if sm >= 4 {
            break;
        }
        let m = p1.sm(sm);
        m.clkdiv().write(|w| {
            w.set_int(1);
            w.set_frac(0);
        });
        m.execctrl().write(|w| {
            w.set_side_en(false);
            w.set_wrap_bottom(pr::MIRROR_AT);
            w.set_wrap_top(pr::MIRROR_AT);
        });
        m.shiftctrl().write(|_| {});
        m.pinctrl().write(|w| {
            w.set_sideset_count(0);
            w.set_in_base(pad);
            w.set_out_base(pin);
            w.set_out_count(1);
            w.set_set_base(pin);
            w.set_set_count(1);
        });
        let ins = |i: u16| m.instr().write(|w| w.set_instr(i));
        ins(if out & (1u32 << pin) != 0 {
            pr::EXEC_SET_PINS_1
        } else {
            pr::EXEC_SET_PINS_0
        });
        ins(pr::EXEC_SET_PINDIRS_1);
        // `jmp MIRROR_AT` (JMP 000, always: the address alone).
        ins(u16::from(pr::MIRROR_AT));
        pac::IO_BANK0
            .gpio(usize::from(pin))
            .ctrl()
            .write(|w| w.set_funcsel(FUNCSEL_PIO1));
        mask |= 1 << sm;
        sm += 1;
    }
    pio_ctrl::set(
        p1,
        ctrl::restart(mask) | ctrl::clkdiv_restart(mask) | ctrl::enable(mask),
    );
}

/// Halts whose count was unknown since boot ([`Steps::halt`], core 1
/// writes; core 0 reads it for the bench page: a counter, relaxed).
static HALT_UNKNOWN: AtomicU32 = AtomicU32::new(0);

/// Halts whose count was unknown since boot (the bench page).
#[cfg(feature = "bench-stream")]
pub fn halt_unknown() -> u32 {
    HALT_UNKNOWN.load(Ordering::Relaxed)
}

/// Set by either fault force, from either core (one byte store): core
/// 1's next tick halts the machines exactly and never arms them again
/// (`kiseki_fw_support::pio_gate`). The boot's safe levels do not set it.
static FORCE: ForceNote = ForceNote::new();

/// A fault force was noted since reset (the bench self-test's boot check
/// and [`init`]'s).
#[cfg(feature = "bench-stream")]
pub fn force_noted() -> bool {
    FORCE.noted()
}

/// Bench images: the figures `ks-device halt-test --during-motion` reads
/// (`tick_stats.rs`). Core 1 writes them when serving a snapshot
/// ([`Steps::counters`]), core 0 reads them after the snapshot is
/// served: counters, relaxed, one writer each.
#[cfg(feature = "bench-stream")]
pub mod bench {
    use core::sync::atomic::{AtomicU32, Ordering};

    /// Motor 0's steps dropped by halts since boot, signed as its
    /// position (two's complement).
    pub static DROPPED0: AtomicU32 = AtomicU32::new(0);
    /// Most samples one motor had waiting for FIFO room since boot.
    pub static QUEUE_MAX: AtomicU32 = AtomicU32::new(0);
    /// The host asked for a lock-out during motion (core 0 writes:
    /// `pio_gate::Knock`).
    pub static REQUESTED: AtomicU32 = AtomicU32::new(0);
    /// Core 1 raised it (`pio_gate::Provoke`).
    pub static FIRED: AtomicU32 = AtomicU32::new(0);

    /// See [`DROPPED0`].
    pub fn get(a: &AtomicU32) -> u32 {
        a.load(Ordering::Relaxed)
    }
    /// See [`DROPPED0`].
    pub fn set(a: &AtomicU32, v: u32) {
        a.store(v, Ordering::Relaxed);
    }
}

/// The recoverable force's part (`safe::force_recoverable`, either core):
/// note the force. STEP and DIR stay on PIO0: the dead-man has already
/// stalled every machine with STEP low when stall layer 2 forces (it
/// waits at least 100 ms without a tick; the FIFOs drain within 800 us of
/// encoder words, 85 ms of any words), and core 1's own forces (the
/// guard, a refused tick) are followed by its exact halt. A force that
/// lands inside an arm, after its second read of the note and before its
/// enable, is bounded as `kiseki_fw_support::pio_gate`'s module doc says
/// (no step unless the next tick is about 100 us late; at most the
/// dead-man's 800 us if core 1 stops). ENABLE, on SIO, is forced inactive
/// by the caller. Moving the pins would be a read-modify-write of
/// `GPIOn_CTRL` that could race the other core's terminal force.
#[inline(always)]
pub fn force_recoverable() {
    FORCE.note();
}

/// The terminal force's part (`safe::force_terminal`, either core, after
/// the pad overrides, which drive STEP low whatever PIO0 does: 2.19.6.1,
/// Table 286): note the force and stop every machine of the block, the
/// driver line's too (one plain `CTRL` store of 0).
/// Core 1 could enable them again only in an arm it began before the note;
/// the panic path forces again once core 1 is held in reset.
#[inline(always)]
pub fn force_terminal() {
    FORCE.note();
    pac::PIO0.ctrl().write(|_| {});
}

/// The arm's first step (and the self-test's): every driven machine's TX
/// FIFO emptied by [`pr::FIFO`] forced `pull noblock` (STEP stays low: a
/// stopped machine, at `top` after a halt or `init`), any word in an RX
/// FIFO read away, then, after the settle, `true` when every TX FIFO and
/// RX FIFO reads empty (`FSTAT`, RP2040 datasheet 3.7, Table 378, printed
/// p. 357). Nothing relies on a change of `FJOIN_TX` flushing them.
pub(crate) fn drain() -> bool {
    let pio = pac::PIO0;
    for m in 0..N {
        if SM_MASK & (1 << m) == 0 {
            continue;
        }
        for _ in 0..pr::FIFO {
            exec(m, pr::EXEC_PULL_NOBLOCK);
        }
        for _ in 0..4 {
            if pio.fstat().read().rxempty() & (1 << m) != 0 {
                break;
            }
            let _ = pio.rxf(m).read();
        }
    }
    cortex_m::asm::delay(pr::HALT_SETTLE);
    // The bench read 4 TXSTALL flags at the first armed tick after every
    // boot until this clear, and none since it. Which step sets them is
    // not established: the datasheet sets TXSTALL for a blocking `pull`
    // (3.7, Table 379), and these forced `pull`s do not block. Cleared
    // here, while the machines are stopped, so the flags an armed tick
    // reads are the running machines' own.
    pio.fdebug().write(|w| {
        w.set_txstall(SM_MASK);
        w.set_txover(SM_MASK);
        w.set_rxunder(SM_MASK);
    });
    let f = pio.fstat().read();
    f.txempty() & SM_MASK == SM_MASK && f.rxempty() & SM_MASK == SM_MASK
}

/// The halt's self-test (bench images: core 0, boot).
#[cfg(feature = "bench-stream")]
#[path = "pio_halt_test.rs"]
pub mod halt_test;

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
/// Without the bench statistics 0: nothing reads the work's timing.
#[inline(always)]
fn cycles_now() -> u32 {
    #[cfg(feature = "bench-stream")]
    {
        cortex_m::peripheral::SYST::get_current()
    }
    #[cfg(not(feature = "bench-stream"))]
    {
        0
    }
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
    /// Idle, armed or off (`kiseki_fw_support::pio_gate`).
    gate: Gate,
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
    /// Halts (lock-outs, `Shutdown` faults, forces) with the output armed.
    halts: u32,
    /// Steps dropped by halts (written, not emitted), and per motor signed.
    dropped: u32,
    dropped_motor: [i32; N],
    /// Halted machines whose count was unknown (Y not read: the RX FIFO
    /// not holding exactly the forced `push`'s word).
    unknown: u32,
    /// The losses as of the last [`Steps::take_lost`].
    lost_watch: LostWatch,
    /// The encoder's overdue runs as of the last [`Steps::take_lost`], and
    /// the last one seen since then not yet taken ([`Steps::take_overdue`]).
    overdue_seen: u32,
    overdue_late: Option<(u8, u32)>,
    /// The grouping (`cfg(motor_groups)`).
    #[cfg(motor_groups)]
    groups: kiseki_fw_support::pio_group::PioGroups,
    /// Bench: `SMx_ADDR` values seen at halts (bit per address), and
    /// those seen with the STEP level high (`DBG_PADOUT`).
    #[cfg(feature = "bench-stream")]
    seen_addr: u32,
    #[cfg(feature = "bench-stream")]
    seen_high: u32,
    /// Bench: halts whose STEP level read (`DBG_PADOUT` after the settle)
    /// differed from a second read after another settle or from the pad
    /// (SIO `GPIO_IN`), on a driven motor's STEP.
    #[cfg(feature = "bench-stream")]
    level_bad: u32,
}

impl Steps {
    /// Not armed (the first motion tick arms).
    pub const fn new() -> Self {
        Self {
            enc: Encoder::new(),
            filler: FILLER,
            gate: Gate::new(),
            t0: 0,
            grid: TickGrid::new(),
            tick_at: 0,
            overrun: None,
            overrun_mon: OverrunMonitor::new(),
            stalls: 0,
            txover: 0,
            halts: 0,
            dropped: 0,
            dropped_motor: [0; N],
            unknown: 0,
            lost_watch: LostWatch::new(),
            overdue_seen: 0,
            overdue_late: None,
            work: 0,
            #[cfg(motor_groups)]
            groups: kiseki_fw_support::pio_group::PioGroups::new(
                board::MOTOR_GROUPS,
                board::GROUP_LIMITS,
                DIR_LOW_MASK,
            ),
            #[cfg(feature = "bench-stream")]
            seen_addr: 0,
            #[cfg(feature = "bench-stream")]
            seen_high: 0,
            #[cfg(feature = "bench-stream")]
            level_bad: 0,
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
    /// jitter never moves it); then the gate's decision
    /// (`kiseki_fw_support::pio_gate::Gate::begin`): arm, the stall and
    /// overflow flags and the FIFO levels, the exact halt after a force,
    /// or nothing.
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
        let mut gate = self.gate;
        gate.begin(&FORCE, self);
        self.gate = gate;
        // No run past the newest window's end plus the late limit (the
        // dead-man's bound), from this tick's samples on; after the gate,
        // whose arm moves the machines' cycle origin (`t0`).
        let newest = self
            .tick_at
            .wrapping_add((LEAD_TICKS + 1) * MOTION_TICK_TICKS);
        self.enc.deadline(self.cyc(newest));
        self.work = cycles_between(a, cycles_now());
    }

    /// fw-core's discard (a lock-out or a `Shutdown` fault): the exact halt
    /// if the machines run (`Gate::discard`).
    pub fn discard(&mut self) {
        let mut gate = self.gate;
        gate.discard(&FORCE, self);
        self.gate = gate;
    }

    /// An armed tick's start: the stall and overflow flags (counted,
    /// cleared) and the FIFO levels (the encoder's room).
    #[inline(always)]
    fn tick_levels(&mut self) {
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
        // A joined leader's room: the least of its group's FIFOs.
        #[cfg(motor_groups)]
        self.groups.after_begin(&mut self.enc);
    }

    /// The arm's words (module doc; after [`drain`]): the encoder's
    /// machines at cycle 0, a run without steps each up to the newest
    /// window's start (the tick's end fills the rest as on every tick),
    /// then the wait for the device tick the machines start on.
    #[inline(always)]
    fn prepare(&mut self) {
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
        #[cfg(not(motor_groups))]
        for m in 0..N {
            if SM_MASK & (1 << m) != 0 {
                self.enc.fill(&mut Fifos, m, due, now_c);
            }
        }
        // Every joined group padded onto one cursor first, then each
        // schedule filled through the fan-out.
        #[cfg(motor_groups)]
        {
            self.groups.after_arm(&mut self.enc, &mut Fifos, now_c);
            let fol = self.groups.all_followers();
            for m in 0..N {
                if SM_MASK & !fol & (1 << m) != 0 {
                    let since = self.enc.wr(m);
                    self.enc
                        .fill(&mut self.groups.fan_out(&mut Fifos), m, due, now_c);
                    self.groups.sync(&mut self.enc, m, since);
                }
            }
        }
        let mut n = 0;
        while (TickTimer::now_raw().wrapping_sub(self.t0) as i32) < 0 && n < ARM_SPIN {
            n += 1;
        }
    }

    /// The arm's last step (the gate has read the note again just before):
    /// every machine enabled, their dividers restarted together.
    #[inline(always)]
    fn enable(&mut self) {
        pio_ctrl::set(
            pac::PIO0,
            ctrl::enable(SM_MASK) | ctrl::clkdiv_restart(SM_MASK),
        );
        // Normally `t0` itself; a later tick (the spin cut short) moves
        // the origin with it: the words are lengths, so nothing else
        // changes.
        self.t0 = TickTimer::now_raw();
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
            #[cfg(not(motor_groups))]
            if n > board::MAX_STEPS_PER_TICK && self.overrun.is_none() {
                self.overrun = Some((motor, steps));
            }
            // The limit of the grouping in force (a joined group's leader
            // carries every member's steps).
            #[cfg(motor_groups)]
            if n > u32::from(self.groups.limit()) && self.overrun.is_none() {
                self.overrun = Some((motor, steps));
            }
            // A joined member never gets a sample of its own (fw-core):
            // one could not reach its machine, counted lost.
            #[cfg(motor_groups)]
            if self.groups.is_follower(m) {
                self.enc.not_written(n);
                return;
            }
            let e = if self.gate.writable() {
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
                    #[cfg(not(motor_groups))]
                    self.enc.sample(&mut Fifos, m, &p, level, now);
                    #[cfg(motor_groups)]
                    {
                        let since = self.enc.wr(m);
                        self.enc
                            .sample(&mut self.groups.fan_out(&mut Fifos), m, &p, level, now);
                        self.groups.sync(&mut self.enc, m, since);
                    }
                }
                None => self.enc.not_written(n),
            }
        }
    }

    /// The tick's end (core 1, after fw-core's tick): every machine
    /// filled up to its horizon (`Encoder::horizon`, from fw-core's
    /// `next_sample` (`next`) and `motor_busy` (`busy`)): a motor with a
    /// stream to its next sample's instant less a DIR setup, but never
    /// past the newest window's end, which is where a motor without one
    /// is filled to.
    /// `next(m)` and `busy(m)` are fw-core's accessors, read per motor
    /// right before its fill; `busy` only for a motor without a next
    /// sample (the horizon ignores it otherwise).
    #[inline(never)]
    pub fn end(&mut self, next: impl Fn(u8) -> Option<u32>, busy: impl Fn(u8) -> bool) {
        if !self.gate.writable() {
            return;
        }
        let a = cycles_now();
        let due = self.cyc(self.tick_at.wrapping_add(LEAD_TICKS * MOTION_TICK_TICKS));
        let due_idle = due.wrapping_add(MOTION_TICK_TICKS.wrapping_mul(CPT));
        let t0 = self.t0;
        let cyc = move |t: u32| {
            t.wrapping_sub(t0)
                .wrapping_mul(CPT)
                .wrapping_sub(ARM_OFFSET)
        };
        // Every horizon first (fw-core's accessors read before any fill).
        let mut to = [0u32; N];
        for (m, slot) in to.iter_mut().enumerate() {
            let i = m as u8;
            let nx = next(i);
            *slot = Encoder::<N, CPT>::horizon(nx.map(cyc), nx.is_none() && busy(i), due, due_idle);
        }
        // The present cycle per motor, right before its store.
        #[cfg(not(motor_groups))]
        self.enc
            .fill_each(&mut Fifos, SM_MASK, &to, move || cyc(TickTimer::now_raw()));
        // Each schedule through the fan-out, its members mirrored after.
        #[cfg(motor_groups)]
        {
            let since: [u8; N] = core::array::from_fn(|m| self.enc.wr(m));
            let mask = SM_MASK & !self.groups.all_followers();
            self.enc
                .fill_each(&mut self.groups.fan_out(&mut Fifos), mask, &to, move || {
                    cyc(TickTimer::now_raw())
                });
            for (m, s) in since.iter().enumerate() {
                if mask & (1 << m) != 0 {
                    self.groups.sync(&mut self.enc, m, *s);
                }
            }
        }
        self.work = self.work.wrapping_add(cycles_between(a, cycles_now()));
    }

    /// The exact halt (the gate's: fw-core's `discard_steps`, a lock-out
    /// or a `Shutdown` fault; and the first tick after a force). One
    /// `CTRL` write stops every step machine in the same cycle; after the
    /// settle (`pr::HALT_SETTLE`: the stop and the last pin write through
    /// their register stages) per machine its address, TX level, STEP
    /// level (`DBG_PADOUT`) and Y (forced `mov isr, y` and `push`, STEP
    /// kept at its level, into the RX FIFO that clearing `FJOIN_TX` gives
    /// back) go to `Encoder::unplayed`, which counts the steps written and
    /// not emitted exactly (`kiseki_fw_support::pio_run`, "Halt"). A pulse
    /// left high is held at least `HIGH` cycles (512 ns) more, then `jmp 0
    /// side 0` drives STEP low on each: a step counted emitted is a whole
    /// pulse, never a runt. The machines are restarted (their internal
    /// state cleared, 3.7); the next arm drains the FIFOs ([`drain`]). The
    /// dropped steps are counted (`dropped`, and signed per motor in
    /// `dropped_motor`). DIR keeps its level.
    #[inline(never)]
    pub fn halt(&mut self) {
        let pio = pac::PIO0;
        pio_ctrl::clear(pio, ctrl::enable(SM_MASK));
        cortex_m::asm::delay(pr::HALT_SETTLE);
        let lv = pio.flevel().read().0;
        let pad = pio.dbg_padout().read();
        #[cfg(feature = "bench-stream")]
        self.check_level(pad);
        let mut hold = false;
        for m in 0..N {
            let Some(d) = board::MOTORS.get(m) else {
                continue;
            };
            if SM_MASK & (1 << m) == 0 {
                continue;
            }
            let high = pad & (1u32 << d.step) != 0;
            hold |= high;
            let sm = pio.sm(m);
            let addr = sm.addr().read().addr();
            sm.shiftctrl().modify(|w| w.set_fjoin_tx(false));
            exec(m, pr::with_side(pr::EXEC_MOV_ISR_Y, high));
            exec(m, pr::with_side(pr::EXEC_PUSH, high));
            // The settle again: a read by the very next load after the
            // `push` shows the RX level from before it (on the part: 0).
            cortex_m::asm::delay(pr::HALT_SETTLE);
            // Y only from an RX FIFO holding exactly the `push`'s word
            // (FLEVEL, RP2040 datasheet 3.7, Table 380, printed p. 358):
            // empty, the `push` did not land; more, a word was there
            // before. Otherwise the run in progress is counted unknown
            // (`take_lost` then latches `InternalError`), the FIFO read
            // away.
            let rx = (pio.flevel().read().0 >> (8 * m + 4)) & 0xF;
            let y = if rx == 1 {
                Some(pio.rxf(m).read())
            } else {
                for _ in 0..rx.min(4) {
                    let _ = pio.rxf(m).read();
                }
                None
            };
            let u = self.enc.unplayed(
                m,
                &pr::Stopped {
                    addr,
                    fifo: (lv >> (8 * m)) & 0xF,
                    y,
                    step_high: high,
                },
            );
            self.dropped = self.dropped.wrapping_add(u.total());
            if u.unknown != 0 {
                self.unknown = self.unknown.wrapping_add(1);
                // One writer (core 1; core 0's boot self-test before it
                // starts): a load and a store, no read-modify-write.
                let all = HALT_UNKNOWN.load(Ordering::Relaxed);
                HALT_UNKNOWN.store(all.wrapping_add(1), Ordering::Relaxed);
            }
            #[cfg(feature = "bench-stream")]
            {
                self.seen_addr |= 1 << (addr & 31);
                if high {
                    self.seen_high |= 1 << (addr & 31);
                }
            }
            if let Some(c) = self.dropped_motor.get_mut(m) {
                *c = c.wrapping_add(u.signed(d.dir_low));
            }
        }
        if hold {
            // At least `HALT_HOLD` cycles, which is at least `HIGH`
            // (`delay` waits at least the cycles it is given).
            cortex_m::asm::delay(pr::HALT_HOLD);
        }
        for m in 0..N {
            if SM_MASK & (1 << m) != 0 {
                exec(m, pr::EXEC_JMP_TOP);
                pio.sm(m).shiftctrl().modify(|w| w.set_fjoin_tx(true));
            }
        }
        pio_ctrl::set(pio, ctrl::restart(SM_MASK));
        pio.fdebug().write(|w| {
            w.set_txstall(SM_MASK);
            w.set_txover(SM_MASK);
            w.set_rxunder(SM_MASK);
        });
        self.halts = self.halts.wrapping_add(1);
    }

    /// Bench: the halt's STEP level read (`pad`) against a second read
    /// after another settle and against the pads themselves (SIO
    /// `GPIO_IN`, through its synchroniser): any difference on a driven
    /// motor's STEP is counted (`level_bad`; the self-test wants none).
    /// After a terminal force the pads are overridden low, so a motion
    /// halt then may count one: only the self-test's own halts are judged.
    #[cfg(feature = "bench-stream")]
    #[inline(always)]
    fn check_level(&mut self, pad: u32) {
        cortex_m::asm::delay(pr::HALT_SETTLE);
        let late = pac::PIO0.dbg_padout().read();
        let pins = pac::SIO.gpio_in(0).read();
        if ((pad ^ late) | (pad ^ pins)) & STEP_PINS != 0 {
            self.level_bad = self.level_bad.wrapping_add(1);
        }
    }

    /// Bench: see [`Steps::check_level`].
    #[cfg(feature = "bench-stream")]
    pub(crate) fn level_bad(&self) -> u32 {
        self.level_bad
    }

    /// Steps lost since the last call (not written: a sample finding its
    /// motor's queue of waiting samples full, a run past the late limit,
    /// or the output stopped by a force; or a TXOVER, which loses a word, or a
    /// halt whose count is unknown: both counted as 0xFFFF, "not known").
    /// `Some` latches `InternalError` (`motion.rs`).
    pub fn take_lost(&mut self) -> Option<u32> {
        let (lost, overdue) = self.enc.lost_overdue();
        // Overdue runs since the last call: `Late` (`motion.rs`).
        if overdue != self.overdue_seen {
            self.overdue_seen = overdue;
            let (m, past) = self.enc.overdue();
            // Cycles to microseconds without a division (no library call
            // on core 1). `past` is usually below the late limit (62 500
            // cycles) but can exceed it (its window older than the
            // newest); the clamp at 2^20 keeps the product in 32 bits.
            const PER_CYCLE: u32 = (1 << 16) / CPT;
            let us = past.min(1 << 20).wrapping_mul(PER_CYCLE) >> 16;
            self.overdue_late = Some((m, us));
        }
        self.lost_watch.take(lost, self.txover, self.unknown)
    }

    /// Take the last overdue run since the last call, if any (motor, how
    /// many microseconds its last step came after its window's end):
    /// `motion.rs` raises `Late` (`StopMotion`) for it, so motion stops
    /// through the ordinary path and every step handed over still plays
    /// (`pio_run::LATE_STOP_US`). Read after [`Steps::take_lost`].
    pub fn take_overdue(&mut self) -> Option<(u8, u32)> {
        self.overdue_late.take()
    }

    /// Bench: the steps written since boot (`pio_gate::Provoke`).
    #[cfg(feature = "bench-stream")]
    pub fn written(&self) -> u32 {
        self.enc.written()
    }

    /// The boot check failed ([`init`]'s `Err`; core 0, before core 1
    /// starts): the gate `Off`, so the machines are never armed.
    pub fn refuse(&mut self) {
        self.gate.refuse();
    }

    /// Join or split (fw-core's intake on core 1, every motor idle):
    /// with the machines running, a join first pads every member onto
    /// one cursor (`kiseki_fw_support::pio_group`; `Busy` when it cannot).
    #[cfg(motor_groups)]
    pub fn switch(
        &mut self,
        group: u8,
        join: Option<u8>,
    ) -> Result<(), kiseki_proto::MotorGroupError> {
        let armed = self.gate.writable();
        let now = self.cyc(TickTimer::now_raw());
        self.groups
            .switch(&mut self.enc, &mut Fifos, armed, group, join, now)
            .map(|_| ())
    }

    /// The limit with the groups of `joined` joined.
    #[cfg(motor_groups)]
    pub fn grouping_limit(&self, joined: u8) -> u8 {
        self.groups.grouping_limit(joined)
    }

    /// Take the recorded step overrun.
    pub fn take_overrun(&mut self) -> Option<(u8, i32)> {
        self.overrun.take()
    }

    /// This tick's own work in cycles (`None` when not armed; bench
    /// statistics).
    #[cfg(feature = "bench-stream")]
    pub fn work(&self) -> Option<u32> {
        self.gate.writable().then_some(self.work)
    }

    /// The counters for the `StepDma` page of the bench statistics (the
    /// page's fields, this output's meanings): `steps` written, `moved` by
    /// a pulse rule, `late` (counted per run), `dir_changes`, `lost` (not
    /// written: no FIFO room or not armed), `dropped` = steps the halts
    /// dropped (written, not emitted), `ahead_max` = most words one FIFO
    /// held, `gate_trips` = halts, `rearms` = slips (a moving motor's
    /// machine ran dry and was re-anchored: `pio_run::Counters::slips`),
    /// `desyncs` = TXSTALL and TXOVER flags seen (one per machine and
    /// tick).
    #[cfg(feature = "bench-stream")]
    pub fn counters(&self) -> StepCounters {
        let s = self.enc.stats();
        #[cfg(feature = "bench-stream")]
        {
            let d0 = self.dropped_motor.first().copied().unwrap_or(0);
            bench::set(&bench::DROPPED0, d0 as u32);
            bench::set(&bench::QUEUE_MAX, s.queue_max);
        }
        StepCounters {
            steps: s.steps,
            moved: s.moved,
            late: s.late,
            dir_changes: s.dir_changes,
            lost: s.lost,
            dropped: self.dropped,
            ahead_max: s.fifo_max,
            gate_trips: self.halts,
            rearms: s.slips,
            desyncs: self.stalls.wrapping_add(self.txover),
        }
    }
}

/// The register work of the gate's decisions (`kiseki_fw_support::pio_gate`).
impl Machines for Steps {
    #[inline(always)]
    fn drain(&mut self) -> bool {
        drain()
    }
    #[inline(always)]
    fn prepare(&mut self) {
        Steps::prepare(self);
    }
    #[inline(always)]
    fn enable(&mut self) {
        Steps::enable(self);
    }
    #[inline(always)]
    fn halt(&mut self) {
        Steps::halt(self);
    }
    #[inline(always)]
    fn levels(&mut self) {
        self.tick_levels();
    }
}
