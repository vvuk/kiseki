// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Panic handler: interrupts off, the message over defmt (the shared
//! logger takes over whatever its state, `logger.rs`), then `udf`. With
//! the watchdog running nothing feeds it any more, so the chip resets
//! about 0.5 s later. There are no power outputs to force safe on a
//! eddy-probe-only device. No panic is reachable in this crate by design (no
//! alloc, no panics on any input); this is the required handler.

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    if crate::logger::enter_panic() {
        let (file, line) = info.location().map_or(("?", 0), |l| (l.file(), l.line()));
        defmt::error!(
            "panic at {=str}:{=u32}: {=str}",
            file,
            line,
            info.message()
                .as_str()
                .unwrap_or("(formatted message, not rendered)")
        );
    }
    cortex_m::asm::udf()
}
