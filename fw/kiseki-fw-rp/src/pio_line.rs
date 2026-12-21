// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The registers of the TMC2209's own line (board `comm-pin`): PIO1 state
//! machine 3 with the program of `kiseki_fw_support::pio_line`, which has
//! the design and the tests. Core 0, thread mode only; no interrupt, no
//! DMA.
//!
//! PIO1 is shared: nothing here resets the block or touches another state
//! machine, its FIFOs or its instructions. `CTRL` holds every machine's
//! enable bit and is changed by read-modify-write, as by the block's other
//! users, all of them core 0's thread mode (`neopixel.rs`, `pio_step.rs`);
//! only `neopixel::stop` runs elsewhere, on terminal paths, after which
//! the LED line is held by its pad override.
//!
//! Until [`Regs::new`] the pin is as reset leaves it: an input with the
//! pad's pull-down. From then on it is an input with the pull-up, driven
//! only while the program sends a frame. A forced or halted device leaves
//! the machine alone: it ends its frame and releases the line by itself.

use embassy_rp::pac;
use kiseki_fw_support::pio_line::{
    EXEC_HIGH, EXEC_RELEASE, EXEC_START, Frame, Machine, ORIGIN, PROGRAM, SM, clkdiv,
};

/// FUNCSEL of PIO1 (datasheet 2.19.2, Table 280: F7).
const FUNCSEL_PIO1: u8 = 7;

const _: () = assert!(clkdiv(crate::board::SYSCLK_HZ, crate::drivers::BAUD).is_some());

/// The state machine and its pin.
pub struct Regs(());

fn enable(on: bool) {
    pac::PIO1.ctrl().modify(|w| {
        let others = w.sm_enable() & !(1 << SM);
        w.set_sm_enable(others | u8::from(on) << SM);
    });
}

/// Executed at once, also while the machine is stopped (datasheet 3.5.7).
fn exec(instr: u16) {
    pac::PIO1.sm(SM).instr().write(|w| w.set_instr(instr));
}

impl Regs {
    /// Load the program, set the machine up for the pin and
    /// `drivers::BAUD`, and give the pin to PIO1, released with the pad's
    /// pull-up. `None` when the baud rate has no divider. Once, thread
    /// mode; PIO1 is out of reset (`embassy_rp::init`).
    pub fn new(pin: embassy_rp::Peri<'static, impl embassy_rp::gpio::Pin>) -> Option<Self> {
        let n = pin.pin();
        let (int, frac) = clkdiv(crate::board::SYSCLK_HZ, crate::drivers::BAUD)?;
        let pio = pac::PIO1;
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
            .write(|w| w.set_funcsel(FUNCSEL_PIO1));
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
        let pio = pac::PIO1;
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
        pio.ctrl().modify(|w| {
            w.set_sm_restart(1 << SM);
            w.set_clkdiv_restart(1 << SM);
        });
        exec(EXEC_START);
        pio.txf(SM).write_value(frame.count());
        for w in frame.words() {
            pio.txf(SM).write_value(*w);
        }
        enable(true);
        true
    }

    fn rx(&mut self) -> Option<u32> {
        if pac::PIO1.fstat().read().rxempty() & (1 << SM) != 0 {
            return None;
        }
        Some(pac::PIO1.rxf(SM).read())
    }
}
