// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Panic handler: outputs to their safe state, then stop; the watchdog
//! resets the chip.
//!
//! Replaces `panic-probe`. Interrupts off first (no motion tick can step or
//! re-enable a driver afterwards), then direct GPIO writes force every
//! driver enable and STEP inactive and every heater and fan inactive
//! (`hal::force_safe_levels`; it does not take the device lock, which the
//! panic may hold), and light the status LED steadily. Then the message
//! goes out over defmt and `udf` raises a HardFault, which probe-rs
//! reports; the default HardFault handler spins with the pins as set.
//!
//! With the independent watchdog running (`status.rs`, default) nothing
//! feeds it any more, so the chip resets about 0.5 s later: every pin is
//! then hi-Z until the next init drives heaters, fans, enables and STEP
//! inactive again (what the board does in that window: hardware test #20).
//! The same holds for a HardFault that is not a panic and for a hang. The
//! host learns of it from `kiseki/system/info` (`independent_watchdog`).
//! PROPOSED (docs/decisions.md).

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    crate::hal::force_safe_levels();
    crate::hal::force_status_led_on();
    defmt::error!("panic: {}", defmt::Display2Format(info));
    cortex_m::asm::udf()
}
