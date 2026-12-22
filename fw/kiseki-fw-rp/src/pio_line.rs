// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The registers of the TMC2209's own line (board `comm-pin`): state
//! machine 3 of PIO1, or of PIO0 in an image whose CAN link has PIO1, with
//! the program of `kiseki_fw_support::pio_line`, which has the design and
//! the tests. Core 0, thread mode only; no interrupt, no DMA.
//!
//! The block is shared: with the LED chain and a `precise-pio` image's
//! mirrors on PIO1 (core 0's thread mode too), with the step output on
//! PIO0, whose machines core 1 starts and halts. So nothing here resets
//! the block or touches another state machine, its FIFOs or its
//! instructions, and `CTRL`, which holds every machine's enable bit, is
//! changed through `pio_ctrl` (atomic, this machine's bits only).
//! [`Regs::new`] runs before core 1 starts, so the program and the pin are
//! in place before the step output runs, and its boot check sees the pin.
//!
//! Until [`Regs::new`] the pin is as reset leaves it: an input with the
//! pad's pull-down. From then on it is an input with the pull-up, driven
//! only while the program sends a frame. A lock-out or a recoverable force
//! leaves the machine alone: it ends its frame and releases the line by
//! itself. So does a terminal force, except where the machine is on PIO0
//! beside the `precise-pio` step output: that force stops every machine of
//! the block, this one too, in the middle of a frame if there is one, and
//! then releases the pin ([`release`]).

use crate::pio_ctrl;
use embassy_rp::pac;
use kiseki_fw_support::pio_gate::ctrl;
use kiseki_fw_support::pio_line::{
    self as pl, EXEC_HIGH, EXEC_RELEASE, Frame, LEN, Machine, SM, clkdiv,
};

/// The block, its name, where the program is loaded, and the pin function
/// that is the block's (datasheet 2.19.2, Table 280: F6, F7).
const PIO: pac::pio::Pio = if cfg!(link_can) { pac::PIO0 } else { pac::PIO1 };
/// See [`PIO`].
pub const BLOCK: &str = if cfg!(link_can) { "PIO0" } else { "PIO1" };
const ORIGIN: u8 = if cfg!(link_can) {
    pl::ORIGIN_PIO0
} else {
    pl::ORIGIN
};
const FUNCSEL: u8 = if cfg!(link_can) { 6 } else { 7 };
const PROGRAM: [u16; LEN] = pl::program(ORIGIN);

/// This machine's bit in `CTRL`'s fields.
const ME: u8 = 1 << SM;

const _: () = assert!(clkdiv(crate::board::SYSCLK_HZ, crate::drivers::BAUD).is_some());

/// The state machine and its pin.
pub struct Regs(());

fn enable(on: bool) {
    if on {
        pio_ctrl::set(PIO, ctrl::enable(ME));
    } else {
        pio_ctrl::clear(PIO, ctrl::enable(ME));
    }
}

/// Executed at once, also while the machine is stopped (datasheet 3.5.7).
#[inline(always)]
fn exec(instr: u16) {
    PIO.sm(SM).instr().write(|w| w.set_instr(instr));
}

/// The terminal force's part on PIO0 (`safe::force_terminal`, either core,
/// after the block's machines are stopped): the pin an input again, so that
/// a frame cut short does not leave it driven against the driver's answer.
/// One store, to this machine's own instruction register; the pull-up then
/// holds the line high.
#[cfg(all(link_can, step_precise_pio))]
#[inline(always)]
pub fn release() {
    exec(EXEC_RELEASE);
}

impl Regs {
    /// Load the program, set the machine up for the pin and
    /// `drivers::BAUD`, and give the pin to the block, released with the pad's
    /// pull-up. `None` when the baud rate has no divider. Once, thread
    /// mode, before core 1 starts; the block is out of reset
    /// (`embassy_rp::init`).
    pub fn new(pin: embassy_rp::Peri<'static, impl embassy_rp::gpio::Pin>) -> Option<Self> {
        let n = pin.pin();
        let (int, frac) = clkdiv(crate::board::SYSCLK_HZ, crate::drivers::BAUD)?;
        let pio = PIO;
        let sm = pio.sm(SM);
        enable(false);
        for (i, w) in PROGRAM.iter().enumerate() {
            pio.instr_mem(usize::from(ORIGIN) + i)
                .write(|r| r.set_instr_mem(*w));
        }
        sm.clkdiv().write(|w| {
            w.set_int(int);
            w.set_frac(frac);
        });
        sm.execctrl().write(|w| {
            w.set_jmp_pin(n);
            // The program loops by itself; the wrap is out of its way.
            w.set_wrap_bottom(ORIGIN);
            w.set_wrap_top(31);
        });
        // Thresholds 0 mean 32 (datasheet 3.7, SHIFTCTRL).
        sm.shiftctrl().write(|w| {
            w.set_autopull(true);
            w.set_pull_thresh(0);
            w.set_out_shiftdir(true);
            w.set_autopush(true);
            w.set_push_thresh(0);
            w.set_in_shiftdir(true);
        });
        sm.pinctrl().write(|w| {
            w.set_out_base(n);
            w.set_out_count(1);
            w.set_set_base(n);
            w.set_set_count(1);
            w.set_in_base(n);
            w.set_sideset_count(0);
        });
        exec(EXEC_RELEASE);
        exec(EXEC_HIGH);
        pac::PADS_BANK0.gpio(usize::from(n)).modify(|w| {
            w.set_pde(false);
            w.set_pue(true);
            w.set_ie(true);
            w.set_od(false);
        });
        pac::IO_BANK0
            .gpio(usize::from(n))
            .ctrl()
            .write(|w| w.set_funcsel(FUNCSEL));
        Some(Self(()))
    }
}

/// A FIFO flush, like every PIO register, shows a few cycles after its
/// store (`docs/rp2040.md`, "The halt's self-test").
fn settle() {
    cortex_m::asm::delay(kiseki_fw_support::pio_run::HALT_SETTLE);
}

impl Machine for Regs {
    fn start(&mut self, frame: &Frame) -> bool {
        let pio = PIO;
        let sm = pio.sm(SM);
        enable(false);
        exec(EXEC_RELEASE);
        // Changing FJOIN empties both FIFOs (datasheet 3.5.3); checked.
        for join in [true, false] {
            sm.shiftctrl().modify(|w| w.set_fjoin_rx(join));
            settle();
        }
        let st = pio.fstat().read();
        if st.txempty() & st.rxempty() & (1 << SM) == 0 {
            return false;
        }
        // Shift counters, input shift register and delay cleared, the
        // divider at phase 0, the program at its top.
        pio_ctrl::set(pio, ctrl::restart(ME) | ctrl::clkdiv_restart(ME));
        exec(pl::exec_start(ORIGIN));
        pio.txf(SM).write_value(frame.count());
        for w in frame.words() {
            pio.txf(SM).write_value(*w);
        }
        enable(true);
        true
    }

    fn rx(&mut self) -> Option<u32> {
        if PIO.fstat().read().rxempty() & (1 << SM) != 0 {
            return None;
        }
        Some(PIO.rxf(SM).read())
    }
}
