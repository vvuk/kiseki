// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Panic handler: outputs to their safe state, then stop; the watchdog
//! resets the chip.
//!
//! Replaces `panic-probe`. Interrupts off first (no motion tick can step or
//! re-enable a driver afterwards), then direct GPIO writes force every
//! driver enable and STEP inactive and every heater and PWM output inactive
//! (`hal::force_safe_levels`; it does not take the device lock, which the
//! panic may hold), and light the status LED steadily. Then the message
//! goes out over defmt (the logger is taken over even if some context was
//! mid-line, `logger.rs`) and `udf` raises a HardFault, which probe-rs
//! reports; the default HardFault handler spins with the pins as set.
//!
//! With the independent watchdog running (`status.rs`, default) nothing
//! feeds it any more, so the chip resets about 0.5 s later: every pin is
//! then hi-Z until the next init drives heaters, PWM outputs, enables and STEP
//! inactive again (what the board does in that window: hardware test #20).
//! A HardFault that is not a panic, and any exception or interrupt without
//! a handler, go to the handlers below (same safe levels, then halt). A
//! hang is reset by the IWDG; layer 2 (`status.rs`, `kiseki-fw-support::
//! stall`) forces the safe levels when the motion tick stops. The host
//! learns of it from `kiseki/system/info` (`independent_watchdog`).
//! PROPOSED (docs/decisions.md).

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    cortex_m::interrupt::disable();
    crate::hal::force_safe_terminal();
    crate::hal::force_status_led_on();
    // Take the logger whatever its state (logger.rs): a frame some context
    // was writing is abandoned unpublished; a nested panic logs nothing.
    // Without room in the ring the message waits for the host while it is
    // draining (at most 100 ms, logger.rs; pins are already safe), then
    // replaces the oldest lines. A watchdog reset clears the ring.
    if crate::logger::enter_panic() {
        // File and line always. The message only when it is a plain string
        // (`panic!("lit")`, `assert!(c, "lit")`); `unwrap`, `expect` (its
        // literal too), index and `assert_eq!` carry formatting arguments,
        // which are not rendered: core::fmt would cost about 5 KiB of flash
        // (ksk-184d).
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

// One of this crate's `unsafe` items, listed in the `unsafe` register in
// docs/decisions.md (user decision 2026-11-27): cortex-m-rt requires
// HardFault and the default handler to be declared `unsafe fn`. They do
// nothing unsafe themselves: interrupts off, the same register writes as
// the panic handler (heater, PWM output, driver enable and STEP pins to
// their safe levels), then spin. With the IWDG running it resets the chip
// about 0.5 s later; without it the pins stay safe. Before this a
// non-panic HardFault spun in cortex-m-rt's default handler with every pin
// as it was (a heater phase could stay on).

/// HardFault (any fault that is not a panic): outputs safe, then halt.
#[allow(unsafe_code)]
#[cortex_m_rt::exception]
unsafe fn HardFault(frame: &cortex_m_rt::ExceptionFrame) -> ! {
    cortex_m::interrupt::disable();
    crate::hal::force_safe_terminal();
    crate::hal::force_status_led_on();
    // After a panic (its `udf`) the logger is already taken: nothing more.
    // A HardFault from a stack overflow may fault again here (lockup on the
    // M0+); the pins are already safe, only the message is lost. On the
    // F103xB (20 KiB, Katapult's RAM is the whole part) the stack is at the
    // top of RAM above the statics, as on the G0: an overflow runs over
    // `.bss` and `.data` before anything faults (K-549).
    if crate::logger::enter_panic() {
        defmt::error!("hard fault at pc {=u32:#010x}", frame.pc());
    }
    loop {
        cortex_m::asm::nop();
    }
}

/// Any exception or interrupt without a handler: outputs safe, then halt.
#[allow(unsafe_code)]
#[cortex_m_rt::exception]
unsafe fn DefaultHandler(_irqn: i16) -> ! {
    cortex_m::interrupt::disable();
    crate::hal::force_safe_terminal();
    crate::hal::force_status_led_on();
    loop {
        cortex_m::asm::nop();
    }
}
