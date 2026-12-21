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

/// The boot warning of a precise-ring image (each family's `after_init`):
/// the image's step limit, and the model's limit too when they differ (a
/// bench image's `steps-per-tick-limit` lowered it; K-774 review finding
/// 3). `chip` names the family as the message reads, `rate` its motion
/// tick; `how` is the model word: "fitted" on the H7, whose event and
/// fill costs are fitted on hardware, "derived" where the whole model is
/// estimates (`kiseki_fw_support::step_event_ring`).
#[cfg(step_precise_ring)]
fn warn_precise_ring(chip: &str, rate: &str, how: &str) {
    let image = crate::board::MAX_STEPS_PER_TICK;
    let model = crate::precise_ring::LIMITS.steps_per_tick;
    if image == model {
        defmt::warn!(
            "step output precise-ring on the {=str} is EXPERIMENTAL and not run on hardware: {=str} motion tick, limit {} steps per motor per motion tick (ESTIMATED costs), some steps late by a few us (Embassy critical sections); default builds use burst",
            chip,
            rate,
            image
        );
    } else {
        defmt::warn!(
            "step output precise-ring on the {=str} is EXPERIMENTAL and not run on hardware: {=str} motion tick, limit {} steps per motor per motion tick (the image's steps-per-tick-limit; {=str} {}, ESTIMATED costs), some steps late by a few us (Embassy critical sections); default builds use burst",
            chip,
            rate,
            image,
            how,
            model
        );
    }
}

/// The OTG core's device IN endpoints, register by register, for
/// `kiseki_fw_support::otg_in_abort` (the bus-reset IN abort and the CAN
/// bridge's per-endpoint abort): the same synopsys core on the H7 and the
/// F4. The family passes its register block and endpoint count; its
/// `OTG_IN_ENDPOINTS` carries the count's reference-manual source.
#[cfg(all(link_usb, any(chip_family = "f4", chip_family = "h7")))]
struct OtgInRegs {
    regs: embassy_stm32::pac::otg::Otg,
    endpoints: usize,
}

#[cfg(all(link_usb, any(chip_family = "f4", chip_family = "h7")))]
impl kiseki_fw_support::otg_in_abort::OtgIn for OtgInRegs {
    fn endpoints(&self) -> usize {
        self.endpoints
    }
    fn critical<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        cortex_m::interrupt::free(|_| f(self))
    }
    fn armed(&mut self, ep: usize) -> bool {
        self.regs.diepctl(ep).read().epena()
    }
    fn set_nak(&mut self, ep: usize) {
        self.regs.diepctl(ep).modify(|w| w.set_snak(true));
    }
    fn nak_effective(&mut self, ep: usize) -> bool {
        self.regs.diepint(ep).read().inepne()
    }
    fn disable(&mut self, ep: usize) {
        self.regs.diepctl(ep).modify(|w| {
            w.set_snak(true);
            w.set_epdis(true);
        });
    }
    fn clear_flags(&mut self, ep: usize) {
        self.regs.diepint(ep).write(|w| {
            w.set_inepne(true);
            w.set_epdisd(true);
        });
    }
    fn fifo(&mut self, ep: usize) -> u8 {
        self.regs.diepctl(ep).read().txfnum()
    }
    fn ahb_idle(&mut self) -> bool {
        self.regs.grstctl().read().ahbidl()
    }
    fn flush(&mut self, fifo: u8) {
        self.regs.grstctl().write(|w| {
            w.set_txfflsh(true);
            w.set_txfnum(fifo);
        });
    }
    fn flushing(&mut self) -> bool {
        self.regs.grstctl().read().txfflsh()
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

/// Every NVIC line to its level, SysTick to the motion level
/// ([`PRIO_SCHEME`], `kiseki_fw_support::irq_prio`). Same order and
/// reasons as the G0 (`g0.rs`, whose ARMv6-M version stays its own: word
/// access only there): after `init`, before SysTick is started and before
/// any line beyond what `init` itself enabled (the time driver's timer,
/// TIM4 on the F103 and TIM3 on the F4 and the H7, and on those two the
/// DMA lines) is unmasked; embassy's `enable` unmasks without touching
/// the priority (embassy-hal-internal 0.5.0 `src/interrupt.rs` line 151),
/// so the levels set here hold for every driver created later. One copy
/// for the ARMv7-M families (F1, F4, H7): the loop differs only by the
/// family's [`NVIC_LINES`], [`PRIO_BITS`] and [`PRIO_SCHEME`].
#[cfg(any(chip_family = "f1", chip_family = "f4", chip_family = "h7"))]
pub fn set_interrupt_priorities(cp: &mut cortex_m::Peripherals) {
    use kiseki_fw_support::irq_prio::encode;
    // ARMv7-M: one byte per line, byte access allowed (cortex-m 0.7.10
    // `src/peripheral/nvic.rs` line 61).
    for (line, ipr) in cp.NVIC.ipr.iter().take(usize::from(NVIC_LINES)).enumerate() {
        let level = encode(PRIO_SCHEME.line_level(line as u16), PRIO_BITS);
        // SAFETY: a plain store to an implemented NVIC priority byte (the
        // first NVIC_LINES); changing a priority cannot break memory
        // safety. Lines `init` already enabled (embassy's time driver,
        // TIM4 on the F103 and TIM3 on the F4 and the H7, and on those
        // two the DMA lines) change priority while enabled, which the
        // architecture permits for a line that is not active (architecture
        // rule, section not re-checked in the ARMv7-M ARM); main runs
        // in thread mode, so none is active. Every line gets the HAL
        // level below SysTick, which is not running yet, except, with
        // precise-ring, TIM2 above it (not unmasked yet:
        // `precise_ring::start`).
        #[allow(unsafe_code)]
        unsafe {
            ipr.write(level)
        };
    }
    // SAFETY: SHPR3's SysTick byte (cortex-m 0.7.10 `src/peripheral/scb.rs`
    // line 1089); `unsafe` there because a priority change can break
    // priority-based (BASEPRI) critical sections, and none are used
    // (every lock in this firmware is a PRIMASK critical section).
    #[allow(unsafe_code)]
    unsafe {
        cp.SCB.set_priority(
            cortex_m::peripheral::scb::SystemHandler::SysTick,
            encode(PRIO_SCHEME.systick, PRIO_BITS),
        )
    };
}

/// The priorities as the registers hold them now.
#[cfg(any(chip_family = "f1", chip_family = "f4", chip_family = "h7"))]
pub fn read_priorities(nvic: &cortex_m::peripheral::NVIC) -> kiseki_fw_support::irq_prio::Readback {
    kiseki_fw_support::irq_prio::Readback::from_raw_for(
        cortex_m::peripheral::SCB::get_priority(cortex_m::peripheral::scb::SystemHandler::SysTick),
        nvic.ipr
            .iter()
            .take(usize::from(NVIC_LINES))
            .map(|r| r.read()),
        PRIO_BITS,
        PRIO_SCHEME,
    )
}
