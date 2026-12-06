// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The chip boundary: everything that differs between chip families.
//!
//! `build.rs` maps the board file's `mcu` to a family
//! (`kiseki_fw_support::chip::Family`) and sets `cfg(chip_family = ...)`;
//! exactly one of the modules below is compiled and re-exported here. The
//! rest of the crate (fw-core glue, links, motion interrupt, supervisor,
//! step output, input table) is chip-independent and uses only these items
//! (plus Embassy's portable drivers: GPIO, TIM2 as a 32-bit timer, UID,
//! SysTick from cortex-m).
//!
//! Every family module provides:
//!
//! * clocks: `rcc_config()` (embassy RCC config from the board's crystal),
//!   `SYSCLK_HZ` (SysTick source, motion tick), `TIM2_CLOCK_HZ` (checked
//!   against embassy's timer clock at boot), `CLOCK_DESC` (boot log),
//!   `before_init() -> Result<(), Fail>` (checks while the reset clocks
//!   run; `Err` = init from `fallback_rcc_config()`, a crystal-free tree
//!   with the same SYSCLK, TIM2 and USB clocks, and run locked out),
//!   `after_init(&mut cortex_m::Peripherals, &TickTimer, crystal) -> [Result<(), Fail>; 2]`
//!   (caches; crystal and USB supply checks, each failure a lock-out,
//!   `kiseki_fw_support::boot_check`);
//! * pins before init: `enable_gpio_clocks()`, `gpio_block(port)`: the
//!   safe-pins-first PAC sequence (`hal::safe_outputs_early`) and the
//!   fault handlers' BSRR writes;
//! * IWDG: `start_watchdog()`, `feed()`; reset flags: `take_reset_cause()`;
//! * USB: `UsbIrqs`, `UsbPeriph`, `UsbDriver<'d>`, `usb_driver(...)`;
//! * thermistor ADC: `Thermistors` (`new(adc, channels)`, `read(i)` as a
//!   12-bit value, the wire's scale), plus `AnalogIn` where the family
//!   needs its own channel type.
//!
//! The Katapult request slot is placed by `build.rs` (memory.x) from the
//! family's RAM (`kiseki_fw_support::chip::ram`); the CAN link and the
//! eddy probe bus exist for the G0 only (build.rs refuses them elsewhere).

#[cfg(chip_family = "g0")]
mod g0;
#[cfg(chip_family = "g0")]
pub use g0::*;

#[cfg(chip_family = "h7")]
mod h7;
#[cfg(chip_family = "h7")]
pub use h7::*;

/// The HAL level ([`kiseki_fw_support::irq_prio::HAL`]) as the register
/// byte of this chip, in the form embassy-stm32's `Priority` carries it.
/// Every priority this firmware hands embassy goes through
/// [`hal_priority`]: embassy-stm32's named `Priority::P<n>` variants are
/// 4-bit encodings on every chip, so `P2` is level 0 on the G0B1
/// (`kiseki_fw_support::irq_prio` module docs, bean ksk-azro). A chip
/// whose level the enum cannot carry fails the build here.
const HAL_PRIORITY_BYTE: u8 = match kiseki_fw_support::irq_prio::embassy_stm32_byte(
    kiseki_fw_support::irq_prio::HAL,
    PRIO_BITS,
) {
    Some(b) => b,
    None => panic!("embassy-stm32's Priority cannot carry the HAL level on this chip"),
};

/// The HAL level as an embassy-stm32 `Priority` (see [`HAL_PRIORITY_BYTE`]).
pub fn hal_priority() -> embassy_stm32::interrupt::Priority {
    embassy_stm32::interrupt::Priority::from(HAL_PRIORITY_BYTE)
}
