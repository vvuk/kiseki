// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The exact halt's self-test (bench images only): core 0 runs it once at
//! boot, after [`super::init`] and before core 1 starts, so nothing else
//! touches PIO0 meanwhile. It settles on the part what the halt and the
//! arm take from the RP2040 datasheet (build 4c5ccacb2c2f) and the host
//! model cannot show. The results go to the bench statistics ([`result`];
//! `ks-device halt-test` reads and judges them; `docs/rp2040.md`, "The
//! halt's self-test").
//!
//! 0. Boot: no fault force noted when the test starts and when it ends
//!    (K-1113: the boot's safe levels must leave the output armable).
//! 1. A forced `nop side 1`, then `nop side 0`, on motor 0's disabled
//!    machine: the STEP level in `DBG_PADOUT` (3.7, Table 386, printed
//!    p. 360) and on the pad (SIO `GPIO_IN`), read by the very next load,
//!    after the halt's settle (`pio_run::HALT_SETTLE`, the same wait) and
//!    64 cycles later; and before the first force.
//! 2. The FIFOs: three words into the joined TX FIFO, then the arm's
//!    drain (`super::drain`) and `FLEVEL`; three words again, `FJOIN_TX`
//!    cleared (3.5.3, printed p. 323: "changing FJOIN discards any data")
//!    and `FLEVEL` by the very next load and after the settle, `FJOIN_TX`
//!    set again and `FLEVEL` after the settle, the drain again; then with
//!    `FJOIN_TX` cleared, forced `set y`, `mov isr, y`, `push`: the RX
//!    level after the settle (the halt's guard wants exactly 1) and `RXF`
//!    (A), and again with `RXF` read right after the `push` store (B),
//!    `FDEBUG.RXUNDER`.
//! 3. The halt end to end, on the plan of `pio_run::sweep`: per
//!    combination (1 to 25 steps, both directions, then 1 to 5 steps,
//!    reversed when the count is even) and per offset, the arm's drain,
//!    the real encoder's words, the machine started, a wait of `3q`
//!    cycles with the samples shifted `r` cycles (so the stop falls on
//!    every 11th cycle of the run, to the cycle, the first offset turning
//!    with the combination), then the real [`super::Steps::halt`]. A PIO1
//!    state machine counts motor 0's STEP pulses meanwhile (the input is
//!    always connected, so a PIO sees every pin whatever its function:
//!    2.19.2, Table 281, printed p. 232; through the 2-flip-flop
//!    synchroniser, 3.5.6.3, printed p. 330, which a pulse of 64 cycles
//!    passes). Its count plus the halt's must equal the steps written at
//!    every halt. Also: every address seen (the plan reaches all 17:
//!    `pio_run` test `halt_sweep_covers_every_address_and_phase`), the
//!    addresses seen with STEP high (which `SMx_ADDR` reading the part
//!    gives during a delay), halts whose count was unknown, halts whose
//!    STEP level read differed from a later read or from the pad, drains
//!    that left a FIFO not empty, and the longest halt.
//!
//! **What the part showed** (SKR Pico V1.0, four boots alike). These are
//! not in the datasheet:
//!
//! * a PIO register read by the very next load after a store to the same
//!   block still shows the value before the store: `DBG_PADOUT` after a
//!   forced side-set, on both edges (`GPIO_IN`, read after it, already
//!   showed the new level), and `FLEVEL`'s RX level after a forced `push`
//!   (0, with the pushed word in `RXF` two loads later). After the settle
//!   both read the new value;
//! * clearing `FJOIN_TX` flushes the TX FIFO, late: `FLEVEL` still reads
//!   the old TX level by the next load and 0 after the settle;
//! * `SMx_ADDR` shows the next instruction during a delay;
//! * a forced instruction executes at once, also against a running delay
//!   (no unknown count at any address).
//!
//! The sweep makes 22 731 halts; the waits add up to 0.54 s and each round
//! costs about 35 us more, so the test takes about 1.4 s at boot, before
//! USB comes up. Every loop is a count; the watchdog is armed only after
//! it (`main.rs`). Motor 0's STEP pin pulses meanwhile; a bench image never
//! drives ENABLE active. Afterwards PIO0 is as `init` left it (motor 0's
//! DIR latch set back to its SIO level, FIFOs drained), and PIO1's state
//! machine 3 is stopped (its three instructions stay at 28 to 30, which
//! the LED chain's program at 0 to 3 does not reach).

use super::{Fifos, HALT_UNKNOWN, Steps, board, drain, exec, force_noted};
use crate::pio_ctrl;
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_rp::pac;
use kiseki_fw_support::pio_gate::ctrl;
use kiseki_fw_support::pio_run::{self as pr, Encoder, TxFifo, sweep};

/// The result words (`ks-device halt-test` knows this layout).
pub mod word {
    /// [`super::MAGIC`] once the test ran.
    pub const RAN: usize = 0;
    /// Check 1, per level (side 1: bits 0 to 5; side 0: bits 8 to 13):
    /// `DBG_PADOUT` by the next load, after the settle, 64 cycles later;
    /// `GPIO_IN` the same (bits 3 to 5). Bit 16 `DBG_PADOUT` and bit 17
    /// `GPIO_IN` before the first force. Bit 24: check 2's
    /// `FDEBUG.RXUNDER` after B.
    pub const SIDE: usize = 1;
    /// Check 2, fields: 3..0 TX after three words; 7..4 TX after the
    /// drain; bit 8 the drain read empty; 15..12 TX and 18..16 RX by the
    /// next load after `FJOIN_TX` cleared; 23..20 TX after the settle;
    /// 27..24 TX after `FJOIN_TX` set again; bit 28 the second drain read
    /// empty; 31..29 the RX level after the forced `push` (A).
    pub const JOIN: usize = 2;
    /// Check 2: Y read in A (21 written) and in B (22 written).
    pub const Y_A: usize = 3;
    /// See [`Y_A`].
    pub const Y_B: usize = 4;
    /// Check 3: halts, steps written, PIO1's pulse count, the halts'
    /// dropped steps (all summed).
    pub const HALTS: usize = 5;
    /// See [`HALTS`].
    pub const STEPS: usize = 6;
    /// See [`HALTS`].
    pub const PULSES: usize = 7;
    /// See [`HALTS`].
    pub const DROPPED: usize = 8;
    /// Check 3: halts whose pulses plus dropped differ from the steps
    /// written (count known).
    pub const MISMATCH: usize = 9;
    /// Check 3: halts whose count was unknown (Y not read).
    pub const UNKNOWN: usize = 10;
    /// Check 3: `SMx_ADDR` values seen at the halts, bit per address.
    pub const ADDR: usize = 11;
    /// Check 3: the same, with STEP high.
    pub const ADDR_HIGH: usize = 12;
    /// Check 3: PIO1 counter reads that found its RX FIFO empty.
    pub const COUNTER_EMPTY: usize = 13;
    /// Check 3: the first mismatch: combination (bits 7..0), the offset
    /// (bits 31..8).
    pub const FIRST_BAD: usize = 14;
    /// Check 3: the longest halt, `CTRL` store to return, in device ticks
    /// (1 us, so up to 1 us more than it was).
    pub const HALT_US: usize = 15;
    /// Check 0: bit 0 a force noted when the test started, bit 1 when it
    /// ended.
    pub const BOOT: usize = 16;
    /// Check 3: halts whose STEP level read differed from a later read or
    /// from the pad (`Steps::check_level`).
    pub const LEVEL_BAD: usize = 17;
    /// Check 3: drains that left a FIFO not empty.
    pub const DRAIN_BAD: usize = 18;
    /// Check 3: halts the plan asks for.
    pub const PLANNED: usize = 19;
    /// Words.
    pub const WORDS: usize = 20;
}

/// [`word::RAN`]'s value ("HT", layout 3: `tick_stats.rs` packs the
/// words into the pages so that the lock-out during motion has room).
pub const MAGIC: u32 = 0x4854_0003;

static RESULT: [AtomicU32; word::WORDS] = [const { AtomicU32::new(0) }; word::WORDS];

/// The result words (core 0; zero until the test ran).
pub fn result() -> [u32; word::WORDS] {
    core::array::from_fn(|i| RESULT.get(i).map_or(0, |w| w.load(Ordering::Relaxed)))
}

fn put(i: usize, v: u32) {
    if let Some(w) = RESULT.get(i) {
        w.store(v, Ordering::Relaxed);
    }
}

/// `mov y, y`: a `nop` (side-set 0, no delay).
const NOP: u16 = 0xA042;
/// `set y, 21` and `set y, 22` (side-set 0).
const SET_Y_21: u16 = 0xE055;
const SET_Y_22: u16 = 0xE056;

/// The PIO1 counter: state machine 3, program at 28 to 30.
const CSM: usize = 3;
const C_TOP: u16 = 28;
/// `wait 1 gpio n`, `wait 0 gpio n` (3.4.3), `jmp x-- 28`.
const fn counter_program(step: u8) -> [u16; 3] {
    [0x2080 | step as u16, 0x2000 | step as u16, 0x0040 | C_TOP]
}
/// `jmp 28`, `mov x, ~null`, `mov isr, x`, `push noblock`.
const C_JMP_TOP: u16 = C_TOP;
const C_X_ALL_ONES: u16 = 0xA02B;
const C_MOV_ISR_X: u16 = 0xA0C1;
const C_PUSH: u16 = 0x8000;

/// Executes `instr` on PIO1's counter machine.
fn cexec(instr: u16) {
    pac::PIO1.sm(CSM).instr().write(|w| w.set_instr(instr));
}

/// The counter stopped and read: pulses since [`counter_start`], `None`
/// when its RX FIFO stayed empty. Also `ks-device halt-test
/// --during-motion`'s count, read once motion has stopped.
pub(crate) fn counter_read() -> Option<u32> {
    let p1 = pac::PIO1;
    p1.ctrl()
        .modify(|w| w.set_sm_enable(w.sm_enable() & !(1 << CSM)));
    cexec(C_MOV_ISR_X);
    cexec(C_PUSH);
    if p1.fstat().read().rxempty() & (1 << CSM) != 0 {
        return None;
    }
    Some(!p1.rxf(CSM).read())
}

/// The counter at 0, running (its program and configuration stay from
/// [`run`]; also the lock-out during motion's, core 0).
pub(crate) fn counter_start() {
    let p1 = pac::PIO1;
    p1.ctrl()
        .modify(|w| w.set_sm_enable(w.sm_enable() & !(1 << CSM)));
    cexec(C_JMP_TOP);
    cexec(C_X_ALL_ONES);
    p1.ctrl().modify(|w| {
        w.set_sm_restart(1 << CSM);
        w.set_sm_enable(w.sm_enable() | 1 << CSM);
    });
}

/// Words go nowhere (the sweep's dry run for a combination's end).
struct Nowhere;

impl TxFifo for Nowhere {
    fn push(&mut self, _m: usize, _word: u32) {}
}

/// Runs the checks (core 0, boot, bench images; module doc).
pub fn run() {
    let Some(d) = board::MOTORS.first() else {
        return;
    };
    if super::SM_MASK & 1 == 0 {
        return;
    }
    let boot = u32::from(force_noted());
    let pio = pac::PIO0;
    let bit = 1u32 << d.step;
    let pad = || pio.dbg_padout().read() & bit != 0;
    let pin = || pac::SIO.gpio_in(0).read() & bit != 0;

    // 1. Side-set of a forced instruction on a disabled machine.
    let mut side = u32::from(pad()) << 16 | u32::from(pin()) << 17;
    for (shift, high) in [(0u32, true), (8, false)] {
        exec(0, pr::with_side(NOP, high));
        let at_once = pad();
        let pin_at_once = pin();
        cortex_m::asm::delay(pr::HALT_SETTLE);
        let settled = pad();
        let pin_settled = pin();
        cortex_m::asm::delay(64);
        let later = pad();
        let pin_later = pin();
        let b = [at_once, settled, later, pin_at_once, pin_settled, pin_later];
        for (i, v) in b.iter().enumerate() {
            side |= u32::from(*v) << (shift + i as u32);
        }
    }

    // 2. The FIFOs: the drain, the join, the forced push.
    let sm = pio.sm(0);
    let words = || {
        for _ in 0..3 {
            pio.txf(0).write_value(pr::r_word(0, false, 0));
        }
    };
    let tx = || pio.flevel().read().0 & 0xF;
    let rx = || pio.flevel().read().0 >> 4 & 0xF;
    words();
    let tx3 = tx();
    let drained = drain();
    let tx_drained = tx();
    words();
    sm.shiftctrl().modify(|w| w.set_fjoin_tx(false));
    let lv = pio.flevel().read().0;
    cortex_m::asm::delay(pr::HALT_SETTLE);
    let tx_settled = tx();
    sm.shiftctrl().modify(|w| w.set_fjoin_tx(true));
    cortex_m::asm::delay(pr::HALT_SETTLE);
    let tx_joined = tx();
    let drained2 = drain();
    sm.shiftctrl().modify(|w| w.set_fjoin_tx(false));
    exec(0, SET_Y_21);
    exec(0, pr::EXEC_MOV_ISR_Y);
    exec(0, pr::EXEC_PUSH);
    // Not by the very next load: on the part that load still shows the
    // RX level before the push (module doc).
    cortex_m::asm::delay(pr::HALT_SETTLE);
    let rx_a = rx();
    let y_a = pio.rxf(0).read();
    exec(0, SET_Y_22);
    exec(0, pr::EXEC_MOV_ISR_Y);
    exec(0, pr::EXEC_PUSH);
    let y_b = pio.rxf(0).read();
    let under = pio.fdebug().read().rxunder() & 1;
    pio.fdebug().write(|w| w.set_rxunder(1));
    sm.shiftctrl().modify(|w| w.set_fjoin_tx(true));
    exec(0, pr::EXEC_JMP_TOP);
    pio_ctrl::set(pio, ctrl::restart(1));
    put(
        word::JOIN,
        tx3 | tx_drained << 4
            | u32::from(drained) << 8
            | (lv & 0xF) << 12
            | (lv >> 4 & 0x7) << 16
            | tx_settled << 20
            | tx_joined << 24
            | u32::from(drained2) << 28
            | rx_a.min(7) << 29,
    );
    put(word::Y_A, y_a);
    put(word::Y_B, y_b);
    put(word::SIDE, side | u32::from(under) << 24);

    // 3. The halt end to end, counted by PIO1.
    let p1 = pac::PIO1;
    for (i, w) in counter_program(d.step).iter().enumerate() {
        p1.instr_mem(usize::from(C_TOP) + i)
            .write(|r| r.set_instr_mem(*w));
    }
    let csm = p1.sm(CSM);
    csm.clkdiv().write(|w| {
        w.set_int(1);
        w.set_frac(0);
    });
    csm.execctrl().write(|w| {
        w.set_wrap_bottom(C_TOP as u8);
        w.set_wrap_top(C_TOP as u8 + 2);
    });
    csm.shiftctrl().write(|_| {});
    csm.pinctrl().write(|_| {});
    let mut t = Tally::default();
    for c in 0..sweep::COMBOS {
        // The run's end, from a dry run of the same words.
        let mut e: Encoder<{ super::N }, { super::CPT }> = Encoder::new();
        e.arm([false; super::N]);
        let Some((_, end)) = sweep::write(&mut e, &mut Nowhere, 0, c, 0) else {
            continue;
        };
        for o in sweep::offsets(c, end) {
            t.planned = t.planned.wrapping_add(1);
            t.round(c, o);
        }
    }
    p1.ctrl()
        .modify(|w| w.set_sm_enable(w.sm_enable() & !(1 << CSM)));
    put(word::HALTS, t.halts);
    put(word::STEPS, t.steps);
    put(word::PULSES, t.pulses);
    put(word::DROPPED, t.dropped);
    put(word::MISMATCH, t.mismatch);
    put(word::UNKNOWN, t.unknown);
    put(word::ADDR, t.addr);
    put(word::ADDR_HIGH, t.addr_high);
    put(word::COUNTER_EMPTY, t.counter_empty);
    put(word::FIRST_BAD, t.first_bad);
    put(word::HALT_US, t.halt_us);
    put(word::LEVEL_BAD, t.level_bad);
    put(word::DRAIN_BAD, t.drain_bad);
    put(word::PLANNED, t.planned);
    // The test's own unknown halts are its result, not the motion's.
    HALT_UNKNOWN.store(0, Ordering::Relaxed);
    // The FIFOs as the arm wants them (the last halt left its words).
    if !drain() {
        t.drain_bad = t.drain_bad.wrapping_add(1);
        put(word::DRAIN_BAD, t.drain_bad);
    }

    // Motor 0's DIR latch back at its SIO level (`init` set the machine's
    // SET base to DIR).
    let out = pac::SIO.gpio_out(0).value().read() & 1 << d.dir != 0;
    exec(
        0,
        if out {
            pr::EXEC_SET_PINS_1
        } else {
            pr::EXEC_SET_PINS_0
        },
    );
    put(word::BOOT, boot | u32::from(force_noted()) << 1);
    put(word::RAN, MAGIC);
}

/// Check 3's sums.
#[derive(Default)]
struct Tally {
    halts: u32,
    planned: u32,
    steps: u32,
    pulses: u32,
    dropped: u32,
    mismatch: u32,
    unknown: u32,
    addr: u32,
    addr_high: u32,
    counter_empty: u32,
    first_bad: u32,
    halt_us: u32,
    level_bad: u32,
    drain_bad: u32,
}

impl Tally {
    /// One halt of combination `c` at offset `o` (`pio_run::sweep`).
    fn round(&mut self, c: u32, o: u32) {
        let (q, r) = sweep::wait(o);
        let pio = pac::PIO0;
        // The arm's drain: the last round's halt left its words.
        if !drain() {
            self.drain_bad = self.drain_bad.wrapping_add(1);
        }
        let mut st = Steps::new();
        let pads = pac::SIO.gpio_in(0).read();
        st.enc.arm(core::array::from_fn(|m| {
            board::MOTORS
                .get(m)
                .is_some_and(|d| pads & (1u32 << d.dir) != 0)
        }));
        let Some((written, _)) = sweep::write(&mut st.enc, &mut Fifos, 0, c, r) else {
            return;
        };
        counter_start();
        pio_ctrl::set(pio, ctrl::enable(1) | ctrl::clkdiv_restart(1));
        let unknown = st.unknown;
        // Nothing of core 0's interrupts inside the run and the halt: the
        // wait (3 cycles a count, from SRAM) and the halt's length are its
        // own, so the stop falls `3q` cycles plus a constant after the
        // enable.
        let us = cortex_m::interrupt::free(|_| {
            cortex_m::asm::delay(q);
            let t = crate::hal::TickTimer::now_raw();
            st.halt();
            crate::hal::TickTimer::now_raw().wrapping_sub(t)
        });
        self.halt_us = self.halt_us.max(us);
        // Every pulse through PIO1's synchroniser and counted.
        cortex_m::asm::delay(200);
        let pulses = counter_read();
        self.halts = self.halts.wrapping_add(1);
        self.steps = self.steps.wrapping_add(written);
        self.dropped = self.dropped.wrapping_add(st.dropped);
        self.addr |= st.seen_addr;
        self.addr_high |= st.seen_high;
        self.level_bad = self.level_bad.wrapping_add(st.level_bad());
        match pulses {
            None => self.counter_empty = self.counter_empty.wrapping_add(1),
            Some(p) => {
                self.pulses = self.pulses.wrapping_add(p);
                if st.unknown != unknown {
                    self.unknown = self.unknown.wrapping_add(1);
                } else if p.wrapping_add(st.dropped) != written {
                    if self.mismatch == 0 {
                        self.first_bad = c | o << 8;
                    }
                    self.mismatch = self.mismatch.wrapping_add(1);
                }
            }
        }
    }
}
