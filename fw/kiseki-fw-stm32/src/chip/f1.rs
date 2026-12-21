// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! STM32F103 (Cortex-M3, thumbv7m): the Sovol Zero toolhead (bean
//! ksk-ve3r), built as the STM32F103CB (128 KiB flash, 20 KiB RAM; the
//! toolhead's flash size register reads 128 KiB, hwtest 333, K-549; its
//! package is not read), and the Sovol SV06 ACE toolhead, built as the
//! high-density STM32F103RE (512 KiB, 64 KiB; feature `stm32f103re`: the
//! same code, its own NVIC line count), and the Sovol SV08 main board, the
//! same die in LQFP100 (feature `stm32f103ve`: ports D and E in full). CAN link (bxCAN, `can_link/bxcan.rs`) or USB link
//! (the USB FS device, CDC-ACM like the other STM32 images; ksk-pirk), one
//! per image: the USB device and the bxCAN share their 512-byte packet SRAM
//! and cannot run together (RM0008 Rev 21, section 23.2, p. 622;
//! `kiseki_board::build_target::usb_can_refusal`).
//!
//! References: RM0008 Rev 21 (`stm32f10x_reference_manual_rm0008_rev21.pdf`),
//! DS5319 Rev 20 (`stm32f103x8_xb_datasheet_ds5319_rev20.pdf`, the x8/xB
//! parts) and DS5792 Rev 13 (`stm32f103xc_xd_xe_datasheet_ds5792_rev13.pdf`,
//! the xC/xD/xE parts, whose pin functions match the xB's for the pins
//! cited), cited by section and page below. Nothing in this
//! module has run on hardware (hardware test beans under the Sovol Zero
//! toolhead epic).
//!
//! What differs from the G0 and the H7:
//!
//! * **GPIO** is the F1 block: four bits per pin in CRL/CRH (MODE and
//!   CNF), no MODER/PUPDR/AFR (RM0008 section 9.2.1-9.2.2, p. 171-172,
//!   Table 20 "Port bit configuration table", p. 161). BSRR, IDR and ODR
//!   are where the rest of the firmware expects them.
//! * **No 32-bit timer**: the device tick is TIM2 (low 16 bits, 8 MHz)
//!   cascaded into TIM3 (high 16 bits), TIM3 clocked by TIM2's update
//!   event through its internal trigger ITR1 (RM0008 section 15.3.15
//!   "Timer synchronization", "Using one timer as prescaler for another
//!   timer", p. 398; Table 86 "TIMx Internal trigger connection", p. 409:
//!   TIM3's ITR1 is TIM2). [`TickTimer::now_raw`] reads the pair.
//! * **IWDG** from the LSI of 30..60 kHz (DS5792 Table 26 "LSI oscillator
//!   characteristics", p. 63), not 32 kHz.
//! * **ADC1** read by register writes here (embassy-stm32 0.6's F1 ADC has
//!   only an interrupt-driven read).

use crate::board;
use embassy_stm32::Peri;
use embassy_stm32::pac;
use embassy_stm32::pac::iwdg::vals::{Key, Pr};
use embassy_stm32::peripherals::{ADC1, TIM2};
use embassy_stm32::rcc::{
    ADCPrescaler, AHBPrescaler, APBPrescaler, Hse, HseMode, Pll, PllMul, PllPreDiv, PllSource,
    Sysclk,
};
use embassy_stm32::time::Hertz;
use embassy_stm32::timer::low_level::Timer;
use kiseki_proto::{ResetCause, Tick};

/// Core clock (SYSCLK), set by [`rcc_config`]: 72 MHz.
pub const SYSCLK_HZ: u32 = 72_000_000;

/// The burst step output's motion tick period in device ticks: the G0's
/// (`kiseki_fw_support::step::G0_BURST_PERIOD`, 10 kHz; the F103's own
/// burst model `F1_BURST_COST` keeps the same period, unmeasured).
#[cfg_attr(step_precise_ring, allow(dead_code))]
pub const BURST_PERIOD: u32 = kiseki_fw_support::step::G0_BURST_PERIOD;

/// Core clock of [`fallback_rcc_config`]: 64 MHz.
pub const FALLBACK_SYSCLK_HZ: u32 = 64_000_000;
const _: () = assert!(
    FALLBACK_SYSCLK_HZ.is_multiple_of(crate::motion::MOTION_HZ)
        && FALLBACK_SYSCLK_HZ.is_multiple_of(crate::hal::TICK_HZ)
);

/// The image initialised from [`fallback_rcc_config`] (set by it, before
/// `embassy_stm32::init`).
static ON_FALLBACK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The core clock the image runs at: [`SYSCLK_HZ`], or
/// [`FALLBACK_SYSCLK_HZ`] on the fallback tree. The motion tick's SysTick
/// reload and its grid check take it from here (review of ksk-ve3r,
/// finding 5: from the 72 MHz constant the fallback ran SysTick 1/9 slow
/// and misjudged every tick's lateness).
#[inline]
pub fn sysclk_hz() -> u32 {
    if ON_FALLBACK.load(core::sync::atomic::Ordering::Relaxed) {
        FALLBACK_SYSCLK_HZ
    } else {
        SYSCLK_HZ
    }
}

/// TIM2's clock: APB1 is 36 MHz (its maximum, AHB / 2), and a timer on an
/// APB with a prescaler other than 1 runs at twice the APB clock (RM0008
/// section 7.2 "Clocks", p. 93): 72 MHz.
pub const TIM2_CLOCK_HZ: u32 = 72_000_000;

/// Clock tree for the boot log.
pub const CLOCK_DESC: &str = "72 MHz";

/// Before `embassy_stm32::init`: start the crystal with a bounded wait
/// (embassy-stm32 0.6's F1 RCC waits for HSERDY without one, which would
/// hang the boot with the link down). The HSE starts in 2 ms typical
/// (DS5792 Table 23, tSU(HSE), p. 60). `Err` = run from
/// [`fallback_rcc_config`], locked out (`BootCheck`, `HSE_START`).
pub fn before_init() -> Result<(), kiseki_fw_support::boot_check::Fail> {
    stop_pll()?;
    if board::HSE_HZ.is_none() {
        return Ok(());
    }
    let cr = pac::RCC.cr();
    cr.modify(|w| {
        w.set_hsebyp(false);
        w.set_hseon(true);
    });
    // At least 10 ms at the reset clock (HSI 8 MHz; each pass is several
    // cycles, a volatile read included).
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

/// Polls for each step of [`stop_pll`]: the SYSCLK switch takes a few
/// cycles of both clocks, the PLL stops within microseconds; 100 000
/// polls are at least several milliseconds at any SYSCLK the PLL can make.
const PLL_STOP_POLLS: u32 = 100_000;

/// A bootloader (Katapult builds for the F103 run at 72 MHz from the PLL)
/// may hand over with the PLL running. The PLL's configuration bits
/// (CFGR.PLLMUL, PLLSRC, PLLXTPRE) are writable only while it is off
/// (RM0008 Rev 21, section 7.3.2 "Clock configuration register
/// (RCC_CFGR)", p. 102), and embassy-stm32 0.6's F1 RCC writes them and
/// sets PLLON without ever clearing it: its settings would be ignored and
/// the clock would be the bootloader's, with nothing noticing (its clock
/// numbers are computed, not measured). So: the HSI on, SYSCLK switched
/// to it, the PLL off, PLLRDY dropped; each wait bounded. A failure is
/// `RCC_RESET` (value: the step, 0 = HSI, 1 = switch, 2 = PLL off) and
/// selects the fallback tree, but the boot is not expected to get there:
/// `embassy_stm32::init` follows, and its F1 RCC setup waits without a
/// bound for the HSI, the SYSCLK switch and the PLL. A failure here most
/// likely ends in those waits and an IWDG reset loop with the link down and
/// the outputs at their early safe levels.
fn stop_pll() -> Result<(), kiseki_fw_support::boot_check::Fail> {
    let (cr, cfgr) = (pac::RCC.cr(), pac::RCC.cfgr());
    if !cr.read().pllon() {
        return Ok(());
    }
    let fail = |step: u32, why: &'static str| {
        Err(kiseki_fw_support::boot_check::Fail::new(
            kiseki_proto::boot_check::RCC_RESET,
            step,
            why,
        ))
    };
    cr.modify(|w| w.set_hsion(true));
    if !(0..PLL_STOP_POLLS).any(|_| cr.read().hsirdy()) {
        return fail(0, "clock reset: the HSI did not start (PLL left running)");
    }
    cfgr.modify(|w| w.set_sw(pac::rcc::vals::Sw::HSI));
    if !(0..PLL_STOP_POLLS).any(|_| cfgr.read().sws() == pac::rcc::vals::Sw::HSI) {
        return fail(
            1,
            "clock reset: SYSCLK did not switch to the HSI (PLL left running)",
        );
    }
    cr.modify(|w| w.set_pllon(false));
    if !(0..PLL_STOP_POLLS).any(|_| !cr.read().pllrdy()) {
        return fail(
            2,
            "clock reset: the PLL a bootloader left running did not stop",
        );
    }
    Ok(())
}

/// 72 MHz SYSCLK from the PLL: crystal x `PLL_N` (8 MHz x 9; build.rs
/// requires an exact multiplier), AHB 72 MHz, APB1 / 2 = 36 MHz (its
/// maximum: the bxCAN clock), APB2 72 MHz, ADC / 6 = 12 MHz (at most
/// 14 MHz, DS5792 Table 59, fADC, p. 106). Flash wait states and the
/// prefetch buffer are set by embassy-stm32's F1 RCC (2 wait states above
/// 48 MHz, RM0008 FLASH_ACR, p. 60).
pub fn rcc_config() -> embassy_stm32::rcc::Config {
    let mut rcc = embassy_stm32::rcc::Config::default();
    if let Some(hz) = board::HSE_HZ {
        rcc.hse = Some(Hse {
            freq: Hertz(hz),
            mode: HseMode::Oscillator,
        });
        rcc.pll = Some(Pll {
            src: PllSource::HSE,
            prediv: PllPreDiv::DIV1,
            mul: PllMul::from_bits((board::PLL_N - 2) as u8),
        });
        rcc.sys = Sysclk::PLL1_P;
    }
    rcc.ahb_pre = AHBPrescaler::DIV1;
    rcc.apb1_pre = APBPrescaler::DIV2;
    rcc.apb2_pre = APBPrescaler::DIV1;
    rcc.adc_pre = ADCPrescaler::DIV6;
    rcc
}

/// The clock tree after a failed [`before_init`]: HSI / 2 x 16 = 64 MHz,
/// the most the F103's PLL makes from the HSI (RM0008 Figure 8 "Clock tree", p. 93), so
/// NOT the crystal tree's 72 MHz: TIM2 at 64 MHz (the device tick is still
/// 8 MHz: [`TickTimer::new`] takes the prescaler from the timer clock),
/// APB1 32 MHz (the bxCAN runs `board::CAN_TIMING_FALLBACK`), the motion
/// tick at its normal rate ([`sysclk_hz`] says 64 MHz from here on, so
/// the SysTick reload and the cycles per device tick follow). The device
/// runs locked out here (no motion, no heating; the boot check also sees
/// TIM2 at 64 MHz, `TICK_CLOCK`), so only its link needs to work. The
/// panic handler's log wait (`logger.rs`, from [`SYSCLK_HZ`]) is 1/8
/// longer here, which only delays the reset.
pub fn fallback_rcc_config() -> embassy_stm32::rcc::Config {
    ON_FALLBACK.store(true, core::sync::atomic::Ordering::Relaxed);
    let mut rcc = rcc_config();
    rcc.hse = None;
    rcc.pll = Some(Pll {
        src: PllSource::HSI,
        prediv: PllPreDiv::DIV2,
        mul: PllMul::MUL16,
    });
    rcc.sys = Sysclk::PLL1_P;
    // 64 / 6 = 10.7 MHz ADC clock.
    rcc
}

/// After `embassy_stm32::init`: the device tick frozen while a debug probe
/// halts the core (DBGMCU_CR DBG_TIM2_STOP and DBG_TIM3_STOP, RM0008
/// section 31.16.3, p. 1101: the tick pair stops together), the flash
/// settings in the boot log. No checks of its own: the crystal was
/// checked before init and the F103 has no USB supply to check (its USB
/// transceiver runs from VDD), so both results are `Ok`.
pub fn after_init(
    _cp: &mut cortex_m::Peripherals,
    _clock: &crate::hal::TickTimer,
    _crystal: bool,
) -> [Result<(), kiseki_fw_support::boot_check::Fail>; 2] {
    pac::DBGMCU.cr().modify(|w| {
        w.set_tim2(true);
        w.set_tim3(true);
    });
    let acr = pac::FLASH.acr().read();
    defmt::info!(
        "flash: FLASH_ACR {=u32:#010x} (latency {}, prefetch {})",
        acr.0,
        acr.latency().to_bits(),
        acr.prftbe()
    );
    // The image's limit (a bench image's `steps-per-tick-limit` included);
    // the derived one too when they differ (as on the other families).
    #[cfg(step_precise_ring)]
    if board::MAX_STEPS_PER_TICK == crate::precise_ring::LIMITS.steps_per_tick {
        defmt::warn!(
            "step output precise-ring on the STM32F103 is EXPERIMENTAL and not run on hardware: 5 kHz motion tick, limit {} steps per motor per motion tick (ESTIMATED costs), some steps late by a few us (Embassy critical sections); default builds use burst",
            board::MAX_STEPS_PER_TICK
        );
    } else {
        defmt::warn!(
            "step output precise-ring on the STM32F103 is EXPERIMENTAL and not run on hardware: 5 kHz motion tick, limit {} steps per motor per motion tick (the image's steps-per-tick-limit; derived {}, ESTIMATED costs), some steps late by a few us (Embassy critical sections); default builds use burst",
            board::MAX_STEPS_PER_TICK,
            crate::precise_ring::LIMITS.steps_per_tick
        );
    }
    [Ok(()), Ok(())]
}

/// Ticks after a TIM2 wrap in which [`TickTimer::now_raw`] does not trust
/// TIM3 yet: the slave counter increments a few timer clocks after the
/// master's update (resynchronisation of the trigger input; RM0008 does
/// not give a number), and one tick is 9 timer clocks at 72 MHz. Two
/// ticks (250 ns) is the margin; the hardware check is the monotonic
/// read test of the Sovol Zero toolhead hwtest beans.
const WRAP_GUARD: u16 = 2;

/// Free-running 32-bit device tick at [`crate::hal::TICK_HZ`] from two
/// cascaded 16-bit timers: TIM2 counts the low half at 8 MHz, TIM3 the
/// high half, clocked by TIM2's update event (TIM2 CR2.MMS = update,
/// TIM3 SMCR TS = ITR1, SMS = external clock mode 1). The pair wraps at
/// 2^32 like the G0's and H7's 32-bit TIM2: the wire's `u32` tick.
pub struct TickTimer {
    tim: Timer<'static, TIM2>,
}

impl TickTimer {
    /// TIM2's reload (ARR): it counts the whole 16 bits, so
    /// [`TickTimer::now_low`] is the tick modulo 2^16, which the step
    /// output's short waits rely on (`hal.rs`, `StepIo::SHORT_MASK`, built
    /// from this constant; precise-ring's `RING_FAMILY.counter_mask` is
    /// asserted equal to it).
    pub const LOW_ARR: u16 = 0xFFFF;

    /// Configure and start the pair at `TICK_HZ`; the counter starts at 0.
    /// TIM3 is taken by register writes (no other code uses it: a reserved
    /// timer, `kiseki_fw_support::chip::Family::reserved_timers`).
    pub fn new(tim2: Peri<'static, TIM2>) -> Self {
        let mut tim = Timer::new(tim2);
        tim.stop();
        tim.set_max_compare_value(Self::LOW_ARR);
        let lo = tim.regs_gp16();
        // Sets PSC and issues an update event, which loads PSC and clears
        // CNT. TIM3 is not a slave yet (its clock is still off), so that
        // event counts nowhere.
        tim.set_tick_freq(Hertz(crate::hal::TICK_HZ));
        pac::RCC.apb1enr().modify(|w| w.set_tim3en(true));
        pac::RCC.apb1rstr().modify(|w| w.set_tim3rst(true));
        pac::RCC.apb1rstr().modify(|w| w.set_tim3rst(false));
        let hi = pac::TIM3;
        hi.psc().write_value(0);
        hi.arr().write(|w| w.set_arr(0xFFFF));
        hi.smcr().modify(|w| {
            w.set_ts(pac::timer::vals::Ts::ITR1);
            w.set_sms(pac::timer::vals::Sms::EXT_CLOCK_MODE);
        });
        hi.egr().write(|w| w.set_ug(true));
        hi.cr1().modify(|w| w.set_cen(true));
        // From now on every TIM2 overflow counts in TIM3.
        lo.cr2()
            .modify(|w| w.set_mms(pac::timer::vals::Mms::UPDATE));
        tim.start();
        Self { tim }
    }

    /// Timer input clock (for the boot log and the boot check).
    pub fn clock_hz(&self) -> u32 {
        self.tim.get_clock_frequency().0
    }

    /// The 32-bit tick without a handle: low half, high half, low half
    /// again. The high half belongs to the first low read when the low half
    /// did not wrap between the two low reads and the first is at least
    /// [`WRAP_GUARD`] past a wrap (TIM3 has counted that wrap by then).
    /// Otherwise read again; after a few tries (never more than one retry
    /// with a running counter: a wrap every 8.2 ms) the last reading is
    /// taken as it is. Register reads only: callable from any context.
    #[inline]
    pub fn now_raw() -> Tick {
        let (lo, hi) = (pac::TIM2, pac::TIM3);
        let mut last = 0u32;
        for _ in 0..4 {
            let l1 = lo.cnt().read().cnt();
            let h = hi.cnt().read().cnt();
            let l2 = lo.cnt().read().cnt();
            last = (u32::from(h) << 16) | u32::from(l2);
            if l2 >= l1 && l1 >= WRAP_GUARD {
                return (u32::from(h) << 16) | u32::from(l1);
            }
        }
        last
    }

    /// Current counter value.
    pub fn now(&self) -> Tick {
        Self::now_raw()
    }

    /// The tick's low 16 bits: TIM2's counter alone, one APB1 load (TIM2
    /// counts up to ARR, 0xFFFF, and restarts from 0, RM0008 Rev 21,
    /// section 15.3.2, p. 369: the low half of [`TickTimer::now_raw`]).
    /// For the step output's short waits
    /// (`kiseki_fw_support::step::short_wait_over`: never shorter than the
    /// wait, exact while less than 2^16 ticks, 8.19 ms, pass).
    #[inline(always)]
    pub fn now_low() -> u32 {
        u32::from(pac::TIM2.cnt().read().cnt())
    }
}

/// Clock the GPIO ports the safe-level code writes (before init), and the
/// AFIO (its remap register routes CAN to PB8/PB9); then give PA15, PB3
/// and PB4 to the GPIO ([`release_jtag_pins`]) before any safe level is
/// written.
pub fn enable_gpio_clocks() {
    pac::RCC.apb2enr().modify(|w| {
        w.set_afioen(true);
        w.set_gpioaen(true);
        w.set_gpioben(true);
        w.set_gpiocen(true);
        w.set_gpioden(true);
        w.set_gpioeen(true);
    });
    release_jtag_pins();
}

/// JTAG off, SWD kept: AFIO_MAPR.SWJ_CFG = 010 (RM0008 Rev 21, section
/// 9.4.2, p. 184; section 31.4.4, p. 1085: "To use the serial wire DP to
/// release some GPIOs, the user software must set SWJ_CFG=010 just after
/// reset. This releases PA15, PB3 and PB4"). From reset the debug port
/// owns those three as JTDI (pulled up), JTDO and NJTRST (pulled up)
/// (p. 161), and CRL/CRH and BSRR writes do not reach them: a heater or
/// enable there would sit on the internal pull-up. PA13/PA14 stay SWD
/// (refused for anything else by build.rs on the F1). The field is
/// write-only (reads are undefined), so it is written with the other
/// MAPR bits at their reset value (nothing remaps before this). embassy's
/// init resets the AFIO and writes `Config::swj` straight after, inside
/// its critical section; [`hal_interrupt_config`] sets that to
/// `SwdOnly`, so the three pins are back with the GPIO a few instructions
/// later (between the two writes they are JTAG pins again, with their
/// pull-ups, for well under a microsecond).
pub fn release_jtag_pins() {
    pac::AFIO
        .mapr()
        .write(|w| w.set_swj_cfg(pac::afio::vals::SwjCfg::JTAG_DISABLE));
}

/// Make the step output's BSRR stores reach the pins before the next
/// counter read: the GPIO sits behind the AHB-APB2 bridge, whose writes
/// the Cortex-M3 may complete early; reading the port back and a DSB hold
/// the next instruction until the GPIO has performed it (as on the H7).
#[inline(always)]
pub fn settle_gpio(g: pac::gpio::Gpio) {
    let _ = g.odr().read();
    cortex_m::asm::dsb();
}

/// The precise-ring model of this family (`step_event_ring::F1_RING`:
/// ESTIMATES until hwtest 490, the G0's 5 kHz motion tick and run cap, a
/// 16-bit counter; both densities).
#[cfg(step_precise_ring)]
pub const RING_FAMILY: kiseki_fw_support::step_event_ring::RingFamily =
    kiseki_fw_support::step_event_ring::F1_RING;

/// The precise-ring player's whole-counter read (`precise_ring.rs`
/// `Io::now`), once per entry: the cascaded pair, [`TickTimer::now_raw`]
/// (three APB1 loads and its retry rule). Its low 16 bits are a TIM2
/// reading, so the short reads after it ([`ring_now_short`]) extend from
/// it (`kiseki_fw_support::step_event_ring::extend_short`).
#[cfg(step_precise_ring)]
#[inline(always)]
pub fn ring_now() -> u32 {
    TickTimer::now_raw()
}

/// The precise-ring player's reads inside a run: TIM2's CNT alone, the
/// device tick's low 16 bits ([`TickTimer::now_low`], one APB1 load).
#[cfg(step_precise_ring)]
#[inline(always)]
pub fn ring_now_short() -> u32 {
    TickTimer::now_low()
}

/// The precise-ring compare: TIM2's CCR1 = the low 16 bits of `at`
/// (CCR1 is 16 bits, RM0008 Rev 21 section 15.4.13, p. 419; taken at once
/// with OC1PE = 0, the reset value of TIMx_CCMR1, section 15.4.7, pp.
/// 413-414).
/// CC1IF is set when CNT equals it (section 15.3.8 "Output compare mode",
/// p. 386; section 15.4.5, pp. 410-411), i.e. at `at` when `at` is less
/// than 2^16 ticks ahead (8.19 ms; the player arms at most three motion
/// ticks, 600 us, ahead: `step_event_ring::short_counter_valid`), earlier
/// otherwise (an entry that finds nothing due and arms again). The
/// channel stays in frozen output mode with CC1E 0 (reset values): no pin
/// is driven. The compare does not touch the cascade: TIM2's master
/// output TRGO is its update event (CR2.MMS = 010, [`TickTimer::new`];
/// RM0008 section 15.4.2, p. 406: a compare reaches TRGO only with MMS
/// 011 or 100), so TIM3 still counts TIM2's overflows only.
#[cfg(step_precise_ring)]
#[inline(always)]
pub fn ring_compare(at: u32) {
    pac::TIM2
        .ccr(0)
        .write_value(pac::timer::regs::Ccr1ch(at & 0xFFFF));
}

#[cfg(step_precise_ring)]
const _: () = assert!(RING_FAMILY.counter_mask == TickTimer::LOW_ARR as u32);

/// After `precise_ring::stop`'s NVIC mask: a DSB then an ISB, so a TIM2
/// request already pending cannot be taken after the caller's next
/// instruction (ARM DAI 0321A, AN321, section 4.6; as on the H7 and the
/// F4, K-774 review finding 1).
#[cfg(step_precise_ring)]
#[inline(always)]
pub fn ring_mask_barrier() {
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
}

/// GPIO register block of port `port` (A = 0).
pub const fn gpio_block(port: u8) -> Option<pac::gpio::Gpio> {
    Some(match port {
        0 => pac::GPIOA,
        1 => pac::GPIOB,
        2 => pac::GPIOC,
        3 => pac::GPIOD,
        4 => pac::GPIOE,
        _ => return None,
    })
}

/// The drive speed of the firmware's outputs (`hal::OutPin`): the F1's
/// fastest, MODE 11 (50 MHz), as [`pin_output`] sets for the safe pins.
pub const OUT_SPEED: embassy_stm32::gpio::Speed = embassy_stm32::gpio::Speed::VeryHigh;

/// Pin `n` of `g` a push-pull output at 50 MHz (CRL/CRH: MODE 11, CNF 00;
/// RM0008 Table 20, p. 161). The output data register keeps its level.
#[inline(always)]
pub fn pin_output(g: pac::gpio::Gpio, n: usize) {
    if n < 16 {
        g.cr(n / 8).modify(|w| {
            w.set_mode(n % 8, pac::gpio::vals::Mode::OUTPUT50MHZ);
            w.set_cnf_out(n % 8, pac::gpio::vals::CnfOut::PUSH_PULL);
        });
    }
}

/// Pin `n` of `g` to its peripheral: alternate function push-pull (MODE
/// 11, CNF 10). The F1 has no per-pin function number (`_af` unused): the
/// AFIO remap decides which peripheral drives the pin.
#[allow(dead_code)]
pub fn pin_alternate(g: pac::gpio::Gpio, n: usize, _af: u8) {
    if n < 16 {
        g.cr(n / 8).modify(|w| {
            w.set_mode(n % 8, pac::gpio::vals::Mode::OUTPUT50MHZ);
            w.set_cnf_out(n % 8, pac::gpio::vals::CnfOut::ALT_PUSH_PULL);
        });
    }
}

/// Fastest output edges: an F1 output at 50 MHz already is ([`pin_output`]).
#[allow(dead_code)]
pub fn pin_high_speed(_g: pac::gpio::Gpio, _n: usize) {}

/// IWDG prescaler: LSI / 8. The LSI is 30..60 kHz (40 typical; DS5792
/// Table 26, p. 63), so the counter runs at 3.75..7.5 kHz.
const PR: Pr = Pr::DIVIDE_BY8;

/// IWDG reload for `status::WATCHDOG_TIMEOUT_MS` at the typical 40 kHz / 8
/// (5 kHz): 2500 counts = 500 ms typical, 333 ms at the fastest LSI and
/// 667 ms at the slowest (the supervisor feeds every 50 ms). 12-bit
/// counter (RM0008 section 19.4.3, p. 497).
const RELOAD: u16 = (crate::status::WATCHDOG_TIMEOUT_MS * 5 - 1) as u16;
const _: () = assert!(crate::status::WATCHDOG_TIMEOUT_MS * 5 - 1 <= 0xFFF);

/// Start the IWDG (500 ms typical) with register writes (no peripheral
/// ownership needed, so it can run before `embassy_stm32::init`). Also
/// freezes it while a debug probe halts the core (DBGMCU_CR DBG_IWDG_STOP,
/// RM0008 section 31.16.3, p. 1101). Cannot be undone.
pub fn start_watchdog() {
    pac::DBGMCU.cr().modify(|w| w.set_iwdg(true));
    let iwdg = pac::IWDG;
    // Start first (this also forces the LSI on), then configure (RM0008
    // section 19.3.2, p. 495: PR and RLR are writable after the 0x5555 key).
    iwdg.kr().write(|w| w.set_key(Key::START));
    iwdg.kr().write(|w| w.set_key(Key::ENABLE));
    iwdg.pr().write(|w| w.set_pr(PR));
    iwdg.rlr().write(|w| w.set_rl(RELOAD));
    // The new values take effect after a few LSI cycles; wait for that,
    // bounded (the reset values, /4 and 4095, give 273..546 ms, so leaving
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
/// reset: two 32-bit stores, low word first. The F103's SRAM is plain
/// byte/half-word/word SRAM with no parity or ECC (RM0008 section 3.3.1
/// "Embedded SRAM", p. 53 mentions none), so each store is complete on its
/// own.
pub fn store_katapult_request(slot: &crate::boot::RequestSlot, [lo, hi]: [u32; 2]) {
    use core::sync::atomic::Ordering;
    let [slot_lo, slot_hi] = &slot.0;
    slot_lo.store(lo, Ordering::SeqCst);
    slot_hi.store(hi, Ordering::SeqCst);
}

/// Read and clear the reset flags (RCC_CSR, RM0008 section 7.3.10, p. 90;
/// RMVF clears them). The F1 has no option-byte-load flag.
pub fn take_reset_cause() -> ResetCause {
    let csr = pac::RCC.csr().read();
    let cause = ResetCause {
        power: csr.porrstf(),
        pin: csr.pinrstf(),
        software: csr.sftrstf(),
        independent_watchdog: csr.iwdgrstf(),
        window_watchdog: csr.wwdgrstf(),
        low_power: csr.lpwrrstf(),
        option_byte: false,
    };
    pac::RCC.csr().modify(|w| w.set_rmvf(true));
    cause
}

/// One ADC1 input: the channel, its pin put in analog mode (CNF 00, MODE
/// 00; RM0008 Table 20, p. 161). The pin is consumed (nothing else can
/// claim it).
pub struct AnalogIn {
    ch: u8,
}

impl AnalogIn {
    /// Put `pin` in analog mode and remember its channel (`ch` from
    /// `kiseki_fw_support::chip::f103_adc_channel`).
    #[allow(dead_code)] // boards without thermistors (the Sovol Zero toolhead file so far)
    pub fn new(pin: Peri<'static, impl embassy_stm32::gpio::Pin>, ch: u8) -> Self {
        if let Some(g) = gpio_block(pin.port()) {
            let n = usize::from(pin.pin());
            if n < 16 {
                g.cr(n / 8).modify(|w| {
                    w.set_mode(n % 8, pac::gpio::vals::Mode::INPUT);
                    w.set_cnf_in(n % 8, pac::gpio::vals::CnfIn::ANALOG);
                });
            }
        }
        Self { ch }
    }
}

/// Internal ADC1 channels (RM0008 section 11.10, p. 235): temperature
/// sensor and VREFINT, enabled by CR2.TSVREFE. Read for the CAN nonce
/// only.
#[cfg_attr(not(link_can), allow(dead_code))]
pub const ADC_TEMPERATURE: u8 = 16;
/// See [`ADC_TEMPERATURE`].
#[cfg_attr(not(link_can), allow(dead_code))]
pub const ADC_VREFINT: u8 = 17;

/// Longest wait for a calibration step or a conversion, in polls (a
/// conversion of 239.5 + 12.5 ADC clocks at 12 MHz is 21 us).
const ADC_POLLS: u32 = 100_000;

/// The thermistor inputs on ADC1 (12 bit, the wire's resolution), read by
/// register writes: single conversion, software start, one channel in the
/// regular sequence.
pub struct Thermistors {
    pins: [AnalogIn; board::ADC_COUNT],
}

impl Thermistors {
    /// Bring up ADC1: clock on and reset, power up, wait tSTAB (1 us,
    /// DS5792 Table 59, p. 106), then reset the calibration and calibrate
    /// (RM0008 section 11.4, p. 223), each wait bounded (a failure only
    /// leaves the readings uncalibrated; the stale rule covers an ADC that
    /// never converts). Every channel at 239.5 ADC clocks of sample time
    /// (20 us at 12 MHz) for the high-impedance divider.
    pub fn new(_adc: Peri<'static, ADC1>, pins: [AnalogIn; board::ADC_COUNT]) -> Self {
        pac::RCC.apb2enr().modify(|w| w.set_adc1en(true));
        pac::RCC.apb2rstr().modify(|w| w.set_adc1rst(true));
        pac::RCC.apb2rstr().modify(|w| w.set_adc1rst(false));
        let adc = pac::ADC1;
        adc.cr2().modify(|w| w.set_adon(true));
        // >= 1 us at 72 MHz (each pass is a few cycles).
        for _ in 0..200u32 {
            cortex_m::asm::nop();
        }
        adc.cr2().modify(|w| w.set_rstcal(true));
        for _ in 0..ADC_POLLS {
            if !adc.cr2().read().rstcal() {
                break;
            }
        }
        adc.cr2().modify(|w| w.set_cal(true));
        for _ in 0..ADC_POLLS {
            if !adc.cr2().read().cal() {
                break;
            }
        }
        let st = pac::adc::vals::SampleTime::CYCLES239_5;
        adc.smpr2().write(|w| {
            for i in 0..10 {
                w.set_smp(i, st);
            }
        });
        adc.smpr1().write(|w| {
            for i in 0..8 {
                w.set_smp(i, st);
            }
        });
        adc.cr2().modify(|w| {
            w.set_cont(false);
            w.set_align(false);
            // EXTSEL 111 = SWSTART, with the external trigger enabled
            // (RM0008 section 11.12.3, p. 240).
            w.set_extsel(7);
            w.set_exttrig(true);
            w.set_tsvrefe(true);
        });
        adc.sqr1().write(|w| w.set_l(0));
        Self { pins }
    }

    /// The ADC, for the CAN nonce's noise samples (before sampling starts).
    #[cfg_attr(not(link_can), allow(dead_code))]
    pub fn adc_mut(&mut self) -> &mut Self {
        self
    }

    /// One conversion of ADC1 channel `ch` (12 bit), `None` if it does not
    /// end within the bound.
    pub fn convert(&mut self, ch: u8) -> Option<u16> {
        let adc = pac::ADC1;
        adc.sqr3().write(|w| w.set_sq(0, ch));
        // A read of DR clears EOC; start.
        let _ = adc.dr().read();
        adc.cr2().modify(|w| w.set_swstart(true));
        for _ in 0..ADC_POLLS {
            if adc.sr().read().eoc() {
                return Some(adc.dr().read().data() & 0x0FFF);
            }
        }
        None
    }

    /// One conversion of thermistor `i` (12 bit). A conversion that does
    /// not end is `None` (no sample: fw-core's stale rule turns the
    /// heaters off).
    pub fn read(&mut self, i: usize) -> Option<u16> {
        let ch = self.pins.get(i)?.ch;
        self.convert(ch)
    }
}

/// OUT packet staging the USB driver needs: none (the FS device core
/// reads its packet SRAM directly).
#[cfg(link_usb)]
pub const USB_EP_OUT_BYTES: usize = 0;

// The USB device's low-priority line (every transfer and the bus events;
// shared with the bxCAN's RX0, which a USB image never enables). The
// high-priority line serves only isochronous and double-buffered bulk
// endpoints, which the CDC-ACM link does not use (RM0008 Rev 21, section
// 23.3.1 "Description of USB blocks", p. 624).
#[cfg(link_usb)]
embassy_stm32::bind_interrupts!(pub struct UsbIrqs {
    USB_LP_CAN1_RX0 => embassy_stm32::usb::InterruptHandler<embassy_stm32::peripherals::USB>;
});

/// The USB device peripheral (USB FS device core).
#[cfg(link_usb)]
pub type UsbPeriph = embassy_stm32::peripherals::USB;

/// The USB device driver.
#[cfg(link_usb)]
pub type UsbDriver<'d> = embassy_stm32::usb::Driver<'d, UsbPeriph>;

/// Whether the clock tree the image runs can clock the USB device: 48 MHz
/// from the 72 MHz PLL / 1.5 (`kiseki_fw_support::clock::f1_usb_prescaler_1_5`).
/// The crystal-free fallback tree (64 MHz, after a failed crystal check)
/// cannot, so the link is not started there (and embassy's driver would
/// panic without a USB clock); the device is locked out on that tree
/// anyway. D+ stays floating there: with the fixed pull-up the hub sees an
/// attach and the host logs enumeration errors, with no device or tty,
/// which is the clue for a device stuck on the fallback clock. Even a 48 MHz HSI tree would be no USB clock: the HSI is 1 %
/// at best, user-trimmed (DS5792 Rev 13, Table 25 "HSI oscillator
/// characteristics", p. 61), far beyond the USB full-speed 0.25 %.
#[cfg(link_usb)]
pub fn usb_clock_ok() -> bool {
    kiseki_fw_support::clock::f1_usb_prescaler_1_5(sysclk_hz()).is_some()
}

/// The USB driver on D+ (PA12) and D- (PA11), which the USB device takes
/// as soon as it is enabled, with no GPIO setting (RM0008 Table 29, p.
/// 168). The F103 has no internal D+ pull-up: the board has a fixed
/// 1.5 kOhm one (only a fixed pull-up is supported, user, 2026-12-08), so a reset leaves the host thinking the device is still
/// attached. D+ is first driven low for 10 ms as a GPIO output (an SE0 far
/// longer than a hub needs to see a disconnect), so the host sees a
/// detach and enumerates the device afresh (after a reset into the
/// firmware, from Katapult or the watchdog). A busy wait: the link task
/// starts once, the IWDG's 333 ms at the fastest LSI is far off.
#[cfg(link_usb)]
pub fn usb_driver<'d>(
    periph: Peri<'d, UsbPeriph>,
    mut dp: Peri<'d, impl embassy_stm32::usb::DpPin<UsbPeriph>>,
    dm: Peri<'d, impl embassy_stm32::usb::DmPin<UsbPeriph>>,
    _ep_out: &'d mut [u8],
) -> UsbDriver<'d> {
    {
        use embassy_stm32::gpio::{Level, Output, Speed};
        let _detach = Output::new(dp.reborrow(), Level::Low, Speed::Low);
        cortex_m::asm::delay(sysclk_hz() / 100);
        // Dropped: back to a floating input, for the USB device to take.
    }
    embassy_stm32::usb::Driver::new(periph, UsbIrqs, dp, dm)
}

/// The USB stack saw a bus reset: nothing to do on the FS device core
/// (its driver derives the endpoints' state from the USB_EPnR registers,
/// which a USB reset clears; RM0008 Rev 21, section 23.4.2, "USB reset (RESET
/// interrupt)", p. 625).
#[cfg(link_usb)]
pub fn usb_bus_reset() {}

/// NVIC lines on the STM32F103CB (medium density): positions 0 to 42
/// (stm32-metapac 21.0.0 `stm32f103cb` `Interrupt`, last `USBWAKEUP = 42`;
/// RM0008 Rev 21, Table 63, pp. 204-205).
#[cfg(feature = "stm32f103cb")]
pub const NVIC_LINES: u16 = 43;
#[cfg(feature = "stm32f103cb")]
const _: () = assert!(embassy_stm32::interrupt::Interrupt::USBWAKEUP as u16 + 1 == NVIC_LINES);

/// NVIC lines on the STM32F103RE and VE (high density): positions 0 to 59
/// (stm32-metapac 21.0.0 `stm32f103re`/`stm32f103ve` `Interrupt`, last
/// `DMA2_CHANNEL4_5 = 59`; RM0008 Rev 21, Table 63, pp. 204-205).
#[cfg(any(feature = "stm32f103re", feature = "stm32f103ve"))]
pub const NVIC_LINES: u16 = 60;
#[cfg(any(feature = "stm32f103re", feature = "stm32f103ve"))]
const _: () =
    assert!(embassy_stm32::interrupt::Interrupt::DMA2_CHANNEL4_5 as u16 + 1 == NVIC_LINES);

/// Implemented priority bits (4 on the STM32F103: 16 levels; the scheme
/// uses the top four, `kiseki_fw_support::irq_prio`).
pub const PRIO_BITS: u8 = embassy_stm32::NVIC_PRIO_BITS;
const _: () = assert!(PRIO_BITS == 4);

/// Priorities embassy-stm32 sets itself during `init` (embassy-stm32 0.6.0
/// `src/lib.rs` `Config`, default `Priority::P0`): the F1's DMA1 (a
/// BDMA-type controller in embassy's terms), moved to the HAL level
/// (through [`super::hal_priority`]: ksk-azro). Also the debug port: init
/// writes `Config::swj` into AFIO_MAPR (its default keeps full JTAG), so
/// it is `SwdOnly` here, the setting [`release_jtag_pins`] made before
/// init.
pub fn hal_interrupt_config(config: &mut embassy_stm32::Config) {
    config.bdma_interrupt_priority = super::hal_priority();
    config.swj = embassy_stm32::gpio::SwjCfg::SwdOnly;
}

/// The priority scheme of this build (`kiseki_fw_support::irq_prio`):
/// burst SysTick 0, every line 2; precise-ring (the other families'
/// scheme) TIM2 (the step event interrupt, NVIC position 28: RM0008 Rev
/// 21 Table 63, p. 205, the same in every density's table; asserted below
/// from stm32-metapac) 0, SysTick 1, every other line 2 (the TIM4 time
/// driver, USB `USB_LP_CAN1_RX0` or the bxCAN lines, the USARTs, I2C and
/// the DMA lines embassy binds), never above the motion tick.
/// The driver lines take no interrupt at all (`socket_bus_f1.rs`: TIM1
/// with ETR and DMA1 channels 2 and 6; `socket_bus_f1hd.rs`: TIM6, TIM7
/// and DMA2 channels 3 and 4, every interrupt enable off): their timing
/// is the DMA's, which the player at level 0 does not hold up, and none
/// shares TIM2.
#[cfg(not(step_precise_ring))]
pub const PRIO_SCHEME: kiseki_fw_support::irq_prio::Scheme =
    kiseki_fw_support::irq_prio::Scheme::BURST;
/// See the burst build's.
#[cfg(step_precise_ring)]
pub const PRIO_SCHEME: kiseki_fw_support::irq_prio::Scheme =
    kiseki_fw_support::irq_prio::Scheme::precise_ring(
        embassy_stm32::interrupt::Interrupt::TIM2 as u16,
    );
#[cfg(step_precise_ring)]
const _: () = assert!(embassy_stm32::interrupt::Interrupt::TIM2 as u16 == 28);

/// Every NVIC line to its level, SysTick to the motion level
/// ([`PRIO_SCHEME`], `kiseki_fw_support::irq_prio`). Same order and
/// reasons as the G0 and the H7: after `init`, before SysTick and before
/// any other driver unmasks a line.
pub fn set_interrupt_priorities(cp: &mut cortex_m::Peripherals) {
    use kiseki_fw_support::irq_prio::encode;
    // ARMv7-M: one byte per line, byte access allowed (cortex-m 0.7.10
    // `src/peripheral/nvic.rs` line 61).
    for (line, ipr) in cp.NVIC.ipr.iter().take(usize::from(NVIC_LINES)).enumerate() {
        let level = encode(PRIO_SCHEME.line_level(line as u16), PRIO_BITS);
        // SAFETY: a plain store to an implemented NVIC priority byte (the
        // first NVIC_LINES); changing a priority cannot break memory
        // safety. Lines `init` already enabled (the TIM4 time driver)
        // change priority while enabled, which the architecture permits
        // for a line that is not active; main runs in thread mode, so none
        // is active. Every line gets the HAL level below SysTick, which is
        // not running yet, except, with precise-ring, TIM2 above it (not
        // unmasked yet: `precise_ring::start`).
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
