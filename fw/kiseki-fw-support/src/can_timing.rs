// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![allow(clippy::arithmetic_side_effects)] // bounded: clock <= u32, quanta <= 25
//! Classic CAN nominal bit timing for the STM32 FDCAN (run in classic
//! mode: no FD frames, no bit-rate switching) and the bxCAN.
//!
//! Register facts (RM0444, FDCAN "Nominal bit timing and prescaler
//! register (FDCAN_NBTP)"): one bit is `1 + TSEG1 + TSEG2` time quanta
//! (synchronisation segment, then TSEG1 = propagation + phase segment 1,
//! then TSEG2 = phase segment 2); a quantum is `prescaler` kernel clock
//! periods. Fields hold value - 1: NBRP 0..=511 (prescaler 1..=512),
//! NTSEG1 0..=255 (1..=256), NTSEG2 0..=127 (1..=128), NSJW 0..=127.
//!
//! Policy (PROPOSED): the bit rate must divide the kernel clock exactly
//! (no rounding: a rate that cannot be hit is refused at build time), 8 to
//! 25 quanta per bit with the smallest prescaler (most quanta), the sample
//! point closest to a target that depends on the rate ([`target_sample_point`],
//! the CiA 301 recommendation, also the Linux SocketCAN bit-timing default):
//! 75 % above 800 kbit/s, 80 % above 500 kbit/s, otherwise 87.5 % (ties:
//! the earlier point), SJW = phase segment 2. All nodes on a bus should
//! sample at the same point; the host adapter is set to match
//! (`ip link set can0 type can bitrate 1000000 sample-point 0.75`).
//!
//! From the 8 MHz HSE kernel clock this gives:
//!
//! | rate | prescaler | quanta (sync+TSEG1+TSEG2) | SP | SJW | tolerance |
//! |---|---|---|---|---|---|
//! | 1 Mbit/s | 1 | 1+5+2 = 8 | 75 % | 2 | 9803 ppm |
//! | 500 kbit/s | 1 | 1+13+2 = 16 | 87.5 % | 2 | 4854 ppm |
//! | 250 kbit/s | 2 | 1+13+2 = 16 | 87.5 % | 2 | 4854 ppm |
//! | 125 kbit/s | 4 | 1+13+2 = 16 | 87.5 % | 2 | 4854 ppm |
//!
//! A crystal (tens of ppm) is far inside every one of these.
//!
//! **bxCAN** ([`nominal_bxcan`]; STM32F1 and F4, RM0008 Rev 21, section 24.7.7
//! "Bit timing", p. 670, and "CAN bit timing register (CAN_BTR)", p. 683):
//! the same bit layout (sync, BS1 = TSEG1, BS2 = TSEG2), but narrower
//! fields: BRP 1..=1024, TS1 1..=16, TS2 1..=8, SJW 1..=4. Of the
//! prescalers with 8..=25 quanta whose segments fit those fields, the one
//! whose sample point is closest to the same target is taken (ties: the
//! smaller prescaler), and SJW is TSEG2 capped at 4. From the F103's
//! 36 MHz APB1 clock (its 72 MHz tree; the F4's is 36 MHz too) and from the
//! 32 MHz of its crystal-free fallback tree:
//!
//! | clock | rate | prescaler | quanta (sync+TSEG1+TSEG2) | SP | SJW | tolerance |
//! |---|---|---|---|---|---|---|
//! | 36 MHz | 1 Mbit/s | 3 | 1+8+3 = 12 | 75 % | 3 | 9803 ppm |
//! | 36 MHz | 500 kbit/s | 9 | 1+6+1 = 8 (24 quanta would need TSEG1 20) | 87.5 % | 1 | 4854 ppm |
//! | 32 MHz | 1 Mbit/s | 2 | 1+11+4 = 16 | 75 % | 4 | 9803 ppm |
//!
//! Oscillator tolerance (ISO 11898-1 conditions, as in Bosch's "The
//! Configuration of the CAN Bit Timing"): each node's clock may deviate by
//! `df <= min(SJW / (20 * NBT), min(PS1, PS2) / (2 * (13 * NBT - PS2)))`,
//! NBT the quanta per bit. Kiseki puts all of TSEG1 before the sample
//! point, so `min(PS1, PS2)` is taken as PS2 (the FDCAN does not split
//! TSEG1; PS2 <= TSEG1 always holds here).

/// A nominal bit timing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitTiming {
    /// Kernel clock periods per quantum (1..=512).
    pub prescaler: u16,
    /// Quanta from the end of the sync segment to the sample point (TSEG1).
    pub seg1: u16,
    /// Quanta after the sample point (TSEG2).
    pub seg2: u16,
    /// Resynchronisation jump width in quanta.
    pub sjw: u16,
}

impl BitTiming {
    /// Quanta per bit.
    pub const fn quanta(&self) -> u32 {
        1 + self.seg1 as u32 + self.seg2 as u32
    }

    /// Sample point in per mille of the bit.
    pub const fn sample_point_permille(&self) -> u32 {
        (1 + self.seg1 as u32) * 1000 / self.quanta()
    }

    /// Allowed oscillator deviation per node, in ppm (see the module docs).
    pub const fn tolerance_ppm(&self) -> u32 {
        let n = self.quanta() as u64;
        let a = self.sjw as u64 * 1_000_000 / (20 * n);
        let b = self.seg2 as u64 * 1_000_000 / (2 * (13 * n - self.seg2 as u64));
        (if a < b { a } else { b }) as u32
    }

    /// Bit rate from kernel clock `clock_hz`.
    pub const fn bitrate(&self, clock_hz: u32) -> u32 {
        clock_hz / (self.prescaler as u32 * self.quanta())
    }

    /// The FDCAN_NBTP register word (RM0468 Rev 3 61.5.7, p. 2571; the
    /// same layout in RM0444): NSJW[31:25], NBRP[24:16], NTSEG1[15:8],
    /// NTSEG2[6:0], each field the value minus one. Values outside the
    /// fields' ranges (0 or above 128/512/256/128) are masked, never
    /// carried into a neighbour: callers validate first
    /// (`gs_usb::validate_timing`, [`nominal`]).
    pub const fn nbtp(&self) -> u32 {
        (nbtp_field(self.sjw, 0x7f) << 25)
            | (nbtp_field(self.prescaler, 0x1ff) << 16)
            | (nbtp_field(self.seg1, 0xff) << 8)
            | nbtp_field(self.seg2, 0x7f)
    }
}

/// One NBTP field: `value - 1`, masked to the field.
const fn nbtp_field(value: u16, mask: u32) -> u32 {
    (value as u32).wrapping_sub(1) & mask
}

/// Why no timing exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimingError {
    /// Bit rate 0 or above 1 Mbit/s (the classic CAN maximum).
    OutOfRange,
    /// No prescaler gives 8..=25 quanta per bit exactly.
    NotExact,
}

/// Fewest / most quanta per bit accepted.
pub const MIN_QUANTA: u32 = 8;
/// See [`MIN_QUANTA`].
pub const MAX_QUANTA: u32 = 25;

/// Target sample point in per mille for `bitrate` (CiA 301; the same
/// thresholds as the Linux bit-timing calculator).
pub const fn target_sample_point(bitrate: u32) -> u32 {
    if bitrate > 800_000 {
        750
    } else if bitrate > 500_000 {
        800
    } else {
        875
    }
}

/// Field limits of a CAN controller's bit timing register, in quanta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest prescaler.
    pub prescaler: u32,
    /// Largest TSEG1.
    pub seg1: u32,
    /// Largest TSEG2.
    pub seg2: u32,
    /// Largest SJW.
    pub sjw: u32,
}

/// The FDCAN's nominal timing fields (RM0444, FDCAN_NBTP).
pub const FDCAN: Limits = Limits {
    prescaler: 512,
    seg1: 256,
    seg2: 128,
    sjw: 128,
};

/// The bxCAN's (RM0008 Rev 21, CAN_BTR, p. 683).
pub const BXCAN: Limits = Limits {
    prescaler: 1024,
    seg1: 16,
    seg2: 8,
    sjw: 4,
};

/// The FDCAN timing for `bitrate` from a kernel clock of `clock_hz`.
pub const fn nominal(clock_hz: u32, bitrate: u32) -> Result<BitTiming, TimingError> {
    nominal_with(clock_hz, bitrate, FDCAN)
}

/// The bxCAN timing for `bitrate` from its APB clock `clock_hz`: among the
/// prescalers whose quanta and segments fit, the one whose sample point is
/// closest to the target (ties: the smaller prescaler, more quanta). The
/// bxCAN's narrow TSEG1 often rules out the smallest prescaler's exact
/// point (36 MHz at 1 Mbit/s: 18 quanta give 72.2 %, 12 quanta 75 %), and
/// every node should sample at the same point as the host adapter.
pub const fn nominal_bxcan(clock_hz: u32, bitrate: u32) -> Result<BitTiming, TimingError> {
    if bitrate == 0 || bitrate > 1_000_000 {
        return Err(TimingError::OutOfRange);
    }
    if !clock_hz.is_multiple_of(bitrate) {
        return Err(TimingError::NotExact);
    }
    let per_bit = clock_hz / bitrate;
    let target = target_sample_point(bitrate);
    let mut best: Option<BitTiming> = None;
    let mut best_err = u32::MAX;
    let mut p: u32 = 1;
    while p <= BXCAN.prescaler {
        if let Some(t) = at_prescaler(per_bit, p, bitrate, BXCAN) {
            let err = t.sample_point_permille().abs_diff(target);
            if err < best_err {
                best_err = err;
                best = Some(t);
            }
        }
        p += 1;
    }
    match best {
        Some(t) => Ok(t),
        None => Err(TimingError::NotExact),
    }
}

/// The timing for `bitrate` from a kernel clock of `clock_hz` within the
/// controller's `limits`: the smallest prescaler whose quanta per bit are
/// 8..=25 and whose segments fit.
pub const fn nominal_with(
    clock_hz: u32,
    bitrate: u32,
    limits: Limits,
) -> Result<BitTiming, TimingError> {
    if bitrate == 0 || bitrate > 1_000_000 {
        return Err(TimingError::OutOfRange);
    }
    if !clock_hz.is_multiple_of(bitrate) {
        return Err(TimingError::NotExact);
    }
    let per_bit = clock_hz / bitrate;
    let mut p: u32 = 1;
    while p <= limits.prescaler {
        if let Some(t) = at_prescaler(per_bit, p, bitrate, limits) {
            return Ok(t);
        }
        p += 1;
    }
    Err(TimingError::NotExact)
}

/// The timing at prescaler `p` (`per_bit` clocks per bit), if its quanta
/// per bit are 8..=25 and its segments fit `limits`: the sample point
/// closest to the target, SJW = TSEG2 capped at the field.
const fn at_prescaler(per_bit: u32, p: u32, bitrate: u32, limits: Limits) -> Option<BitTiming> {
    if !per_bit.is_multiple_of(p) {
        return None;
    }
    let n = per_bit / p;
    if n < MIN_QUANTA || n > MAX_QUANTA {
        return None;
    }
    // Sample point closest to the target t (per mille): (1 + seg1) / n ~
    // t / 1000. Candidates floor and ceil of t n / 1000; ties to the
    // earlier.
    let t = target_sample_point(bitrate);
    let lo = t * n / 1000;
    let hi = (t * n).div_ceil(1000);
    let err_lo = t * n - 1000 * lo;
    let err_hi = 1000 * hi - t * n;
    let mut before = if err_hi < err_lo { hi } else { lo };
    // Keep seg1 >= 1 and seg2 >= 1 (n >= 8 makes both hold for every
    // target above; clamp anyway).
    if before < 2 {
        before = 2;
    }
    if before > n - 1 {
        before = n - 1;
    }
    // before = 1 + seg1; seg2 >= 1.
    let seg1 = before - 1;
    let seg2 = n - before;
    if seg1 > limits.seg1 || seg2 > limits.seg2 {
        return None;
    }
    let sjw = if seg2 < limits.sjw { seg2 } else { limits.sjw };
    Some(BitTiming {
        prescaler: p as u16,
        seg1: seg1 as u16,
        seg2: seg2 as u16,
        sjw: sjw as u16,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hse_8mhz_standard_rates() {
        // 1 Mbit/s: 8 quanta of 125 ns, sample at 75 %.
        let t = nominal(8_000_000, 1_000_000).unwrap();
        assert_eq!(
            t,
            BitTiming {
                prescaler: 1,
                seg1: 5,
                seg2: 2,
                sjw: 2
            }
        );
        assert_eq!(t.sample_point_permille(), 750);
        assert_eq!(t.tolerance_ppm(), 9803);
        assert_eq!(t.bitrate(8_000_000), 1_000_000);
        // 500 kbit/s: 16 quanta.
        let t = nominal(8_000_000, 500_000).unwrap();
        assert_eq!((t.prescaler, t.seg1, t.seg2, t.sjw), (1, 13, 2, 2));
        assert_eq!(t.sample_point_permille(), 875);
        assert_eq!(t.tolerance_ppm(), 4854);
        // 800 kbit/s: 10 quanta, 80 %.
        let t = nominal(8_000_000, 800_000).unwrap();
        assert_eq!((t.prescaler, t.seg1, t.seg2, t.sjw), (1, 7, 2, 2));
        assert_eq!(t.sample_point_permille(), 800);
        // 250 kbit/s: prescaler 2, 16 quanta.
        let t = nominal(8_000_000, 250_000).unwrap();
        assert_eq!((t.prescaler, t.seg1, t.seg2), (2, 13, 2));
        assert_eq!(t.bitrate(8_000_000), 250_000);
        // 125 kbit/s.
        let t = nominal(8_000_000, 125_000).unwrap();
        assert_eq!((t.prescaler, t.quanta()), (4, 16));
    }

    #[test]
    fn inexact_rates_refused() {
        assert_eq!(nominal(8_000_000, 300_000), Err(TimingError::NotExact));
        assert_eq!(nominal(8_000_000, 1_500_000), Err(TimingError::OutOfRange));
        assert_eq!(nominal(8_000_000, 0), Err(TimingError::OutOfRange));
        // 8 MHz / 1.6 MHz-ish: 5 quanta only.
        assert_eq!(nominal(4_000_000, 800_000), Err(TimingError::NotExact));
    }

    #[test]
    fn every_result_is_exact_and_near_its_target() {
        for clock in [8_000_000u32, 16_000_000, 24_000_000, 64_000_000] {
            for rate in [
                10_000u32, 20_000, 50_000, 100_000, 125_000, 250_000, 500_000, 800_000, 1_000_000,
            ] {
                if let Ok(t) = nominal(clock, rate) {
                    assert_eq!(t.bitrate(clock) * t.prescaler as u32 * t.quanta(), clock);
                    assert_eq!(t.bitrate(clock), rate);
                    assert!((MIN_QUANTA..=MAX_QUANTA).contains(&t.quanta()));
                    let sp = t.sample_point_permille();
                    let target = target_sample_point(rate);
                    assert!(sp.abs_diff(target) <= 50, "{clock} {rate}: {sp}");
                    assert!(t.seg2 >= 1 && t.seg1 >= 1 && t.sjw <= t.seg2 && t.seg1 >= t.seg2);
                    assert!(t.prescaler >= 1 && t.seg1 <= 256 && t.seg2 <= 128);
                }
            }
        }
        // 64 MHz PCLK at 1 Mbit/s: prescaler 4, 16 quanta.
        let t = nominal(64_000_000, 1_000_000).unwrap();
        assert_eq!((t.prescaler, t.quanta()), (4, 16));
    }

    #[test]
    fn fdcan_results_unchanged_by_the_limits() {
        // The 8 MHz table of the module docs, through `nominal_with`.
        for rate in [1_000_000u32, 500_000, 250_000, 125_000] {
            assert_eq!(
                nominal(8_000_000, rate),
                nominal_with(8_000_000, rate, FDCAN)
            );
        }
    }

    #[test]
    fn bxcan_f103_clocks() {
        // 36 MHz APB1 (72 MHz tree), 1 Mbit/s: prescaler 2 (18 quanta)
        // would sample at 72.2 %; prescaler 3 (12 quanta) hits 75 %.
        let t = nominal_bxcan(36_000_000, 1_000_000).unwrap();
        assert_eq!((t.prescaler, t.seg1, t.seg2, t.sjw), (3, 8, 3, 3));
        assert_eq!(t.sample_point_permille(), 750);
        assert_eq!(t.tolerance_ppm(), 9803);
        assert_eq!(t.bitrate(36_000_000), 1_000_000);
        // 32 MHz (the fallback tree), 1 Mbit/s: 16 quanta, SJW capped at 4.
        let t = nominal_bxcan(32_000_000, 1_000_000).unwrap();
        assert_eq!((t.prescaler, t.seg1, t.seg2, t.sjw), (2, 11, 4, 4));
        assert_eq!(t.sample_point_permille(), 750);
        assert_eq!(t.tolerance_ppm(), 9803);
        // 500 kbit/s from 36 MHz: 24 quanta at prescaler 3 would need
        // TSEG1 20 (> 16); 8 quanta at prescaler 9 hit 87.5 %.
        let t = nominal_bxcan(36_000_000, 500_000).unwrap();
        assert_eq!((t.prescaler, t.seg1, t.seg2, t.sjw), (9, 6, 1, 1));
        assert_eq!(t.sample_point_permille(), 875);
        assert_eq!(t.tolerance_ppm(), 4854);
        // The FDCAN's choice (smallest prescaler) would not fit the bxCAN.
        let f = nominal(36_000_000, 500_000).unwrap();
        assert!(f.seg1 > 16);
    }

    #[test]
    fn bxcan_results_fit_the_register() {
        for clock in [8_000_000u32, 32_000_000, 36_000_000, 42_000_000, 45_000_000] {
            for rate in [
                10_000u32, 20_000, 50_000, 100_000, 125_000, 250_000, 500_000, 800_000, 1_000_000,
            ] {
                if let Ok(t) = nominal_bxcan(clock, rate) {
                    assert_eq!(t.bitrate(clock), rate);
                    assert_eq!(t.bitrate(clock) * t.prescaler as u32 * t.quanta(), clock);
                    assert!(t.prescaler >= 1 && t.prescaler <= 1024);
                    assert!((1..=16).contains(&t.seg1), "{clock} {rate}: {t:?}");
                    assert!((1..=8).contains(&t.seg2), "{clock} {rate}: {t:?}");
                    assert!((1..=4).contains(&t.sjw) && t.sjw <= t.seg2);
                }
            }
        }
    }
}
