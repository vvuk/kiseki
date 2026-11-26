// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Panic handler: outputs to their safe state, then stop.
//!
//! Replaces `panic-probe`. Interrupts off first (no motion tick can step or
//! re-enable a driver afterwards), then direct GPIO writes force every
//! driver enable and STEP inactive and every heater and fan inactive
//! (`hal::force_safe_levels`; it does not take the device lock, which the
//! panic may hold). Then the message goes out over defmt and `udf` raises a
//! HardFault, which probe-rs reports; the default HardFault handler spins
//! with the pins as set. The chip is not reset: after a reset every pin is
//! hi-Z until init, and whether the drivers' ENN lines are pulled up then is
//! unverified (docs/hardware-test-queue.md).
//!
//! Not covered: a HardFault that is not a panic (its handler would need
//! `unsafe`, which the crate forbids) and a hang. PROPOSED (docs/decisions.md).

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    crate::hal::force_safe_levels();
    defmt::error!("panic: {}", defmt::Display2Format(info));
    cortex_m::asm::udf()
}
