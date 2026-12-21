// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! STM32F4 (Cortex-M4F, thumbv7em-none-eabihf): the Octopus V1.1 F4
//! variants (STM32F407ZE, STM32F446ZE, STM32F429ZG) and the GigaDevice
//! GD32F425, an STM32F407 clone (Sovol SV06 ACE main board), built with
//! embassy-stm32's STM32F407 (`cfg(f4_part = "stm32" | "gd32f425")`). The
//! host link is USB (OTG_FS), a UART or, on the STM32 parts, CAN (CAN1,
//! `can_link/bxcan.rs`), one per image (the link cfgs of `build.rs`; this
//! module's clock tree serves all three).
//!
//! References: DS8626 Rev 12 (`stm32f407_datasheet_ds8626_rev12.pdf`,
//! STM32F405/407), GD32F4xx User Manual Rev 2.8
//! (`GD32F4xx_user-manual_rev2.8.pdf`), GD32F425xx datasheet Rev 1.7
//! (`GD32F425xx_datasheet_rev1.7.pdf`); ST register layouts as
//! stm32-metapac 21.0.0 encodes them. Nothing in this module has run on
//! hardware (the F4 hardware tests).
//!
//! * **Clocks.** 144 MHz SYSCLK: crystal / M to a 2 MHz PLL input, x 144
//!   = 288 MHz VCO, / 2 (P). PLL48CK / 6 (Q) = 48 MHz for USB. AHB
//!   144 MHz, APB1 / 4 = 36 MHz (TIM2 x 2 = 72 MHz = 9 x the 8 MHz device
//!   tick), APB2 / 2 = 72 MHz. Not the F407's 168 MHz: there APB1 / 4 gives
//!   TIM2 84 MHz, not a multiple of 8 MHz, and 168 MHz on the F446/F429
//!   would have no exact 48 MHz either. Within every part's limits: STM32F407
//!   PLL input 0.95..2.1 MHz, VCO 100..432 MHz, 168 MHz (DS8626 Rev 12,
//!   Table 36, p. 106); GD32F425 PLL input 1..4 MHz, VCO 64..500 MHz,
//!   output up to 250 MHz, core 200 MHz (GD32F425xx datasheet Rev 1.7,
//!   Table 4-20, p. 77; block diagram, p. 13). Flash wait states: embassy
//!   writes 4 (HCLK / 30 MHz, the STM32F4's conservative rule).
//! * **No crystal frequency check** (the F4 has no LPTIM): the crystal's
//!   start is waited for with a bound ([`before_init`]); a wrong `hse-hz`
//!   shows as a wrong device tick rate against the host.
//! * **What a bootloader leaves** (Katapult runs the F4 from its PLL with
//!   its own USB device or CAN): [`before_init`] resets the OTG core and
//!   the CAN controllers, stops the PLL and clears the timer-clock
//!   multiplier, and [`after_init`] checks
//!   TIM2's clock as the RCC registers give it
//!   (`kiseki_fw_support::f4_clock`), not as embassy computed it.
//! * **Fallback tree** (after a failed crystal start): the same 144 MHz
//!   tree from the HSI (16 MHz / 8 = 2 MHz), so SYSCLK, TIM2 and the tick
//!   are unchanged; its 48 MHz is only as good as the HSI (1 % at 25 degC,
//!   DS8626; -1.73..+1.1 % over temperature on the GD32F425, its datasheet
//!   Table 4-17, p. 76), far outside USB's 0.25 %, so the USB link is not
//!   started there ([`usb_clock_ok`]; locked out, LED only), as on the F1.
//!   A CAN link is started, as on the F1: at 1 Mbit/s the bit timing
//!   tolerates 0.98 % per node and the HSI is off by up to 1 % at 25 degC and
//!   4 % over -10..85 degC (DS8626 Rev 12, Table 34, p. 105), so the node may
//!   be unreachable and disturb the bus with error frames.
//! * **IWDG** from the LSI of 17..47 kHz (DS8626 Rev 12, Table 35, p. 105);
//!   the GD32F425's FWDGT has the same registers, keys and prescaler codes
//!   (GD32F4xx User Manual Rev 2.8, section 16.1.4, pp. 324-326) and an
//!   IRC32K of 32 kHz typical (its datasheet gives no range, Table 4-19,
//!   p. 77).
//! * **ADC**: one ADC per image (`cfg(f4_adc)`: ADC1 for PA/PB/PC inputs,
//!   ADC3 for the Octopus's port F), 12 bit, single conversion started by
//!   software, by register writes ([`Thermistors`]).
//!
//! ## GD32F425
//!
//! Checked against the GD32F4xx User Manual Rev 2.8 and the GD32F425xx
//! datasheet Rev 1.7. The same as the STM32F407: the RCC (RCU) register
//! map as embassy writes it, PLL48 from PLLQ at reset (RCU_ADDCTL
//! PLL48MSEL = 0, p. 151), the debug freeze bits (DBG_CTL1 at 0xE004_2008:
//! TIMER1_HOLD bit 0 = TIM2, FWDGT_HOLD bit 12, p. 269), the reset flags
//! (RCU_RSTSCK, p. 138: the RCC_CSR bits), the FWDGT (above), the ADC
//! registers this module writes (ADC_CTL1, ADC_SAMPTx, ADC_RSQx, ADC_STAT;
//! sample-time codes 3..480 cycles, pp. 295-297; ADC_SYNCCTL at ADC0 +
//! 0x304, ADCCK codes 000..011 = PCLK2 / 2..8 as ST's ADCPRE, p. 304), the
//! unique ID at 0x1FFF_7A10 (p. 52), the USBFS on PA11/PA12 with the
//! global and device registers of ST's OTG_FS, core ID 0x0000_1000 (which
//! embassy's driver configures like the STM32F407's), 4 IN and 4 OUT
//! endpoints (pp. 919, 953-955), and 128 KiB of SRAM from 0x2000_0000
//! (more above, unused). What differs and what this module does about it:
//!
//! * **Flash**: FMC_WS has the wait-state count in bits 3:0 like
//!   FLASH_ACR's LATENCY, but it counts only with FMC_WSEN.WSEN set (reset
//!   0: no wait states) and bits 31:4 are reserved: there are no
//!   prefetch, I-cache or D-cache bits (User Manual pp. 69, 76). embassy's
//!   write of LATENCY lands in WSCNT and does nothing; [`after_init`]
//!   turns the ART bits on only on an STM32 (`f4_part = "stm32"`).
//! * **Supply**: PMU_CTL LDOVS (bits 15:14, reset 11 = high) is where
//!   ST's VOS is; embassy writes 11 (Scale 1), the reset value, and
//!   GigaDevice asks for it to be written with the PLL off (p. 87), which
//!   [`before_init`] ensures. The "high-driver mode" GigaDevice recommends
//!   for high frequencies (p. 84) is not entered: 144 MHz is well below
//!   the part's 200 MHz.
//! * **ADC**: a calibration (ADC_CTL1 CLB, bit 2; reserved on ST parts)
//!   "should be performed before starting A/D conversion" (p. 277): done
//!   on the GD32 only.
//! * **Interrupt lines**: the GD32F425 has more than the STM32F407's 82; the
//!   image binds and sets the levels of the F407's lines, and never
//!   unmasks another.
//! * **Device id**: DBG_ID at 0xE004_2000 like DBGMCU_IDCODE, value not
//!   given by GigaDevice (p. 268); not read by the firmware.
//! * **Word-only registers**: the timer registers (sections 18.1.4 and
//!   18.2.4) and the USART data register (section 19.4.2, p. 534) are
//!   defined for word access only. Every register this firmware writes
//!   itself is a 32-bit one, but embassy-stm32 writes a timer's PSC as a
//!   halfword (TIM2, the device tick; TIM3, the time driver), and the UART
//!   link moves bytes to and from USART1's data register. The manual does
//!   not say what such an access does. [`after_init`] reads both
//!   prescalers back and locks the device out (`TICK_CLOCK`) when either is
//!   not the value written, so a wrong tick rate never runs silently; a
//!   USART that misbehaves leaves no link at all. Writing PSC with a word
//!   store ourselves would need `unsafe` (the PAC types it 16-bit), so it
//!   is not done.

use crate::board;
use embassy_stm32::gpio::Flex;
use embassy_stm32::pac;
use embassy_stm32::pac::iwdg::vals::{Key, Pr};
use embassy_stm32::rcc::{
    AHBPrescaler, APBPrescaler, Hse, HseMode, Pll, PllMul, PllPDiv, PllPreDiv, PllQDiv, PllSource,
    Sysclk,
};
use embassy_stm32::time::Hertz;
use embassy_stm32::{Peri, gpio::Pin};
#[cfg(link_usb)]
use embassy_stm32::{bind_interrupts, peripherals, usb};
use kiseki_fw_support::boot_check::Fail;
use kiseki_fw_support::f4_clock::{APB1_DIV, APB2_DIV};
use kiseki_proto::ResetCause;

/// Core clock (SYSCLK), set by [`rcc_config`] and [`fallback_rcc_config`]
/// (`kiseki_fw_support::f4_clock`, the one source of the tree: the UART
/// link's baud check uses its APB clocks).
pub const SYSCLK_HZ: u32 = kiseki_fw_support::f4_clock::SYSCLK_HZ;

/// The core clock the image runs at: always [`SYSCLK_HZ`] (the fallback
/// tree keeps the same SYSCLK; the F1's fallback does not, `f1.rs`).
#[inline(always)]
pub fn sysclk_hz() -> u32 {
    SYSCLK_HZ
}

/// The burst step output's motion tick period in device ticks: the G0's
/// (`kiseki_fw_support::step::G0_BURST_PERIOD`, 10 kHz; the F4's slot
/// cost `F4_SLOT_COST` is an ESTIMATE at that period).
#[cfg_attr(step_precise_ring, allow(dead_code))]
pub const BURST_PERIOD: u32 = kiseki_fw_support::step::G0_BURST_PERIOD;

/// TIM2's clock: APB1 36 MHz (/ 4), timers on an APB with a prescaler
/// other than 1 at twice it.
pub const TIM2_CLOCK_HZ: u32 = 72_000_000;
const _: () = assert!(TIM2_CLOCK_HZ.is_multiple_of(crate::hal::TICK_HZ));
const _: () = assert!(SYSCLK_HZ / APB1_DIV * 2 == TIM2_CLOCK_HZ);

/// embassy's APB prescaler for a divider of the tree.
const fn apb_pre(div: u32) -> APBPrescaler {
    match div {
        2 => APBPrescaler::DIV2,
        4 => APBPrescaler::DIV4,
        8 => APBPrescaler::DIV8,
        16 => APBPrescaler::DIV16,
        _ => APBPrescaler::DIV1,
    }
}
const _: () =
    assert!(matches!(APB1_DIV, 1 | 2 | 4 | 8 | 16) && matches!(APB2_DIV, 1 | 2 | 4 | 8 | 16));

/// The PLL's multiplier and P and Q dividers (the input is 2 MHz on both
/// trees): 2 MHz x 144 / 2 = 144 MHz, / 6 = 48 MHz.
const PLL_N: u16 = 144;
const _: () = assert!(2_000_000 * PLL_N as u32 / 2 == SYSCLK_HZ);
const _: () = assert!(2_000_000 * PLL_N as u32 / 6 == 48_000_000);

/// Clock tree for the boot log.
pub const CLOCK_DESC: &str = "144 MHz (PLL, USB 48 MHz from PLLQ)";

/// The image initialised from [`fallback_rcc_config`] (set by it, before
/// `embassy_stm32::init`).
static ON_FALLBACK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Polls for each bounded wait before init, at the 16 MHz HSI (`stop_pll`
/// switches SYSCLK to it first; before that, the HSI ready wait runs at
/// whatever clock a bootloader left, only faster). A poll is a load from
/// the RCC, a bit test and a branch (the compiler unrolls the loop by
/// seven, sharing the counter step and the back branch): at least
/// [`POLL_CYCLES_MIN`] cycles, and at most [`POLL_CYCLES_MAX`] with the
/// flash wait states a bootloader may leave in FLASH_ACR (up to 15 on the
/// F429) and no prefetch or cache. The HSE wait therefore gives the
/// crystal at least 16 ms, against a start-up time of 2 ms typical on the
/// STM32F407 (DS8626 Rev 12, Table 32, p. 103) and 0.42 ms on the GD32F425
/// (its datasheet Rev 1.7, Table 4-13, p. 75), and lasts at most 160 ms.
/// The IWDG is already running and is fed next only after
/// `embassy_stm32::init`: at most one of the four waits runs to its bound
/// (a failed `stop_pll` step returns at once, skipping the HSE), so the
/// longest stretch is about one bound, under half the IWDG's 340 ms at
/// the fastest LSI.
const POLLS: u32 = 64_000;
/// Fewest cycles per poll: a 2-cycle load and two 1-cycle instructions,
/// no wait states.
const POLL_CYCLES_MIN: u32 = 4;
/// Most cycles per poll, with margin: the unrolled loop is 68 bytes, five
/// 128-bit flash lines per seven polls, each line 16 cycles at 15 wait
/// states with no prefetch or cache: about 17 cycles a poll (the F446
/// image's disassembly).
const POLL_CYCLES_MAX: u32 = 40;
const HSI_HZ: u32 = kiseki_fw_support::f4_clock::HSI_HZ;
/// The bound in milliseconds, at least and at most.
const POLL_MS_MIN: u32 = POLLS / (HSI_HZ / 1000) * POLL_CYCLES_MIN;
const POLL_MS_MAX: u32 = POLLS / (HSI_HZ / 1000) * POLL_CYCLES_MAX;
const _: () = assert!(POLL_MS_MIN >= 15);
// Under half the IWDG's shortest period (4000 counts at 47 kHz / 4).
const _: () = assert!(POLL_MS_MAX * 2 < 340);

/// Before `embassy_stm32::init`: reset the USB core ([`usb_core_reset`])
/// and the CAN controllers ([`can_reset`]), stop a PLL a bootloader left
/// running (Katapult runs the F4 from its PLL), clear the timer-clock
/// multiplier, then start the crystal with a bounded wait ([`POLLS`]).
/// `Err` = run from [`fallback_rcc_config`], locked out (`BootCheck`).
///
/// embassy-stm32 0.6's F4 RCC (`src/rcc/f247.rs`) waits without a bound
/// for HSERDY, HSIRDY, the SYSCLK switch, PLLRDY and the flash latency
/// read-back, and on the F446 and F429 for the over-drive's ODRDY and
/// ODSWRDY (it turns over-drive on whatever the clock); its OTG driver
/// waits for the core's AHB idle and mode bits. A hang there would hold
/// the boot with the link down, outputs at their early safe levels, until
/// the IWDG resets the chip. The bounded steps here leave those waits
/// only the transitions that cannot fail on a working chip, and
/// `stop_pll` running first is also what makes embassy's over-drive
/// switch happen on the HSI, with the PLL off, as RM0090 Rev 23 asks
/// (section 5.1.4, p. 123).
pub fn before_init() -> Result<(), Fail> {
    usb_core_reset();
    can_reset();
    stop_pll()?;
    clear_timer_multiplier();
    if board::HSE_HZ.is_none() {
        return Ok(());
    }
    let cr = pac::RCC.cr();
    cr.modify(|w| {
        w.set_hsebyp(false);
        w.set_hseon(true);
    });
    if (0..POLLS).any(|_| cr.read().hserdy()) {
        return Ok(());
    }
    // SYSCLK is the HSI here (`stop_pll`), so the HSE clocks nothing.
    cr.modify(|w| w.set_hseon(false));
    Err(Fail::new(
        kiseki_proto::boot_check::HSE_START,
        0,
        "crystal check: the HSE did not start within its bound (16..160 ms; no crystal?)",
    ))
}

/// Reset the OTG_FS core (RCC_AHB2RSTR OTGFSRST, bit 7, RM0090 Rev 23,
/// section 6.3.6, p. 174; the GD32F425's RCU_AHB2RST USBFSRST, the same
/// bit, its User Manual Rev 2.8, p. 112) with its clock on, then turn its
/// clock off again. A bootloader with its own USB device (Katapult) jumps
/// to the image with the core configured and its D+ pull-up on; the reset
/// powers the transceiver down (GCCFG PWRDWN, GD32 PWRON: 0), so the pull-up
/// is off and the host sees the device leave. embassy's USB driver resets
/// and configures the core again when the link starts; on the fallback
/// tree it never does, and the host sees no device ([`usb_clock_ok`]).
fn usb_core_reset() {
    let rcc = pac::RCC;
    rcc.ahb2enr().modify(|w| w.set_usb_otg_fsen(true));
    let _ = rcc.ahb2enr().read();
    rcc.ahb2rstr().modify(|w| w.set_usb_otg_fsrst(true));
    rcc.ahb2rstr().modify(|w| w.set_usb_otg_fsrst(false));
    rcc.ahb2enr().modify(|w| w.set_usb_otg_fsen(false));
}

// Every F4 part feature must be named in the per-part decisions of this
// file: the timer-multiplier write below would touch a register that is
// reserved on some parts, and [`OTG_IN_ENDPOINTS`] and [`ADC_TEMPERATURE`]
// differ per part. This guard makes a new part fail to build until all
// three are decided for it.
#[cfg(not(any(
    feature = "stm32f407ze",
    feature = "stm32f446ze",
    feature = "stm32f429zg",
    feature = "gd32f425re"
)))]
compile_error!(
    "new F4 part: decide the timer-clock multiplier register (clear_timer_multiplier, \
     timer_multiplier_set), the OTG IN endpoint count (OTG_IN_ENDPOINTS) and the temperature \
     sensor's channel (ADC_TEMPERATURE) in chip/f4.rs, \
     then add the part's feature to their lists"
);

/// Reset CAN1 and CAN2 (RCC_APB1RSTR CAN1RST and CAN2RST, bits 25 and 26,
/// RM0090 Rev 23, sections 6.3.8 and 7.3.8; the GD32F425's RCU_APB1RST
/// CAN0RST and CAN1RST, the same bits). A bootloader reached over CAN may
/// jump to the image with its controller on the bus; [`stop_pll`] then
/// changes APB1, its bit clock, and it would answer the other nodes'
/// frames with error flags. (The F446's bits as stm32-metapac 21.0.0 has
/// them; its RM0390 was not read.) Out of reset it sleeps until the link starts.
fn can_reset() {
    let rst = pac::RCC.apb1rstr();
    for on in [true, false] {
        rst.modify(|w| {
            w.set_can1rst(on);
            w.set_can2rst(on);
        });
    }
}

/// Clear the timer-clock multiplier a bootloader may have set: TIMPRE
/// (RCC_DCKCFGR bit 24, RM0090 Rev 23, section 6.3.25, p. 208) on the
/// F446 and F429, TIMERSEL (RCU_CFG1 bit 24 at the same offset, 0x8C,
/// GD32F4xx User Manual Rev 2.8, p. 144) on the GD32F425; the STM32F407
/// has neither (0x8C is reserved there, not written). Set, it makes TIM2
/// run at HCLK (144 MHz) and the device tick at twice its rate; its reset
/// value 0 is what [`TIM2_CLOCK_HZ`] assumes, and embassy does not write
/// it. [`after_init`] checks the result.
fn clear_timer_multiplier() {
    #[cfg(any(
        feature = "stm32f446ze",
        feature = "stm32f429zg",
        feature = "gd32f425re"
    ))]
    pac::RCC
        .dckcfgr()
        .modify(|w| w.set_timpre(pac::rcc::vals::Timpre::MUL2));
}

/// The timer-clock multiplier bit as the register holds it.
fn timer_multiplier_set() -> bool {
    #[cfg(any(
        feature = "stm32f446ze",
        feature = "stm32f429zg",
        feature = "gd32f425re"
    ))]
    return pac::RCC.dckcfgr().read().timpre() == pac::rcc::vals::Timpre::MUL4;
    #[cfg(feature = "stm32f407ze")]
    false
}

/// The RCC registers as they are now, and the HSE the tree runs from.
fn clock_regs() -> (kiseki_fw_support::f4_clock::Regs, Option<u32>) {
    let regs = kiseki_fw_support::f4_clock::Regs {
        cfgr: pac::RCC.cfgr().read().0,
        pllcfgr: pac::RCC.pllcfgr().read().0,
        timer_x4: timer_multiplier_set(),
    };
    let hse = if ON_FALLBACK.load(core::sync::atomic::Ordering::Relaxed) {
        None
    } else {
        board::HSE_HZ
    };
    (regs, hse)
}

/// TIM2's clock from the RCC registers as they are now.
fn tim2_clock_from_registers() -> Option<u32> {
    let (regs, hse) = clock_regs();
    kiseki_fw_support::f4_clock::apb1_timer_hz(&regs, hse)
}

/// The APB2 clock (`apb2`) or the APB1 clock from the RCC registers as
/// they are now: a USART's kernel clock (the UART link checks it against
/// the one its baud rate was built for).
#[cfg(link_uart)]
pub fn apb_clock_from_registers(apb2: bool) -> Option<u32> {
    let (regs, hse) = clock_regs();
    kiseki_fw_support::f4_clock::apb_hz(&regs, hse, apb2)
}

/// SYSCLK to the HSI and the main PLL off, each step bounded. The PLL's
/// configuration (RCC_PLLCFGR) takes effect only while it is off, and on
/// the GD32F425 the LDO voltage choice (written by embassy at the start of
/// its init) too (module docs). embassy turns the PLL off itself, but with
/// unbounded waits. A failure is `RCC_RESET` (value: the step, 0 = HSI,
/// 1 = switch, 2 = PLL off); `embassy_stm32::init` follows and most likely
/// hangs in its own waits, ending in an IWDG reset loop with the outputs
/// at their early safe levels and the link down.
fn stop_pll() -> Result<(), Fail> {
    let (cr, cfgr) = (pac::RCC.cr(), pac::RCC.cfgr());
    let fail = |step: u32, why: &'static str| {
        Err(Fail::new(kiseki_proto::boot_check::RCC_RESET, step, why))
    };
    cr.modify(|w| w.set_hsion(true));
    if !(0..POLLS).any(|_| cr.read().hsirdy()) {
        return fail(0, "clock reset: the HSI did not start");
    }
    if cfgr.read().sws() != Sysclk::HSI {
        cfgr.modify(|w| w.set_sw(Sysclk::HSI));
        if !(0..POLLS).any(|_| cfgr.read().sws() == Sysclk::HSI) {
            return fail(1, "clock reset: SYSCLK did not switch to the HSI");
        }
    }
    if cr.read().pllon() || cr.read().pllrdy() {
        cr.modify(|w| w.set_pllon(false));
        if !(0..POLLS).any(|_| !cr.read().pllrdy()) {
            return fail(
                2,
                "clock reset: the PLL a bootloader left running did not stop",
            );
        }
    }
    Ok(())
}

/// The tree of the module docs on `source` with the PLL input divider `m`
/// (source / `m` = 2 MHz).
fn tree(source: PllSource, m: u8) -> embassy_stm32::rcc::Config {
    let mut rcc = embassy_stm32::rcc::Config::default();
    rcc.pll_src = source;
    rcc.pll = Some(Pll {
        prediv: PllPreDiv::from_bits(m),
        mul: PllMul::from_bits(PLL_N),
        divp: Some(PllPDiv::DIV2),
        divq: Some(PllQDiv::from_bits(6)),
        divr: None,
    });
    rcc.sys = Sysclk::PLL1_P;
    rcc.ahb_pre = AHBPrescaler::DIV1;
    rcc.apb1_pre = apb_pre(APB1_DIV);
    rcc.apb2_pre = apb_pre(APB2_DIV);
    // The F446's 48 MHz mux (RCC_DCKCFGR2.CK48MSEL): PLLQ, its reset
    // value, set explicitly. The F407, F429 and GD32F425 have PLLQ fixed
    // (the GD32's RCU_ADDCTL keeps its reset value, PLLQ).
    #[cfg(feature = "stm32f446ze")]
    {
        rcc.mux.clk48sel = embassy_stm32::rcc::mux::Clk48sel::PLL1_Q;
    }
    rcc
}

/// 144 MHz from the crystal (`board::PLL_M` = crystal / 2 MHz, build.rs).
pub fn rcc_config() -> embassy_stm32::rcc::Config {
    match board::HSE_HZ {
        Some(hz) => {
            let mut rcc = tree(PllSource::HSE, board::PLL_M);
            rcc.hse = Some(Hse {
                freq: Hertz(hz),
                mode: HseMode::Oscillator,
            });
            rcc
        }
        // build.rs requires a crystal; this is never built.
        None => fallback_rcc_config(),
    }
}

/// The clock tree after a failed [`before_init`]: the same 144 MHz from
/// the HSI (16 MHz / 8), see the module docs.
pub fn fallback_rcc_config() -> embassy_stm32::rcc::Config {
    ON_FALLBACK.store(true, core::sync::atomic::Ordering::Relaxed);
    tree(PllSource::HSI, 8)
}

/// After `embassy_stm32::init`: the device tick, embassy's time driver
/// timer and the IWDG frozen while a debug probe halts the core
/// (DBGMCU_APB1_FZ DBG_TIM2_STOP, bit 0, and DBG_TIM3_STOP, bit 1;
/// GD32F425 DBG_CTL1 TIMER1_HOLD and TIMER2_HOLD, the same bits). TIM3
/// must stop too: embassy-stm32's driver counts the 16-bit TIM3's
/// half-periods (32.8 ms each) by its interrupts, and a halt longer than
/// that with TIM3 running loses a boundary, so timers armed after it wake
/// a whole period (65.5 ms) late. On an STM32 the ART
/// accelerator on (prefetch, instruction and data caches: embassy's write
/// of LATENCY cleared them), and the flash settings in the boot log. The
/// first result is TIM2's clock as the RCC registers give it against
/// [`TIM2_CLOCK_HZ`] (`TICK_CLOCK`; the boot's own tick-clock check sees
/// only embassy's computed value); no crystal measurement and no USB
/// supply to check, so the second is `Ok`.
pub fn after_init(
    _cp: &mut cortex_m::Peripherals,
    _clock: &crate::hal::TickTimer,
    _crystal: bool,
) -> [Result<(), Fail>; 2] {
    pac::DBGMCU.apb1fzr().modify(|w| {
        w.set_tim2(true);
        w.set_tim3(true);
    });
    #[cfg(f4_part = "stm32")]
    {
        // Caches reset and on, then prefetch (RM0090: reset a cache only
        // while it is off; both are off after embassy's write).
        pac::FLASH.acr().modify(|w| {
            w.set_icrst(true);
            w.set_dcrst(true);
        });
        pac::FLASH.acr().modify(|w| {
            w.set_icrst(false);
            w.set_dcrst(false);
        });
        pac::FLASH.acr().modify(|w| {
            w.set_prften(true);
            w.set_icen(true);
            w.set_dcen(true);
        });
    }
    let acr = pac::FLASH.acr().read();
    defmt::info!(
        "flash: FLASH_ACR {=u32:#010x} (latency {}; GD32F425: FMC_WS, no wait states unless FMC_WSEN)",
        acr.0,
        acr.latency().to_bits()
    );
    #[cfg(step_precise_ring)]
    super::warn_precise_ring("STM32F4", "10 kHz", "derived");
    let tick = match tim2_clock_from_registers() {
        Some(hz) => kiseki_fw_support::boot_check::tick_clock(hz, TIM2_CLOCK_HZ),
        None => kiseki_fw_support::boot_check::tick_clock(0, TIM2_CLOCK_HZ),
    };
    [tick.and(prescalers()), Ok(())]
}

/// TIM2's prescaler (the device tick, [`crate::hal::TickTimer`]) for
/// [`crate::hal::TICK_HZ`], and TIM3's (embassy-stm32 0.6.0's time driver,
/// `src/time_driver/gp16.rs` line 125: `timer clock / TICK_HZ - 1`) for
/// embassy's tick; both count the APB1 timer clock.
const TIM2_PSC: u16 = (TIM2_CLOCK_HZ / crate::hal::TICK_HZ - 1) as u16;
const TIM3_PSC: u16 = (TIM2_CLOCK_HZ as u64 / embassy_time::TICK_HZ - 1) as u16;
const _: () = assert!(TIM2_CLOCK_HZ / crate::hal::TICK_HZ - 1 <= u16::MAX as u32);
const _: () = assert!(TIM2_CLOCK_HZ as u64 / embassy_time::TICK_HZ - 1 <= u16::MAX as u64);

/// TIM2's and TIM3's prescalers read back against what their setup wrote
/// (`TICK_CLOCK` on a mismatch). embassy-stm32 writes PSC with a halfword
/// store (stm32-metapac types it `u16`), and the GD32F425 defines only
/// word access to its timer registers (GD32F4xx User Manual Rev 2.8
/// sections 18.1.4 and 18.2.4): were such a write dropped, PSC would stay
/// 0 and the device tick count at 72 MHz, nine times its rate, with the
/// clock tree itself correct. The read-back is a halfword read as well; a
/// read that misbehaves fails the check rather than passing it. Both
/// counters run already, so a prescaler that read back wrong also took
/// effect wrong: the device is locked out. On an ST part the check passes
/// trivially.
fn prescalers() -> Result<(), Fail> {
    use kiseki_fw_support::boot_check::tick_prescaler;
    let tim2 = pac::TIM2.psc().read();
    let tim3 = pac::TIM3.psc().read();
    defmt::debug!("timers: TIM2 PSC {=u16}, TIM3 PSC {=u16}", tim2, tim3);
    tick_prescaler(
        tim2,
        TIM2_PSC,
        TIM2_CLOCK_HZ,
        "TIM2 prescaler did not read back as written: device tick rate wrong",
    )
    .and(tick_prescaler(
        tim3,
        TIM3_PSC,
        TIM2_CLOCK_HZ,
        "TIM3 prescaler (time driver) did not read back as written: embassy time rate wrong",
    ))
}

/// Clock the GPIO ports the safe-level code writes (before init).
pub fn enable_gpio_clocks() {
    pac::RCC.ahb1enr().modify(|w| {
        w.set_gpioaen(true);
        w.set_gpioben(true);
        w.set_gpiocen(true);
        w.set_gpioden(true);
        w.set_gpioeen(true);
        w.set_gpiofen(true);
        w.set_gpiogen(true);
        w.set_gpiohen(true);
    });
    // A read back before the first access to a port just clocked.
    let _ = pac::RCC.ahb1enr().read();
}

/// Make the step output's BSRR stores reach the pins before the next
/// counter read: the M4's write buffer may complete a store to the GPIO
/// (AHB1) after the next instruction; reading the port back and a DSB hold
/// the next instruction until it has (as on the F1 and H7).
#[inline(always)]
pub fn settle_gpio(g: pac::gpio::Gpio) {
    let _ = g.odr().read();
    cortex_m::asm::dsb();
}

/// The precise-ring model of this family (`step_event_ring::F4_RING`:
/// ESTIMATES until hwtest 491, 10 kHz motion tick, run cap 8; the same
/// on the GD32F425, which runs the same 144 MHz).
#[cfg(step_precise_ring)]
pub const RING_FAMILY: kiseki_fw_support::step_event_ring::RingFamily =
    kiseki_fw_support::step_event_ring::F4_RING;

/// After `precise_ring::stop`'s NVIC mask: a DSB then an ISB, so a TIM2
/// request already pending cannot be taken after the caller's next
/// instruction (ARM DAI 0321A, AN321, section 4.6; K-774 review finding
/// 1).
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
        5 => pac::GPIOF,
        6 => pac::GPIOG,
        7 => pac::GPIOH,
        _ => return None,
    })
}

/// IWDG reload for `status::WATCHDOG_TIMEOUT_MS` at the typical 32 kHz / 4
/// (8 kHz): 4000 counts = 500 ms typical, 340 ms at the fastest LSI
/// (47 kHz) and 941 ms at the slowest (17 kHz); the supervisor feeds every
/// 50 ms. 12-bit counter.
const RELOAD: u16 = (crate::status::WATCHDOG_TIMEOUT_MS * 8 - 1) as u16;
const _: () = assert!(crate::status::WATCHDOG_TIMEOUT_MS * 8 - 1 <= 0xFFF);

/// Start the IWDG (500 ms typical) with register writes, before
/// `embassy_stm32::init`; frozen while a debug probe halts the core
/// (DBGMCU_APB1_FZ DBG_IWDG_STOP, bit 12; GD32F425 FWDGT_HOLD, the same
/// bit). Cannot be undone.
pub fn start_watchdog() {
    pac::DBGMCU.apb1fzr().modify(|w| w.set_iwdg(true));
    let iwdg = pac::IWDG;
    // Start first (this also starts the LSI), then configure.
    iwdg.kr().write(|w| w.set_key(Key::START));
    iwdg.kr().write(|w| w.set_key(Key::ENABLE));
    iwdg.pr().write(|w| w.set_pr(Pr::DIVIDE_BY4));
    iwdg.rlr().write(|w| w.set_rl(RELOAD));
    // The new values take effect after a few LSI cycles; wait for that,
    // bounded (the reset values, / 4 and 4095, give 348..963 ms, so
    // leaving early is harmless).
    for _ in 0..1_000_000u32 {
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
/// reset: two 32-bit stores, low word first. The F4's SRAM has no ECC
/// (neither ST's nor GigaDevice's manual describes one for it), so each
/// store is complete on its own, as on the G0 and F1.
pub fn store_katapult_request(slot: &crate::boot::RequestSlot, [lo, hi]: [u32; 2]) {
    use core::sync::atomic::Ordering;
    let [slot_lo, slot_hi] = &slot.0;
    slot_lo.store(lo, Ordering::SeqCst);
    slot_hi.store(hi, Ordering::SeqCst);
}

/// Read and clear the reset flags (RCC_CSR, RMVF clears them; the
/// GD32F425's RCU_RSTSCK has the same bits). `power` is POR or BOR (both
/// are set at power-on). The F4 drives NRST low on every internal reset, so
/// PINRSTF accompanies software, watchdog and power resets: `pin` is
/// reported only when no other flag is set (as on the H7).
pub fn take_reset_cause() -> ResetCause {
    let csr = pac::RCC.csr().read();
    let other = csr.porrstf()
        || csr.borrstf()
        || csr.sftrstf()
        || csr.wdgrstf()
        || csr.wwdgrstf()
        || csr.lpwrrstf();
    let cause = ResetCause {
        power: csr.porrstf() || csr.borrstf(),
        pin: csr.padrstf() && !other,
        software: csr.sftrstf(),
        independent_watchdog: csr.wdgrstf(),
        window_watchdog: csr.wwdgrstf(),
        low_power: csr.lpwrrstf(),
        option_byte: false,
    };
    pac::RCC.csr().modify(|w| w.set_rmvf(true));
    cause
}

/// OUT packet staging the OTG driver needs: control (64) + the CDC bulk
/// OUT endpoint (64), with room to spare.
#[cfg(link_usb)]
pub const USB_EP_OUT_BYTES: usize = 256;

#[cfg(link_usb)]
bind_interrupts!(pub struct UsbIrqs {
    OTG_FS => usb::InterruptHandler<peripherals::USB_OTG_FS>;
});

/// The USB device peripheral: OTG_FS (the GD32F425's USBFS).
#[cfg(link_usb)]
pub type UsbPeriph = peripherals::USB_OTG_FS;

/// The USB device driver.
#[cfg(link_usb)]
pub type UsbDriver<'d> = usb::Driver<'d, UsbPeriph>;

/// Whether the clock tree the image runs can clock the USB device: only
/// the crystal tree (module docs). Off it the link is not started; the
/// core was reset before init ([`usb_core_reset`], whatever a bootloader
/// left configured), so D+ has no pull-up and the host sees no device.
#[cfg(link_usb)]
pub fn usb_clock_ok() -> bool {
    !ON_FALLBACK.load(core::sync::atomic::Ordering::Relaxed)
}

/// The OTG driver on PA12 (D+) / PA11 (D-), full speed, no VBUS sensing
/// (no board here wires VBUS to PA9: the device assumes the cable is
/// present). The core's own D+ pull-up connects it when the driver starts.
#[cfg(link_usb)]
pub fn usb_driver<'d>(
    periph: Peri<'d, UsbPeriph>,
    dp: Peri<'d, impl usb::DpPin<UsbPeriph>>,
    dm: Peri<'d, impl usb::DmPin<UsbPeriph>>,
    ep_out: &'d mut [u8],
) -> UsbDriver<'d> {
    let mut config = usb::Config::default();
    config.vbus_detection = false;
    usb::Driver::new_fs(periph, UsbIrqs, dp, dm, ep_out, config)
}

/// Device IN endpoints of the OTG_FS core: 4 on the STM32F407 and F429
/// (embassy-stm32 0.6.0 `usb/otg.rs`, `ENDPOINT_COUNT`) and on the
/// GD32F425 (User Manual Rev 2.8, p. 919), 6 on the STM32F446.
#[cfg(all(
    link_usb,
    any(
        feature = "stm32f407ze",
        feature = "stm32f429zg",
        feature = "gd32f425re"
    )
))]
const OTG_IN_ENDPOINTS: usize = 4;
#[cfg(all(link_usb, feature = "stm32f446ze"))]
const OTG_IN_ENDPOINTS: usize = 6;

// The IN-endpoint abort uses the shared synopsys-core registers
// (`chip/mod.rs` `OtgInRegs`).

/// The USB stack saw a bus reset: stop every IN transfer the reset
/// interrupted, as on the H7 (`chip/h7.rs` `usb_bus_reset`; the same
/// synopsys core).
#[cfg(link_usb)]
pub fn usb_bus_reset() {
    let r = kiseki_fw_support::otg_in_abort::abort_armed(
        &mut super::OtgInRegs {
            regs: pac::USB_OTG_FS,
            endpoints: OTG_IN_ENDPOINTS,
        },
        kiseki_fw_support::otg_in_abort::SPIN_LIMIT,
    );
    if r.armed != 0 {
        defmt::warn!(
            "USB reset: IN endpoints {=u32:#x} had a transfer in flight: stopped (still enabled: {=u32:#x}, flush late: {=u32:#x})",
            r.armed,
            r.stuck,
            r.flush_late
        );
    }
}

/// One thermistor ADC input: the pin (owned, analog mode) and its channel.
pub struct AnalogIn {
    _pin: Flex<'static>,
    ch: u8,
}

impl AnalogIn {
    /// Take `pin` as input `ch` of the image's ADC
    /// (`kiseki_fw_support::chip::f4_thermistor_adc`).
    pub fn new(pin: Peri<'static, impl Pin>, ch: u8) -> Self {
        let mut f = Flex::new(pin);
        f.set_as_analog();
        Self { _pin: f, ch }
    }
}

/// The image's thermistor ADC (`cfg(f4_adc)`).
#[cfg(f4_adc = "adc1")]
type AdcPeri = embassy_stm32::peripherals::ADC1;
#[cfg(f4_adc = "adc1")]
const ADC: pac::adc::Adc = pac::ADC1;
#[cfg(f4_adc = "adc3")]
type AdcPeri = embassy_stm32::peripherals::ADC3;
#[cfg(f4_adc = "adc3")]
const ADC: pac::adc::Adc = pac::ADC3;

/// Longest wait for a conversion or the GD32's calibration, in polls of
/// an APB2 register at 144 MHz: a pass takes at least about 5 cycles, so
/// the bound is at least about 280 us, ten conversions of 480 + 12 ADC
/// clocks at 18 MHz (27 us), and at most a few milliseconds. A dead ADC
/// costs it [`kiseki_fw_support::adc_seq::MAX_CONSECUTIVE_FAILURES`]
/// times, then is out of service ([`Thermistors::read`]).
const ADC_POLLS: u32 = 8_000;

/// The thermistor inputs on ADC1 or ADC3 (12 bit, the wire's resolution),
/// read by register writes: single conversion, software start, one channel
/// in the regular sequence.
pub struct Thermistors {
    _adc: Peri<'static, AdcPeri>,
    pins: [AnalogIn; board::ADC_COUNT],
    streak: kiseki_fw_support::adc_seq::FailureStreak,
}

impl Thermistors {
    /// Bring up the ADC: clock on, every ADC reset (RCC_APB2RSTR.ADCRST),
    /// ADC clock PCLK2 / 4 = 18 MHz (at most 36 MHz on the STM32F407 at
    /// 2.4..3.6 V, DS8626; 40 MHz on the GD32F425, its datasheet
    /// Table 4-28), power up and wait for it to settle (3 us, tSTAB), on
    /// the GD32F425 calibrate; every channel at 480 cycles of sample time
    /// (27 us) for the high-impedance divider. A calibration that does not
    /// end only leaves the readings uncalibrated; an ADC that never
    /// converts gives no samples (fw-core's stale rule turns the heaters
    /// off) and is soon out of service ([`Self::read`]).
    pub fn new(adc: Peri<'static, AdcPeri>, pins: [AnalogIn; board::ADC_COUNT]) -> Self {
        let rcc = pac::RCC;
        #[cfg(f4_adc = "adc1")]
        rcc.apb2enr().modify(|w| w.set_adc1en(true));
        #[cfg(f4_adc = "adc3")]
        rcc.apb2enr().modify(|w| w.set_adc3en(true));
        let _ = rcc.apb2enr().read();
        rcc.apb2rstr().modify(|w| w.set_adcrst(true));
        rcc.apb2rstr().modify(|w| w.set_adcrst(false));
        pac::ADC123_COMMON
            .ccr()
            .modify(|w| w.set_adcpre(pac::adccommon::vals::Adcpre::DIV4));
        power_up();
        let st = pac::adc::vals::SampleTime::CYCLES480;
        ADC.smpr2().write(|w| {
            for i in 0..10 {
                w.set_smp(i, st);
            }
        });
        ADC.smpr1().write(|w| {
            for i in 0..9 {
                w.set_smp(i, st);
            }
        });
        // 12 bit (CR1.RES = 0, the reset value), right aligned, single
        // conversion, no external trigger: SWSTART starts it.
        ADC.cr2().modify(|w| {
            w.set_cont(false);
            w.set_align(pac::adc::vals::Align::RIGHT);
            w.set_exten(pac::adc::vals::Exten::DISABLED);
        });
        ADC.sqr1().write(|w| w.set_l(0));
        Self {
            _adc: adc,
            pins,
            streak: kiseki_fw_support::adc_seq::FailureStreak::new(),
        }
    }

    /// One conversion of the ADC's channel `ch` (12 bit), `None` if it does
    /// not end within the bound. A conversion that does not end is stopped
    /// by turning the ADC off and on (ADON), so it cannot end later and be
    /// read as the next channel's; the GD32 loses its calibration with the
    /// power (User Manual Rev 2.8, section 14.4.1, p. 277) and is
    /// calibrated again ([`power_up`]).
    fn convert(&mut self, ch: u8) -> Option<u16> {
        let v = conversion(ADC, ch);
        if v.is_none() {
            ADC.cr2().modify(|w| w.set_adon(false));
            power_up();
        }
        v
    }

    /// The ADC, for the CAN nonce's noise samples (before sampling starts).
    #[cfg(link_can)]
    pub fn adc_mut(&mut self) -> &mut Self {
        self
    }

    /// `n` pairs of conversions of ADC1's temperature sensor and VREFINT
    /// channels at the shortest sample time (3 ADC clocks), each handed to
    /// `add`: noise for the CAN nonce (`entropy.rs`). Always ADC1, the only
    /// ADC with these channels (RM0090 Rev 23, section 13.10, p. 414),
    /// whichever ADC the image's thermistors use; no thermistor is on them,
    /// so their sample time stays as set here. Stops at the first conversion
    /// that does not end, so a dead ADC costs one bounded wait; the ADC is
    /// powered off at the end, so that conversion cannot end later and be
    /// read as a thermistor's.
    #[cfg(link_can)]
    pub fn noise(&mut self, n: usize, mut add: impl FnMut(u16)) {
        let (rcc, adc) = (pac::RCC, pac::ADC1);
        rcc.apb2enr().modify(|w| w.set_adc1en(true));
        let _ = rcc.apb2enr().read();
        // VBATE stays 0 (its reset value): on the F446 and F429 it would
        // put VBAT on the temperature sensor's channel (p. 429).
        let ccr = pac::ADC123_COMMON.ccr();
        ccr.modify(|w| w.set_tsvrefe(true));
        adc.smpr1().modify(|w| {
            for ch in [ADC_TEMPERATURE, ADC_VREFINT] {
                w.set_smp(usize::from(ch) - 10, pac::adc::vals::SampleTime::CYCLES3);
            }
        });
        adc.cr2().modify(|w| w.set_adon(true));
        // tSTAB (3 us) and the sensor's start-up (10 us).
        cortex_m::asm::delay(SYSCLK_HZ / 1_000_000 * 20);
        'pairs: for _ in 0..n {
            for ch in [ADC_TEMPERATURE, ADC_VREFINT] {
                let Some(v) = conversion(adc, ch) else {
                    break 'pairs;
                };
                add(v);
            }
        }
        ccr.modify(|w| w.set_tsvrefe(false));
        adc.cr2().modify(|w| w.set_adon(false));
        // On again when it is the thermistors' ADC.
        #[cfg(f4_adc = "adc1")]
        power_up();
        #[cfg(not(f4_adc = "adc1"))]
        rcc.apb2enr().modify(|w| w.set_adc1en(false));
    }

    /// One conversion of thermistor `i` (12 bit). A conversion that does
    /// not end is `None` (no sample: fw-core's stale rule turns the
    /// heaters off). After `adc_seq::MAX_CONSECUTIVE_FAILURES` of them in
    /// a row (any channel) the ADC is out of service for good and every
    /// read is `None` at once, as on the G0 and H7
    /// (`kiseki_fw_support::adc_seq`): a dead ADC does not cost the
    /// sampling task, and the link task that shares its executor, the
    /// bounded wait on every read.
    pub fn read(&mut self, i: usize) -> Option<u16> {
        let ch = self.pins.get(i)?.ch;
        if !self.streak.in_service() {
            return None;
        }
        let v = self.convert(ch);
        if self.streak.record(v.is_some()) {
            defmt::error!(
                "ADC: {=u8} conversions in a row did not end: out of service until reset (heaters off by the stale rule)",
                kiseki_fw_support::adc_seq::MAX_CONSECUTIVE_FAILURES
            );
        }
        v
    }
}

/// ADC1's temperature sensor channel (RM0090 Rev 23, section 13.10,
/// p. 414): 16 on the STM32F407, 18 on the F429 and the F446 (the F446's as
/// embassy-stm32 0.6.0 has it, `src/adc/v2.rs`; its RM0390 was not read).
#[cfg(link_can)]
const ADC_TEMPERATURE: u8 = if cfg!(feature = "stm32f407ze") {
    16
} else {
    18
};
/// ADC1's VREFINT channel (the same section).
#[cfg(link_can)]
const ADC_VREFINT: u8 = 17;

/// One conversion of `adc`'s channel `ch` (12 bit), `None` if it does not
/// end within [`ADC_POLLS`].
fn conversion(adc: pac::adc::Adc, ch: u8) -> Option<u16> {
    adc.sqr3().write(|w| w.set_sq(0, ch));
    // Clear EOC and OVR from any earlier conversion, then start.
    adc.sr().modify(|w| {
        w.set_eoc(false);
        w.set_ovr(false);
    });
    adc.cr2().modify(|w| w.set_swstart(true));
    for _ in 0..ADC_POLLS {
        if adc.sr().read().eoc() {
            // Reading DR clears EOC.
            return Some(adc.dr().read().0 as u16 & 0x0FFF);
        }
    }
    None
}

/// Power the ADC up (ADON), wait for it to settle (tSTAB, 3 us; on the
/// GD32 also 14 ADC clocks: 1 000 passes of a few cycles each at
/// 144 MHz), and on the GD32F425 calibrate it: ADC_CTL1 RSTCLB (bit 3)
/// then CLB (bit 2), each cleared by the hardware when done (GD32F4xx
/// User Manual Rev 2.8, section 14.4.1, pp. 277-278; ADC_CTL1, p. 295).
/// Run at bring-up and after every power cycle of [`Thermistors::convert`]
/// (the calibration holds only until the next power-off).
fn power_up() {
    ADC.cr2().modify(|w| w.set_adon(true));
    for _ in 0..1_000u32 {
        cortex_m::asm::nop();
    }
    #[cfg(f4_part = "gd32f425")]
    {
        const RSTCLB: u32 = 1 << 3;
        const CLB: u32 = 1 << 2;
        for bit in [RSTCLB, CLB] {
            ADC.cr2().modify(|w| w.0 |= bit);
            if !(0..ADC_POLLS).any(|_| ADC.cr2().read().0 & bit == 0) {
                defmt::error!("ADC calibration did not end: readings uncalibrated");
                break;
            }
        }
    }
}

/// NVIC lines on the STM32F407 (and the image of the GD32F425):
/// positions 0 to 81 (stm32-metapac 21.0.0 `stm32f407ze`/`ve`
/// `Interrupt`, last `FPU = 81`).
#[cfg(any(feature = "stm32f407ze", feature = "gd32f425re"))]
pub const NVIC_LINES: u16 = 82;
#[cfg(any(feature = "stm32f407ze", feature = "gd32f425re"))]
const _: () = assert!(embassy_stm32::interrupt::Interrupt::FPU as u16 + 1 == NVIC_LINES);
/// NVIC lines on the STM32F446: positions 0 to 96 (last `FMPI2C1_ER`).
#[cfg(feature = "stm32f446ze")]
pub const NVIC_LINES: u16 = 97;
#[cfg(feature = "stm32f446ze")]
const _: () = assert!(embassy_stm32::interrupt::Interrupt::FMPI2C1_ER as u16 + 1 == NVIC_LINES);
/// NVIC lines on the STM32F429: positions 0 to 90 (last `DMA2D`).
#[cfg(feature = "stm32f429zg")]
pub const NVIC_LINES: u16 = 91;
#[cfg(feature = "stm32f429zg")]
const _: () = assert!(embassy_stm32::interrupt::Interrupt::DMA2D as u16 + 1 == NVIC_LINES);

/// Implemented priority bits (4 on the STM32F4 and the GD32F425: 16
/// levels; the scheme uses the top four, `kiseki_fw_support::irq_prio`).
pub const PRIO_BITS: u8 = embassy_stm32::NVIC_PRIO_BITS;
const _: () = assert!(PRIO_BITS == 4);

/// Priorities embassy-stm32 sets itself during `init` (embassy-stm32 0.6.0
/// `src/lib.rs` `Config`, default `Priority::P0`): the F4's DMA1 and DMA2,
/// moved to the HAL level (through [`super::hal_priority`]: ksk-azro).
pub fn hal_interrupt_config(config: &mut embassy_stm32::Config) {
    config.dma_interrupt_priority = super::hal_priority();
}

/// The priority scheme of this build (`kiseki_fw_support::irq_prio`):
/// burst SysTick 0, every line 2; precise-ring (the G0's and H7's scheme)
/// TIM2 (the step event interrupt, NVIC position 28: RM0090 Rev 23
/// Table 62, p. 375, and Table 63, p. 379; the F446's the same, asserted
/// below from stm32-metapac; the GD32F425's TIMER1, IRQ 28, GD32F4xx
/// User Manual Rev 3.0, p. 162) 0, SysTick 1, every other line 2: the
/// time driver (TIM3), USB (OTG_FS), the UART link's USART and its DMA2
/// streams, DMA1 and DMA2 (embassy's), never above the motion tick.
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

// `set_interrupt_priorities` and `read_priorities` are the shared
// ARMv7-M implementation in `chip/mod.rs`.
