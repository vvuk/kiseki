// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A PIO block's `CTRL` changed one state machine at a time.
//!
//! The register holds the enable bits of all four machines. In an image
//! with a CAN link, PIO0's belong to both cores: the step output's to core
//! 1, the driver line's to core 0. So each user changes only its own
//! machines' bits (`kiseki_fw_support::pio_gate::ctrl`), by one store to
//! the register's atomic set or clear address, which the block performs in
//! place; never by a read and a write back. The argument and the tests are
//! in `kiseki_fw_support::pio_gate`, "The other core". Only the terminal
//! force stores the whole register (PIO0's, 0: every machine stops).
//!
//! The one user outside this module is the pulse counter of the bench
//! image's halt test (`pio_halt_test.rs`): it reads and writes back PIO1's
//! `CTRL`, on core 0 in thread mode, as every other user of PIO1 in that
//! image, which has no CAN link. A test holds the sources to this
//! (`kiseki_fw_support::pio_gate`).

use embassy_rp::pac::common::{RW, Reg};
use embassy_rp::pac::pio::Pio;
use embassy_rp::pac::pio::regs::Ctrl;

/// Offsets of the atomic aliases (RP2040 datasheet 2.1.2, printed p. 17).
const SET: usize = 0x2000;
const CLEAR: usize = 0x3000;

#[inline(always)]
fn store(pio: Pio, alias: usize, bits: u32) {
    let at = pio.ctrl().as_ptr().wrapping_byte_add(alias);
    // SAFETY: `at` is the set or clear alias of a PIO block's `CTRL`: every
    // peripheral register has both, at these offsets (datasheet 2.1.2), and
    // PIO performs them itself, so no other access can come in between. It
    // is an aligned device register, no memory of Rust's. embassy-rp has
    // the same access, but not in its public API.
    #[allow(unsafe_code)]
    unsafe { Reg::<Ctrl, RW>::from_ptr(at) }.write_value(Ctrl(bits));
}

/// Set `bits` of `pio`'s `CTRL`, leaving the others as they are.
#[inline(always)]
pub fn set(pio: Pio, bits: u32) {
    store(pio, SET, bits);
}

/// Clear `bits` of `pio`'s `CTRL`, leaving the others as they are.
#[inline(always)]
pub fn clear(pio: Pio, bits: u32) {
    store(pio, CLEAR, bits);
}
