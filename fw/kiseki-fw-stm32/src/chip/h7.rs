// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! STM32H723 and STM32H750 (Cortex-M7): Octopus V1.1 H723, Manta M8P
//! V2.0; Sovol Zero main board (H750). `cfg(h7_part = "h723" | "h750")`
//! (`build.rs`, `kiseki_fw_support::chip::H7Part`) selects what differs;
//! the H750 notes are in the "STM32H750" section below.
//!
//! References: RM0468 (STM32H723/733, H725/735, H730 reference manual),
//! DS13313 (STM32H723xE/G datasheet). Section names are given, not page
//! numbers; neither document was available while this was written, so
//! every register-level fact below that embassy-stm32 does not already
//! encode is marked VERIFY and covered by a hardware test
//! (docs/hardware-test-queue.md, Octopus H723 first power-up).
//!
//! * **Power supply: LDO**, the only valid setting: ST's CMSIS header
//!   `cmsis_device_h7` `Include/stm32h723xx.h` (GitHub master, read
//!   2026-11-27 in review) defines PWR_CR3 bits USB33RDY, USBREGEN,
//!   USB33DEN, VBRS, VBE, SCUEN, LDOEN and BYPASS only, with no SMPS bits
//!   (SDEN, SDLEVEL, SMPSEXTHP exist in the H725/H735 headers): the H723
//!   has no SMPS. embassy's `SupplyConfig::LDO` writes LDOEN = 1,
//!   BYPASS = 0 (SDEN is reserved here). The VCAP measurement in hardware
//!   test 106 stays as a sanity check.
//! * **Clocks.** 400 MHz SYSCLK = HSE (board `hse-hz`, 12 MHz UNVERIFIED)
//!   / M x N / 2 (`kiseki_fw_support::clock::h7_pll1`: 12 MHz -> M 3, 4 MHz
//!   reference, N 200, VCO 800 MHz), voltage scale 1 (up to 400 MHz CPU,
//!   so no VOS0 and no CPU_FREQ_BOOST option byte), AHB 200 MHz, APB1..4
//!   100 MHz, APB timer clocks 200 MHz (TIM2 / 25 = the 8 MHz device tick,
//!   exact). Conservative against the 520/550 MHz maximum; the motion
//!   tick stays 20 kHz (faster tick: bean ksk-v2wx). USB's 48 MHz: HSI48
//!   trimmed by the CRS against the host's start-of-frame packets, as on
//!   the G0 (independent of the crystal). ADC and SPI1/2/3 kernel clocks:
//!   per_ck = HSI 64 MHz. A wrong `hse-hz` is caught by [`before_init`] (crystal
//!   against the HSI, before the PLL is configured from it): the image
//!   then runs the same 400 MHz tree from the HSI
//!   ([`fallback_rcc_config`]; USB unaffected) locked out (`BootCheck`)
//!   with the link up; [`after_init`] checks again.
//! * **USB supply**: VDD33USB must be present; [`after_init`] checks
//!   USB33RDY with a bound (embassy's driver would wait forever).
//! * **Caches.** I-cache on (instruction fetches only: nothing writes
//!   flash, so no coherency question). D-cache **off**: no DMA buffer can
//!   ever see stale data, and the MPU stays at its default map. The cost:
//!   every access to the AXI SRAM is an uncached bus access, several
//!   cycles each (`kiseki_fw_support::step::H7_SLOT_COST`), and on the
//!   Sovol Zero the motion tick measured about 2.5 times its cost model
//!   (hwtests 374/376: 176 device ticks, 22 us, for 3 motors at 5 steps
//!   per tick against a model of about 3 500 cycles; the fill about 170
//!   cycles per step against 60). Hence the DTCM below (K-665); the cost
//!   constants stay until hardware measures again.
//! * **RAM.** Two regions (memory.x, `kiseki_fw_support::chip::ram` and
//!   `chip::dtcm`). The DTCM at 0x2000_0000 (128 KiB, the M7's
//!   single-cycle data RAM, which only the core and the MDMA reach:
//!   RM0468 Rev 3 Table 2 p. 106, RM0433 Rev 9 Table 3 p. 104) holds the
//!   motion tick's statics (`motion::MOTION`, `MOTION_CTX`, `SHARED`,
//!   `M_CORE`, at the top; the last 16 bytes are left out for the H750's
//!   second Katapult slot) and below them the stack, down to 0x2000_0000.
//!   `.data`, the rest of `.bss` (the task pool, every DMA buffer:
//!   precise-dma rings, socket-line buffers) and the Katapult request slot
//!   are in the AXI SRAM at 0x2400_0000, which DMA1, DMA2 and the OTG core
//!   reach. No buffer handed to a DMA stream or the USB core is on the
//!   stack or in those three statics (fw/README.md "H7 memory": the audit;
//!   `fw/check-h7-ram.sh` checks every image's placement).
//!   `__pre_init` (below) clears the whole DTCM region with word stores
//!   before anything runs: its content after power-on is undefined and its
//!   ECC is checked on every read and partial write. A stack overflow runs
//!   below 0x2000_0000 into reserved space (a bus error, inferred from
//!   the manuals' register-table note, not stated for the memory map;
//!   hwtest 383 confirms it) and enters the HardFault handler through the
//!   same entry as the F103's (`cfg(stack_below_statics)`, `panic.rs`),
//!   which reports it and puts
//!   the outputs in their safe state, without reaching the statics above
//!   the stack; before K-665 an overflow ran over `.bss` unnoticed.
//!   **Limitation: no FP code.** The target is hard-float and the FPU is
//!   on with lazy FP stacking, but that entry does not handle lazy FP
//!   state: after an overflow the FP frame would lie below the DTCM and
//!   the Rust handler's first FP instruction would bus-fault at priority
//!   -1 and lock the core up, before the outputs are safe. So
//!   `fw/check-h7-ram.sh` fails an H7 image that contains any VFP
//!   instruction. Fix the entry first (clear FPCCR.LSPACT before its
//!   `bx`, or FPCCR.LSPEN = 0 at boot; K-681), then drop the check.
//! * **USB**: the OTG_HS core with its internal full-speed PHY on PA11/PA12
//!   (the H723 has no OTG_FS core; RM0468 "USB on-the-go high-speed"),
//!   full speed only; embassy's synopsys-otg driver; no VBUS sensing.
//! * **ADC**: one ADC per image, chosen by `build.rs` from the board's
//!   thermistor pins (`kiseki_fw_support::chip::h7_thermistor_adc`,
//!   `cfg(h7_adc)`; a mix is refused). The Octopus's PF3..PF7 are ADC3
//!   inputs only (INP5, 9, 4, 8, 3). On the H72x/H73x, ADC3 is a separate
//!   12-bit ADC with its own register map (RM0468 Rev 3 chapter 28 is
//!   ADC1/ADC2, 16-bit, chapter 29 ADC3, 12-bit). stm32-metapac 21
//!   describes ADC3 with the ADC1/2 ("v4") register blocks, whose RES and
//!   sample-time fields do not match that, so embassy's ADC driver is not
//!   used for it: this module programs ADC3 with whole-register values
//!   (raw bits below). The Manta M8P V2.0's thermistors are ADC12_INPx
//!   inputs: [`adc1`] (`h7/adc1.rs`) programs ADC1 the same way.
//! * **IWDG**: IWDG1, same key/prescaler/reload design as the G0 (LSI
//!   32 kHz nominal); frozen while a debug probe halts the core
//!   (DBGMCU_APB4FZ1.WDGLSD1).
//! * **Reset cause**: RCC_RSR, cleared with RMVF.
//!
//! ## STM32H750
//!
//! References: RM0433 Rev 9 (STM32H742, H743/753, H750 reference manual),
//! DS12556 Rev 8 (STM32H750xB datasheet). The H750 is the H743 die. What
//! is the same as above, checked against those:
//!
//! * **Clocks**: the same tree. VOS1 allows a 400 MHz CPU and 200 MHz AHB
//!   (DS12556 Rev 8 Table 110 "General operating conditions", rev V,
//!   pp. 199-200); PLL1 input 2..16 MHz and VCO 192..836 MHz (rev Y,
//!   Table 38, p. 120) or 192..960 MHz (rev V, Table 135, p. 224): the
//!   Zero's 25 MHz crystal / 4 = 6.25 MHz x 128 = 800 MHz VCO, / 2 =
//!   400 MHz (`kiseki_fw_support::clock::h7_pll1`). TIM2 200 MHz, the
//!   8 MHz device tick and the 20 kHz motion tick as above.
//! * **Supply**: LDO (`SupplyConfig::LDO`; DS12556 Table 110 lists the LDO
//!   and the external-VCORE bypass, no SMPS). That the Zero's board leaves
//!   the LDO on is not documented (VERIFY with the clock tree's hardware
//!   test).
//! * **RAM**: the first 128 KiB of the 512 KiB AXI SRAM at 0x2400_0000,
//!   which DMA1, DMA2 and the CPU reach (RM0433 Rev 9 Table 3, p. 104);
//!   its ECC covers 64-bit words and loses an incomplete word at a reset
//!   unless a dummy write follows (§2.4 "Embedded SRAM", p. 136), the
//!   rule [`store_katapult_request`] follows for the H723.
//! * **USB**: the OTG_FS core (OTG2) on PA11/PA12 (DS12556 Rev 8 Table 7,
//!   p. 72), not OTG_HS: `USB_OTG_FS`, interrupt `OTG_FS`. The same
//!   synopsys core with 9 endpoints (RM0433 Table 517, p. 2590), so
//!   [`usb_bus_reset`] runs unchanged on its registers. USB from HSI48,
//!   but the CRS must trim it against OTG2's SOF, CRS_CFGR.SYNCSRC = 00,
//!   not the 10 (OTG HS1) embassy writes (RM0433 Rev 9 Table 87, p. 508;
//!   `crs_sync_from_otg_fs`). The VDD33USB check
//!   (PWR_CR3.USB33DEN/USB33RDY) as above.
//! * **ADC**: ADC1 only (`h7/adc1.rs`); the H750's ADC3 is a third 16-bit
//!   ADC, not the H723's 12-bit ADC3, and is not built (`build.rs` refuses
//!   its pins). ADC_CR's BOOST differs by revision (RM0433 Rev 9 §25.6.3: Y one bit at bit 8, pp. 1003-1005;
//!   V BOOST\[1:0\] at bits 9:8, pp. 1007, 1009): `adc1.rs` reads DBGMCU_IDC.REV_ID (§60.5.8, p. 3195),
//!   writes Y's or V's field, and leaves ADC1 out of service on any other revision (no readings, nothing
//!   heats). The clock tree above is within revision Y's limits too (VOS1 400 MHz, PLL1 input 6.25 MHz,
//!   VCO 800 MHz <= 836 MHz: DS12556 Rev 8 Table 38, pp. 119-120).
//! * **CAN bridge** (`can_bridge.rs`, `cfg(can_bridge)`): FDCAN1 on PB8
//!   (RX) / PB9 (TX), AF9 (DS12556 Rev 8 Table 7, pp. 76-77; Table 8
//!   "Alternate functions", port B, p. 80); kernel clock the crystal
//!   (RCC_D2CCIP1R FDCANSEL = 00 = hse_ck, the reset value, RM0433 Rev 9
//!   p. 413). Same FDCAN, CCU and message RAM addresses and registers as
//!   the H723 (RM0433 p. 135, chapter 56); the gs_usb interface's extra IN
//!   and OUT endpoints fit OTG_FS's 9 endpoints and 4 KB FIFO RAM (Table
//!   517, p. 2590), and [`usb_in_abort`] runs on its registers like
//!   [`usb_bus_reset`].
//! * **Flash**: 128 KiB by DS12556; built as 1 MiB (flash bank 1, the H743
//!   die; bank 2 "is not available on STM32H750xB devices", RM0433 Table 3
//!   note 3) by the board file's `flash-kib` (user decision 2026-12-08).
//!   The image only runs from it; nothing here writes flash.

use crate::board;
use crate::hal::TickTimer;
use embassy_stm32::gpio::Flex;
use embassy_stm32::pac;
use embassy_stm32::pac::iwdg::vals::{Key, Pr};
#[cfg(h7_adc = "adc3")]
use embassy_stm32::peripherals::ADC3;
use embassy_stm32::rcc::{
    Hse, HseMode, Hsi48Config, Pll, PllDiv, PllMul, PllPreDiv, PllSource, Sysclk, mux,
};
use embassy_stm32::time::Hertz;
use embassy_stm32::{Peri, gpio::Pin};
#[cfg(link_usb)]
use embassy_stm32::{bind_interrupts, peripherals, usb};
use kiseki_fw_support::boot_check::Fail;
use kiseki_proto::ResetCause;
use kiseki_proto::boot_check as cause;

/// Core clock (SYSCLK), set by [`rcc_config`].
pub const SYSCLK_HZ: u32 = kiseki_fw_support::clock::H7_SYSCLK_HZ;

/// The core clock the image runs at: always [`SYSCLK_HZ`] (the fallback
/// tree keeps the same SYSCLK; the F1's fallback does not, `f1.rs`).
#[inline(always)]
pub fn sysclk_hz() -> u32 {
    SYSCLK_HZ
}

/// The burst step output's motion tick period in device ticks
/// (`kiseki_fw_support::step::H7_BURST_PERIOD`, 20 kHz; precise-dma keeps
/// the same period).
#[cfg_attr(step_precise_ring, allow(dead_code))]
pub const BURST_PERIOD: u32 = kiseki_fw_support::step::H7_BURST_PERIOD;

/// APB1 timer clock (TIM2): HCLK 200 MHz, APB1 / 2, timers x 2.
pub const TIM2_CLOCK_HZ: u32 = 200_000_000;
const _: () = assert!(TIM2_CLOCK_HZ.is_multiple_of(crate::hal::TICK_HZ));

// `__pre_init`: clear the DTCM region (K-665) before anything reads it.
// cortex-m-rt's `Reset` calls `__pre_init` (link.x PROVIDEs an empty
// default) after loading SP and VTOR and before it clears `.bss`, copies
// `.data` and calls `main`; no Rust code has run. The image's stack and the
// motion statics are in the DTCM (`build.rs`, `kiseki_fw_support::chip::
// dtcm`), whose content after a power-on is undefined and whose ECC is
// checked on every read and on every partial-word write (a read-modify-
// write; RM0433 Rev 9 pp. 137, 140; RM0468 Rev 3 pp. 140, 144); what a
// never-written word does then is not stated. So every word
// of the region, `__kiseki_dtcm_start` to `__kiseki_dtcm_end` (`memory.x`:
// the whole `DTCM` region, 8-byte aligned at both ends, ASSERTed), is
// written here with whole-word stores (`STM` of two zero registers), before
// the first push, the first read of a static or the first byte store. The
// statics placed there are zero-initialised (`.bss` input sections only,
// `memory.x`), so this is also their initialisation, as cortex-m-rt's own
// `.bss` loop is for the rest. 16 382 iterations at the reset clock (HSI,
// 64 MHz) from flash with the reset wait states: a few milliseconds at most.
// SAFETY: defines the `__pre_init` symbol cortex-m-rt calls with `bl`
// from `Reset` before RAM is initialised. It uses r0-r3 only (caller-saved
// in AAPCS; `Reset` keeps nothing in them across the call), touches no
// stack (no push; SP is valid but the stack is part of what it clears, and
// nothing is on it yet), writes only the bytes between the two linker
// symbols, which are inside the DTCM (an always-mapped RAM of the core,
// clocked from reset) and hold no object yet, and returns with `bx lr`.
#[allow(unsafe_code)]
mod dtcm_clear {
    core::arch::global_asm!(
        ".section .text.__pre_init, \"ax\"",
        ".global __pre_init",
        ".type __pre_init, %function",
        ".thumb_func",
        "__pre_init:",
        "    ldr r0, =__kiseki_dtcm_start",
        "    ldr r1, =__kiseki_dtcm_end",
        "    movs r2, #0",
        "    movs r3, #0",
        "1:",
        "    cmp r0, r1",
        "    bhs 2f",
        "    stmia r0!, {{r2, r3}}",
        "    b 1b",
        "2:",
        "    bx lr",
        "    .ltorg",
        ".size __pre_init, . - __pre_init",
    );
}

/// Clock tree for the boot log.
pub const CLOCK_DESC: &str = "400 MHz (PLL1, VOS1, LDO; I-cache on, D-cache off)";

/// HSI frequency (RM0468 RCC; embassy `HSI_FREQ`): the crystal check's
/// reference.
const HSI_HZ: u32 = 64_000_000;

/// 400 MHz from PLL1 (see the module docs).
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
    pll1_tree(&mut rcc, source, board::PLL_M, board::PLL_N);
    // The CAN bridge's FDCAN kernel clock: the crystal (RCC_D2CCIP1R
    // FDCANSEL = HSE, the reset value, set explicitly; RM0433 Rev 9
    // p. 413 on the H750), so its bit rate is
    // as accurate as the crystal and independent of the PLLs. Only on the
    // crystal tree: without it the bridge is locked out (`can_bridge.rs`).
    #[cfg(can_bridge)]
    if board::HSE_HZ.is_some() {
        rcc.mux.fdcansel = mux::Fdcansel::HSE;
    }
    rcc
}

/// The 400 MHz tree from PLL1 on `source` (reference / `m` x `n` / 2),
/// USB from HSI48 + CRS, ADC3 and LPTIM1 from the HSI.
fn pll1_tree(rcc: &mut embassy_stm32::rcc::Config, source: PllSource, m: u8, n: u16) {
    use embassy_stm32::rcc::{AHBPrescaler, APBPrescaler, VoltageScale};
    rcc.pll1 = Some(Pll {
        source,
        prediv: PllPreDiv::from_bits(m),
        mul: PllMul::from_bits(n.saturating_sub(1)),
        divp: Some(PllDiv::DIV2),
        divq: None,
        divr: None,
    });
    rcc.sys = Sysclk::PLL1_P;
    rcc.d1c_pre = AHBPrescaler::DIV1;
    rcc.ahb_pre = AHBPrescaler::DIV2;
    rcc.apb1_pre = APBPrescaler::DIV2;
    rcc.apb2_pre = APBPrescaler::DIV2;
    rcc.apb3_pre = APBPrescaler::DIV2;
    rcc.apb4_pre = APBPrescaler::DIV2;
    rcc.voltage_scale = VoltageScale::Scale1;
    // H723: LDO, chosen here. H750: embassy-stm32 0.6.0 has no supply
    // choice for RM0433 parts and always writes SCUEN = 1, LDOEN = 1 (the
    // LDO; `src/rcc/h.rs`, `cfg(pwr_h7rm0433)`).
    #[cfg(h7_part = "h723")]
    {
        rcc.supply_config = embassy_stm32::rcc::SupplyConfig::LDO;
    }
    rcc.hsi48 = Some(Hsi48Config {
        sync_from_usb: true,
    });
    rcc.mux.usbsel = mux::Usbsel::HSI48;
    // per_ck = HSI (reset value): ADC3's kernel clock and the crystal
    // check's reference (LPTIM1).
    rcc.mux.persel = mux::Persel::HSI;
    rcc.mux.adcsel = mux::Adcsel::PER;
    rcc.mux.lptim1sel = mux::Lptim1sel::PER;
    // SPI1/2/3 kernel clock: per_ck (the HSI, above). Its reset value is
    // pll1_q_ck (RM0468 Rev 3 §8.7.19 RCC_D2CCIP1R, SPI123SEL bits 14:12,
    // p. 393), which this tree does not run (`divq: None`): embassy's
    // `Spi::new` would then panic on the clock it cannot find. Both trees
    // (crystal and fallback) go through here.
    rcc.mux.spi123sel = mux::Saisel::PER;
}

/// The SPI1/2/3 kernel clock [`pll1_tree`] selects: per_ck = HSI 64 MHz
/// (the driver SPI bus, `driver_spi.rs`, asserts its SCK from it).
#[allow(dead_code)]
pub const SPI_KERNEL_HZ: u32 = HSI_HZ;

/// Before `embassy_stm32::init`, while SYSCLK is still the HSI: start the
/// HSE and measure it against the HSI, so a wrong crystal (faster or
/// slower than the board file's `hse-hz`) is refused before the PLL is
/// configured from it. A crystal faster than declared would put the PLL1
/// VCO above its range (16 MHz declared as 12: 1067 MHz), and the PLL
/// would then not lock (embassy waits forever) or the core would run far
/// above 400 MHz; this check runs first, so neither happens.
///
/// LPTIM1 counts 1 ms of the declared crystal (per_ck = HSE) while TIM2
/// counts the 64 MHz HSI (APB1 timer clock at the reset prescalers):
/// 64 000 expected, within `HSE_CHECK_TOLERANCE_PERMILLE`. TIM2, LPTIM1
/// and the kernel-clock muxes are put back to their reset state; the HSE
/// stays on for embassy (turned off again on failure).
///
/// The check needs the reset clock tree (SYSCLK = HSI / 1, all bus
/// prescalers / 1), so it first brings the tree there from whatever a
/// bootloader left ([`kiseki_fw_support::rcc_reset::normalise`]: flash
/// latency up, SYSCLK to the HSI, prescalers / 1, PLLs off, HSE off; only
/// frequency-lowering steps, every wait bounded). A step that does not
/// complete is an `Err`. There is no skip path.
///
/// `Err` = the image must not use the HSE: the caller then initialises
/// from [`fallback_rcc_config`] and runs locked out (`BootCheck`).
pub fn before_init() -> Result<(), Fail> {
    let Some(declared) = board::HSE_HZ else {
        return Ok(());
    };
    let rcc = pac::RCC;
    // Whatever a bootloader (Katapult) left: back to the reset tree first.
    if let Err(step) = kiseki_fw_support::rcc_reset::normalise(
        &mut ResetTree,
        kiseki_fw_support::rcc_reset::SPIN_LIMIT,
    ) {
        return Err(Fail::new(cause::RCC_RESET, step as u32, step.message()));
    }
    // TIM2 free-running at the HSI (64 MHz): the reference and the bounds.
    rcc.apb1lenr().modify(|w| w.set_tim2en(true));
    let _ = rcc.apb1lenr().read();
    let t = pac::TIM2;
    t.psc().write_value(0);
    t.arr().write_value(u32::MAX);
    t.egr().write(|w| w.set_ug(true));
    t.cr1().write(|w| w.set_cen(true));
    let now = || t.cnt().read();
    // HSE off since the reset step: HSEBYP is writable now, then HSEON.
    rcc.cr().modify(|w| w.set_hsebyp(false));
    rcc.cr().modify(|w| w.set_hseon(true));
    // HSE start-up: 10 ms bound (crystal start-up is a few ms).
    let t0 = now();
    let started = loop {
        if rcc.cr().read().hserdy() {
            break true;
        }
        if now().wrapping_sub(t0) > HSI_HZ / 100 {
            break false;
        }
    };
    let result = if started {
        rcc.d1ccipr().modify(|w| w.set_persel(mux::Persel::HSE));
        rcc.d2ccip2r()
            .modify(|w| w.set_lptim1sel(mux::Lptim1sel::PER));
        let counts = kiseki_fw_support::clock::hse_check_counts(declared);
        let expected = kiseki_fw_support::clock::hse_check_expected(declared, counts, HSI_HZ);
        let measured = ticks_per_lptim(now, counts, expected.saturating_mul(4));
        rcc.d1ccipr().modify(|w| w.set_persel(mux::Persel::HSI));
        rcc.d2ccip2r()
            .modify(|w| w.set_lptim1sel(mux::Lptim1sel::PCLK1));
        match measured {
            None => Err(Fail::new(
                cause::HSE_COUNT,
                0,
                "crystal check: LPTIM1 (HSE) did not count",
            )),
            Some(m) => {
                defmt::info!(
                    "crystal check before the PLL: {} HSI cycles per {} HSE cycles (expected {} for {} Hz, +-{} permille)",
                    m,
                    counts,
                    expected,
                    declared,
                    kiseki_fw_support::clock::HSE_CHECK_TOLERANCE_PERMILLE
                );
                if kiseki_fw_support::clock::plausible(
                    m,
                    expected,
                    kiseki_fw_support::clock::HSE_CHECK_TOLERANCE_PERMILLE,
                ) {
                    Ok(())
                } else {
                    Err(Fail::new(
                        cause::CRYSTAL_BEFORE,
                        m,
                        "crystal check failed: the board file's hse-hz does not match the crystal (read Y1's marking)",
                    ))
                }
            }
        }
    } else {
        Err(Fail::new(
            cause::HSE_START,
            0,
            "crystal check: the HSE did not start within 10 ms (no crystal?)",
        ))
    };
    // TIM2 back to its reset state for embassy (TickTimer).
    t.cr1().write(|w| w.set_cen(false));
    rcc.apb1lrstr().modify(|w| w.set_tim2rst(true));
    rcc.apb1lrstr().modify(|w| w.set_tim2rst(false));
    rcc.apb1lenr().modify(|w| w.set_tim2en(false));
    if result.is_err() {
        rcc.cr().modify(|w| w.set_hseon(false));
    }
    result
}

/// [`kiseki_fw_support::rcc_reset::ClockTree`] on the H7 RCC and flash.
struct ResetTree;

impl kiseki_fw_support::rcc_reset::ClockTree for ResetTree {
    fn max_flash_latency(&mut self) -> bool {
        // 7 wait states: the most the field holds (RM0468 FLASH_ACR); read
        // back before any clock change, as RM0468 asks.
        pac::FLASH.acr().modify(|w| w.set_latency(7));
        pac::FLASH.acr().read().latency() == 7
    }
    fn hsi_on(&mut self) {
        pac::RCC.cr().modify(|w| w.set_hsion(true));
    }
    fn hsi_ready(&mut self) -> bool {
        pac::RCC.cr().read().hsirdy()
    }
    fn select_hsi(&mut self) {
        pac::RCC
            .cfgr()
            .modify(|w| w.set_sw(pac::rcc::vals::Sw::HSI));
    }
    fn hsi_selected(&mut self) -> bool {
        pac::RCC.cfgr().read().sws() == pac::rcc::vals::Sw::HSI
    }
    fn hsi_div1(&mut self) {
        pac::RCC
            .cr()
            .modify(|w| w.set_hsidiv(pac::rcc::vals::Hsidiv::DIV1));
    }
    fn hsi_div1_done(&mut self) -> bool {
        let cr = pac::RCC.cr().read();
        cr.hsidivf() && cr.hsidiv() == pac::rcc::vals::Hsidiv::DIV1
    }
    fn prescalers_div1(&mut self) {
        use pac::rcc::vals::{Hpre, Ppre};
        let rcc = pac::RCC;
        rcc.d1cfgr().modify(|w| {
            w.set_d1cpre(Hpre::DIV1);
            w.set_hpre(Hpre::DIV1);
            w.set_d1ppre(Ppre::DIV1);
        });
        rcc.d2cfgr().modify(|w| {
            w.set_d2ppre1(Ppre::DIV1);
            w.set_d2ppre2(Ppre::DIV1);
        });
        rcc.d3cfgr().modify(|w| w.set_d3ppre(Ppre::DIV1));
    }
    fn plls_off(&mut self) {
        pac::RCC.cr().modify(|w| {
            for n in 0..3 {
                w.set_pllon(n, false);
            }
        });
    }
    fn plls_stopped(&mut self) -> bool {
        let cr = pac::RCC.cr().read();
        (0..3).all(|n| !cr.pllrdy(n))
    }
    fn hse_off(&mut self) {
        pac::RCC.cr().modify(|w| w.set_hseon(false));
    }
    fn hse_stopped(&mut self) -> bool {
        !pac::RCC.cr().read().hserdy()
    }
}

/// PLL1 from the HSI for [`fallback_rcc_config`]: 64 MHz / 16 = 4 MHz
/// reference, x 200 = 800 MHz VCO, / 2 = 400 MHz (the same VCO and
/// SYSCLK as from a 12 MHz crystal; the reference is inside PLL1's
/// 2..16 MHz input range).
const FALLBACK_PLL: (u8, u16) = (16, 200);
const _: () = assert!(HSI_HZ / FALLBACK_PLL.0 as u32 * FALLBACK_PLL.1 as u32 / 2 == SYSCLK_HZ);

/// The clock tree after a failed [`before_init`] (locked-out start):
/// the normal 400 MHz tree with PLL1 on the HSI, the crystal unused. Every
/// derived clock is as in [`rcc_config`] (SYSCLK, TIM2 200 MHz, so the
/// device tick is 8 MHz to the HSI's accuracy; SysTick and the motion
/// tick as built), and USB keeps HSI48 + CRS, which needs no crystal
/// (RM0468 RCC, "HSI48" and "CRS"): the link runs.
pub fn fallback_rcc_config() -> embassy_stm32::rcc::Config {
    let mut rcc = embassy_stm32::rcc::Config::default();
    pll1_tree(&mut rcc, PllSource::HSI, FALLBACK_PLL.0, FALLBACK_PLL.1);
    rcc
}

/// After `embassy_stm32::init`: I-cache on, the crystal check again (now
/// TIM2 from the HSE through PLL1 against the HSI; a second line of
/// defence; skipped unless `crystal`, the tree from [`rcc_config`] with a
/// crystal), then the USB supply. Returns both checks' results (crystal,
/// USB supply); each failure locks the device out, a missing USB supply
/// also leaves no link.
///
/// TIM2 (8 MHz from the HSE through PLL1) is counted while LPTIM1 counts
/// 32 000 cycles of the HSI (64 MHz RC, 0.5 ms): 4000 TIM2 ticks
/// expected. Without a crystal (`hse-hz` absent: PLL from the HSI) there
/// is nothing to check.
///
/// USB: the OTG PHY needs VDD33USB. embassy's USB driver enables the
/// supply detector (PWR_CR3.USB33DEN, USBREGEN = 0: VDD33USB supplied
/// with 3.3 V directly) and then waits for USB33RDY without a bound. This
/// does the same with a 100 ms bound first, so an unpowered VDD33USB pin
/// is a visible lock-out (LED; no link possible) instead of a silent hang:
/// the USB driver is then never created. That the Octopus H723
/// wires VDD33USB to 3.3 V is not documented anywhere (the PCB is the
/// F446 layout): VERIFY, hardware test 106.
pub fn after_init(
    cp: &mut cortex_m::Peripherals,
    clock: &TickTimer,
    crystal: bool,
) -> [Result<(), Fail>; 2] {
    let mut out = [Ok(()), Ok(())];
    // Only the I-cache: the D-cache must stay off while
    // `store_katapult_request` writes the Katapult request with plain
    // stores (enable it only after cleaning that slot before the reset).
    cp.SCB.enable_icache();
    // TIM2 (the device tick) frozen while a debug probe halts the core, so
    // a halt inside the motion interrupt is not counted as its cost
    // (DBGMCU_APB1LFZ1.DBG_TIM2, bit 0; same reason as on the G0,
    // hardware test 17).
    pac::DBGMCU.apb1lfzr1().modify(|w| w.set_tim2(true));
    // The image's limit (a bench image's `steps-per-tick-limit` included);
    // the fitted one too when they differ (K-774 review finding 3).
    #[cfg(step_precise_ring)]
    if board::MAX_STEPS_PER_TICK == crate::precise_ring::LIMITS.steps_per_tick {
        defmt::warn!(
            "step output precise-ring on the STM32H7 is EXPERIMENTAL and not run on hardware: 10 kHz motion tick, limit {} steps per motor per motion tick (ESTIMATED costs), some steps late by a few us (Embassy critical sections); default builds use burst",
            board::MAX_STEPS_PER_TICK
        );
    } else {
        defmt::warn!(
            "step output precise-ring on the STM32H7 is EXPERIMENTAL and not run on hardware: 10 kHz motion tick, limit {} steps per motor per motion tick (the image's steps-per-tick-limit; fitted {}, ESTIMATED costs), some steps late by a few us (Embassy critical sections); default builds use burst",
            board::MAX_STEPS_PER_TICK,
            crate::precise_ring::LIMITS.steps_per_tick
        );
    }
    if crystal && board::HSE_HZ.is_some() {
        out[0] = crystal_after(clock);
    }
    #[cfg(link_usb)]
    {
        pac::PWR.cr3().modify(|w| {
            w.set_usb33den(true);
            w.set_usbregen(false);
        });
        if !wait_us(100_000, || pac::PWR.cr3().read().usb33rdy()) {
            out[1] = Err(Fail::new(
                cause::USB_SUPPLY,
                0,
                "USB: VDD33USB not present (PWR_CR3.USB33RDY not set within 100 ms)",
            ));
        }
    }
    out
}

/// The crystal re-check of [`after_init`].
fn crystal_after(clock: &TickTimer) -> Result<(), Fail> {
    {
        const HSI_COUNTS: u32 = 32_000;
        let expected =
            (u64::from(crate::hal::TICK_HZ) * u64::from(HSI_COUNTS) / u64::from(HSI_HZ)) as u32;
        let Some(measured) =
            ticks_per_lptim(|| clock.now(), HSI_COUNTS, expected.saturating_mul(4))
        else {
            return Err(Fail::new(
                cause::HSI_COUNT,
                0,
                "crystal check: LPTIM1 (HSI) did not count",
            ));
        };
        defmt::info!(
            "crystal check: {} device ticks per {} HSI cycles (expected {}, +-{} permille)",
            measured,
            HSI_COUNTS,
            expected,
            kiseki_fw_support::clock::HSE_CHECK_TOLERANCE_PERMILLE
        );
        if !kiseki_fw_support::clock::plausible(
            measured,
            expected,
            kiseki_fw_support::clock::HSE_CHECK_TOLERANCE_PERMILLE,
        ) {
            return Err(Fail::new(
                cause::CRYSTAL_AFTER,
                measured,
                "crystal check failed: the board file's hse-hz does not match the crystal (read Y1's marking)",
            ));
        }
    }
    Ok(())
}

/// Ticks of `now` while LPTIM1 (on its kernel clock, set by the caller)
/// advances `counts` (< 65536); `None` if it does not advance within
/// `limit` ticks.
fn ticks_per_lptim(now: impl Fn() -> u32, counts: u32, limit: u32) -> Option<u32> {
    let rcc = pac::RCC;
    rcc.apb1lenr().modify(|w| w.set_lptim1en(true));
    let _ = rcc.apb1lenr().read();
    let lp = pac::LPTIM1;
    lp.cr().write(|w| w.set_enable(false));
    // Internal clock, no prescaler (CFGR reset value), written while
    // disabled; ARR only while enabled (RM0468 LPTIM).
    lp.cfgr().write_value(pac::lptim::regs::Cfgr(0));
    lp.cr().write(|w| w.set_enable(true));
    // ARROK may still be set from an earlier call: clear it, so the wait
    // below sees this write's acknowledgement.
    lp.icr().write(|w| w.set_arrokcf(true));
    lp.arr().write(|w| w.set_arr(0xFFFF));
    // The ARR write reaches the kernel-clock domain later (ISR.ARROK);
    // until then the reset value 1 applies.
    let t_arr = now();
    while !lp.isr().read().arrok() {
        if now().wrapping_sub(t_arr) > limit {
            stop_lptim();
            return None;
        }
    }
    lp.cr().write(|w| {
        w.set_enable(true);
        w.set_cntstrt(true);
    });
    // CNT runs on the asynchronous kernel clock: read until two reads agree.
    let cnt = || -> u16 {
        let mut a = lp.cnt().read().cnt();
        for _ in 0..8 {
            let b = lp.cnt().read().cnt();
            if a == b {
                break;
            }
            a = b;
        }
        a
    };
    let start_t = now();
    // Let the counter start (a few kernel clocks after CNTSTRT).
    let lp0 = loop {
        let c = cnt();
        if c != 0 {
            break c;
        }
        if now().wrapping_sub(start_t) > limit {
            stop_lptim();
            return None;
        }
    };
    let t0 = now();
    loop {
        let c = cnt();
        if u32::from(c.wrapping_sub(lp0)) >= counts {
            let d = now().wrapping_sub(t0);
            stop_lptim();
            return Some(d);
        }
        if now().wrapping_sub(t0) > limit {
            stop_lptim();
            return None;
        }
    }
}

fn stop_lptim() {
    pac::LPTIM1.cr().write(|w| w.set_enable(false));
    pac::RCC.apb1lenr().modify(|w| w.set_lptim1en(false));
}

/// Clock the GPIO ports the safe-level code writes (before init).
pub fn enable_gpio_clocks() {
    pac::RCC.ahb4enr().modify(|w| {
        w.set_gpioaen(true);
        w.set_gpioben(true);
        w.set_gpiocen(true);
        w.set_gpioden(true);
        w.set_gpioeen(true);
        w.set_gpiofen(true);
        w.set_gpiogen(true);
        w.set_gpiohen(true);
    });
    // RM0468 RCC: after enabling a peripheral clock, wait before the first
    // register access (a read back of the enable register suffices).
    let _ = pac::RCC.ahb4enr().read();
}

/// Make the step output's BSRR stores reach the pins before the next
/// counter read (`StepIo::settle`, used after the STEP stores of a slot
/// and after the DIR stores): on the H723 a store to GPIO (AHB4) is posted
/// through the AXI/AHB matrix, so read the last port's ODR back, then DSB.
///
/// Guaranteed (Armv7-M ARM, DSB; Device accesses in program order): no
/// instruction after the DSB (the TIM2 read that starts the wait) executes
/// before the ODR read has completed, i.e. the GPIO peripheral has
/// performed it. Design argument, not a guarantee: that the earlier posted
/// BSRR stores (this and the other ports, DIR included) were performed
/// before that read (in-order handling through the single AXI->AHB4
/// bridge; a DSB alone would not cover a bufferable store's early
/// response), and that register -> pad adds only a few AHB4 clocks. Both
/// are checked on the analyser (hardware test queue, Octopus step timing,
/// test 118). `dsb()` is a safe function (no `unsafe` here).
#[inline(always)]
#[cfg_attr(step_precise_dma, allow(dead_code))] // the burst path is not built (precise-ring's player uses it)
pub fn settle_gpio(g: pac::gpio::Gpio) {
    let _ = g.odr().read();
    cortex_m::asm::dsb();
}

/// The precise-ring model of this family (`step_event_ring::H7_RING`:
/// event and fill fitted to hwtest 394, 10 kHz motion tick, run cap 8).
#[cfg(step_precise_ring)]
pub const RING_FAMILY: kiseki_fw_support::step_event_ring::RingFamily =
    kiseki_fw_support::step_event_ring::H7_RING;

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

/// IWDG reload for `status::WATCHDOG_TIMEOUT_MS` at LSI 32 kHz / 4
/// (8 kHz): 4000 counts = 500 ms (12-bit counter, at most 4095).
const RELOAD: u16 = (crate::status::WATCHDOG_TIMEOUT_MS * 8 - 1) as u16;
const _: () = assert!(crate::status::WATCHDOG_TIMEOUT_MS * 8 - 1 <= 0xFFF);

/// Start IWDG1 (500 ms) before `embassy_stm32::init`; frozen while a debug
/// probe halts the core. Cannot be undone (RM0468 IWDG).
pub fn start_watchdog() {
    pac::DBGMCU.apb4fzr1().modify(|w| w.set_iwdg1(true));
    let iwdg = pac::IWDG1;
    iwdg.kr().write(|w| w.set_key(Key::START));
    iwdg.kr().write(|w| w.set_key(Key::ENABLE));
    iwdg.pr().write(|w| w.set_pr(Pr::DIVIDE_BY4));
    iwdg.rlr().write(|w| w.set_rl(RELOAD));
    // Bounded wait for the new values (see the G0).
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
    pac::IWDG1.kr().write(|w| w.set_key(Key::RESET));
}

/// A word in the AXI SRAM other than the request slot: written once after
/// the request (see [`store_katapult_request`]).
static AXI_FLUSH: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Leave Katapult's request in its slot (`boot.rs`) just before the system
/// reset, so that it survives the reset (ksk-rjfh).
///
/// The slot is in the AXI SRAM, whose ECC covers 64-bit words (RM0468
/// Rev 3 §2.4 "Embedded SRAM", p. 140), on a 64-bit AXI port (§2.2.3,
/// Table 4 "AMIB configuration", p. 113, TARG 7). The general rule is ST's
/// AN5342 Rev 9 §2 "ECC overview", p. 4: a write narrower than the ECC word
/// is held by the ECC until the next write and is lost if a reset comes
/// first; the remedy is a dummy incomplete write after each regular one, to
/// another address in the same memory. RM0468 p. 140 says it for the part
/// (a half word "is not really written to the SRAM after reset"; the
/// read-back it recommends is for DTCM and ITCM only). Two 32-bit stores
/// are two such partial writes: on the Manta the request never reached
/// Katapult (hwtest 271). So:
///
/// 1. one `STRD` of both words to the 8-byte aligned slot
///    ([`crate::boot::RequestSlot`] is `align(8)`): a whole ECC word in
///    one access (the D-cache is off, so it goes straight to the bus; if it
///    is ever enabled, the slot's line and `AXI_FLUSH`'s must be cleaned
///    before the reset, or the slot placed in a non-cacheable region: a
///    dirty line is not written back by the reset and the request would be
///    lost silently);
/// 2. `DSB`: the store has left the core before anything else happens;
/// 3. one store to another AXI SRAM word ([`AXI_FLUSH`]) and a `DSB`:
///    ST's dummy incomplete write (AN5342 above): a write to a different
///    address in the same SRAM completes a pending partial write. It is
///    required, not optional: the `STRD` alone is correct only if it
///    reaches the controller as one 64-bit write, which is inferred.
///
/// `SCB::sys_reset` then issues its own `DSB` before SYSRESETREQ.
pub fn store_katapult_request(slot: &crate::boot::RequestSlot, [lo, hi]: [u32; 2]) {
    use core::sync::atomic::Ordering;
    let addr = slot.0[0].as_ptr();
    // SAFETY: `addr` is the start of `slot`, a live `'static` 8-byte,
    // 8-aligned array of two `AtomicU32` (atomics allow writes through a
    // shared reference); STRD writes exactly those 8 bytes (low word at
    // `addr`, high word at `addr + 4`), which is what two atomic stores
    // would write. Interrupts are masked by the caller, so nothing else
    // touches the slot. The asm block reads no other memory, leaves the
    // stack and flags alone, and is a compiler barrier (no `nomem`).
    #[allow(unsafe_code)]
    unsafe {
        core::arch::asm!(
            "strd {lo}, {hi}, [{addr}]",
            "dsb sy",
            addr = in(reg) addr,
            lo = in(reg) lo,
            hi = in(reg) hi,
            options(nostack, preserves_flags),
        );
    }
    // `black_box`: nothing reads AXI_FLUSH, and without it the compiler
    // drops the store (seen in the disassembly).
    core::hint::black_box(&AXI_FLUSH).store(lo, Ordering::SeqCst);
    cortex_m::asm::dsb();
    #[cfg(h7_part = "h750")]
    store_katapult_request_dtcm([lo, hi]);
}

/// H750 only: the request also at the end of the DTCM, `0x2001_FFF8`.
///
/// Katapult's slot is the last 8 bytes of the RAM it was built with
/// (docs/katapult-interface.md). Its H7 default is the AXI SRAM
/// (`0x2401_FFF8`, written above), but the Zero's stock firmware links its
/// RAM in the DTCM (`RAM_START 0x20000000`, `RAM_SIZE 0x20000`), and the
/// installed Katapult may have been built the same way; then it reads
/// `0x2001_FFF8` (user decision 2026-12-08: write both; hardware test 323
/// records which one works). A Katapult reads only its own slot, so the
/// other copy is ignored.
///
/// Our image keeps both addresses free: its stack and motion statics are
/// in the DTCM (K-665), but `memory.x`'s `DTCM` region ends
/// `kiseki_fw_support::chip::DTCM_TOP_RESERVED` (16) bytes below the
/// DTCM's end, at 0x2001_FFF0, so no section, stack byte or static is
/// linked at 0x2001_FFF0..0x2002_0000 and `__pre_init` does not clear
/// them. So nothing live is at either address written here, and nothing
/// reads them before the reset that follows.
/// The DTCM (128 KiB) is on the M7's TCM interface, needs no enable
/// (RM0433 Rev 9 §2.4 "Embedded SRAM", p. 136: "DTCM-RAM on TCM interface
/// is mapped at the address 0x2000 0000 and accessible by Cortex-M7"; the
/// stock firmware runs its RAM there from reset). Its ECC word is 32 bits
/// (p. 137: 7 ECC bits per 32-bit word; 64-bit words only for the AXI
/// SRAM and ITCM), so both words of the `STRD` are complete ECC words;
/// the dummy write to `0x2001_FFF0` follows p. 137's rule for a reset
/// after a write anyway.
#[cfg(h7_part = "h750")]
fn store_katapult_request_dtcm([lo, hi]: [u32; 2]) {
    /// The last 8 bytes of the 128 KiB DTCM.
    const DTCM_SLOT: usize = 0x2001_FFF8;
    /// Another DTCM word, below the slot: the dummy write.
    const DTCM_FLUSH: usize = 0x2001_FFF0;
    // SAFETY: both addresses are inside the H750's DTCM (0x2000_0000 +
    // 128 KiB, RM0433 Rev 9 §2.4, pp. 136-137),
    // which is always mapped and accessible to the core; DTCM_SLOT is
    // 8-aligned for STRD. No object of this program lives at
    // 0x2001_FFF0..0x2002_0000 (`memory.x`'s DTCM region ends below it,
    // the stack's top included; see the doc comment), so these stores
    // alias nothing Rust knows about. Interrupts are masked by the
    // caller and the reset follows. The asm reads no memory, leaves the
    // stack and flags alone, and is a compiler barrier (no `nomem`).
    #[allow(unsafe_code)]
    unsafe {
        core::arch::asm!(
            "strd {lo}, {hi}, [{slot}]",
            "str {lo}, [{flush}]",
            "dsb sy",
            slot = in(reg) DTCM_SLOT,
            flush = in(reg) DTCM_FLUSH,
            lo = in(reg) lo,
            hi = in(reg) hi,
            options(nostack, preserves_flags),
        );
    }
}

/// Read and clear the reset flags (RCC_RSR; RMVF clears them). The H7
/// has no option-byte-loader reset flag; `power` is POR or BOR. The H7
/// drives NRST on every internal reset, so PINRSTF accompanies software,
/// watchdog and power resets too (RM0468 "Reset", from memory, VERIFY:
/// hardware test 109): `pin` is reported only when no other flag is set.
pub fn take_reset_cause() -> ResetCause {
    let rsr = pac::RCC.rsr().read();
    let other = rsr.porrstf()
        || rsr.borrstf()
        || rsr.sftrstf()
        || rsr.iwdg1rstf()
        || rsr.wwdg1rstf()
        || rsr.lpwrrstf();
    let cause = ResetCause {
        power: rsr.porrstf() || rsr.borrstf(),
        pin: rsr.pinrstf() && !other,
        software: rsr.sftrstf(),
        independent_watchdog: rsr.iwdg1rstf(),
        window_watchdog: rsr.wwdg1rstf(),
        low_power: rsr.lpwrrstf(),
        option_byte: false,
    };
    pac::RCC.rsr().modify(|w| w.set_rmvf(true));
    cause
}

/// OUT packet staging the OTG driver needs: control (64) + the CDC bulk
/// OUT endpoint (64), with room to spare.
#[cfg(link_usb)]
pub const USB_EP_OUT_BYTES: usize = 256;

#[cfg(all(link_usb, h7_part = "h723"))]
bind_interrupts!(pub struct UsbIrqs {
    OTG_HS => usb::InterruptHandler<peripherals::USB_OTG_HS>;
});

/// The USB device peripheral: OTG_HS with the internal FS PHY.
#[cfg(all(link_usb, h7_part = "h723"))]
pub type UsbPeriph = peripherals::USB_OTG_HS;

/// Its registers (for [`usb_bus_reset`]).
#[cfg(all(link_usb, h7_part = "h723"))]
const USB_REGS: pac::otg::Otg = pac::USB_OTG_HS;

#[cfg(all(link_usb, h7_part = "h750"))]
bind_interrupts!(pub struct UsbIrqs {
    OTG_FS => usb::InterruptHandler<peripherals::USB_OTG_FS>;
});

/// The USB device peripheral on the H750's PA11/PA12: OTG_FS (module docs).
#[cfg(all(link_usb, h7_part = "h750"))]
pub type UsbPeriph = peripherals::USB_OTG_FS;

/// Its registers (for [`usb_bus_reset`]).
#[cfg(all(link_usb, h7_part = "h750"))]
const USB_REGS: pac::otg::Otg = pac::USB_OTG_FS;

/// The USB device driver.
#[cfg(link_usb)]
pub type UsbDriver<'d> = usb::Driver<'d, UsbPeriph>;

/// The OTG driver on PA12 (D+) / PA11 (D-), full speed, no VBUS sensing
/// (the board is self-powered from its main input; with no VBUS pin wired
/// to the MCU the device assumes the cable is present).
#[cfg(link_usb)]
pub fn usb_driver<'d>(
    periph: Peri<'d, UsbPeriph>,
    dp: Peri<'d, impl usb::DpPin<UsbPeriph>>,
    dm: Peri<'d, impl usb::DmPin<UsbPeriph>>,
    ep_out: &'d mut [u8],
) -> UsbDriver<'d> {
    #[cfg(h7_part = "h750")]
    crs_sync_from_otg_fs();
    let mut config = usb::Config::default();
    config.vbus_detection = false;
    usb::Driver::new_fs(periph, UsbIrqs, dp, dm, ep_out, config)
}

/// H750: point the CRS (HSI48 trimming, the USB clock) at the SOFs of the
/// core that is actually used, before the USB driver starts.
///
/// embassy-stm32 0.6.0 (`Hsi48Config { sync_from_usb: true }`,
/// `src/rcc/hsi48.rs`) writes CRS_CFGR.SYNCSRC = 10, metapac's `USB`, for
/// every chip. On RM0433 parts that input is OTG HS1's SOF; OTG2 (the
/// OTG_FS core on PA11/PA12 used here) is input 00 (RM0433 Rev 9, Table 87
/// "CRS interconnection", p. 508: crs_sync_in_0 = USB2 SOF, crs_sync_in_2 =
/// OTG HS1 SOF, the default). OTG_HS is never enabled on this board, so
/// with 10 HSI48 would never be trimmed: ±1 % at 30 °C and -4.5..+3.5 %
/// over temperature (DS12556 Rev 8 Table 34, p. 117) against the ±0.25 %
/// USB full speed needs. SYNCSRC is writable only while CRS_CR.CEN = 0
/// (§9.7.2 CRS_CFGR, p. 512), so: counter off, source 00 (metapac calls
/// it `GPIO`, the name of input 0 on other parts), counter and automatic
/// trimming on again. The H723 (one OTG core, USB1) keeps embassy's 10.
#[cfg(all(link_usb, h7_part = "h750"))]
fn crs_sync_from_otg_fs() {
    use embassy_stm32::pac::crs::vals::Syncsrc;
    let crs = pac::CRS;
    crs.cr().modify(|w| w.set_cen(false));
    crs.cfgr().modify(|w| w.set_syncsrc(Syncsrc::GPIO));
    crs.cr().modify(|w| {
        w.set_autotrimen(true);
        w.set_cen(true);
    });
}

/// The OTG core's IN endpoints, register by register
/// (`kiseki_fw_support::otg_in_abort`). RM0468 Rev 3 section 62.14:
/// OTG_DIEPCTLx (p. 2730) and OTG_DIEPINTx (p. 2731), x = 0 to 8;
/// OTG_GRSTCTL. The H750's OTG_FS (RM0433's OTG_HS2) has the same
/// registers and 9 device endpoints (RM0433 Rev 9, Table 517 "OTG_HS
/// implementation", p. 2590).
#[cfg(link_usb)]
struct OtgHsIn(pac::otg::Otg);

#[cfg(link_usb)]
impl kiseki_fw_support::otg_in_abort::OtgIn for OtgHsIn {
    fn endpoints(&self) -> usize {
        9
    }
    fn critical<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        cortex_m::interrupt::free(|_| f(self))
    }
    fn armed(&mut self, ep: usize) -> bool {
        self.0.diepctl(ep).read().epena()
    }
    fn set_nak(&mut self, ep: usize) {
        self.0.diepctl(ep).modify(|w| w.set_snak(true));
    }
    fn nak_effective(&mut self, ep: usize) -> bool {
        self.0.diepint(ep).read().inepne()
    }
    fn disable(&mut self, ep: usize) {
        self.0.diepctl(ep).modify(|w| {
            w.set_snak(true);
            w.set_epdis(true);
        });
    }
    fn clear_flags(&mut self, ep: usize) {
        self.0.diepint(ep).write(|w| {
            w.set_inepne(true);
            w.set_epdisd(true);
        });
    }
    fn fifo(&mut self, ep: usize) -> u8 {
        self.0.diepctl(ep).read().txfnum()
    }
    fn ahb_idle(&mut self) -> bool {
        self.0.grstctl().read().ahbidl()
    }
    fn flush(&mut self, fifo: u8) {
        self.0.grstctl().write(|w| {
            w.set_txfflsh(true);
            w.set_txfnum(fifo);
        });
    }
    fn flushing(&mut self) -> bool {
        self.0.grstctl().read().txfflsh()
    }
}

/// The USB stack saw a bus reset (`embassy_usb::Handler::reset`, after the
/// driver reconfigured the endpoints): stop every IN transfer the reset
/// interrupted, which the driver leaves enabled, so the transmit task can
/// write again once the host configures the device (ksk-1kvk,
/// `kiseki_fw_support::otg_in_abort`). Thread mode; EP 0 included. Each
/// register write and the FIFO flush run with interrupts masked (under
/// 17 us per stopped endpoint, `otg_in_abort::FLUSH_SPIN`), the waits for
/// the NAK and the disable with interrupts enabled; a few register reads
/// when nothing is in flight.
#[cfg(link_usb)]
pub fn usb_bus_reset() {
    let r = kiseki_fw_support::otg_in_abort::abort_armed(
        &mut OtgHsIn(USB_REGS),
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

/// Stop the transfer armed on IN endpoint `ep` alone and flush its FIFO
/// (`kiseki_fw_support::otg_in_abort::abort_one`): the CAN bridge's MODE
/// reset on its gs_usb IN endpoint (embassy-usb-synopsys-otg 0.3.3 has no
/// per-endpoint IN abort). Thread mode; masked as [`usb_bus_reset`].
#[cfg(can_bridge)]
pub fn usb_in_abort(ep: usize) -> kiseki_fw_support::otg_in_abort::Aborted {
    kiseki_fw_support::otg_in_abort::abort_one(
        &mut OtgHsIn(USB_REGS),
        ep,
        kiseki_fw_support::otg_in_abort::SPIN_LIMIT,
    )
}

#[cfg(h7_adc = "adc1")]
mod adc1;
#[cfg(h7_adc = "adc1")]
pub use adc1::Thermistors;

/// One thermistor ADC input (ADC3 or ADC1, `cfg(h7_adc)`): the pin
/// (owned, analog mode) and its channel.
pub struct AnalogIn {
    _pin: Flex<'static>,
    ch: u8,
}

impl AnalogIn {
    /// Take `pin` as input `ch` of the image's ADC (`kiseki_fw_support::chip`).
    pub fn new(pin: Peri<'static, impl Pin>, ch: u8) -> Self {
        let mut f = Flex::new(pin);
        f.set_as_analog();
        Self { _pin: f, ch }
    }
}

// ADC3 register bits (RM0468 ADC3 chapter, VERIFY; whole-register writes
// through the PAC's raw values, see the module docs).
#[cfg(h7_adc = "adc3")]
const ISR_ADRDY: u32 = 1 << 0;
#[cfg(h7_adc = "adc3")]
const CR_ADEN: u32 = 1 << 0;
#[cfg(h7_adc = "adc3")]
use kiseki_fw_support::adc_seq::{CR_ADSTART, CR_ADSTP};
#[cfg(h7_adc = "adc3")]
const CR_ADVREGEN: u32 = 1 << 28;
#[cfg(h7_adc = "adc3")]
const CR_ADCAL: u32 = 1 << 31;
#[cfg(h7_adc = "adc3")]
/// CFGR: reset value (JQDIS) with RES = 00 (12 bit), right aligned,
/// single conversion, software trigger; OVRMOD so a late read never stalls.
const CFGR: u32 = (1 << 31) | (1 << 12);
#[cfg(h7_adc = "adc3")]
/// CCR: CKMODE = 00 (asynchronous kernel clock, per_ck = HSI 64 MHz),
/// PRESC = 0010 (/4): 16 MHz ADC clock, as on the G0.
const CCR: u32 = 0b0010 << 18;
#[cfg(h7_adc = "adc3")]
/// Sample time code 110: 247.5 ADC clocks (15.5 µs at 16 MHz). The pins'
/// 0.1 µF at the ADC input (board file) makes the source stiff for the
/// sampling capacitor; the long time also covers the 4.7 kΩ + 2 x 2.37 kΩ
/// path. One conversion is about 16 µs.
const SMP: u32 = 0b110;
#[cfg(h7_adc = "adc3")]
/// ADC3 resolution (bits): the wire's 12.
const BITS: u8 = 12;

#[cfg(h7_adc = "adc3")]
/// The thermistor inputs on ADC3 (12 bit).
pub struct Thermistors {
    _adc: Peri<'static, ADC3>,
    pins: [AnalogIn; board::ADC_COUNT],
    seq: kiseki_fw_support::adc_seq::Sequencer,
    reported_ready: bool,
}

#[cfg(h7_adc = "adc3")]
/// EOC bound: 200 µs (one conversion is about 16 µs); ADSTP bound 100 µs.
const EOC_TICKS: u32 = 200 * (crate::hal::TICK_HZ / 1_000_000);
#[cfg(h7_adc = "adc3")]
const STOP_TICKS: u32 = 100 * (crate::hal::TICK_HZ / 1_000_000);

/// Busy-wait up to `us` microseconds for `done` (TIM2 runs from init).
fn wait_us(us: u32, mut done: impl FnMut() -> bool) -> bool {
    let t0 = TickTimer::now_raw();
    let limit = us.saturating_mul(crate::hal::TICK_HZ / 1_000_000);
    loop {
        if done() {
            return true;
        }
        if TickTimer::now_raw().wrapping_sub(t0) > limit {
            return false;
        }
    }
}

#[cfg(h7_adc = "adc3")]
impl Thermistors {
    /// Bring up ADC3: clock, regulator, calibration, enable; sample times
    /// of every channel used. A step that does not complete leaves it not
    /// ready: every read is then `None` (fw-core reports the channels as
    /// stale and nothing heats).
    pub fn new(adc: Peri<'static, ADC3>, pins: [AnalogIn; board::ADC_COUNT]) -> Self {
        let mut s = Self {
            _adc: adc,
            pins,
            seq: kiseki_fw_support::adc_seq::Sequencer::new(false, EOC_TICKS, STOP_TICKS),
            reported_ready: false,
        };
        let ready = s.init();
        s.seq = kiseki_fw_support::adc_seq::Sequencer::new(ready, EOC_TICKS, STOP_TICKS);
        s.reported_ready = ready;
        if !ready {
            defmt::error!("ADC3 did not come up: no thermistor readings");
        }
        s
    }

    fn init(&mut self) -> bool {
        use pac::adc::regs;
        pac::RCC.ahb4enr().modify(|w| w.set_adc3en(true));
        let _ = pac::RCC.ahb4enr().read();
        let adc = pac::ADC3;
        pac::ADC3_COMMON
            .ccr()
            .write_value(pac::adccommon::regs::Ccr(CCR));
        // Out of deep power-down, regulator on, then tADCVREG_STUP
        // (datasheet: tens of µs at most; 50 µs here).
        adc.cr().write_value(regs::Cr(0));
        adc.cr().write_value(regs::Cr(CR_ADVREGEN));
        wait_us(50, || false);
        // Single-ended calibration (ADCALDIF = 0), ADEN = 0.
        adc.cr().write_value(regs::Cr(CR_ADVREGEN | CR_ADCAL));
        if !wait_us(10_000, || adc.cr().read().0 & CR_ADCAL == 0) {
            return false;
        }
        // At least 4 ADC clocks between the end of calibration and ADEN.
        wait_us(2, || false);
        adc.cfgr().write_value(regs::Cfgr(CFGR));
        let (mut smpr1, mut smpr2) = (0u32, 0u32);
        for p in &self.pins {
            match p.ch {
                0..=9 => smpr1 |= SMP << (3 * u32::from(p.ch)),
                10..=19 => smpr2 |= SMP << (3 * (u32::from(p.ch) - 10)),
                _ => {}
            }
        }
        adc.smpr(0).write_value(regs::Smpr(smpr1));
        adc.smpr(1).write_value(regs::Smpr(smpr2));
        adc.isr().write_value(regs::Isr(ISR_ADRDY));
        adc.cr().write_value(regs::Cr(CR_ADVREGEN | CR_ADEN));
        wait_us(10_000, || adc.isr().read().0 & ISR_ADRDY != 0)
    }

    /// One conversion of channel `i` as a 12-bit value; `None` if ADC3
    /// is out of service or this conversion failed (timeout: stopped and
    /// discarded; overrun; channel read-back mismatch). The rules that
    /// keep a late conversion from ever being read as the next channel's
    /// are in `kiseki_fw_support::adc_seq` (host-tested).
    pub fn read(&mut self, i: usize) -> Option<u16> {
        let ch = self.pins.get(i)?.ch;
        match self.seq.convert(&mut Adc3Regs, ch) {
            Ok(v) => Some(kiseki_fw_support::clock::adc_to_12bit(
                (v & 0xFFFF) as u16,
                BITS,
            )),
            Err(why) => {
                if !self.seq.is_ready() && self.reported_ready {
                    self.reported_ready = false;
                    defmt::error!("ADC3 out of service ({}): no thermistor readings", &why);
                }
                None
            }
        }
    }
}

#[cfg(h7_adc = "adc3")]
/// ADC3 register access for `kiseki_fw_support::adc_seq`.
struct Adc3Regs;

#[cfg(h7_adc = "adc3")]
/// ADC3 CR bits that act when written 1 (ADDIS, ADSTART, JADSTART, ADSTP,
/// JADSTP, ADCAL): written 0 unless asked for.
const CR_ACTION_BITS: u32 = 0b11_1110 | (1 << 31);

#[cfg(h7_adc = "adc3")]
/// Read-modify-write of ADC3 CR: every other bit keeps its value
/// (DEEPPWD, ADVREGEN, ADEN, the calibration-mode bits, which ST allows
/// to be written only with ADEN = 0), plus the one action bit `bit`.
fn adc3_cr_set(bit: u32) {
    let cr = pac::ADC3.cr().read().0;
    pac::ADC3
        .cr()
        .write_value(pac::adc::regs::Cr((cr & !CR_ACTION_BITS) | bit));
}

#[cfg(h7_adc = "adc3")]
impl kiseki_fw_support::adc_seq::AdcRegs for Adc3Regs {
    fn isr(&mut self) -> u32 {
        pac::ADC3.isr().read().0
    }
    fn clear_isr(&mut self, bits: u32) {
        pac::ADC3.isr().write_value(pac::adc::regs::Isr(bits));
    }
    fn cr(&mut self) -> u32 {
        pac::ADC3.cr().read().0
    }
    fn start(&mut self) {
        adc3_cr_set(CR_ADSTART);
    }
    fn stop(&mut self) {
        adc3_cr_set(CR_ADSTP);
    }
    fn set_channel(&mut self, ch: u8) {
        // SQR1: one conversion (L = 0), SQ1 = ch (bits 10:6).
        pac::ADC3
            .sqr1()
            .write_value(pac::adc::regs::Sqr1(u32::from(ch & 0x1F) << 6));
    }
    fn channel(&mut self) -> u8 {
        ((pac::ADC3.sqr1().read().0 >> 6) & 0x1F) as u8
    }
    fn dr(&mut self) -> u32 {
        pac::ADC3.dr().read().0
    }
    fn now(&mut self) -> u32 {
        TickTimer::now_raw()
    }
}

/// NVIC lines on the STM32H723: positions 0 to 162 (stm32-metapac 21.0.0
/// `stm32h723ze` `Interrupt`, last `TIM24 = 162`).
#[cfg(h7_part = "h723")]
pub const NVIC_LINES: u16 = 163;
#[cfg(h7_part = "h723")]
const _: () = assert!(embassy_stm32::interrupt::Interrupt::TIM24 as u16 + 1 == NVIC_LINES);
/// NVIC lines on the STM32H750: positions 0 to 149 (stm32-metapac 21.0.0
/// `stm32h750vb` `Interrupt`, last `WAKEUP_PIN = 149`).
#[cfg(h7_part = "h750")]
pub const NVIC_LINES: u16 = 150;
#[cfg(h7_part = "h750")]
const _: () = assert!(embassy_stm32::interrupt::Interrupt::WAKEUP_PIN as u16 + 1 == NVIC_LINES);

/// Implemented priority bits (4 on the H723: 16 levels; the scheme uses
/// the top four, `kiseki_fw_support::irq_prio`).
pub const PRIO_BITS: u8 = embassy_stm32::NVIC_PRIO_BITS;
const _: () = assert!(PRIO_BITS == 4);

/// Priorities embassy-stm32 sets itself during `init` (embassy-stm32 0.6.0
/// `src/lib.rs` `Config`, default `Priority::P0`; `src/dma/dma_bdma.rs`
/// lines 443-456 `set_priority_with_cs`): BDMA, DMA, MDMA, moved to the
/// HAL level (through [`super::hal_priority`], like every priority handed
/// to embassy: ksk-azro).
pub fn hal_interrupt_config(config: &mut embassy_stm32::Config) {
    config.bdma_interrupt_priority = super::hal_priority();
    config.dma_interrupt_priority = super::hal_priority();
    config.mdma_interrupt_priority = super::hal_priority();
}

/// The priority scheme of this build (`kiseki_fw_support::irq_prio`):
/// burst and precise-dma SysTick 0, every line 2; precise-ring (the G0's
/// scheme, `docs/proposals/h7-precise-ring-proposal.md` section 5) TIM2 (the
/// step event interrupt, NVIC position 28, RM0433 Rev 9 Table 147,
/// p. 754) 0, SysTick 1, every other line 2.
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
/// reasons as the G0 (`g0.rs`): after `init`, before SysTick and before
/// any other driver unmasks a line.
pub fn set_interrupt_priorities(cp: &mut cortex_m::Peripherals) {
    use kiseki_fw_support::irq_prio::encode;
    // ARMv7-M: one byte per line, byte access allowed (cortex-m 0.7.10
    // `src/peripheral/nvic.rs` line 61).
    for (line, ipr) in cp.NVIC.ipr.iter().take(usize::from(NVIC_LINES)).enumerate() {
        let level = encode(PRIO_SCHEME.line_level(line as u16), PRIO_BITS);
        // SAFETY: a plain store to an implemented NVIC priority byte (the
        // first NVIC_LINES); changing a priority cannot break memory
        // safety. Lines `init` already enabled (TIM3, the DMA lines) change
        // priority while enabled, which the architecture permits for a
        // line that is not active (architecture rule, section not re-checked
        // in the ARMv7-M ARM); main runs in thread
        // mode, so none is active. Every line gets the HAL level below
        // SysTick (which is not running yet), except, with precise-ring,
        // TIM2 above it (not unmasked yet: `precise_ring::start`).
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
