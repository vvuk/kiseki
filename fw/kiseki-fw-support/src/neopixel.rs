// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Addressable LED (WS2812B / SK6812 type) waveform arithmetic,
//! host-testable: the bit timing for a timer clock, the encoder from
//! colour bytes to timer compare words, and a decoder that reads a
//! waveform back against the datasheet windows (tests, the simulator).
//!
//! The data line carries one bit per period: high for T0H (a 0) or T1H
//! (a 1), then low for the rest; a low of at least the reset time latches
//! what was shifted in. The firmware produces it with a timer in PWM
//! mode 1 whose compare register a DMA channel reloads once per period
//! (one compare word per bit, most significant bit first, and a final 0
//! that leaves the line low), so no code runs per bit.
//!
//! Datasheet timing (the only numbers used):
//!
//! | | T0H | T1H | T0L | T1L | period | reset |
//! |---|---|---|---|---|---|---|
//! | WS2812B (Worldsemi WS2812B datasheet, no revision mark, p. 3 "Data transfer time") | 0.40 µs ± 150 ns | 0.80 µs ± 150 ns | 0.85 µs ± 150 ns | 0.45 µs ± 150 ns | 1.25 µs ± 600 ns | above 50 µs |
//! | SK6812 (SPC/SK6812 Rev. 01, p. 5) and SK6812RGBW (SPC/SK6812RGBW Rev. 01, p. 5, section 10) | 0.30 µs ± 150 ns | 0.60 µs ± 150 ns | 0.90 µs ± 150 ns | 0.60 µs ± 150 ns | 1.25 µs ± 600 ns | 80 µs |
//!
//! One timing serves both families, inside every window of both: T0H
//! 0.35 µs (both: 0.25..0.45), T1H 0.70 µs (both: 0.65..0.75), period
//! 1.25 µs, so T0L 0.90 µs (both: 0.75..1.00) and T1L 0.55 µs (both:
//! 0.45..0.60). [`Timing::for_clock`] rounds these to timer counts and
//! refuses a clock whose rounding leaves a window.

/// Bit period, nanoseconds.
pub const PERIOD_NS: u32 = 1_250;
/// High time of a 0 bit, nanoseconds (target).
pub const T0H_NS: u32 = 350;
/// High time of a 1 bit, nanoseconds (target).
pub const T1H_NS: u32 = 700;
/// Low time between two frames enforced by the firmware, microseconds:
/// more than six times the longest datasheet reset time above (80 µs).
pub const RESET_GAP_US: u32 = 500;

/// One part's windows, nanoseconds (min, max inclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Windows {
    /// High time of a 0.
    pub t0h: (u32, u32),
    /// High time of a 1.
    pub t1h: (u32, u32),
    /// Low time of a 0.
    pub t0l: (u32, u32),
    /// Low time of a 1.
    pub t1l: (u32, u32),
    /// Bit period.
    pub period: (u32, u32),
    /// Shortest low time that latches (reset), nanoseconds.
    pub reset: u32,
}

/// WS2812B (table in the module documentation).
pub const WS2812B: Windows = Windows {
    t0h: (250, 550),
    t1h: (650, 950),
    t0l: (700, 1_000),
    t1l: (300, 600),
    period: (650, 1_850),
    reset: 50_000,
};

/// SK6812 and SK6812RGBW (table in the module documentation).
pub const SK6812: Windows = Windows {
    t0h: (150, 450),
    t1h: (450, 750),
    t0l: (750, 1_050),
    t1l: (450, 750),
    period: (650, 1_850),
    reset: 80_000,
};

/// The parts every timing must satisfy.
pub const PARTS: [Windows; 2] = [WS2812B, SK6812];

fn within(v: u64, w: (u32, u32)) -> bool {
    v >= u64::from(w.0) && v <= u64::from(w.1)
}

/// Timer settings for the waveform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// PSC register value.
    pub psc: u16,
    /// Counter counts per bit (ARR = period - 1), at most 256 so that
    /// every compare word fits a byte.
    pub period: u16,
    /// Compare word of a 0 bit (counts high).
    pub t0h: u8,
    /// Compare word of a 1 bit (counts high).
    pub t1h: u8,
    /// Counter clock, Hz (timer clock / (psc + 1)).
    pub count_hz: u32,
}

impl Timing {
    /// The finest timing for a timer clocked at `clock_hz`: the smallest
    /// prescaler that keeps the period within 256 counts, period and high
    /// times rounded to the nearest count. `None` when the rounded timing
    /// leaves a window of any of [`PARTS`] (a clock of a few MHz or less).
    pub fn for_clock(clock_hz: u32) -> Option<Timing> {
        let mut div: u32 = 1;
        while div <= 16 {
            let count_hz = clock_hz.checked_div(div)?;
            let counts = |ns: u32| -> u64 {
                (u64::from(count_hz).saturating_mul(u64::from(ns))).saturating_add(500_000_000)
                    / 1_000_000_000
            };
            let period = counts(PERIOD_NS);
            if period <= 256 {
                let t = Timing {
                    psc: u16::try_from(div.checked_sub(1)?).ok()?,
                    period: u16::try_from(period).ok()?,
                    t0h: u8::try_from(counts(T0H_NS)).ok()?,
                    t1h: u8::try_from(counts(T1H_NS)).ok()?,
                    count_hz,
                };
                return t.fits_all().then_some(t);
            }
            div = div.saturating_add(1);
        }
        None
    }

    /// Nanoseconds of `counts` counter counts (rounded down).
    pub fn ns(&self, counts: u32) -> u64 {
        (u64::from(counts).saturating_mul(1_000_000_000))
            .checked_div(u64::from(self.count_hz))
            .unwrap_or(0)
    }

    /// ARR register value.
    pub fn arr(&self) -> u16 {
        self.period.saturating_sub(1)
    }

    /// Every bit time is inside `w`.
    pub fn fits(&self, w: &Windows) -> bool {
        let p = u32::from(self.period);
        let (h0, h1) = (u32::from(self.t0h), u32::from(self.t1h));
        h0 > 0
            && h1 > h0
            && h1 < p
            && within(self.ns(h0), w.t0h)
            && within(self.ns(h1), w.t1h)
            && within(self.ns(p.saturating_sub(h0)), w.t0l)
            && within(self.ns(p.saturating_sub(h1)), w.t1l)
            && within(self.ns(p), w.period)
    }

    /// Inside the windows of every part of [`PARTS`].
    pub fn fits_all(&self) -> bool {
        PARTS.iter().all(|w| self.fits(w))
    }

    /// Duration of a frame of `bytes` colour bytes on the wire,
    /// nanoseconds (the bits; the reset gap comes on top).
    pub fn frame_ns(&self, bytes: usize) -> u64 {
        self.ns(u32::from(self.period))
            .saturating_mul(8)
            .saturating_mul(bytes as u64)
    }
}

/// Compare words a frame of `bytes` colour bytes needs: eight per byte and
/// the final 0.
pub const fn words(bytes: usize) -> usize {
    bytes.saturating_mul(8).saturating_add(1)
}

/// Encode `frame` into compare words: per byte eight words, most
/// significant bit first (`t.t1h` for a 1, `t.t0h` for a 0), then one 0
/// (the line stays low). Returns the number of words written; a frame
/// that does not fit `out` is cut at a whole byte (the final 0 always
/// fits unless `out` is empty).
pub fn encode(frame: &[u8], t: &Timing, out: &mut [u8]) -> usize {
    // Whole bytes that fit beside the final 0.
    let room = out.len().saturating_sub(1) / 8;
    let mut n: usize = 0;
    for (&b, dst) in frame.iter().take(room).zip(out.as_chunks_mut::<8>().0) {
        let mut mask = 0x80u8;
        for w in dst.iter_mut() {
            *w = if b & mask != 0 { t.t1h } else { t.t0h };
            mask >>= 1;
        }
        n = n.saturating_add(8);
    }
    if let Some(w) = out.get_mut(n) {
        *w = 0;
        n = n.saturating_add(1);
    }
    n
}

/// What a waveform failed on ([`decode`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaveError {
    /// Word `at` is a high time outside both the 0 and the 1 window (or
    /// its low time is outside the window of its bit).
    BadBit {
        /// Index of the word.
        at: usize,
    },
    /// The bits before the final 0 are not whole bytes.
    Ragged,
    /// No final 0 word: the line would not go low.
    NoEnd,
    /// `out` is too short.
    Overflow,
}

/// Read compare words back as an LED of windows `w` would: each word is
/// a high time, classified by `w`'s windows (high and low time both
/// checked); the first 0 word ends the frame. Returns the bytes decoded.
pub fn decode(wave: &[u8], t: &Timing, w: &Windows, out: &mut [u8]) -> Result<usize, WaveError> {
    let p = u32::from(t.period);
    let mut bits: usize = 0;
    let mut cur = 0u8;
    let mut n: usize = 0;
    for (at, &word) in wave.iter().enumerate() {
        if word == 0 {
            return if bits == 0 {
                Ok(n)
            } else {
                Err(WaveError::Ragged)
            };
        }
        let h = u32::from(word);
        let (high, low) = (t.ns(h), t.ns(p.saturating_sub(h)));
        let bit = if h >= p {
            return Err(WaveError::BadBit { at });
        } else if within(high, w.t0h) && within(low, w.t0l) {
            0
        } else if within(high, w.t1h) && within(low, w.t1l) {
            1
        } else {
            return Err(WaveError::BadBit { at });
        };
        cur = (cur << 1) | bit;
        bits = bits.saturating_add(1);
        if bits == 8 {
            *out.get_mut(n).ok_or(WaveError::Overflow)? = cur;
            n = n.saturating_add(1);
            bits = 0;
            cur = 0;
        }
    }
    Err(WaveError::NoEnd)
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
mod tests {
    use super::*;

    /// Timer clocks of the chip families: G0B1 64 MHz (TIM1, TIM17 on
    /// PCLK = SYSCLK), H723 275 MHz and 137.5 MHz (timer kernel clock of
    /// APB2 at 550 MHz SYSCLK with and without the x2), plus round ones.
    const CLOCKS: [u32; 6] = [
        64_000_000,
        275_000_000,
        137_500_000,
        48_000_000,
        72_000_000,
        16_000_000,
    ];

    #[test]
    fn g0_timing_is_inside_both_datasheets() {
        let t = Timing::for_clock(64_000_000).unwrap();
        assert_eq!(
            t,
            Timing {
                psc: 0,
                period: 80,
                t0h: 22,
                t1h: 45,
                count_hz: 64_000_000
            }
        );
        // 15.625 ns per count.
        assert_eq!(t.ns(80), 1_250);
        assert_eq!(t.ns(22), 343); // T0H 343.75 ns
        assert_eq!(t.ns(45), 703); // T1H 703.125 ns
        assert_eq!(t.ns(80 - 22), 906); // T0L
        assert_eq!(t.ns(80 - 45), 546); // T1L
        assert!(t.fits(&WS2812B) && t.fits(&SK6812));
    }

    #[test]
    fn h7_timing_uses_a_prescaler_and_fits() {
        let t = Timing::for_clock(275_000_000).unwrap();
        assert_eq!((t.psc, t.period), (1, 172));
        assert!(t.fits_all());
        let t = Timing::for_clock(137_500_000).unwrap();
        assert_eq!((t.psc, t.period), (0, 172));
        assert!(t.fits_all());
    }

    #[test]
    fn every_listed_clock_fits_and_every_bit_time_is_in_window() {
        for hz in CLOCKS {
            let t = Timing::for_clock(hz).unwrap_or_else(|| panic!("{hz}"));
            assert!(t.period <= 256 && t.t1h < u8::MAX, "{hz}: {t:?}");
            for w in PARTS {
                let p = u32::from(t.period);
                for (h, hw, lw) in [(t.t0h, w.t0h, w.t0l), (t.t1h, w.t1h, w.t1l)] {
                    let h = u32::from(h);
                    assert!(within(t.ns(h), hw), "{hz}: high {h} {t:?}");
                    assert!(within(t.ns(p - h), lw), "{hz}: low {h} {t:?}");
                }
                assert!(within(t.ns(p), w.period));
                // The enforced gap latches.
                assert!(u64::from(RESET_GAP_US) * 1_000 > u64::from(w.reset));
            }
        }
    }

    #[test]
    fn clocks_too_slow_for_the_windows_are_refused() {
        // 2 MHz: 500 ns per count, a 0 would be high for 500 ns (SK6812
        // allows 450 ns at most).
        assert!(Timing::for_clock(2_000_000).is_none());
        assert!(Timing::for_clock(1_000_000).is_none());
        assert!(Timing::for_clock(0).is_none());
        // Whatever is accepted is inside every window.
        for hz in (3_000_000..300_000_000).step_by(1_000_003) {
            if let Some(t) = Timing::for_clock(hz) {
                assert!(t.fits_all(), "{hz}");
            }
        }
    }

    #[test]
    fn encode_is_msb_first_with_a_final_zero() {
        let t = Timing::for_clock(64_000_000).unwrap();
        let mut out = [0xEEu8; 32];
        let n = encode(&[0b1010_0001, 0xFF], &t, &mut out);
        assert_eq!(n, 17);
        assert_eq!(&out[..8], &[45, 22, 45, 22, 22, 22, 22, 45]);
        assert_eq!(&out[8..16], &[45; 8]);
        assert_eq!(out[16], 0);
        assert_eq!(out[17], 0xEE);
        assert_eq!(words(2), 17);
        // Empty frame: just the final 0.
        assert_eq!(encode(&[], &t, &mut out), 1);
    }

    #[test]
    fn encode_cuts_at_a_whole_byte_and_keeps_the_final_zero() {
        let t = Timing::for_clock(64_000_000).unwrap();
        // Room for 2 bytes + end = 17; 20 words hold 2 bytes, not 3.
        let mut out = [0xEEu8; 20];
        let n = encode(&[1, 2, 3], &t, &mut out);
        assert_eq!(n, 17);
        assert_eq!(out[16], 0);
        // Exactly 16 words: one byte and the end (not two bytes without).
        let mut out = [0xEEu8; 16];
        assert_eq!(encode(&[1, 2, 3], &t, &mut out), 9);
        assert_eq!(out[8], 0);
        let mut none: [u8; 0] = [];
        assert_eq!(encode(&[1], &t, &mut none), 0);
    }

    #[test]
    fn decode_reads_back_every_byte_for_both_parts() {
        for hz in CLOCKS {
            let t = Timing::for_clock(hz).unwrap();
            let frame: [u8; 256] = core::array::from_fn(|i| i as u8);
            let mut wave = [0u8; 2049];
            assert_eq!(encode(&frame, &t, &mut wave), 2049);
            for w in PARTS {
                let mut back = [0u8; 256];
                assert_eq!(decode(&wave, &t, &w, &mut back), Ok(256));
                assert_eq!(back, frame);
            }
        }
    }

    #[test]
    fn decode_rejects_bad_waveforms() {
        let t = Timing::for_clock(64_000_000).unwrap();
        let mut out = [0u8; 8];
        // A high time between the windows (0.5 µs = 32 counts: outside
        // WS2812B's 0 window (max 0.55 fits!) so use 0.6 µs = 38 counts:
        // above T0H max 0.55, below T1H min 0.65).
        let mut wave = [22u8; 9];
        wave[8] = 0;
        wave[3] = 38;
        assert_eq!(
            decode(&wave, &t, &WS2812B, &mut out),
            Err(WaveError::BadBit { at: 3 })
        );
        // Full-period high.
        wave[3] = 80;
        assert_eq!(
            decode(&wave, &t, &WS2812B, &mut out),
            Err(WaveError::BadBit { at: 3 })
        );
        // 7 bits then the end.
        let wave = [22, 22, 22, 22, 22, 22, 22, 0];
        assert_eq!(
            decode(&wave, &t, &WS2812B, &mut out),
            Err(WaveError::Ragged)
        );
        // No end.
        assert_eq!(
            decode(&[22; 8], &t, &WS2812B, &mut out),
            Err(WaveError::NoEnd)
        );
        let mut tiny = [0u8; 0];
        assert_eq!(
            decode(
                &[22, 22, 22, 22, 22, 22, 22, 22, 0],
                &t,
                &WS2812B,
                &mut tiny
            ),
            Err(WaveError::Overflow)
        );
    }

    #[test]
    fn frame_time() {
        let t = Timing::for_clock(64_000_000).unwrap();
        // 256 bytes: 2048 bits of 1.25 µs = 2.56 ms.
        assert_eq!(t.frame_ns(256), 2_560_000);
    }
}
