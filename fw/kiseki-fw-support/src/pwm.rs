// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Hardware PWM arithmetic (host-testable): prescaler and period of a
//! 16-bit timer for a frequency, and the compare value of a duty.
//!
//! The timer counts 0..=ARR in PWM mode 1 with ARR = `period - 1`; the
//! output is active while the counter is below CCR. CCR = 0 is never
//! active (0 %), CCR = `period` (above ARR) always active (100 %), so both
//! ends are exact. `period` is at most 65 535 so that the 100 % compare
//! fits the 16-bit CCR.

/// Prescaler and period of one PWM timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// PSC register value (the counter clock is the timer clock / (psc + 1)).
    pub psc: u16,
    /// Counts per PWM period (ARR = period - 1), 2..=65 535.
    pub period: u32,
}

/// Largest period: the 100 % compare (`period`) must fit 16 bits.
pub const MAX_PERIOD: u32 = 65_535;
/// Smallest period accepted (duty steps of 1/256 or finer).
pub const MIN_PERIOD: u32 = 256;

impl Timing {
    /// The smallest prescaler (finest resolution) that fits the period in
    /// [`MAX_PERIOD`] counts; the period rounded to the nearest count.
    /// `None`: `hz` is 0 or so high that fewer than [`MIN_PERIOD`] counts
    /// remain, or so low that the prescaler overflows.
    pub fn for_hz(clock_hz: u32, hz: u32) -> Option<Timing> {
        if hz == 0 {
            return None;
        }
        let clock = u64::from(clock_hz);
        let hz = u64::from(hz);
        // Counter clocks per PWM period at prescaler 1.
        let total = clock.checked_div(hz)?;
        let div = total.div_ceil(u64::from(MAX_PERIOD)).max(1);
        let psc = u16::try_from(div.checked_sub(1)?).ok()?;
        let den = div.checked_mul(hz)?;
        let period = clock.checked_add(den / 2)?.checked_div(den)?;
        let period = u32::try_from(period).ok()?.min(MAX_PERIOD);
        (period >= MIN_PERIOD).then_some(Timing { psc, period })
    }

    /// The frequency the timer produces, in millihertz.
    pub fn actual_mhz(&self, clock_hz: u32) -> u64 {
        let den = (u64::from(self.psc).saturating_add(1)).saturating_mul(u64::from(self.period));
        (u64::from(clock_hz).saturating_mul(1000))
            .saturating_add(den / 2)
            .checked_div(den)
            .unwrap_or(0)
    }

    /// ARR register value.
    pub fn arr(&self) -> u16 {
        u16::try_from(self.period.saturating_sub(1)).unwrap_or(u16::MAX)
    }

    /// The compare value for `duty` (0..=65 535, the wire's PWM duty scale):
    /// 0 -> 0 (never active), 65 535 -> `period` (always active), else
    /// `duty * period / 65 535` rounded to the nearest count.
    pub fn compare(&self, duty: u16) -> u16 {
        compare(duty, self.period)
    }
}

/// See [`Timing::compare`].
pub fn compare(duty: u16, period: u32) -> u16 {
    let period = period.min(MAX_PERIOD);
    match duty {
        0 => 0,
        u16::MAX => u16::try_from(period).unwrap_or(u16::MAX),
        d => {
            // x / 65 535 without a divide (the motion tick's code must not
            // call the M0+'s software divide, `check-tick-code.sh`): for
            // every x <= 65 535^2 + 32 767, floor(x / 65 535) =
            // (x + (x >> 16) + 1) >> 16 (checked exhaustively over that
            // range offline; the test below compares every duty). All
            // 32-bit: x < 2^32 and the sum below stays under 2^32.
            // `period` <= 65 535 and d < 65 535: no wrap happens; wrapping
            // ops keep the code free of overflow checks.
            let x = u32::from(d).wrapping_mul(period).wrapping_add(32_767);
            let v = x.wrapping_add(x >> 16).wrapping_add(1) >> 16;
            u16::try_from(v).unwrap_or(u16::MAX)
        }
    }
}

/// An RP2040 PWM slice set up for one frequency (RP2040 datasheet build
/// 4c5ccacb2c2f, section 4.5.2, printed pp. 498-502): the counter counts
/// 0..=TOP and wraps (trailing-edge mode, `CSR.PH_CORRECT` 0); a channel's
/// output is high while the counter is below its compare value, so compare
/// 0 is a glitch-free 0 % and compare TOP + 1 a glitch-free 100 %
/// (4.5.2.2, printed p. 500). `TOP` and the compare values are
/// double-buffered: a write takes effect when the counter next wraps
/// (4.5.2.3, printed p. 501). The clock divider is 8.4 fixed point; only
/// its integer part is used here, 1..=255 (4.5.2.4, printed p. 501).
///
/// The same arithmetic as the STM32 timers ([`Timing`]): `period` = TOP +
/// 1 counts, compare = [`compare`]`(duty, period)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rp2040Slice {
    /// `DIV.INT`, 1..=255 (`DIV.FRAC` 0).
    pub div_int: u8,
    /// `TOP` (period - 1).
    pub top: u16,
}

impl Rp2040Slice {
    /// The slice for `hz` at the system clock `sys_hz` (the PWM counts
    /// `clk_sys`): [`Timing::for_hz`]'s smallest divider and rounded
    /// period. `None` where that has no divider of 1..=255 or fewer than
    /// [`MIN_PERIOD`] counts.
    pub fn for_hz(sys_hz: u32, hz: u32) -> Option<Rp2040Slice> {
        let t = Timing::for_hz(sys_hz, hz)?;
        let div_int = u8::try_from(u32::from(t.psc).checked_add(1)?).ok()?;
        Some(Rp2040Slice {
            div_int,
            top: t.arr(),
        })
    }

    /// Counts per period (TOP + 1).
    pub fn period(&self) -> u32 {
        u32::from(self.top).saturating_add(1)
    }

    /// The frequency produced, in millihertz.
    pub fn actual_mhz(&self, sys_hz: u32) -> u64 {
        Timing {
            psc: u16::from(self.div_int).saturating_sub(1),
            period: self.period(),
        }
        .actual_mhz(sys_hz)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rp2040_slices_at_125_mhz() {
        let sys = 125_000_000;
        // 100 Hz (the board file's default): 1.25 M counts -> divider 20,
        // 62 500 counts.
        let s = Rp2040Slice::for_hz(sys, 100).unwrap();
        assert_eq!((s.div_int, s.top, s.period()), (20, 62_499, 62_500));
        assert_eq!(s.actual_mhz(sys), 100_000);
        // 25 kHz: divider 1, 5 000 counts.
        let s = Rp2040Slice::for_hz(sys, 25_000).unwrap();
        assert_eq!((s.div_int, s.period()), (1, 5_000));
        assert_eq!(s.actual_mhz(sys), 25_000_000);
        // The board loader's range, 10..=50 000 Hz, all fit a divider of
        // 255 or less and keep at least 256 counts.
        for hz in [10u32, 11, 50, 100, 1_000, 25_000, 50_000] {
            let s = Rp2040Slice::for_hz(sys, hz).unwrap();
            assert!(s.div_int >= 1 && s.period() >= MIN_PERIOD, "{hz}");
            let f = s.actual_mhz(sys);
            let want = u64::from(hz) * 1000;
            // Within 0.1 % of the asked frequency.
            assert!(f.abs_diff(want) * 1000 <= want, "{hz}: {f}");
        }
        // 10 Hz: 12.5 M counts -> divider 191.
        assert_eq!(Rp2040Slice::for_hz(sys, 10).unwrap().div_int, 191);
        // Below about 7.5 Hz no 8-bit divider fits; 0 Hz is refused.
        assert_eq!(Rp2040Slice::for_hz(sys, 7), None);
        assert_eq!(Rp2040Slice::for_hz(sys, 0), None);
        // Above sys / 256 too few counts remain.
        assert_eq!(Rp2040Slice::for_hz(sys, 500_000), None);
    }

    #[test]
    fn rp2040_compare_ends() {
        let s = Rp2040Slice::for_hz(125_000_000, 100).unwrap();
        // 0 % is compare 0, 100 % is TOP + 1 (datasheet 4.5.2.2).
        assert_eq!(compare(0, s.period()), 0);
        assert_eq!(
            u32::from(compare(u16::MAX, s.period())),
            u32::from(s.top) + 1
        );
        assert_eq!(compare(32_768, s.period()), 31_250);
    }

    #[test]
    fn g0_100hz_and_25khz() {
        // G0 timer clock 64 MHz.
        let t = Timing::for_hz(64_000_000, 100).unwrap();
        assert_eq!((t.psc, t.period, t.arr()), (9, 64_000, 63_999));
        assert_eq!(t.actual_mhz(64_000_000), 100_000);
        let t = Timing::for_hz(64_000_000, 25_000).unwrap();
        assert_eq!((t.psc, t.period), (0, 2_560));
        assert_eq!(t.actual_mhz(64_000_000), 25_000_000);
        let t = Timing::for_hz(64_000_000, 50_000).unwrap();
        assert_eq!((t.psc, t.period), (0, 1_280));
        // 10 Hz: 6.4 M counts -> divider 98 (PSC 97), period 65 306.
        let t = Timing::for_hz(64_000_000, 10).unwrap();
        assert!(t.period <= MAX_PERIOD && t.period > 60_000, "{t:?}");
        let f = t.actual_mhz(64_000_000);
        assert!((9_990..=10_010).contains(&f), "{f}");
    }

    #[test]
    fn range_limits() {
        assert_eq!(Timing::for_hz(64_000_000, 0), None);
        // 64 MHz / 256 counts = 250 kHz is the highest.
        assert!(Timing::for_hz(64_000_000, 250_000).is_some());
        assert_eq!(Timing::for_hz(64_000_000, 252_000), None);
        // Prescaler overflow: 1 Hz from 200 MHz needs psc 3052 (fine);
        // a frequency needing a prescaler above 65 536 fails.
        assert!(Timing::for_hz(200_000_000, 1).is_some());
        assert_eq!(Timing::for_hz(u32::MAX, 0), None);
    }

    #[test]
    fn compare_exact_ends() {
        for clock in [64_000_000u32, 200_000_000, 275_000_000] {
            for hz in [10u32, 100, 1_000, 25_000, 50_000] {
                let t = Timing::for_hz(clock, hz).unwrap();
                assert_eq!(t.compare(0), 0);
                // 100 %: above ARR.
                assert_eq!(u32::from(t.compare(u16::MAX)), t.period);
                assert!(t.compare(u16::MAX) > t.arr());
                // Anything above 0 is above 0 at periods >= 65 535 / ...:
                // monotonic and within half a count of the ideal.
                let mut prev = 0;
                for d in (0..=u16::MAX).step_by(97) {
                    let c = t.compare(d);
                    assert!(c >= prev);
                    prev = c;
                    let ideal = f64::from(d) * f64::from(t.period) / 65_535.0;
                    assert!(
                        (f64::from(c) - ideal).abs() <= 0.5 + 1e-9,
                        "{d} {c} {ideal}"
                    );
                }
            }
        }
    }

    #[test]
    fn compare_is_the_rounded_quotient_for_every_duty() {
        for period in [MIN_PERIOD, 1_280, 2_560, 64_000, 65_306, MAX_PERIOD] {
            for d in 1..u16::MAX {
                let exact = (u64::from(d) * u64::from(period) + 32_767) / 65_535;
                assert_eq!(u64::from(compare(d, period)), exact, "{d} {period}");
            }
        }
    }

    #[test]
    fn compare_bench_duties() {
        // The bench duties at 100 Hz on the G0 (period 64 000).
        let t = Timing::for_hz(64_000_000, 100).unwrap();
        // 1/255 of full scale: duty 257 -> 251 counts (0.392 %).
        assert_eq!(t.compare(257), 251);
        // 10 %: duty 6554 -> 6400 counts.
        assert_eq!(t.compare(6_554), 6_400);
        // 50 %: duty 32 768 -> 32 000.
        assert_eq!(t.compare(32_768), 32_000);
        // 99 %: duty 64 880 -> 63 360.
        assert_eq!(t.compare(64_880), 63_360);
        // One count short of full and full.
        assert_eq!(t.compare(65_534), 63_999);
        assert_eq!(t.compare(65_535), 64_000);
    }
}
