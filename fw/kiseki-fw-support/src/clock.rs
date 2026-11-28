// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Clock-tree arithmetic and checks (no_std, host-testable).
//!
//! * [`h7_pll1`]: the STM32H723 PLL1 settings for the SYSCLK this firmware
//!   runs at ([`H7_SYSCLK_HZ`]) from a crystal frequency, or why none fits.
//! * [`plausible`]: whether a measured count matches the expected one
//!   within a tolerance, for the crystal check at boot (a board file with
//!   a wrong `hse-hz` must fail visibly, not run every clock at a wrong
//!   rate).
//! * [`adc_to_12bit`]: the wire's 12-bit ADC scale from a conversion of
//!   another resolution.

/// SYSCLK of the H723 build: 400 MHz. Voltage scale 1 allows up to
/// 400 MHz CPU, 200 MHz AHB and 100 MHz APB (RM0468 / DS13313; the same
/// limits embassy-stm32 checks for this power-supply family), so no VOS0
/// and no CPU frequency boost option are needed. PROPOSED.
pub const H7_SYSCLK_HZ: u32 = 400_000_000;

/// PLL1 VCO: 800 MHz, inside the wide VCO range (192..=836 MHz,
/// RM0468 PLL characteristics as used by embassy-stm32), divided by P = 2.
pub const H7_VCO_HZ: u32 = 800_000_000;

/// PLL1 settings: reference = source / `m`, VCO = reference x `n`,
/// SYSCLK = VCO / 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pll {
    /// Pre-divider DIVM (1..=63).
    pub m: u8,
    /// Multiplier DIVN (4..=512).
    pub n: u16,
    /// Reference frequency (source / m), Hz.
    pub ref_hz: u32,
}

/// PLL1 for [`H7_SYSCLK_HZ`] from `source_hz`: the smallest `m` that puts
/// the reference at 2..=16 MHz (the PLL input ranges 2..16 MHz, RM0468)
/// with an exact integer `n` (no fractional mode). Prefers a reference of
/// at most 8 MHz (input range 4..8 MHz or lower). `None` if no exact
/// setting exists.
pub fn h7_pll1(source_hz: u32) -> Option<Pll> {
    let mut best: Option<Pll> = None;
    for m in 1u32..=63 {
        if !source_hz.is_multiple_of(m) {
            continue;
        }
        let ref_hz = source_hz.checked_div(m).unwrap_or(0);
        if !(2_000_000..=16_000_000).contains(&ref_hz) || !H7_VCO_HZ.is_multiple_of(ref_hz) {
            continue;
        }
        let n = H7_VCO_HZ.checked_div(ref_hz).unwrap_or(0);
        if !(4..=512).contains(&n) {
            continue;
        }
        let p = Pll {
            m: m as u8,
            n: n as u16,
            ref_hz,
        };
        if ref_hz <= 8_000_000 {
            return Some(p);
        }
        best.get_or_insert(p);
    }
    best
}

/// `measured` is within `tolerance_permille` of `expected` (both counts of
/// one clock over a window timed by another).
pub fn plausible(measured: u32, expected: u32, tolerance_permille: u32) -> bool {
    let diff = u64::from(measured.abs_diff(expected));
    diff.saturating_mul(1000) <= u64::from(expected).saturating_mul(u64::from(tolerance_permille))
}

/// The crystal check's tolerance: 5 %. The reference is the H723's HSI
/// (64 MHz RC, factory trimmed; its spread over temperature is a few
/// percent at most, DS13313 HSI characteristics, VERIFY); the crystal
/// values a board could plausibly carry instead of a 12 MHz one (8, 16,
/// 24, 25 MHz) are at least 33 % off.
pub const HSE_CHECK_TOLERANCE_PERMILLE: u32 = 50;

/// A conversion of `bits` resolution (1..=16) as a 12-bit value: the wire
/// contract (`docs/thermal.md`: sums of 12-bit samples, `adc_bits` 12).
/// Wider results are shifted down (truncating), narrower ones up.
pub fn adc_to_12bit(raw: u16, bits: u8) -> u16 {
    match bits {
        12 => raw & 0x0FFF,
        13..=16 => (raw >> bits.saturating_sub(12)) & 0x0FFF,
        1..=11 => (raw << 12u8.saturating_sub(bits)) & 0x0FFF,
        _ => 0,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn octopus_crystal_gives_400_mhz() {
        let p = h7_pll1(12_000_000).unwrap();
        assert_eq!((p.m, p.n, p.ref_hz), (3, 200, 4_000_000));
        assert_eq!(p.ref_hz * u32::from(p.n) / 2, H7_SYSCLK_HZ);
    }

    #[test]
    fn other_crystals() {
        assert_eq!(h7_pll1(8_000_000).unwrap().m, 1);
        assert_eq!(h7_pll1(25_000_000).unwrap().ref_hz, 6_250_000);
        assert_eq!(h7_pll1(64_000_000).unwrap().ref_hz, 8_000_000); // HSI
        // No exact setting: 800 MHz is not a multiple of any 2..16 MHz
        // reference of 13.5 MHz.
        assert_eq!(h7_pll1(13_500_000), None);
        assert_eq!(h7_pll1(0), None);
    }

    #[test]
    fn plausibility_window() {
        assert!(plausible(4000, 4000, HSE_CHECK_TOLERANCE_PERMILLE));
        assert!(plausible(4190, 4000, HSE_CHECK_TOLERANCE_PERMILLE));
        assert!(!plausible(4300, 4000, HSE_CHECK_TOLERANCE_PERMILLE));
        // A 8 MHz crystal declared as 12 MHz: everything runs at 2/3.
        assert!(!plausible(2667, 4000, HSE_CHECK_TOLERANCE_PERMILLE));
        // 16 MHz declared as 12 MHz.
        assert!(!plausible(5333, 4000, HSE_CHECK_TOLERANCE_PERMILLE));
        assert!(!plausible(0, 4000, HSE_CHECK_TOLERANCE_PERMILLE));
    }

    #[test]
    fn adc_scaling() {
        assert_eq!(adc_to_12bit(0x0ABC, 12), 0x0ABC);
        assert_eq!(adc_to_12bit(0xFFFF, 16), 0x0FFF);
        assert_eq!(adc_to_12bit(0x8000, 16), 0x0800);
        assert_eq!(adc_to_12bit(0x3FF, 10), 0xFFC);
        assert_eq!(adc_to_12bit(5, 0), 0);
        assert_eq!(adc_to_12bit(0xFFFF, 12), 0x0FFF);
    }
}
