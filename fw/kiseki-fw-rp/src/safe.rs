// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The safe levels of the board's pins (`board::SAFE_HIGH`,
//! `board::SAFE_LOW`: driver enables high, STEP, heater and fan gates and
//! LED data low; `docs/rp2040.md`, "Safe states").
//!
//! Two ways to force them, both plain register writes that need no lock
//! and no state:
//!
//! * [`force_recoverable`]: SIO `GPIO_OUT_SET`/`GPIO_OUT_CLR` (RP2040
//!   datasheet 2.3.1.7, Table 17, printed p. 40), for the pins SIO drives,
//!   and compare 0 on the PWM slices of the hardware-PWM outputs
//!   (`power::force_off`; inactive from each slice's next wrap). The
//!   outputs can run again afterwards (stall layer 2, lock-outs). It does
//!   not touch the LED chain: its data pin is on the PIO function, which
//!   SIO does not reach, so the state machine keeps running (a frame in
//!   progress finishes; the LEDs keep their colours), as on the STM32
//!   images (`neopixel.rs`).
//! * [`force_terminal`]: `GPIOn_CTRL` OUTOVER = the safe level and OEOVER =
//!   enable for every safe pin (DS 2.19.6.1, Table 286, printed
//!   pp. 240-241): the pad drives that level whatever FUNCSEL selects (SIO,
//!   PWM, PIO) and whatever is written to SIO later. For the panic,
//!   HardFault, unhandled exception and bootloader entry paths; it holds
//!   until a reset puts IO_BANK0 back in its reset state. The LED data
//!   pin is one of the safe pins, so the override beats its PIO function;
//!   then the LED chain's DMA channel and state machine are stopped.
//!
//! The SIO masks are written first in [`force_terminal`] too, so a pin is
//! at its level both before and after the override takes effect.
//!
//! The boot's safe levels ([`after_init`]) are the same stores without
//! the precise-pio step output's force note: they are not a fault force,
//! and the note would keep that output off until reset
//! (`kiseki_fw_support::pio_gate`).

use crate::board::{SAFE_HIGH, SAFE_LOW};
use embassy_rp::pac;

/// Every safe pin.
const SAFE: u32 = SAFE_HIGH | SAFE_LOW;

/// FUNCSEL of SIO (DS 2.19.2, Table 280: F5).
pub(crate) const FUNCSEL_SIO: u8 = 5;

/// The safe levels through SIO, then compare 0 on every PWM slice that
/// drives an output (`power::force_off`: SIO does not reach a pin on the
/// PWM function). Shared by the fault force and the boot.
#[inline(always)]
fn set_levels() {
    pac::SIO.gpio_out(0).value_set().write_value(SAFE_HIGH);
    pac::SIO.gpio_out(0).value_clr().write_value(SAFE_LOW);
    #[cfg(power)]
    crate::power::force_off();
}

/// A fault force: the safe levels ([`set_levels`]) and, on precise-pio,
/// the force noted (recoverable).
#[inline(always)]
pub fn force_recoverable() {
    // precise-pio: STEP and DIR are on PIO0, which SIO does not reach;
    // the force is noted and the output stops (`pio_step::force_recoverable`).
    #[cfg(step_precise_pio)]
    crate::pio_step::force_recoverable();
    set_levels();
}

/// The safe levels through the pad overrides (terminal; see the module).
// The masks are board constants, zero on a board without driven outputs
// (the Eddy USB): clippy then sees every bit test as constant.
#[allow(clippy::bad_bit_mask)]
pub fn force_terminal() {
    force_recoverable();
    for n in 0..30usize {
        let bit = 1u32 << n;
        if SAFE & bit == 0 {
            continue;
        }
        let high = SAFE_HIGH & bit != 0;
        pac::IO_BANK0.gpio(n).ctrl().modify(|w| {
            w.set_outover(if high {
                pac::io::vals::Outover::HIGH
            } else {
                pac::io::vals::Outover::LOW
            });
            w.set_oeover(pac::io::vals::Oeover::ENABLE);
        });
    }
    // The LED chain's data line is overridden low above; its DMA channel
    // and state machine stop too (no further FIFO or pin write).
    #[cfg(neopixel)]
    crate::neopixel::stop();
    // precise-pio: STEP is overridden low above whatever PIO0 drives; the
    // state machines stop too.
    #[cfg(step_precise_pio)]
    crate::pio_step::force_terminal();
    // The driver's line was on the same block: its pin released.
    #[cfg(all(link_can, step_precise_pio, driver_line))]
    crate::pio_line::release();
}

/// After `embassy_rp::init` (which resets IO_BANK0 and PADS_BANK0, so the
/// safe pins are back in their pad reset state, input with pull-down):
/// the levels and output enables in SIO again, then FUNCSEL SIO for each
/// safe pin, as `__pre_init` did (ramimage.rs). Thread mode, before any
/// interrupt of this firmware is enabled. Not a fault force: STEP and DIR
/// are still on SIO and no output has run, so the precise-pio step output
/// is not told (it arms at the first move).
// As `force_terminal`: the masks may be zero.
#[allow(clippy::bad_bit_mask)]
pub fn after_init() {
    set_levels();
    pac::SIO.gpio_oe(0).value_set().write_value(SAFE);
    for n in 0..30usize {
        if SAFE & (1u32 << n) != 0 {
            pac::IO_BANK0
                .gpio(n)
                .ctrl()
                .write(|w| w.set_funcsel(FUNCSEL_SIO));
        }
    }
}
