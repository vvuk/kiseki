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
//!   `SYSCLK_HZ` (SysTick source, motion tick), `sysclk_hz()` (the core
//!   clock the image runs at: the constant, except on the F1's fallback
//!   tree), `TIM2_CLOCK_HZ` (checked
//!   against embassy's timer clock at boot), `CLOCK_DESC` (boot log),
//!   `before_init() -> Result<(), Fail>` (checks while the reset clocks
//!   run; `Err` = init from `fallback_rcc_config()`, a crystal-free tree
//!   with the same SYSCLK, TIM2 and USB clocks, and run locked out; the
//!   F1's fallback tree is 64 MHz and has no USB clock: `usb_clock_ok()`),
//!   `after_init(&mut cortex_m::Peripherals, &TickTimer, crystal) -> [Result<(), Fail>; 2]`
//!   (caches; crystal and USB supply checks, each failure a lock-out,
//!   `kiseki_fw_support::boot_check`);
//! * pins before init: `enable_gpio_clocks()`, `gpio_block(port)`: the
//!   safe-pins-first PAC sequence (`hal::safe_outputs_early`) and the
//!   fault handlers' BSRR writes; `pin_output`, `pin_alternate`,
//!   `pin_high_speed`: a pin's mode by register writes (the MODER/AFR/
//!   OSPEEDR versions below for the G0 and H7, CRL/CRH in `f1.rs`);
//! * IWDG: `start_watchdog()`, `feed()`; reset flags: `take_reset_cause()`;
//! * USB: `UsbIrqs`, `UsbPeriph`, `UsbDriver<'d>`, `usb_driver(...)`;
//! * thermistor ADC: `Thermistors` (`new(adc, channels)`, `read(i)` as a
//!   12-bit value, the wire's scale), plus `AnalogIn` where the family
//!   needs its own channel type;
//! * the step outputs: `settle_gpio(port)` (posted GPIO stores performed
//!   before the next counter read), `PRIO_SCHEME`, `BURST_PERIOD` (the
//!   motion tick period of a burst or precise-dma image, in device
//!   ticks); with precise-ring (the
//!   G0, H7 and F4) `RING_FAMILY` (the ring's cost terms and constants,
//!   `kiseki_fw_support::step_event_ring::RingFamily`) and
//!   `ring_mask_barrier()` (after `precise_ring::stop`'s NVIC mask).
//!
//! The shared defaults below are gated on a **positive** family list,
//! never `not(chip_family = ...)`: a default compiled for a new family
//! would silently override that family's own item from
//! `pub use family::*` (a local item wins over a glob import without a
//! warning). With positive lists a new family fails to build until it is
//! added to each list or provides the item itself.
//!
//! The F1 has no 32-bit timer; it also provides the device tick
//! (`TickTimer`, a cascaded TIM2/TIM3 pair) that `hal.rs` builds on TIM2
//! for the others.
//!
//! The Katapult request slot is placed by `build.rs` (memory.x) from the
//! family's RAM (`kiseki_fw_support::chip::ram`); the CAN link exists for
//! the G0 (FDCAN) and the F1 (bxCAN; an F1 image has USB or CAN, never
//! both), the eddy probe bus for the G0 and the F1
//! (build.rs refuses them elsewhere).

#[cfg(chip_family = "g0")]
mod g0;
#[cfg(chip_family = "g0")]
pub use g0::*;

#[cfg(chip_family = "h7")]
mod h7;
#[cfg(chip_family = "h7")]
pub use h7::*;

#[cfg(chip_family = "f1")]
mod f1;
#[cfg(chip_family = "f1")]
pub use f1::*;

#[cfg(chip_family = "f4")]
mod f4;
#[cfg(chip_family = "f4")]
pub use f4::*;

/// Whether the clock tree the image runs can clock the USB device: always
/// on the G0 (HSI48 with the CRS) and the H7 (the fallback tree keeps the
/// USB clock); the F1 and the F4 have their own (`f1.rs`, `f4.rs`: no USB
/// on their fallback trees).
#[cfg(all(link_usb, any(chip_family = "g0", chip_family = "h7")))]
pub fn usb_clock_ok() -> bool {
    true
}

/// The precise-ring player's counter and compare (`precise_ring.rs`
/// `Io`) on the G0, H7 and F4: TIM2 is the 32-bit device clock, so a read
/// is its CNT and the compare its CCR1, 32 bits wide; there is no short
/// counter (`RING_FAMILY.counter_mask` is the whole counter, asserted).
/// The F1's are in `f1.rs` (TIM2 is the low half of its device clock).
#[cfg(all(
    step_precise_ring,
    any(chip_family = "g0", chip_family = "h7", chip_family = "f4")
))]
mod ring_counter {
    use embassy_stm32::pac;

    const _: () = assert!(super::RING_FAMILY.counter_mask == u32::MAX);

    /// The device tick: TIM2's CNT (one load).
    #[inline(always)]
    pub fn ring_now() -> u32 {
        pac::TIM2.cnt().read()
    }

    /// The same: the whole counter is one load here (the player never
    /// calls it: `RING_FAMILY.counter_mask` is the whole counter).
    #[inline(always)]
    pub fn ring_now_short() -> u32 {
        ring_now()
    }

    /// CCR1 = `at`, all 32 bits (taken at once: OC1PE is 0).
    #[inline(always)]
    pub fn ring_compare(at: u32) {
        pac::TIM2.ccr(0).write_value(at);
    }
}
#[cfg(all(
    step_precise_ring,
    any(chip_family = "g0", chip_family = "h7", chip_family = "f4")
))]
pub use ring_counter::*;

/// The drive speed of the firmware's outputs (`hal::OutPin`): OSPEEDR
/// "high" on the G0, H7 and F4.
#[cfg(any(chip_family = "g0", chip_family = "h7", chip_family = "f4"))]
pub const OUT_SPEED: embassy_stm32::gpio::Speed = embassy_stm32::gpio::Speed::High;

/// Pin `n` of `g` a general-purpose output (MODER; the output data
/// register keeps its level). G0, H7 and F4: the same GPIO block.
#[cfg(any(chip_family = "g0", chip_family = "h7", chip_family = "f4"))]
#[inline(always)]
pub fn pin_output(g: embassy_stm32::pac::gpio::Gpio, n: usize) {
    if n < 16 {
        g.moder()
            .modify(|w| w.set_moder(n, embassy_stm32::pac::gpio::vals::Moder::OUTPUT));
    }
}

/// Pin `n` of `g` to alternate function `af`: AFR first, then MODER.
#[cfg(any(chip_family = "g0", chip_family = "h7", chip_family = "f4"))]
#[allow(dead_code)] // boards without a hardware-PWM output
pub fn pin_alternate(g: embassy_stm32::pac::gpio::Gpio, n: usize, af: u8) {
    if n < 16 {
        g.afr(n / 8).modify(|w| w.set_afr(n % 8, af));
        g.moder()
            .modify(|w| w.set_moder(n, embassy_stm32::pac::gpio::vals::Moder::ALTERNATE));
    }
}

/// Pin `n` of `g` at its fastest output edges (OSPEEDR).
#[cfg(any(chip_family = "g0", chip_family = "h7", chip_family = "f4"))]
#[allow(dead_code)] // bench images only (step mirror)
pub fn pin_high_speed(g: embassy_stm32::pac::gpio::Gpio, n: usize) {
    if n < 16 {
        g.ospeedr()
            .modify(|w| w.set_ospeedr(n, embassy_stm32::pac::gpio::vals::Ospeedr::HIGH_SPEED));
    }
}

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
