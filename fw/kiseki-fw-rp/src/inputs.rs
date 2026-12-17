// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The digital inputs of an RP2040 board: the device's input table
//! (`board::INPUTS`: the board's `input`s, then its free header pins; the
//! index the host uses), as on the STM32 images.
//!
//! [`init`] makes every available slot an input at rest: SIO function
//! with the output enable off, input buffer on, Schmitt trigger on
//! (RP2040 datasheet 2.19.6.3, Table 346: the pad register's IE, SCHMITT,
//! PUE, PDE), and the rest pull: the pad pull-down (the reset state) where
//! the board fits no pull on the line (`board::INPUT_REST_DOWN`: the
//! header pins), none where it does (the endstops' pull-ups). The host
//! sets the pull of the ones it uses at run time ([`configure`], from
//! thread mode only: a read-modify-write of the pad register, which
//! nothing else writes); a released slot returns to its rest pull.
//! [`read`] is one load of SIO `GPIO_IN` (2.3.1.7), the level after the
//! pad's synchroniser: cheap enough for the motion interrupt's trigger
//! checks.

use crate::board;
use embassy_rp::pac;
use kiseki_proto::InputPull;

/// The bit of `GPIOn` (n <= 29 from build.rs; never panics).
#[inline(always)]
const fn bit(n: u8) -> u32 {
    1u32.wrapping_shl(n as u32)
}

/// The pull of a released slot on `pin`: the pad pull-down where the
/// board fits none, else none.
const fn rest(pin: u8) -> InputPull {
    if board::INPUT_REST_DOWN & bit(pin) != 0 {
        InputPull::Down
    } else {
        InputPull::None
    }
}

/// Every available slot released, at its rest pull. Thread mode, before
/// the motion interrupt starts.
pub fn init() {
    for &(pin, available) in &board::INPUTS {
        if available {
            pac::SIO.gpio_oe(0).value_clr().write_value(bit(pin));
            set_pad(pin, rest(pin));
            pac::IO_BANK0
                .gpio(usize::from(pin))
                .ctrl()
                .write(|w| w.set_funcsel(crate::safe::FUNCSEL_SIO));
        }
    }
}

/// The pad of `pin` as an input with `pull`.
fn set_pad(pin: u8, pull: InputPull) {
    pac::PADS_BANK0.gpio(usize::from(pin)).modify(|w| {
        w.set_od(false);
        w.set_ie(true);
        w.set_schmitt(true);
        w.set_pue(pull == InputPull::Up);
        w.set_pde(pull == InputPull::Down);
    });
}

/// Input `i` with MCU pull `pull` (`None`: released, back to its rest
/// pull); `false` for an unavailable slot or past the table.
pub fn configure(i: u8, pull: Option<InputPull>) -> bool {
    match board::INPUTS.get(usize::from(i)) {
        Some(&(pin, true)) => {
            set_pad(pin, pull.unwrap_or(rest(pin)));
            true
        }
        _ => false,
    }
}

/// The level of input `i` (`true` = high); `false` for an unavailable
/// slot or past the table.
#[inline]
pub fn read(i: u8) -> bool {
    match board::INPUTS.get(usize::from(i)) {
        Some(&(pin, true)) => pac::SIO.gpio_in(0).read() & bit(pin) != 0,
        _ => false,
    }
}
