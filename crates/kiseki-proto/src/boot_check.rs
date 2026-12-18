// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! [`crate::FaultCode::BootCheck`]: the `detail` layout and the causes.
//!
//! `detail` = cause in bits 31..24, a cause-specific value in bits 23..0
//! (saturated). The device sends the first failed check; every failure
//! is in its boot log.

/// The clock tree could not be brought back to its reset state before
/// the crystal check (H7; value = the step, 0-based, in
/// `kiseki_fw_support::rcc_reset::Step` order).
pub const RCC_RESET: u8 = 1;
/// The crystal did not start within 10 ms (H7 and G0; value 0).
pub const HSE_START: u8 = 2;
/// The timer counting the crystal did not count (H7; value 0).
pub const HSE_COUNT: u8 = 3;
/// Crystal against the internal oscillator before the PLL: outside the
/// tolerance (H7; value = measured internal-oscillator cycles).
pub const CRYSTAL_BEFORE: u8 = 4;
/// The device tick timer's clock is not the one the image was built
/// for (value = timer clock in kHz), or (STM32F4) a timer's prescaler did
/// not read back as written (value = the rate it counts at, in kHz).
pub const TICK_CLOCK: u8 = 5;
/// The timer counting the internal oscillator did not count after init
/// (H7; value 0).
pub const HSI_COUNT: u8 = 6;
/// Crystal against the internal oscillator after init: outside the
/// tolerance (H7; value = measured device ticks).
pub const CRYSTAL_AFTER: u8 = 7;
/// The USB transceiver supply is absent (H7 VDD33USB; value 0). No USB
/// link is possible, so a host never sees this one.
pub const USB_SUPPLY: u8 = 8;
/// The motion tick's code copied to SRAM at boot (`tick-in-ram`) does not
/// read back as its flash image (value = index of the first differing
/// word). The motion tick is not started.
pub const RAM_CODE: u8 = 9;
/// The RP2040's PIO step output (`step-output "precise-pio"`) found its
/// pins or its force note wrong at boot, so it never arms (value: 1 a
/// fault force noted before the output was set up; 2 + (GPIO << 8) a
/// STEP pin not low before its hand-over to PIO0, the set-up then not
/// run; 3 + (GPIO << 8) a STEP pin not low after it; 4 + (GPIO << 8) a
/// driver ENABLE pin not on SIO after the set-up, or its output or output
/// enable changed by it; 5 + (GPIO << 8) a STEP or DIR pin not on PIO0
/// after the set-up, or another pin on PIO0).
pub const STEP_OUTPUT: u8 = 10;

/// `detail` for `cause` and `value`.
pub const fn detail(cause: u8, value: u32) -> u32 {
    let v = if value > 0x00FF_FFFF {
        0x00FF_FFFF
    } else {
        value
    };
    ((cause as u32) << 24) | v
}

/// What failed, for a `detail`.
pub const fn describe(detail: u32) -> &'static str {
    match (detail >> 24) as u8 {
        RCC_RESET => "clock tree reset before the crystal check did not complete",
        HSE_START => "crystal did not start (running from the internal oscillator)",
        HSE_COUNT => "crystal check timer did not count (running from the internal oscillator)",
        CRYSTAL_BEFORE => {
            "crystal frequency differs from the board file's hse-hz (running from the internal oscillator)"
        }
        TICK_CLOCK => "device tick timer clock differs from the build's (tick rate wrong)",
        HSI_COUNT => "crystal re-check timer did not count after init",
        CRYSTAL_AFTER => "crystal re-check after init failed",
        USB_SUPPLY => "USB transceiver supply absent",
        RAM_CODE => "motion tick code copied to SRAM did not verify (no motion tick)",
        STEP_OUTPUT => "PIO step output pins or force note wrong at boot (the output never arms)",
        _ => "unknown boot check",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_and_names() {
        assert_eq!(detail(TICK_CLOCK, 200_000), 0x0503_0D40);
        assert_eq!(detail(CRYSTAL_BEFORE, u32::MAX), 0x04FF_FFFF);
        assert!(describe(detail(TICK_CLOCK, 1)).contains("tick"));
        assert!(describe(detail(CRYSTAL_BEFORE, 1)).contains("hse-hz"));
        assert_eq!(describe(0), "unknown boot check");
    }
}
