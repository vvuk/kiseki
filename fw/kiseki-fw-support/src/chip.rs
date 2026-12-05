// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Chip families of `kiseki-fw-stm32` (used by `build.rs`).
//!
//! The board file's `mcu` names the chip; this module maps it to the
//! family whose code `kiseki-fw-stm32` compiles (`cfg(chip_family = ...)`),
//! the Rust target and Cargo chip feature the build must have been started
//! with (both are fixed before `build.rs` runs, so the build checks them
//! and names the right command), the RAM the linker may use, and the bits
//! of per-family code generation (ADC channels) that depend on it.
//!
//! Adding a family (F4 next, bean ksk-rm47): a row in `kiseki-board`'s
//! chip -> build table (`build_target`: crate, target, chip feature,
//! profile), a variant here, its RAM and ports, a Cargo feature, a build and
//! a clippy alias in `fw/.cargo/config.toml` (`build_command` names the
//! build alias; the test `table_agrees_with_the_fw_aliases_and_features` in
//! `kiseki-board` pins table, aliases and features together), and
//! `kiseki-fw-stm32/src/chip/<family>.rs` implementing the same items as
//! `chip/g0.rs`.

use kiseki_board::build_target::ChipFamily;

/// A chip family with its own `kiseki-fw-stm32/src/chip/<name>.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// STM32G0B1 (Cortex-M0+): SKR Mini E3 V3.0, EBB36.
    G0,
    /// STM32H723 (Cortex-M7): Octopus V1.1 H723.
    H7,
}

impl Family {
    /// The family of a board file `mcu` chip name (`"STM32G0B1RE"`).
    pub fn of_chip(chip: &str) -> Option<Family> {
        match ChipFamily::of_chip(chip)? {
            ChipFamily::G0 => Some(Family::G0),
            ChipFamily::H7 => Some(Family::H7),
            ChipFamily::Rp2040 => None,
        }
    }

    /// The family in `kiseki-board`'s chip -> build table.
    fn table(self) -> ChipFamily {
        match self {
            Family::G0 => ChipFamily::G0,
            Family::H7 => ChipFamily::H7,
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

    /// The documented build command (from `fw/`, `fw/.cargo/config.toml`
    /// aliases), without the board's environment variables.
    pub fn build_command(self) -> &'static str {
        self.table().build_command()
    }

    /// GPIO ports the family's safe-level code maps (A = 0): the G0B1 has
    /// A..F (E only on the 100-pin package, never named by a board file
    /// here), the H723 A..H in LQFP144 (RM0468 memory map; J and K are
    /// not bonded on LQFP144).
    pub fn ports(self) -> &'static [u8] {
        match self {
            Family::G0 => &[0, 1, 2, 3, 5],
            Family::H7 => &[0, 1, 2, 3, 4, 5, 6, 7],
        }
    }

    /// Embassy peripheral of the USB device on the board's D+/D- pins.
    /// H723: PA11/PA12 belong to the OTG_HS core's internal full-speed PHY
    /// (it has no OTG_FS; RM0468), run full speed only.
    pub fn usb_periph(self) -> &'static str {
        match self {
            Family::G0 => "USB",
            Family::H7 => "USB_OTG_HS",
        }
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
///   reach it, unlike the DTCM (DTCM is unused for now).
pub fn ram(chip: &str) -> Option<(u32, u32)> {
    match Family::of_chip(chip)? {
        Family::G0 => Some((0x2000_0000, 144)),
        Family::H7 => Some((0x2400_0000, 128)),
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

/// Rust source of the `adc_parts!` macro: takes (ADC peripheral, the
/// thermistor channels) out of Embassy's peripherals for the family's
/// `chip::Thermistors::new`. `adc` = (name, pin) in board order.
pub fn adc_parts(family: Family, adc: &[(String, String)]) -> Result<String, String> {
    let (periph, chans) = match family {
        Family::G0 => (
            "ADC1",
            adc.iter()
                .map(|a| format!("embassy_stm32::adc::AdcChannel::degrade_adc($p.{})", a.1))
                .collect::<Vec<_>>(),
        ),
        Family::H7 => {
            let mut v = Vec::new();
            for (name, pin) in adc {
                let ch = h723_adc3_channel(pin).ok_or_else(|| {
                    format!("thermistor `{name}` on {pin}: not an ADC3 input this build supports")
                })?;
                v.push(format!("crate::chip::AnalogIn::new($p.{pin}, {ch})"));
            }
            ("ADC3", v)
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
        assert_eq!(Family::of_chip("STM32F446ZE"), None);
        assert_eq!(Family::H7.target(), "thumbv7em-none-eabihf");
        assert_eq!(ram("STM32H723ZE"), Some((0x2400_0000, 128)));
        assert_eq!(ram("STM32G0B1CB"), Some((0x2000_0000, 144)));
        assert_eq!(ram("STM32F407ZE"), None);
    }

    #[test]
    fn octopus_thermistors_are_adc3_channels() {
        let pins = ["PF3", "PF4", "PF5", "PF6", "PF7"];
        let ch: Vec<u8> = pins.iter().map(|p| h723_adc3_channel(p).unwrap()).collect();
        assert_eq!(ch, [5, 9, 4, 8, 3]);
        assert_eq!(h723_adc3_channel("PA0"), None);
        let adc = vec![("TB".to_string(), "PF3".to_string())];
        let s = adc_parts(Family::H7, &adc).unwrap();
        assert!(s.contains("($p.ADC3, [crate::chip::AnalogIn::new($p.PF3, 5)])"));
        let bad = vec![("X".to_string(), "PA0".to_string())];
        assert!(adc_parts(Family::H7, &bad).is_err());
        let g0 = adc_parts(Family::G0, &[("T".to_string(), "PA0".to_string())]).unwrap();
        assert!(g0.contains("($p.ADC1, [embassy_stm32::adc::AdcChannel::degrade_adc($p.PA0)])"));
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

#[cfg(test)]
mod rp_tests {
    use super::*;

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
