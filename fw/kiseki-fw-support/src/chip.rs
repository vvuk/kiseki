// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Chip families of `kiseki-fw-stm32` (used by `build.rs`).
//!
//! The board file's `mcu` names the chip; this module maps it to the
//! family whose code `kiseki-fw-stm32` compiles (`cfg(chip_family = ...)`),
//! the Rust target and Cargo chip feature the build must have been started
//! with (both are fixed before `build.rs` runs, so the build checks them;
//! `cargo fw` picks both), the RAM the linker may use, and the bits
//! of per-family code generation (ADC channels) that depend on it.
//!
//! Adding a family: a row in `kiseki-board`'s
//! chip -> build table (`build_target`: crate, target, chip feature,
//! profile), a variant here, its RAM and ports, a Cargo feature (the test
//! `table_agrees_with_the_fw_config_and_features` in `kiseki-board` pins
//! table and features together), a test config in `fw/test-configs/`, and
//! `kiseki-fw-stm32/src/chip/<family>.rs` implementing the same items as
//! `chip/g0.rs`.

use kiseki_board::build_target::ChipFamily;

/// A chip family with its own `kiseki-fw-stm32/src/chip/<name>.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// STM32G0B1 (Cortex-M0+): SKR Mini E3 V3.0, EBB36.
    G0,
    /// STM32H723 and STM32H750 (Cortex-M7): Octopus V1.1 H723, Manta M8P
    /// V2.0; Sovol Zero main board. The parts differ in a few places
    /// ([`H7Part`], `cfg(h7_part)`).
    H7,
    /// STM32F103 (Cortex-M3): the Sovol Zero toolhead (CAN through bxCAN).
    F1,
    /// STM32F407, STM32F446, STM32F429 and the GD32F425 (Cortex-M4F): the
    /// Octopus V1.1 F4 variants, the Sovol SV06 ACE main board. The parts
    /// differ in a few places ([`F4Part`], `cfg(f4_part)`).
    F4,
}

/// A part of the F4 family: what `chip/f4.rs` does differently per part
/// (`cfg(f4_part = "stm32" | "gd32f425")`, set by `build.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum F4Part {
    /// An STM32F407, STM32F446 or STM32F429.
    Stm32,
    /// The GigaDevice GD32F425, an STM32F407 clone, built with embassy's
    /// STM32F407 (GD32F4xx User Manual Rev 2.8; GD32F425xx datasheet
    /// Rev 1.7): its flash has no ART accelerator bits and its ADC wants a
    /// calibration (`chip/f4.rs` module docs).
    Gd32f425,
}

impl F4Part {
    /// The part of a board file `mcu` chip name; `None` outside the F4 family.
    pub fn of_chip(chip: &str) -> Option<F4Part> {
        match Family::of_chip(chip)? {
            Family::F4 if chip.to_ascii_uppercase().starts_with("GD32F425") => {
                Some(F4Part::Gd32f425)
            }
            Family::F4 => Some(F4Part::Stm32),
            _ => None,
        }
    }

    /// The `cfg(f4_part = "...")` value.
    pub fn cfg(self) -> &'static str {
        match self {
            F4Part::Stm32 => "stm32",
            F4Part::Gd32f425 => "gd32f425",
        }
    }
}

/// A part of the H7 family: what `chip/h7.rs` does differently per part
/// (`cfg(h7_part = "h723" | "h750")`, set by `build.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum H7Part {
    /// STM32H723 (RM0468, DS13313).
    H723,
    /// STM32H750 (RM0433, DS12556): the H742/H743/H753 die.
    H750,
}

impl H7Part {
    /// The part of a board file `mcu` chip name; `None` outside the H7 family.
    pub fn of_chip(chip: &str) -> Option<H7Part> {
        let c = chip.to_ascii_uppercase();
        if c.starts_with("STM32H723") {
            Some(H7Part::H723)
        } else if c.starts_with("STM32H750") {
            Some(H7Part::H750)
        } else {
            None
        }
    }

    /// The `cfg(h7_part = "...")` value.
    pub fn cfg(self) -> &'static str {
        match self {
            H7Part::H723 => "h723",
            H7Part::H750 => "h750",
        }
    }

    /// Embassy peripheral of the USB device on PA11/PA12.
    ///
    /// * H723: the OTG_HS core with its internal full-speed PHY (it has no
    ///   OTG_FS; RM0468), run full speed only.
    /// * H750: the OTG_FS core (OTG2): PA11 is OTG_FS_DM, PA12 OTG_FS_DP
    ///   (DS12556 Rev 8, Table 7 "STM32H750xB pin/ball definition", p. 72);
    ///   its OTG_HS core is on PB14/PB15 or ULPI.
    pub fn usb_periph(self) -> &'static str {
        match self {
            H7Part::H723 => "USB_OTG_HS",
            H7Part::H750 => "USB_OTG_FS",
        }
    }
}

impl Family {
    /// The family of a board file `mcu` chip name (`"STM32G0B1RE"`).
    pub fn of_chip(chip: &str) -> Option<Family> {
        match ChipFamily::of_chip(chip)? {
            ChipFamily::G0 => Some(Family::G0),
            ChipFamily::H7 => Some(Family::H7),
            ChipFamily::F1 => Some(Family::F1),
            ChipFamily::F4 => Some(Family::F4),
            ChipFamily::Rp2040 => None,
        }
    }

    /// The family in `kiseki-board`'s chip -> build table.
    fn table(self) -> ChipFamily {
        match self {
            Family::G0 => ChipFamily::G0,
            Family::H7 => ChipFamily::H7,
            Family::F1 => ChipFamily::F1,
            Family::F4 => ChipFamily::F4,
        }
    }

    /// Timers this firmware uses itself, so no PWM output may take them for
    /// hardware PWM: (timer number, what uses it).
    pub fn reserved_timers(self) -> &'static [(u8, &'static str)] {
        match self {
            Family::G0 => &[
                (2, "device tick and step timer"),
                (
                    4,
                    "Embassy time driver (`time-driver-tim4` from the chip feature; shares the `TIM3_TIM4` vector with TIM3)",
                ),
                (
                    16,
                    "CAN nonce entropy source (LSI capture at boot, `entropy.rs`)",
                ),
            ],
            Family::H7 => &[
                (2, "device tick and step timer"),
                (
                    3,
                    "Embassy time driver (`time-driver-tim3` from the chip feature)",
                ),
            ],
            // The F103 has no 32-bit timer: the device tick is TIM2 (low
            // half) cascaded into TIM3 (high half, clocked by TIM2's
            // update through ITR1; `chip/f1.rs`).
            Family::F1 => &[
                (1, "driver line on PA12 (TIM1_ETR resync, `socket_bus_f1`)"),
                (2, "device tick, low 16 bits"),
                (3, "device tick, high 16 bits (slave of TIM2)"),
                (
                    4,
                    "Embassy time driver (`time-driver-tim4` from the chip feature)",
                ),
            ],
            // TIM1 and TIM8: the only timers with requests on DMA2, the
            // DMA whose ports reach the GPIO ports (`socket_bus_f4.rs`).
            // Reserved in every F4 image, as TIM1 on the F1.
            Family::F4 => &[
                (1, "driver lines' transmit pacing (`socket_bus_f4`)"),
                (2, "device tick (32-bit)"),
                (
                    3,
                    "Embassy time driver (`time-driver-tim3` from the chip feature)",
                ),
                (8, "driver lines' receive sampling (`socket_bus_f4`)"),
            ],
        }
    }

    /// `cfg(chip_family = "...")` value and source file name.
    pub fn name(self) -> &'static str {
        self.table().name()
    }

    /// Rust target the family builds for (`kiseki-board`'s table).
    pub fn target(self) -> &'static str {
        self.table().target()
    }

    /// GPIO ports the family's safe-level code maps (A = 0): the G0B1 has
    /// A..F (E only on the 100-pin package, never named by a board file
    /// here), the H723 A..H in LQFP144 (RM0468 memory map; J and K are
    /// not bonded on LQFP144), the F103 A..E (RM0008 Rev 21, memory map:
    /// GPIOA..GPIOE on every F103; F and G only on high density parts),
    /// the F4 A..H (GPIOA..GPIOH on the STM32F407, F446 and F429, stm32-
    /// metapac 21.0.0; on the GD32F425 too, GD32F4xx User Manual Rev 2.8,
    /// Table 1-2 "Memory map of GD32F4xx devices", p. 39; its LQFP64 bonds
    /// only A..D and H, the others are clocked and never named).
    pub fn ports(self) -> &'static [u8] {
        match self {
            Family::G0 => &[0, 1, 2, 3, 5],
            Family::H7 => &[0, 1, 2, 3, 4, 5, 6, 7],
            Family::F1 => &[0, 1, 2, 3, 4],
            Family::F4 => &[0, 1, 2, 3, 4, 5, 6, 7],
        }
    }
}

/// Embassy peripheral of the USB device on the board's D+/D- pins (PA11 /
/// PA12 on every chip here): the G0B1's USB, on the H7 per part
/// ([`H7Part::usb_periph`]). `None` for a chip of no family here.
pub fn usb_periph(chip: &str) -> Option<&'static str> {
    match Family::of_chip(chip)? {
        Family::G0 => Some("USB"),
        Family::H7 => H7Part::of_chip(chip).map(H7Part::usb_periph),
        // The F103's USB device (exclusive with the bxCAN: they share
        // their packet SRAM, `kiseki_board::build_target::usb_can_refusal`).
        Family::F1 => Some("USB"),
        // OTG_FS on PA11/PA12 (AF10); the GD32F425's USBFS on the same
        // pins (GD32F425xx datasheet Rev 1.7, Table 2-7, p. 46).
        Family::F4 => Some("USB_OTG_FS"),
    }
}

/// RAM origin and size in KiB that the linker may use.
///
/// * STM32G0B1: 144 KiB SRAM at 0x2000_0000 (128 KiB with parity enabled;
///   parity off here). Every G0B1 package has the same SRAM.
/// * STM32H723: the 128 KiB AXI SRAM at 0x2400_0000 (RM0468 memory map;
///   with the reset value of the TCM/AXI sharing option, more AXI SRAM
///   follows, unused here). It is what Katapult uses for H7 (its Kconfig
///   RAM_START 0x24000000, RAM_SIZE 0x20000: docs/katapult-interface.md),
///   so the request slot is its last 8 bytes; and every DMA master can
///   reach it, unlike the DTCM. `.data`, `.bss` and everything a DMA
///   master or the USB core touches link here; the stack and the motion
///   statics are in the DTCM instead ([`dtcm`], K-665).
/// * STM32H750: the same 128 KiB at 0x2400_0000, the first quarter of its
///   512 KiB AXI SRAM, "accessible by all system masters except BDMA"
///   (RM0433 Rev 9, section 2.4 "Embedded SRAM", p. 135), so the Katapult
///   request slot is where Katapult's H7 default puts it. The stock
///   firmware links its RAM in the DTCM at 0x2000_0000 instead (which
///   neither DMA1/DMA2 nor the OTG core reach); which slot the installed
///   Katapult reads is a hardware test.
/// * STM32F103: by the part's flash size letter (the 11th character).
///   The xD and xE have 64 KiB at 0x2000_0000 (DS5792 Rev 13, Table 2
///   "STM32F103xC, STM32F103xD and STM32F103xE features", p. 11; the xC
///   48 KiB), so the STM32F103RE (Sovol SV06 ACE toolhead); every
///   other F103 is taken as the medium-density 20 KiB (DS5319 Rev 20,
///   Table 2, p. 10: the x8/xB parts), the STM32F103CB (Sovol Zero
///   toolhead, hwtest 333, K-549). Only those two have a build row.
/// * STM32F4: 128 KiB at 0x2000_0000 on every part, which is what
///   Katapult builds for the F407, F429 and F446 with (`RAM_START`
///   0x20000000, `RAM_SIZE` 0x20000, its `src/stm32/Kconfig`;
///   docs/katapult-interface.md), so the request slot is 0x2001_FFF8.
///   STM32F407: SRAM1 112 KiB and SRAM2 16 KiB, contiguous; the F446 has
///   128 KiB; the F429 has 64 KiB more (SRAM3) above, unused here. The
///   GD32F425: SRAM0 112 KiB, SRAM1 16 KiB and SRAM2 64 KiB from
///   0x2000_0000 (GD32F425xx datasheet Rev 1.7, Table 2-2 "GD32F425xx
///   memory map", pp. 14-16), the first 128 KiB used. Every DMA master
///   reaches it; the 64 KiB CCM/TCM RAM at 0x1000_0000 (CPU only) is not
///   used.
pub fn ram(chip: &str) -> Option<(u32, u32)> {
    match Family::of_chip(chip)? {
        Family::G0 => Some((0x2000_0000, 144)),
        Family::H7 => Some((0x2400_0000, 128)),
        Family::F1 if f103_high_density(chip) => Some((0x2000_0000, 64)),
        Family::F1 => Some((0x2000_0000, 20)),
        Family::F4 => Some((0x2000_0000, 128)),
    }
}

/// Whether an STM32F103 part is an xD or xE (512 or 384 KiB of flash, 64
/// KiB of SRAM): the 11th character of the name (`STM32F103RE`).
pub fn f103_high_density(chip: &str) -> bool {
    Family::of_chip(chip) == Some(Family::F1)
        && matches!(chip.as_bytes().get(10), Some(b'D' | b'E' | b'd' | b'e'))
}

/// The DTCM, as origin and size in KiB, on the chips whose images link
/// their stack (and the motion statics) there (K-665): the STM32H723 and
/// STM32H750, 128 KiB at 0x2000_0000 (RM0433 Rev 9 §2.4 "Embedded SRAM",
/// pp. 136-137; RM0468 Rev 3 §2.4, pp. 139-140).
///
/// Why: the AXI SRAM ([`ram`]) is reached over the AXI bus with the
/// D-cache off, several cycles per access; the DTCM is the M7's own
/// single-cycle data RAM. Its constraints, each with its source:
///
/// * only the core and the MDMA reach it: DMA1, DMA2, BDMA and the USB OTG
///   cores do not (RM0433 Rev 9 Table 3 "Bus-master-to-bus-slave
///   interconnect", p. 104; RM0468 Rev 3 Table 2, p. 106). Nothing a DMA
///   stream or the OTG core reads or writes may be placed there;
/// * it needs no clock enable and is usable from reset: the DTCM is a
///   memory "implicitly allocated to the CPU", with no enable bit (RM0433
///   Rev 9 §8.5 "Memory handling", p. 369; RM0468 Rev 3 p. 349); its RCC
///   bits only keep its clock in CSleep (DTCM1LPEN/DTCM2LPEN, set at
///   reset);
/// * its content after a power-on is not stated anywhere (undefined); the
///   image clears it on every reset, so nothing depends on what a reset
///   leaves in it;
/// * ECC, always on: 7 bits per 32-bit word, checked on every read and on
///   every partial-word write, which is a read-modify-write (RM0433 Rev 9
///   p. 137 and §3.2 p. 140; RM0468 Rev 3 p. 140 and §3.2 p. 144; on the
///   H723 off only with the CPUFREQ_BOOST option byte, which no image
///   sets). What a read of a never-written word returns or signals is not
///   stated, so the image writes every word of its DTCM region with whole
///   32-bit stores before anything reads it (`__pre_init`, `chip/h7.rs`);
/// * below it, 0x1FF2_0000..0x1FFF_FFFF is reserved on both parts (RM0433
///   Rev 9 Table 7 "Memory map", p. 131; RM0468 Rev 3 Table 6, p. 133),
///   and "accessing a reserved area results in a bus error" is note 1 of
///   the register boundary address table (RM0433 Table 8, p. 135; RM0468
///   Table 7, p. 139), not of the memory map: applying it to this region
///   is an inference, confirmed only by hwtest 383 (K-679). If it holds, a
///   stack at the bottom of the DTCM that overflows faults on its first
///   access below 0x2000_0000, whatever its frame sizes (896 KiB of
///   reserved space, more than the whole DTCM).
///
/// The last [`DTCM_TOP_RESERVED`] bytes are never linked: the H750 writes
/// Katapult's request there too (`chip/h7.rs`
/// `store_katapult_request_dtcm`).
pub fn dtcm(chip: &str) -> Option<(u32, u32)> {
    match Family::of_chip(chip)? {
        Family::H7 => Some((0x2000_0000, 128)),
        Family::G0 | Family::F1 | Family::F4 => None,
    }
}

/// Bytes at the top of the DTCM ([`dtcm`]) that no region of the image
/// covers: the H750's second Katapult request slot (0x2001_FFF8, 8 bytes)
/// and the dummy word written after it (0x2001_FFF0), on both H7 parts
/// for one layout.
pub const DTCM_TOP_RESERVED: u32 = 16;

/// RAM in KiB as a Katapult build for the chip is configured (its request
/// slot is the last 8 bytes of it, `boot::katapult_layout`). The same as
/// [`ram`] except the STM32F103: Katapult's STM32 Kconfig sets `RAM_SIZE`
/// 0x5000 (20 KiB, "Ram size of stm32f103x8") for every F103 but the x6,
/// whatever the part (`docs/katapult-interface.md`, "STM32F103").
pub fn katapult_ram_kib(chip: &str) -> Option<u32> {
    match Family::of_chip(chip)? {
        Family::F1 => Some(20),
        _ => ram(chip).map(|(_, kib)| kib),
    }
}

/// Whether the image links its stack at the bottom of RAM, below `.data`,
/// `.bss` and `.uninit` (K-618), so that a stack overflow leaves the SRAM
/// and faults instead of writing over the statics (`kiseki-fw-stm32`'s
/// `build.rs` places it; its HardFault entry takes a fresh stack when the
/// overflow left none, `panic.rs`). Every STM32F103 image: the Sovol Zero
/// toolhead's 20 KiB leave about 5 KiB of stack, and an overflow there ran
/// over embassy's statics (K-615).
///
/// The other families keep cortex-m-rt's stack at the top of RAM, above the
/// statics (K-97). Turning it on for one is this function plus, on the G0,
/// moving `tick-in-ram`'s RAM code, which also wants the start of RAM.
pub fn stack_below_statics(chip: &str) -> bool {
    matches!(Family::of_chip(chip), Some(Family::F1))
}

/// ADC1 input channel of a pin on the STM32F103 (ADC12_INx / ADC123_INx;
/// DS5792 Rev 13, Table 5 "High-density STM32F103xC/D/E pin definitions",
/// from p. 31, and the same on the medium-density parts, DS5319 Rev 20,
/// Table 5, pp. 28-31: PA0..PA7 IN0..IN7, PB0 IN8, PB1 IN9, PC0..PC5
/// IN10..IN15).
pub fn f103_adc_channel(pin: &str) -> Option<u8> {
    let (port, n) = (pin.get(..2)?, pin.get(2..)?.parse::<u8>().ok()?);
    match (port, n) {
        ("PA", 0..=7) => Some(n),
        ("PB", 0..=1) => n.checked_add(8),
        ("PC", 0..=5) => n.checked_add(10),
        _ => None,
    }
}

/// ADC3 input channel of a pin on the STM32H723 (positive single-ended
/// inputs INPx; stm32-metapac's pin data for STM32H723ZE, cross-checked
/// with DS13313's pin table names ADC3_INPx). Only the pins a board file
/// may name as a thermistor are listed (port F, the Octopus's PF3..PF7).
pub fn h723_adc3_channel(pin: &str) -> Option<u8> {
    Some(match pin {
        "PF3" => 5,
        "PF4" => 9,
        "PF5" => 4,
        "PF6" => 8,
        "PF7" => 3,
        "PF8" => 7,
        "PF9" => 2,
        "PF10" => 6,
        _ => return None,
    })
}

/// ADC1 input channel of a pin on the STM32H723 (positive single-ended
/// inputs ADC12_INPx, which ADC1 and ADC2 share). DS13313 Rev 5, Table 7
/// "STM32H723 pin and ball descriptions", p. 61 (LQFP144 pins 43..47):
/// PA7 ADC12_INP7, PC4 ADC12_INP4, PC5 ADC12_INP8, PB0 ADC12_INP9,
/// PB1 ADC12_INP5. Only the pins a board file names as a thermistor are
/// listed (the Manta M8P V2.0's TH3, TH2, TH1, TH0, TB).
pub fn h723_adc12_channel(pin: &str) -> Option<u8> {
    Some(match pin {
        "PA7" => 7,
        "PC4" => 4,
        "PC5" => 8,
        "PB0" => 9,
        "PB1" => 5,
        _ => return None,
    })
}

/// ADC1 input channel of a pin on the STM32F4 (ADC123_INx / ADC12_INx):
/// PA0..PA7 IN0..IN7, PB0 IN8, PB1 IN9, PC0..PC5 IN10..IN15 (DS8626
/// Rev 12, Table 7 "STM32F40xxx pin and ball definitions", from p. 49).
/// The GD32F425 numbers them the same (ADC012_INx; its PA1 is ADC012_IN1,
/// GD32F425xx datasheet Rev 1.7, Table 2-6, p. 41).
pub fn f4_adc1_channel(pin: &str) -> Option<u8> {
    let (port, n) = (pin.get(..2)?, pin.get(2..)?.parse::<u8>().ok()?);
    match (port, n) {
        ("PA", 0..=7) => Some(n),
        ("PB", 0..=1) => n.checked_add(8),
        ("PC", 0..=5) => n.checked_add(10),
        _ => None,
    }
}

/// ADC3 input channel of a port F pin on the STM32F4 (the Octopus V1.1's
/// thermistors): PF3 IN9, PF4 IN14, PF5 IN15, PF6 IN4, PF7 IN5, PF8 IN6,
/// PF9 IN7, PF10 IN8 (DS8626 Rev 12, Table 7, p. 49; ST's pin data in
/// stm32-metapac 21.0.0 gives the F446 and F429 the same).
pub fn f4_adc3_channel(pin: &str) -> Option<u8> {
    Some(match pin {
        "PF3" => 9,
        "PF4" => 14,
        "PF5" => 15,
        "PF6" => 4,
        "PF7" => 5,
        "PF8" => 6,
        "PF9" => 7,
        "PF10" => 8,
        _ => return None,
    })
}

/// An F4 image's thermistor ADC (ADC1 or ADC3, `cfg(f4_adc)`) and each
/// thermistor's channel (board order): all on ADC1 inputs
/// ([`f4_adc1_channel`]), else all on port F ADC3 inputs
/// ([`f4_adc3_channel`]); a mix is refused (one ADC per image). No
/// thermistors: ADC1. The GD32F425's LQFP64 has no port F, so its pins are
/// ADC1's.
pub fn f4_thermistor_adc(adc: &[(String, String)]) -> Result<(H7Adc, Vec<u8>), String> {
    if let Some(v) = adc
        .iter()
        .map(|(_, pin)| f4_adc1_channel(pin))
        .collect::<Option<Vec<u8>>>()
    {
        return Ok((H7Adc::Adc1, v));
    }
    if let Some(v) = adc
        .iter()
        .map(|(_, pin)| f4_adc3_channel(pin))
        .collect::<Option<Vec<u8>>>()
    {
        return Ok((H7Adc::Adc3, v));
    }
    let on = |f: fn(&str) -> Option<u8>| adc.iter().find(|(_, p)| f(p).is_some());
    if let (Some(a), Some(b)) = (on(f4_adc1_channel), on(f4_adc3_channel)) {
        return Err(format!(
            "thermistors on two ADCs (`{}` on {}: ADC1, `{}` on {}: ADC3): one ADC per STM32F4 image is supported",
            a.0, a.1, b.0, b.1
        ));
    }
    let (name, pin) = adc
        .iter()
        .find(|(_, p)| f4_adc1_channel(p).is_none() && f4_adc3_channel(p).is_none())
        .map_or(("?", "?"), |(n, p)| (n.as_str(), p.as_str()));
    Err(format!(
        "thermistor `{name}` on {pin}: not an ADC input this build supports on the STM32F4 (ADC1: PA0..PA7, PB0, PB1, PC0..PC5; ADC3: PF3..PF10)"
    ))
}

/// The ADC an H723 or F4 image reads its thermistors with (`cfg(h7_adc)`,
/// `cfg(f4_adc)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum H7Adc {
    /// ADC1 (16 bit; the ADC12_INPx pins: Manta M8P V2.0).
    Adc1,
    /// ADC3 (12 bit; port F: Octopus V1.1 H723).
    Adc3,
}

impl H7Adc {
    /// Embassy peripheral name, also the `cfg(h7_adc)` value in lower case.
    pub fn name(self) -> &'static str {
        match self {
            H7Adc::Adc1 => "ADC1",
            H7Adc::Adc3 => "ADC3",
        }
    }

    /// The `cfg(h7_adc = "...")` value.
    pub fn cfg(self) -> &'static str {
        match self {
            H7Adc::Adc1 => "adc1",
            H7Adc::Adc3 => "adc3",
        }
    }
}

/// An H7 image's thermistor ADC and each thermistor's channel (board
/// order), from the pins: all on ADC3 inputs, or all on ADC1 inputs. A pin
/// that is neither, or a mix of the two, is refused (one ADC per image; a
/// mix would need both brought up). No thermistors: ADC3 on the H723
/// (nothing converts), ADC1 on the H750.
///
/// The ADC3 code is the H723's separate 12-bit ADC3; the H750's ADC3 is a
/// third 16-bit ADC like ADC1 and is not built, so on the H750 only the
/// ADC12_INPx pins of [`h723_adc12_channel`] are taken. They have the same
/// channels on the H750: PC4 ADC12_INP4, PC5 ADC12_INP8, PA7 ADC12_INP7,
/// PB0 ADC12_INP9, PB1 ADC12_INP5 (DS12556 Rev 8, Table 7 "STM32H750xB
/// pin/ball definition", pp. 63-64).
pub fn h7_thermistor_adc(
    part: H7Part,
    adc: &[(String, String)],
) -> Result<(H7Adc, Vec<u8>), String> {
    let mut on3 = Vec::new();
    let mut on1 = Vec::new();
    for (name, pin) in adc {
        if part == H7Part::H750 {
            match h723_adc12_channel(pin) {
                Some(ch) => on1.push((name, pin, ch)),
                None => {
                    return Err(format!(
                        "thermistor `{name}` on {pin}: not an ADC1 input this build supports on the STM32H750 (PA7, PB0, PB1, PC4, PC5)"
                    ));
                }
            }
            continue;
        }
        if let Some(ch) = h723_adc3_channel(pin) {
            on3.push((name, pin, ch));
        } else if let Some(ch) = h723_adc12_channel(pin) {
            on1.push((name, pin, ch));
        } else {
            return Err(format!(
                "thermistor `{name}` on {pin}: not an ADC1 or ADC3 input this build supports"
            ));
        }
    }
    if part == H7Part::H750 {
        return Ok((H7Adc::Adc1, on1.iter().map(|c| c.2).collect()));
    }
    match (on3.first(), on1.first()) {
        (Some(a), Some(b)) => Err(format!(
            "thermistors on two ADCs (`{}` on {}: ADC3, `{}` on {}: ADC1): one ADC per H723 image is supported",
            a.0, a.1, b.0, b.1
        )),
        (None, Some(_)) => Ok((H7Adc::Adc1, on1.iter().map(|c| c.2).collect())),
        _ => Ok((H7Adc::Adc3, on3.iter().map(|c| c.2).collect())),
    }
}

/// Rust source of the `adc_parts!` macro: takes (ADC peripheral, the
/// thermistor channels) out of Embassy's peripherals for the family's
/// `chip::Thermistors::new`. `adc` = (name, pin) in board order, `chip`
/// the board file's `mcu`.
pub fn adc_parts(chip: &str, adc: &[(String, String)]) -> Result<String, String> {
    let family = Family::of_chip(chip).ok_or_else(|| format!("{chip}: no chip family"))?;
    let (periph, chans) = match family {
        Family::G0 => (
            "ADC1",
            adc.iter()
                .map(|a| format!("embassy_stm32::adc::AdcChannel::degrade_adc($p.{})", a.1))
                .collect::<Vec<_>>(),
        ),
        Family::H7 => {
            let part = H7Part::of_chip(chip).ok_or_else(|| format!("{chip}: no H7 part"))?;
            let (which, chs) = h7_thermistor_adc(part, adc)?;
            let v = adc
                .iter()
                .zip(chs)
                .map(|((_, pin), ch)| format!("crate::chip::AnalogIn::new($p.{pin}, {ch})"))
                .collect();
            (which.name(), v)
        }
        Family::F4 => {
            let (which, chs) = f4_thermistor_adc(adc)?;
            let v = adc
                .iter()
                .zip(chs)
                .map(|((_, pin), ch)| format!("crate::chip::AnalogIn::new($p.{pin}, {ch})"))
                .collect();
            (which.name(), v)
        }
        Family::F1 => {
            let mut v = Vec::new();
            for (name, pin) in adc {
                let ch = f103_adc_channel(pin).ok_or_else(|| {
                    format!("thermistor `{name}` on {pin}: not an ADC1 input of the STM32F103")
                })?;
                v.push(format!("crate::chip::AnalogIn::new($p.{pin}, {ch})"));
            }
            ("ADC1", v)
        }
    };
    Ok(format!(
        "/// Takes the ADC ({periph}) and the thermistor channels.\n\
         macro_rules! adc_parts {{ ($p:ident) => {{ ($p.{periph}, [{}]) }}; }}\npub(crate) use adc_parts;\n",
        chans.join(", ")
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn families_from_board_chips() {
        assert_eq!(Family::of_chip("STM32G0B1RE"), Some(Family::G0));
        assert_eq!(Family::of_chip("STM32G0B1CB"), Some(Family::G0));
        assert_eq!(Family::of_chip("STM32H723ZE"), Some(Family::H7));
        assert_eq!(Family::of_chip("STM32F446ZE"), Some(Family::F4));
        assert_eq!(Family::of_chip("GD32F425RE"), Some(Family::F4));
        assert_eq!(Family::F4.target(), "thumbv7em-none-eabihf");
        for c in ["STM32F407ZE", "STM32F446ZE", "STM32F429ZG", "GD32F425RE"] {
            assert_eq!(ram(c), Some((0x2000_0000, 128)), "{c}");
            assert_eq!(katapult_ram_kib(c), Some(128), "{c}");
            assert_eq!(usb_periph(c), Some("USB_OTG_FS"), "{c}");
        }
        assert_eq!(Family::H7.target(), "thumbv7em-none-eabihf");
        assert_eq!(ram("STM32H723ZE"), Some((0x2400_0000, 128)));
        assert_eq!(ram("STM32G0B1CB"), Some((0x2000_0000, 144)));
        assert_eq!(Family::of_chip("STM32F103CB"), Some(Family::F1));
        assert_eq!(Family::F1.target(), "thumbv7m-none-eabi");
        assert_eq!(ram("STM32F103CB"), Some((0x2000_0000, 20)));
        assert_eq!(ram("STM32F103RE"), Some((0x2000_0000, 64)));
        assert_eq!(ram("stm32f103re"), Some((0x2000_0000, 64)));
        assert_eq!(ram("STM32F103C8"), Some((0x2000_0000, 20)));
        assert!(f103_high_density("STM32F103VD"));
        assert!(!f103_high_density("STM32F103RB"));
        assert!(!f103_high_density("STM32F407ZE"));
    }

    #[test]
    fn katapult_ram_is_the_part_s_except_on_the_f103() {
        assert_eq!(katapult_ram_kib("STM32G0B1CB"), Some(144));
        assert_eq!(katapult_ram_kib("STM32H723ZE"), Some(128));
        assert_eq!(katapult_ram_kib("STM32F103CB"), Some(20));
        // Katapult's F103 build is 20 KiB on the xE too.
        assert_eq!(katapult_ram_kib("STM32F103RE"), Some(20));
    }

    #[test]
    fn only_the_h7_has_a_dtcm_region() {
        assert_eq!(dtcm("STM32H723ZE"), Some((0x2000_0000, 128)));
        assert_eq!(dtcm("STM32H750VB"), Some((0x2000_0000, 128)));
        assert_eq!(dtcm("STM32G0B1CB"), None);
        assert_eq!(dtcm("STM32F103CB"), None);
        assert_eq!(dtcm("STM32F407ZE"), None);
        // The reserved top keeps the H750's DTCM Katapult slot and its
        // dummy word (0x2001_FFF0..0x2002_0000) out of every region, and
        // leaves the region's end 8-aligned (the stack top's alignment).
        let (o, kib) = dtcm("STM32H750VB").unwrap();
        assert_eq!(o + kib * 1024 - DTCM_TOP_RESERVED, 0x2001_FFF0);
        assert_eq!(DTCM_TOP_RESERVED % 8, 0);
    }

    #[test]
    fn only_the_f103_links_its_stack_below_the_statics() {
        assert!(stack_below_statics("STM32F103CB"));
        assert!(stack_below_statics("stm32f103re"));
        assert!(!stack_below_statics("STM32G0B1CB"));
        assert!(!stack_below_statics("STM32H723ZE"));
        assert!(!stack_below_statics("STM32H750VB"));
        assert!(!stack_below_statics("STM32F407ZE"));
    }

    #[test]
    fn f103_thermistors_are_adc1_channels() {
        let ch: Vec<Option<u8>> = [
            "PA0", "PA7", "PB0", "PB1", "PC0", "PC5", "PB2", "PA8", "PC6", "X",
        ]
        .iter()
        .map(|p| f103_adc_channel(p))
        .collect();
        assert_eq!(
            ch,
            [
                Some(0),
                Some(7),
                Some(8),
                Some(9),
                Some(10),
                Some(15),
                None,
                None,
                None,
                None
            ]
        );
        let s = adc_parts("STM32F103CB", &named(&[("T0", "PA3"), ("T1", "PB1")])).unwrap();
        assert!(s.contains(
            "($p.ADC1, [crate::chip::AnalogIn::new($p.PA3, 3), crate::chip::AnalogIn::new($p.PB1, 9)])"
        ));
        let e = adc_parts("STM32F103CB", &named(&[("T", "PB5")])).unwrap_err();
        assert!(e.contains("`T` on PB5"), "{e}");
    }

    #[test]
    fn f4_parts_and_thermistor_adcs() {
        assert_eq!(F4Part::of_chip("GD32F425RE"), Some(F4Part::Gd32f425));
        assert_eq!(F4Part::of_chip("stm32f407ze"), Some(F4Part::Stm32));
        assert_eq!(F4Part::of_chip("STM32H723ZE"), None);
        assert_eq!(F4Part::Gd32f425.cfg(), "gd32f425");
        // The SV06 ACE's bed thermistor on PA1: ADC1 channel 1.
        let sv06 = named(&[("TB", "PA1")]);
        assert_eq!(f4_thermistor_adc(&sv06).unwrap(), (H7Adc::Adc1, vec![1]));
        let s = adc_parts("GD32F425RE", &sv06).unwrap();
        assert!(
            s.contains("($p.ADC1, [crate::chip::AnalogIn::new($p.PA1, 1)])"),
            "{s}"
        );
        // The Octopus V1.1's PF3..PF7 on ADC3.
        let octo = named(&[
            ("TB", "PF3"),
            ("T0", "PF4"),
            ("T1", "PF5"),
            ("T2", "PF6"),
            ("T3", "PF7"),
        ]);
        assert_eq!(
            f4_thermistor_adc(&octo).unwrap(),
            (H7Adc::Adc3, vec![9, 14, 15, 4, 5])
        );
        let s = adc_parts("STM32F446ZE", &octo).unwrap();
        assert!(
            s.contains("($p.ADC3, [crate::chip::AnalogIn::new($p.PF3, 9), "),
            "{s}"
        );
        assert_eq!(f4_thermistor_adc(&[]).unwrap(), (H7Adc::Adc1, vec![]));
        let ch: Vec<Option<u8>> = ["PA0", "PA7", "PB0", "PB1", "PC0", "PC5", "PB2", "PC6"]
            .iter()
            .map(|p| f4_adc1_channel(p))
            .collect();
        assert_eq!(
            ch,
            [
                Some(0),
                Some(7),
                Some(8),
                Some(9),
                Some(10),
                Some(15),
                None,
                None
            ]
        );
        // A mix and an unknown pin are refused, naming the pins.
        let e = f4_thermistor_adc(&named(&[("A", "PA1"), ("B", "PF3")])).unwrap_err();
        assert!(
            e.contains("two ADCs") && e.contains("PA1") && e.contains("PF3"),
            "{e}"
        );
        let e = f4_thermistor_adc(&named(&[("A", "PA1"), ("X", "PD3")])).unwrap_err();
        assert!(e.contains("`X` on PD3"), "{e}");
        assert!(adc_parts("STM32F407ZE", &named(&[("X", "PD3")])).is_err());
    }

    #[test]
    fn octopus_thermistors_are_adc3_channels() {
        let pins = ["PF3", "PF4", "PF5", "PF6", "PF7"];
        let ch: Vec<u8> = pins.iter().map(|p| h723_adc3_channel(p).unwrap()).collect();
        assert_eq!(ch, [5, 9, 4, 8, 3]);
        assert_eq!(h723_adc3_channel("PA0"), None);
        let adc = vec![("TB".to_string(), "PF3".to_string())];
        let s = adc_parts("STM32H723ZE", &adc).unwrap();
        assert!(s.contains("($p.ADC3, [crate::chip::AnalogIn::new($p.PF3, 5)])"));
        let bad = vec![("X".to_string(), "PA0".to_string())];
        assert!(adc_parts("STM32H723ZE", &bad).is_err());
        let g0 = adc_parts("STM32G0B1RE", &[("T".to_string(), "PA0".to_string())]).unwrap();
        assert!(g0.contains("($p.ADC1, [embassy_stm32::adc::AdcChannel::degrade_adc($p.PA0)])"));
    }

    fn named(pins: &[(&str, &str)]) -> Vec<(String, String)> {
        pins.iter()
            .map(|(n, p)| (n.to_string(), p.to_string()))
            .collect()
    }

    #[test]
    fn manta_thermistors_are_adc1_channels() {
        // The Manta M8P V2.0 board file's order: TB, TH0..TH3.
        let adc = named(&[
            ("TB", "PB1"),
            ("TH0", "PB0"),
            ("TH1", "PC5"),
            ("TH2", "PC4"),
            ("TH3", "PA7"),
        ]);
        assert_eq!(
            h7_thermistor_adc(H7Part::H723, &adc).unwrap(),
            (H7Adc::Adc1, vec![5, 9, 8, 4, 7])
        );
        let s = adc_parts("STM32H723ZE", &adc).unwrap();
        assert!(s.contains(
            "($p.ADC1, [crate::chip::AnalogIn::new($p.PB1, 5), crate::chip::AnalogIn::new($p.PB0, 9), \
             crate::chip::AnalogIn::new($p.PC5, 8), crate::chip::AnalogIn::new($p.PC4, 4), \
             crate::chip::AnalogIn::new($p.PA7, 7)])"
        ));
        // No pin is on both tables (the choice would be ambiguous).
        for p in ["PA7", "PC4", "PC5", "PB0", "PB1"] {
            assert_eq!(h723_adc3_channel(p), None, "{p}");
        }
        for p in ["PF3", "PF4", "PF5", "PF6", "PF7", "PF8", "PF9", "PF10"] {
            assert_eq!(h723_adc12_channel(p), None, "{p}");
        }
    }

    #[test]
    fn zero_thermistors_are_adc1_channels_and_adc3_pins_are_refused() {
        // The Sovol Zero main board file's order: TB (PC5), TC (PC4).
        let zero = named(&[("TB", "PC5"), ("TC", "PC4")]);
        assert_eq!(
            h7_thermistor_adc(H7Part::H750, &zero).unwrap(),
            (H7Adc::Adc1, vec![8, 4])
        );
        let s = adc_parts("STM32H750VB", &zero).unwrap();
        assert!(s.contains(
            "($p.ADC1, [crate::chip::AnalogIn::new($p.PC5, 8), crate::chip::AnalogIn::new($p.PC4, 4)])"
        ));
        // No thermistors: ADC1 on the H750 (its ADC3 code is the H723's).
        assert_eq!(
            h7_thermistor_adc(H7Part::H750, &[]).unwrap(),
            (H7Adc::Adc1, vec![])
        );
        // An H723 ADC3 pin is refused on the H750, naming the pins it takes.
        let e = h7_thermistor_adc(H7Part::H750, &named(&[("T", "PF3")])).unwrap_err();
        assert!(e.contains("`T` on PF3") && e.contains("STM32H750"), "{e}");
        assert!(adc_parts("STM32H750VB", &named(&[("T", "PF3")])).is_err());
    }

    #[test]
    fn h7_parts_and_usb_peripherals() {
        assert_eq!(H7Part::of_chip("STM32H723ZE"), Some(H7Part::H723));
        assert_eq!(H7Part::of_chip("stm32h750vb"), Some(H7Part::H750));
        assert_eq!(H7Part::of_chip("STM32G0B1RE"), None);
        assert_eq!(H7Part::H750.cfg(), "h750");
        assert_eq!(usb_periph("STM32H723ZE"), Some("USB_OTG_HS"));
        assert_eq!(usb_periph("STM32H750VB"), Some("USB_OTG_FS"));
        assert_eq!(usb_periph("STM32G0B1CB"), Some("USB"));
        assert_eq!(Family::of_chip("STM32H750VB"), Some(Family::H7));
        assert_eq!(ram("STM32H750VB"), Some((0x2400_0000, 128)));
    }

    #[test]
    fn octopus_still_reads_adc3_and_a_mix_or_unknown_pin_is_refused() {
        let octo = named(&[("TB", "PF3"), ("T0", "PF4"), ("T1", "PF5")]);
        assert_eq!(
            h7_thermistor_adc(H7Part::H723, &octo).unwrap(),
            (H7Adc::Adc3, vec![5, 9, 4])
        );
        assert_eq!(
            h7_thermistor_adc(H7Part::H723, &[]).unwrap(),
            (H7Adc::Adc3, vec![])
        );
        let mix = named(&[("TB", "PF3"), ("TH0", "PB0")]);
        let e = h7_thermistor_adc(H7Part::H723, &mix).unwrap_err();
        assert!(
            e.contains("two ADCs") && e.contains("PF3") && e.contains("PB0"),
            "{e}"
        );
        assert!(adc_parts("STM32H723ZE", &mix).is_err());
        let e = h7_thermistor_adc(H7Part::H723, &named(&[("X", "PA0")])).unwrap_err();
        assert!(e.contains("`X` on PA0"), "{e}");
        assert_eq!(H7Adc::Adc1.cfg(), "adc1");
        assert_eq!(H7Adc::Adc3.cfg(), "adc3");
    }
}

/// RP2040 I2C function of `GPIO<n>` (n 0..=29): `(block, scl)`, where
/// `block` is 0 for I2C0 and 1 for I2C1 and `scl` is true for SCL, false
/// for SDA. RP2040 datasheet (build 4c5ccacb2c2f), section 1.4.3, Table 2
/// (function F3): GPIO 4k is I2C0 SDA, 4k+1 I2C0 SCL, 4k+2 I2C1 SDA,
/// 4k+3 I2C1 SCL. `None` above GPIO29.
pub fn rp2040_i2c_pin(n: u8) -> Option<(u8, bool)> {
    (n <= 29).then_some(((n / 2) % 2, n % 2 == 1))
}

/// What an RP2040 pin does in its UART function (F2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rp2040UartPin {
    /// Transmit.
    Tx,
    /// Receive.
    Rx,
    /// Clear to send.
    Cts,
    /// Request to send.
    Rts,
}

/// RP2040 UART function (F2) of `GPIO<n>` (n 0..=29): `(block, role)`,
/// block 0 for UART0, 1 for UART1. RP2040 datasheet (build
/// 4c5ccacb2c2f), section 2.19.2, Table 280 (printed p. 231): GPIO 4k is
/// TX, 4k+1 RX, 4k+2 CTS, 4k+3 RTS; GPIO 0..3, 12..19 and 28..29 are
/// UART0, GPIO 4..11 and 20..27 UART1. `None` above GPIO29.
pub fn rp2040_uart_pin(n: u8) -> Option<(u8, Rp2040UartPin)> {
    if n > 29 {
        return None;
    }
    let role = match n % 4 {
        0 => Rp2040UartPin::Tx,
        1 => Rp2040UartPin::Rx,
        2 => Rp2040UartPin::Cts,
        _ => Rp2040UartPin::Rts,
    };
    Some(((n / 4).saturating_add(1) / 2 % 2, role))
}

/// RP2040 PWM function (F4) of `GPIO<n>` (n 0..=29): `(slice, b)`, slice
/// 0..=7, `b` true for channel B, false for A. Datasheet section 2.19.2,
/// Table 280 (printed p. 231), repeated in section 4.5.2's channel map:
/// GPIO n is slice (n / 2) mod 8, channel A when n is even. `None` above
/// GPIO29.
pub fn rp2040_pwm(n: u8) -> Option<(u8, bool)> {
    (n <= 29).then_some(((n / 2) % 8, n % 2 == 1))
}

#[cfg(test)]
mod rp_tests {
    use super::*;

    /// Table 280 (datasheet build 4c5ccacb2c2f, printed p. 231), columns
    /// F2 (UART) and F4 (PWM), one row per GPIO, copied from the table.
    const TABLE_280: [(&str, &str); 30] = [
        ("UART0 TX", "PWM0 A"),
        ("UART0 RX", "PWM0 B"),
        ("UART0 CTS", "PWM1 A"),
        ("UART0 RTS", "PWM1 B"),
        ("UART1 TX", "PWM2 A"),
        ("UART1 RX", "PWM2 B"),
        ("UART1 CTS", "PWM3 A"),
        ("UART1 RTS", "PWM3 B"),
        ("UART1 TX", "PWM4 A"),
        ("UART1 RX", "PWM4 B"),
        ("UART1 CTS", "PWM5 A"),
        ("UART1 RTS", "PWM5 B"),
        ("UART0 TX", "PWM6 A"),
        ("UART0 RX", "PWM6 B"),
        ("UART0 CTS", "PWM7 A"),
        ("UART0 RTS", "PWM7 B"),
        ("UART0 TX", "PWM0 A"),
        ("UART0 RX", "PWM0 B"),
        ("UART0 CTS", "PWM1 A"),
        ("UART0 RTS", "PWM1 B"),
        ("UART1 TX", "PWM2 A"),
        ("UART1 RX", "PWM2 B"),
        ("UART1 CTS", "PWM3 A"),
        ("UART1 RTS", "PWM3 B"),
        ("UART1 TX", "PWM4 A"),
        ("UART1 RX", "PWM4 B"),
        ("UART1 CTS", "PWM5 A"),
        ("UART1 RTS", "PWM5 B"),
        ("UART0 TX", "PWM6 A"),
        ("UART0 RX", "PWM6 B"),
    ];

    #[test]
    fn rp2040_uart_and_pwm_pins_follow_datasheet_table_280() {
        for (n, (uart, pwm)) in TABLE_280.iter().enumerate() {
            let n = n as u8;
            let (block, role) = rp2040_uart_pin(n).unwrap();
            let role = match role {
                Rp2040UartPin::Tx => "TX",
                Rp2040UartPin::Rx => "RX",
                Rp2040UartPin::Cts => "CTS",
                Rp2040UartPin::Rts => "RTS",
            };
            assert_eq!(format!("UART{block} {role}"), *uart, "GPIO{n}");
            let (slice, b) = rp2040_pwm(n).unwrap();
            let ch = if b { 'B' } else { 'A' };
            assert_eq!(format!("PWM{slice} {ch}"), *pwm, "GPIO{n}");
        }
        assert_eq!(rp2040_uart_pin(30), None);
        assert_eq!(rp2040_pwm(30), None);
        // The SKR Pico's driver bus: GPIO8 is UART1 TX, GPIO9 UART1 RX.
        assert_eq!(rp2040_uart_pin(8), Some((1, Rp2040UartPin::Tx)));
        assert_eq!(rp2040_uart_pin(9), Some((1, Rp2040UartPin::Rx)));
    }

    #[test]
    fn rp2040_i2c_pins_follow_the_datasheet_table() {
        assert_eq!(rp2040_i2c_pin(0), Some((0, false)));
        assert_eq!(rp2040_i2c_pin(1), Some((0, true)));
        assert_eq!(rp2040_i2c_pin(2), Some((1, false)));
        assert_eq!(rp2040_i2c_pin(3), Some((1, true)));
        assert_eq!(rp2040_i2c_pin(20), Some((0, false)));
        assert_eq!(rp2040_i2c_pin(21), Some((0, true)));
        assert_eq!(rp2040_i2c_pin(26), Some((1, false)));
        assert_eq!(rp2040_i2c_pin(29), Some((0, true)));
        assert_eq!(rp2040_i2c_pin(30), None);
        // Every I2C0 pair (SDA 4k, SCL 4k+1); the BTT Eddy USB's is
        // GPIO20/GPIO21.
        let i2c0: Vec<(u8, u8)> = (0..=29u8)
            .filter(|&n| rp2040_i2c_pin(n) == Some((0, false)))
            .map(|n| (n, n + 1))
            .collect();
        assert_eq!(
            i2c0,
            [
                (0, 1),
                (4, 5),
                (8, 9),
                (12, 13),
                (16, 17),
                (20, 21),
                (24, 25),
                (28, 29)
            ]
        );
    }
}

/// The `can-bridge` build option (`can-bridge "<board CAN link>"`,
/// derived from a printer config's `bridge` node), the chip-level part:
/// `Err` with the message a build script fails with when this chip cannot
/// bridge. The option is in the build hash, so an image built with it set
/// reports the hash a bridge config expects: a build script that ignored it
/// would make an image that claims the bridge without having it.
///
/// The rule (the STM32H723 and the STM32H750) is `kiseki_board::build_target::
/// can_bridge_refusal`, which the printer config's derivation reads too, so
/// the config and the build scripts cannot disagree. The board-level
/// checks are [`can_bridge_link`].
pub fn can_bridge_refusal(chip: &str, bridge: Option<&str>) -> Result<(), String> {
    let Some(link) = bridge else {
        return Ok(());
    };
    match kiseki_board::build_target::can_bridge_refusal(chip) {
        None => Ok(()),
        Some(why) => Err(format!("can-bridge \"{link}\": {why}")),
    }
}

/// The board CAN link a bridge image forwards (`can-bridge`): its
/// FDCAN instance, pins and the FDCAN kernel clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeLink {
    /// FDCAN instance (`"FDCAN1"`).
    pub periph: String,
    /// RX pin.
    pub rx: String,
    /// TX pin.
    pub tx: String,
    /// FDCAN kernel clock in Hz: the crystal (`rcc.mux.fdcansel` = HSE).
    pub kernel_hz: u32,
}

/// The board-level checks of a bridge build and what it bridges: the board
/// file's link `name` (`links`), next to the image's own host link
/// `chosen`. Refused: a CAN host link (the bridge is a second USB
/// interface), a name that is not a CAN link of the board, an FDCAN other
/// than FDCAN1 (the bridge brings up FDCAN1 together with the clock
/// calibration unit, which only FDCAN1's INIT+CCE opens: RM0468 Rev 3
/// p. 2529), CAN pins that are also the USB link's, and a board without a
/// crystal (`hse_hz`), the FDCAN kernel clock.
pub fn can_bridge_link(
    board: &str,
    links: &[kiseki_board::model::Link],
    chosen: &kiseki_board::model::Link,
    name: &str,
    hse_hz: Option<u32>,
) -> Result<BridgeLink, String> {
    use kiseki_board::model::LinkKind;
    let (dp, dm) = match &chosen.kind {
        LinkKind::Usb { dp, dm } => (dp.as_str(), dm.as_str()),
        _ => {
            return Err(format!(
                "can-bridge \"{name}\": board {board}'s host link \"{}\" is not USB; the bridge \
                 is a gs_usb interface beside the USB link (build with link \"<the USB link>\")",
                chosen.name
            ));
        }
    };
    let Some(link) = links.iter().find(|l| l.name == name) else {
        let cans: Vec<&str> = links
            .iter()
            .filter(|l| matches!(l.kind, LinkKind::Can { .. }))
            .map(|l| l.name.as_str())
            .collect();
        return Err(format!(
            "can-bridge \"{name}\": board {board} has no link \"{name}\" (its CAN links: {cans:?})"
        ));
    };
    let LinkKind::Can { periph, rx, tx } = &link.kind else {
        return Err(format!(
            "can-bridge \"{name}\": link \"{name}\" of board {board} is not a CAN link"
        ));
    };
    if periph != "FDCAN1" {
        return Err(format!(
            "can-bridge \"{name}\": link \"{name}\" of board {board} is on {periph}; the bridge \
             drives FDCAN1 only"
        ));
    }
    for p in [rx.as_str(), tx.as_str()] {
        if p == dp || p == dm {
            return Err(format!(
                "can-bridge \"{name}\": link \"{name}\" of board {board} uses {p}, which the USB \
                 link \"{}\" uses too (USB and CAN cannot both run on these pins)",
                chosen.name
            ));
        }
    }
    let Some(kernel_hz) = hse_hz else {
        return Err(format!(
            "can-bridge \"{name}\": board {board} declares no crystal (`hse-hz`), which the \
             bridge's FDCAN clock runs from"
        ));
    };
    Ok(BridgeLink {
        periph: periph.clone(),
        rx: rx.as_str().to_string(),
        tx: tx.as_str().to_string(),
        kernel_hz,
    })
}

#[cfg(test)]
mod can_bridge_tests {
    use super::*;
    use kiseki_board::model::{Link, LinkKind, Pin};

    #[test]
    fn the_bridge_is_built_for_the_h723_and_h750_only() {
        for chip in ["STM32G0B1RE", "STM32G0B1CB", "STM32H723ZE", "RP2040"] {
            assert_eq!(can_bridge_refusal(chip, None), Ok(()), "{chip}");
        }
        assert_eq!(can_bridge_refusal("STM32H723ZE", Some("can")), Ok(()));
        for chip in ["STM32G0B1RE", "STM32G0B1CB"] {
            let e = can_bridge_refusal(chip, Some("can")).unwrap_err();
            assert!(e.contains("can-bridge \"can\""), "{e}");
            assert!(e.contains("STM32H723 and STM32H750 only"), "{e}");
        }
        let e = can_bridge_refusal("RP2040", Some("can")).unwrap_err();
        assert!(e.contains("no CAN controller"), "{e}");
        assert!(can_bridge_refusal("STM32F446ZE", Some("can")).is_err());
        assert_eq!(can_bridge_refusal("stm32h723zg", Some("can")), Ok(()));
        // The other H7 part: the Sovol Zero's H750 (ksk-px0s).
        assert_eq!(ChipFamily::of_chip("STM32H750VB"), Some(ChipFamily::H7));
        assert_eq!(can_bridge_refusal("STM32H750VB", Some("can")), Ok(()));
        // ksk-pirk: the F103's USB and CAN share the packet SRAM (the
        // build option level: `link "usb"` with `can-bridge`).
        let e = can_bridge_refusal("STM32F103CB", Some("can")).unwrap_err();
        assert!(
            e.starts_with("can-bridge \"can\": ") && e.contains("packet SRAM"),
            "{e}"
        );
        assert_eq!(can_bridge_refusal("STM32F103CB", None), Ok(()));
    }

    fn pin(s: &str) -> Pin {
        Pin::parse(s).unwrap()
    }

    fn usb(dp: &str, dm: &str) -> Link {
        Link {
            name: "usb".into(),
            kind: LinkKind::Usb {
                dp: pin(dp),
                dm: pin(dm),
            },
            connector: None,
            termination_jumper: None,
        }
    }

    fn can(name: &str, periph: &str, rx: &str, tx: &str) -> Link {
        Link {
            name: name.into(),
            kind: LinkKind::Can {
                periph: periph.into(),
                rx: pin(rx),
                tx: pin(tx),
            },
            connector: None,
            termination_jumper: None,
        }
    }

    #[test]
    fn the_manta_bridges_fdcan1_on_pd0_pd1() {
        let links = [usb("PA12", "PA11"), can("can", "FDCAN1", "PD0", "PD1")];
        let b = can_bridge_link("manta", &links, &links[0], "can", Some(25_000_000)).unwrap();
        assert_eq!(
            b,
            BridgeLink {
                periph: "FDCAN1".into(),
                rx: "PD0".into(),
                tx: "PD1".into(),
                kernel_hz: 25_000_000,
            }
        );
    }

    #[test]
    fn bridge_builds_that_cannot_work_are_refused() {
        let links = [
            usb("PA12", "PA11"),
            can("can", "FDCAN1", "PD0", "PD1"),
            can("can2", "FDCAN2", "PB5", "PB6"),
            // The SKR Mini E3's CAN pins are its USB pins.
            can("shared", "FDCAN1", "PA11", "PA12"),
        ];
        let err = |chosen: &Link, name: &str, hse: Option<u32>| {
            can_bridge_link("b", &links, chosen, name, hse).unwrap_err()
        };
        let e = err(&links[1], "can", Some(25_000_000));
        assert!(e.contains("is not USB"), "{e}");
        let e = err(&links[0], "nope", Some(25_000_000));
        assert!(e.contains("no link \"nope\"") && e.contains("can2"), "{e}");
        let e = err(&links[0], "usb", Some(25_000_000));
        assert!(e.contains("not a CAN link"), "{e}");
        let e = err(&links[0], "can2", Some(25_000_000));
        assert!(e.contains("FDCAN1 only"), "{e}");
        let e = err(&links[0], "shared", Some(25_000_000));
        assert!(e.contains("PA11") && e.contains("uses too"), "{e}");
        let e = err(&links[0], "can", None);
        assert!(e.contains("no crystal"), "{e}");
    }
}
