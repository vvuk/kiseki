// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! STM32G0B1 (Cortex-M0+): SKR Mini E3 V3.0, EBB36.

use crate::board;
use embassy_stm32::Peri;
use embassy_stm32::adc::{Adc, AnyAdcChannel, SampleTime};
use embassy_stm32::pac;
use embassy_stm32::pac::iwdg::vals::{Key, Pr};
use embassy_stm32::peripherals::ADC1;
#[cfg(link_usb)]
use embassy_stm32::peripherals::USB;
use embassy_stm32::rcc::{
    Hse, HseMode, Hsi48Config, Pll, PllMul, PllPreDiv, PllRDiv, PllSource, Sysclk, mux,
};
use embassy_stm32::time::Hertz;
#[cfg(link_usb)]
use embassy_stm32::{bind_interrupts, peripherals, usb};
use kiseki_proto::ResetCause;

/// Core clock (SYSCLK), set by [`rcc_config`].
pub const SYSCLK_HZ: u32 = 64_000_000;

/// The core clock the image runs at: always [`SYSCLK_HZ`] (the fallback
/// tree keeps the same SYSCLK; the F1's fallback does not, `f1.rs`).
#[inline(always)]
pub fn sysclk_hz() -> u32 {
    SYSCLK_HZ
}

/// The burst step output's motion tick period in device ticks: the G0's
/// measured model (`kiseki_fw_support::step::G0_BURST_PERIOD`, 10 kHz).
#[cfg_attr(step_precise_ring, allow(dead_code))]
pub const BURST_PERIOD: u32 = kiseki_fw_support::step::G0_BURST_PERIOD;

/// TIM2's clock (APB timer clock = SYSCLK at these prescalers).
pub const TIM2_CLOCK_HZ: u32 = 64_000_000;

/// SPI1/SPI2 kernel clock: PCLK = SYSCLK at these prescalers (the driver
/// SPI bus, `driver_spi.rs`, asserts its SCK from it).
#[allow(dead_code)]
pub const SPI_KERNEL_HZ: u32 = SYSCLK_HZ;

/// Before `embassy_stm32::init`: start the crystal through the PAC and
/// wait for HSERDY with a bound, because embassy's own wait
/// (`while !hserdy`) has none and a dead or missing crystal would hang the
/// boot with the link down. The frequency is not measured (the G0's PLL
/// input range admits every crystal the board files declare; a wrong
/// `hse-hz` shows as a wrong tick rate against the host). `Err` = run
/// from [`fallback_rcc_config`], locked out (`BootCheck`, `HSE_START`).
pub fn before_init() -> Result<(), kiseki_fw_support::boot_check::Fail> {
    if board::HSE_HZ.is_none() {
        return Ok(());
    }
    let cr = pac::RCC.cr();
    cr.modify(|w| {
        w.set_hsebyp(false);
        w.set_hseon(true);
    });
    // At least 10 ms at the reset clock (HSI16; each pass is several
    // cycles, a volatile read included). The crystal starts in about 2 ms
    // (typical, datasheet figure assumed).
    let mut ready = false;
    for _ in 0..160_000u32 {
        if cr.read().hserdy() {
            ready = true;
            break;
        }
    }
    if ready {
        return Ok(());
    }
    // Off again unless it clocks the running tree (a bootloader's PLL).
    if pac::RCC.cfgr().read().sws() == pac::rcc::vals::Sw::HSI {
        cr.modify(|w| w.set_hseon(false));
    }
    Err(kiseki_fw_support::boot_check::Fail::new(
        kiseki_proto::boot_check::HSE_START,
        0,
        "crystal check: the HSE did not start within 10 ms (no crystal?)",
    ))
}

/// The clock tree after a failed [`before_init`]: the same 64 MHz tree
/// with the PLL on HSI16 (/ 4 = 4 MHz, so SYSCLK, TIM2 and the tick are
/// unchanged; USB from HSI48 + CRS as always). CAN: the FDCAN kernel clock
/// from PLLQ = 128 / 8 = 16 MHz (no HSI16 choice in FDCANSEL), with the
/// build's prescaler scaled to match ([`CAN_FALLBACK_PRESCALER_MUL`]):
/// the bit rate is then only as accurate as HSI16 (`fw/README.md`).
pub fn fallback_rcc_config() -> embassy_stm32::rcc::Config {
    let mut rcc = rcc_config();
    rcc.hse = None;
    if let Some(pll) = rcc.pll.as_mut() {
        pll.source = PllSource::HSI;
        pll.prediv = PllPreDiv::DIV4;
        #[cfg(link_can)]
        {
            pll.divq = Some(embassy_stm32::rcc::PllQDiv::DIV8);
        }
    }
    #[cfg(link_can)]
    {
        rcc.mux.fdcansel = mux::Fdcansel::PLL1_Q;
    }
    rcc
}

/// FDCAN kernel clock of [`fallback_rcc_config`] over the crystal's.
#[cfg(link_can)]
pub const CAN_FALLBACK_PRESCALER_MUL: u16 = {
    const KERNEL: u32 = 16_000_000;
    assert!(KERNEL.is_multiple_of(board::CAN_CLOCK_HZ));
    (KERNEL / board::CAN_CLOCK_HZ) as u16
};

/// Clock tree for the boot log.
pub const CLOCK_DESC: &str = "64 MHz";

/// 64 MHz SYSCLK from the PLL: source / M = 4 MHz, x32 = 128 MHz VCO, / 2.
///
/// USB needs 48 MHz within 0.25 %. It comes from HSI48 trimmed by the CRS
/// against the host's 1 kHz start-of-frame packets (the usual crystal-less
/// USB setup on the G0): the PLL cannot make 48 MHz with a 64 MHz SYSCLK
/// from this VCO, and HSI48 + CRS works on boards with or without a crystal.
pub fn rcc_config() -> embassy_stm32::rcc::Config {
    let mut rcc = embassy_stm32::rcc::Config::default();
    let source = match board::HSE_HZ {
        Some(hz) => {
            rcc.hse = Some(Hse {
                freq: Hertz(hz),
                mode: HseMode::Oscillator,
            });
            PllSource::HSE
        }
        None => PllSource::HSI,
    };
    rcc.pll = Some(Pll {
        source,
        prediv: PllPreDiv::from_bits(board::PLL_M - 1),
        mul: PllMul::MUL32,
        divp: None,
        divq: None,
        divr: Some(PllRDiv::DIV2),
    });
    rcc.sys = Sysclk::PLL1_R;
    rcc.hsi48 = Some(Hsi48Config {
        sync_from_usb: true,
    });
    rcc.mux.usbsel = mux::Usbsel::HSI48;
    // CAN: the FDCAN kernel clock straight from the crystal (build.rs
    // requires one and derives the bit timing from it).
    #[cfg(link_can)]
    {
        rcc.mux.fdcansel = mux::Fdcansel::HSE;
    }
    rcc
}

/// After `embassy_stm32::init`: flash prefetch on, the device tick
/// frozen while a debug probe halts the core, and the flash settings in
/// the boot log. Never fails on the G0 (no caches to check; the PLL input
/// is a fixed 4 MHz from a crystal the build checked to be a multiple of
/// 4 MHz; no USB supply to check): both results (crystal, USB supply, as
/// on the H7) are `Ok`.
///
/// **Prefetch** (FLASH_ACR.PRFTEN, bit 8 in stm32-metapac's `flash_g0x1`):
/// embassy-stm32 sets LATENCY (2 wait states at 64 MHz) and leaves the
/// instruction cache on (its reset value) but prefetch off (hardware test
/// 17 read FLASH_ACR = 0x00040602). With 2 wait states every sequential
/// fetch the cache misses stalls the M0+; prefetch reads the next flash
/// word ahead. It only changes timing, never behaviour.
///
/// **TIM2 frozen in debug halt** (DBGMCU_APB1FZR.DBG_TIM2_STOP, bit 0): the
/// motion interrupt's cost and lateness statistics subtract TIM2 readings;
/// with TIM2 running while a debug probe halted the core inside the interrupt,
/// the halt's duration was counted as cost (hardware test 17 read
/// `tick_cost_max` 420 087 254 = 52 s). Frozen, device time stands still
/// with the core. Only a debug halt is affected.
pub fn after_init(
    _cp: &mut cortex_m::Peripherals,
    _clock: &crate::hal::TickTimer,
    _crystal: bool,
) -> [Result<(), kiseki_fw_support::boot_check::Fail>; 2] {
    pac::FLASH.acr().modify(|w| w.set_prften(true));
    pac::RCC.apbenr1().modify(|w| w.set_dbgen(true));
    pac::DBGMCU.apb1fzr().modify(|w| w.set_tim2(true));
    let acr = pac::FLASH.acr().read();
    defmt::info!(
        "flash: FLASH_ACR {=u32:#010x} (latency {}, prefetch {}, I-cache {}, I-cache reset {})",
        acr.0,
        acr.latency().to_bits(),
        acr.prften(),
        acr.icen(),
        acr.icrst()
    );
    // The image's limit (a bench image's `steps-per-tick-limit` included);
    // the fitted one too when they differ (K-774 review finding 3).
    #[cfg(step_precise_ring)]
    if board::MAX_STEPS_PER_TICK == crate::precise_ring::LIMITS.steps_per_tick {
        defmt::warn!(
            "timed step output (step-output \"precise-ring\") is EXPERIMENTAL and not run on hardware: limit {} steps per motor per motion tick, some steps late by a few us (Embassy critical sections); default builds use burst",
            board::MAX_STEPS_PER_TICK
        );
    } else {
        defmt::warn!(
            "timed step output (step-output \"precise-ring\") is EXPERIMENTAL and not run on hardware: limit {} steps per motor per motion tick (the image's steps-per-tick-limit; fitted {}), some steps late by a few us (Embassy critical sections); default builds use burst",
            board::MAX_STEPS_PER_TICK,
            crate::precise_ring::LIMITS.steps_per_tick
        );
    }
    [Ok(()), Ok(())]
}

/// Clock the GPIO ports the safe-level code writes (before init).
pub fn enable_gpio_clocks() {
    pac::RCC.gpioenr().modify(|w| {
        w.set_gpioaen(true);
        w.set_gpioben(true);
        w.set_gpiocen(true);
        w.set_gpioden(true);
        w.set_gpiofen(true);
    });
}

/// Make the step output's BSRR stores reach the pins before the next
/// counter read (`StepIo::settle`): nothing on the G0, whose GPIO sits on
/// the single-cycle IOPORT (a store completes before the next access).
#[inline(always)]
pub fn settle_gpio(_g: pac::gpio::Gpio) {}

/// The precise-ring model of this family (`step_event_ring::G0_RING`:
/// ESTIMATES, 5 kHz motion tick, the M0+'s run cap and entry overhead).
#[cfg(step_precise_ring)]
pub const RING_FAMILY: kiseki_fw_support::step_event_ring::RingFamily =
    kiseki_fw_support::step_event_ring::G0_RING;

/// After `precise_ring::stop`'s NVIC mask: nothing on the G0 (its code
/// kept as hwtest 390 measures it; the first pin write is past the
/// window in which a pending request can still be taken,
/// `precise_ring::stop`).
#[cfg(step_precise_ring)]
#[inline(always)]
pub fn ring_mask_barrier() {}

/// GPIO register block of port `port` (A = 0).
pub const fn gpio_block(port: u8) -> Option<pac::gpio::Gpio> {
    Some(match port {
        0 => pac::GPIOA,
        1 => pac::GPIOB,
        2 => pac::GPIOC,
        3 => pac::GPIOD,
        4 => pac::GPIOE,
        5 => pac::GPIOF,
        _ => return None,
    })
}

/// IWDG reload for `status::WATCHDOG_TIMEOUT_MS` at LSI 32 kHz / 4
/// (8 kHz): 4000 counts = 500 ms (12-bit counter, at most 4095).
const RELOAD: u16 = (crate::status::WATCHDOG_TIMEOUT_MS * 8 - 1) as u16;
const _: () = assert!(crate::status::WATCHDOG_TIMEOUT_MS * 8 - 1 <= 0xFFF);

/// Start the IWDG (500 ms) with plain register writes (no peripheral
/// ownership needed, so it can run before `embassy_stm32::init`). Also
/// freezes it while a debug probe halts the core (DBGMCU), so breakpoints
/// do not reset the chip. Cannot be undone.
pub fn start_watchdog() {
    pac::RCC.apbenr1().modify(|w| w.set_dbgen(true));
    pac::DBGMCU.apb1fzr().modify(|w| w.set_iwdg(true));
    let iwdg = pac::IWDG;
    // Start first (this also forces the LSI on), then configure.
    iwdg.kr().write(|w| w.set_key(Key::START));
    iwdg.kr().write(|w| w.set_key(Key::ENABLE));
    iwdg.pr().write(|w| w.set_pr(Pr::DIVIDE_BY4));
    iwdg.rlr().write(|w| w.set_rl(RELOAD));
    // The new values take effect after a few LSI cycles; wait for that,
    // bounded (the reset values are /4 and 4095, i.e. 512 ms, so leaving
    // early is harmless).
    for _ in 0..100_000u32 {
        let sr = iwdg.sr().read();
        if !sr.pvu() && !sr.rvu() {
            break;
        }
    }
    feed();
}

/// Reload the IWDG counter.
pub fn feed() {
    pac::IWDG.kr().write(|w| w.set_key(Key::RESET));
}

/// Leave Katapult's request in its slot (`boot.rs`) just before the system
/// reset: two 32-bit stores, low word first. The G0B1's SRAM has at most
/// a parity bit per byte, no ECC word (RM0444 Rev 6 §2.3, pp. 66-67), so
/// a 32-bit store is complete on its own; works on the SKR (hwtest 231).
pub fn store_katapult_request(slot: &crate::boot::RequestSlot, [lo, hi]: [u32; 2]) {
    use core::sync::atomic::Ordering;
    let [slot_lo, slot_hi] = &slot.0;
    slot_lo.store(lo, Ordering::SeqCst);
    slot_hi.store(hi, Ordering::SeqCst);
}

/// Read and clear the reset flags (RCC_CSR; RMVF clears them, so the next
/// boot reports only its own cause).
pub fn take_reset_cause() -> ResetCause {
    let csr = pac::RCC.csr().read();
    let cause = ResetCause {
        power: csr.pwrrstf(),
        pin: csr.pinrstf(),
        software: csr.sftrstf(),
        independent_watchdog: csr.iwdgrstf(),
        window_watchdog: csr.wwdgrstf(),
        low_power: csr.lpwrrstf(),
        option_byte: csr.oblrstf(),
    };
    pac::RCC.csr().modify(|w| w.set_rmvf(true));
    cause
}

/// OUT packet staging the USB driver needs: none (the FS device core
/// has its own packet memory).
#[cfg(link_usb)]
pub const USB_EP_OUT_BYTES: usize = 0;

#[cfg(link_usb)]
bind_interrupts!(pub struct UsbIrqs {
    USB_UCPD1_2 => usb::InterruptHandler<peripherals::USB>;
});

/// The USB device peripheral (USB FS device core).
#[cfg(link_usb)]
pub type UsbPeriph = USB;

/// The USB device driver.
#[cfg(link_usb)]
pub type UsbDriver<'d> = usb::Driver<'d, USB>;

/// The USB driver on the board's D+/D- pins (`_ep_out` is empty).
#[cfg(link_usb)]
pub fn usb_driver<'d>(
    periph: Peri<'d, USB>,
    dp: Peri<'d, impl usb::DpPin<USB>>,
    dm: Peri<'d, impl usb::DmPin<USB>>,
    _ep_out: &'d mut [u8],
) -> UsbDriver<'d> {
    usb::Driver::new(periph, UsbIrqs, dp, dm)
}

/// The USB stack saw a bus reset: nothing to do on the FS device core. Its
/// driver derives every endpoint's state from the USB_CHEPnR registers,
/// which a USB reset clears in hardware (RM0444 Rev 6, section 37.6.7,
/// p. 1280) and the host's SetConfiguration sets up again, so no transfer
/// of the old session stays armed (the OTG core needs this, `chip/h7.rs`).
#[cfg(link_usb)]
pub fn usb_bus_reset() {}

/// The thermistor inputs on ADC1 (12 bit, the wire's resolution).
pub struct Thermistors {
    adc: Adc<'static, ADC1>,
    pins: [AnyAdcChannel<'static, ADC1>; board::ADC_COUNT],
}

impl Thermistors {
    /// Bring up ADC1 (`Adc::new` calibrates, ADCAL).
    pub fn new(
        adc: Peri<'static, ADC1>,
        pins: [AnyAdcChannel<'static, ADC1>; board::ADC_COUNT],
    ) -> Self {
        Self {
            adc: Adc::new(adc),
            pins,
        }
    }

    /// The ADC, for the CAN nonce's noise samples (before sampling starts).
    #[cfg_attr(not(link_can), allow(dead_code))]
    pub fn adc_mut(&mut self) -> &mut Adc<'static, ADC1> {
        &mut self.adc
    }

    /// One conversion of channel `i` (12 bit; 160.5 ADC clocks of sample
    /// time for the high-impedance divider; about 11 µs at 16 MHz).
    ///
    /// No channel shift is possible here (the H723's ADC3 hazard,
    /// `kiseki_fw_support::adc_seq`): embassy-stm32 0.6 `adc/v3.rs`
    /// `blocking_read` stops any running conversion (ADSTP, waits for
    /// ADSTART = 0), clears EOS and EOC before ADSTART, and waits for EOS
    /// of this conversion before reading DR. Its waits are unbounded: an
    /// ADC that never ends a conversion hangs this task, which fails safe
    /// (no new samples: fw-core's stale rule turns the heaters off; the
    /// executor stalls, so the supervisor stops feeding the IWDG, or the
    /// stall check in `kiseki_fw_support::stall` acts without it).
    pub fn read(&mut self, i: usize) -> Option<u16> {
        let pin = self.pins.get_mut(i)?;
        let v = self.adc.blocking_read(pin, SampleTime::CYCLES160_5);
        Some(kiseki_fw_support::clock::adc_to_12bit(v, 12))
    }
}

/// NVIC lines on the STM32G0B1: positions 0 to 30 (stm32-metapac 21.0.0
/// `stm32g0b1re`/`rc`/`cb` `Interrupt`, last `CEC = 30`).
pub const NVIC_LINES: u16 = 31;
const _: () = assert!(embassy_stm32::interrupt::Interrupt::CEC as u16 + 1 == NVIC_LINES);

/// Implemented priority bits (2 on the Cortex-M0+: four levels).
pub const PRIO_BITS: u8 = embassy_stm32::NVIC_PRIO_BITS;
const _: () = assert!(PRIO_BITS == 2);

/// Priorities embassy-stm32 sets itself during `init` (embassy-stm32 0.6.0
/// `src/lib.rs` `Config`, default `Priority::P0`; `src/dma/dma_bdma.rs`
/// line 448 `set_priority_with_cs`): DMA1/DMA2 (a BDMA-type controller
/// in embassy's terms), moved to the HAL level. Through
/// [`super::hal_priority`], not a named `Priority` (that would be level 0
/// here: ksk-azro); boot overwrites every line afterwards anyway.
pub fn hal_interrupt_config(config: &mut embassy_stm32::Config) {
    config.bdma_interrupt_priority = super::hal_priority();
}

// The driver lines of `kiseki_fw_support::irq_prio::G0B1_DRIVER_LINES`
// (tested against the scheme on the host) are this chip's lines.
const _: () = {
    use embassy_stm32::interrupt::Interrupt as I;
    let t = kiseki_fw_support::irq_prio::G0B1_DRIVER_LINES;
    let real = [
        I::USB_UCPD1_2,
        I::DMA1_CHANNEL1,
        I::DMA1_CHANNEL2_3,
        I::DMA1_CH4_7_DMA2_CH1_5_DMAMUX1_OVR,
        I::TIM3_TIM4,
        I::TIM16_FDCAN_IT0,
        I::TIM17_FDCAN_IT1,
        I::I2C1,
        I::I2C2_3,
        I::USART1,
        I::USART2_LPUART2,
        I::USART3_4_5_6_LPUART1,
    ];
    assert!(t.len() == real.len());
    let mut i = 0;
    while i < t.len() {
        assert!(t[i].1 == real[i] as u16);
        i += 1;
    }
};

/// The priority scheme of this build (`kiseki_fw_support::irq_prio`):
/// burst step output SysTick 0, every line 2; precise-ring TIM2 (the
/// step event interrupt, NVIC position 15, RM0444 Rev 6 table 61, p. 313)
/// 0, SysTick 1, every other line 2.
#[cfg(not(step_precise_ring))]
pub const PRIO_SCHEME: kiseki_fw_support::irq_prio::Scheme =
    kiseki_fw_support::irq_prio::Scheme::BURST;
/// See the burst build's.
#[cfg(step_precise_ring)]
pub const PRIO_SCHEME: kiseki_fw_support::irq_prio::Scheme =
    kiseki_fw_support::irq_prio::Scheme::precise_ring(
        embassy_stm32::interrupt::Interrupt::TIM2 as u16,
    );

/// Every NVIC line to its level, SysTick to the motion level
/// ([`PRIO_SCHEME`], `kiseki_fw_support::irq_prio`). Before SysTick is started and before
/// any driver other than embassy's time driver (TIM4, vector `TIM3_TIM4`, enabled in `init`
/// at its reset priority 0) has unmasked a line; embassy's `enable`
/// unmasks without touching the priority (embassy-hal-internal 0.5.0
/// `src/interrupt.rs` line 151), so the levels set here hold for every
/// driver created later.
pub fn set_interrupt_priorities(cp: &mut cortex_m::Peripherals) {
    use kiseki_fw_support::irq_prio::encode;
    // ARMv6-M: IPR0..IPR7 are 32-bit words of four lines each, word
    // access only (cortex-m 0.7.10 `src/peripheral/nvic.rs` line 75); the
    // 8 words cover lines 0 to 31, line 4k + b in byte b of word k.
    for (k, ipr) in cp.NVIC.ipr.iter().enumerate() {
        let mut word = 0u32;
        for b in 0..4u32 {
            let line = (k as u32 * 4 + b) as u16;
            word |= u32::from(encode(PRIO_SCHEME.line_level(line), PRIO_BITS)) << (8 * b);
        }
        // SAFETY: a plain store to an NVIC priority register (always
        // implemented on ARMv6-M); changing a priority cannot break memory
        // safety. Lines `init` already enabled (the TIM4 time driver, the
        // DMA lines) change priority while enabled, which the architecture
        // permits for a line that is not active (architecture rule, section not
        // re-checked in the ARMv6-M ARM: the new
        // priority applies from the next arbitration); main runs in thread
        // mode, so no line is active here, and a pending one is taken at
        // its new level. Every line gets the HAL level below SysTick
        // (which is not running yet), except, with precise-ring, TIM2
        // above it (not unmasked yet: `precise_ring::start`).
        #[allow(unsafe_code)]
        unsafe {
            ipr.write(word)
        };
    }
    // SAFETY: SHPR3's SysTick byte (cortex-m 0.7.10 `src/peripheral/scb.rs`
    // line 1089); `unsafe` there because a priority change can break
    // priority-based critical sections, and none are used (every lock in
    // this firmware is a PRIMASK critical section).
    #[allow(unsafe_code)]
    unsafe {
        cp.SCB.set_priority(
            cortex_m::peripheral::scb::SystemHandler::SysTick,
            encode(PRIO_SCHEME.systick, PRIO_BITS),
        )
    };
}

/// The priorities as the registers hold them now.
pub fn read_priorities(nvic: &cortex_m::peripheral::NVIC) -> kiseki_fw_support::irq_prio::Readback {
    let words: [u32; 8] = core::array::from_fn(|i| nvic.ipr.get(i).map_or(0, |r| r.read()));
    let lines = kiseki_fw_support::irq_prio::word_lines(&words, NVIC_LINES);
    kiseki_fw_support::irq_prio::Readback::from_raw_for(
        cortex_m::peripheral::SCB::get_priority(cortex_m::peripheral::scb::SystemHandler::SysTick),
        lines,
        PRIO_BITS,
        PRIO_SCHEME,
    )
}
