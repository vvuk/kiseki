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
//! The RP2040 makes the same waveform with a PIO state machine instead
//! ([`Timing::for_pio`], [`pio_program`]): the program holds the bit
//! timing, a DMA channel feeds it the colour bytes themselves.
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

/// Longest delay field of a PIO instruction with no side-set: 5 bits
/// (RP2040 datasheet section 3.4.1, Table 373, printed p. 312).
pub const PIO_MAX_DELAY: u32 = 31;

impl Timing {
    /// The RP2040 PIO timing for a system clock of `clock_hz`: the
    /// smallest integer clock divider (no fractional part, so no jitter:
    /// datasheet 3.5.5, printed p. 327) whose rounded period and high times
    /// fit the four-instruction program of [`pio_program`] (every delay
    /// within [`PIO_MAX_DELAY`]) and every window of [`PARTS`]. `psc` holds
    /// the divider minus one, `count_hz` the state machine's cycle rate,
    /// `period`, `t0h`, `t1h` are state machine cycles. `None` when no
    /// divider up to 255 fits.
    ///
    /// At 125 MHz: divider 3, 41.67 MHz, 24 ns per cycle; period 52
    /// cycles (1 248 ns), T0H 15 (360 ns), T1H 29 (696 ns), so T0L 37
    /// (888 ns) and T1L 23 (552 ns). Divider 2 would need a low delay of
    /// 32 cycles.
    pub fn for_pio(clock_hz: u32) -> Option<Timing> {
        (1u32..=255).find_map(|div| {
            let count_hz = clock_hz.checked_div(div)?;
            let counts = |ns: u32| -> u64 {
                (u64::from(count_hz).saturating_mul(u64::from(ns))).saturating_add(500_000_000)
                    / 1_000_000_000
            };
            let t = Timing {
                psc: u16::try_from(div.checked_sub(1)?).ok()?,
                period: u16::try_from(counts(PERIOD_NS)).ok()?,
                t0h: u8::try_from(counts(T0H_NS)).ok()?,
                t1h: u8::try_from(counts(T1H_NS)).ok()?,
                count_hz,
            };
            (t.fits_all() && pio_delays(&t).is_some()).then_some(t)
        })
    }

    /// The PIO clock divider ([`Timing::for_pio`]): `psc + 1`.
    pub fn pio_div(&self) -> u32 {
        u32::from(self.psc).saturating_add(1)
    }

    /// The low time the firmware keeps between two PIO frames, counted
    /// from the moment the TX FIFO and the DMA channel read empty,
    /// microseconds: [`RESET_GAP_US`], plus the time the state machine
    /// still needs for what it holds then, plus 1 for rounding.
    ///
    /// The FIFO reads empty when the state machine's autopull takes the
    /// last byte, which happens on the `out` that shifts out the 8th bit
    /// of the byte before it (datasheet 3.5.4.2, printed pp. 326-327). So
    /// the rest of that bit (up to one period) and the 8 bits of the last
    /// byte are still to go: 9 bits, 11.3 µs at 125 MHz. Two bytes' time
    /// ([`Timing::frame_ns`]`(2)`, 16 bits) covers it with room.
    pub fn pio_reset_gap_us(&self) -> u32 {
        let tail_us = u32::try_from(self.frame_ns(2).div_ceil(1_000)).unwrap_or(u32::MAX);
        RESET_GAP_US.saturating_add(tail_us).saturating_add(1)
    }
}

/// The OUT shift direction of the PIO state machine: left (most
/// significant bit first), so a colour byte is sent MSB first.
pub const PIO_OUT_SHIFT_RIGHT: bool = false;
/// The autopull threshold: one colour byte per FIFO word, in the word's
/// top 8 bits (the byte lanes: see [`pio_program`]).
pub const PIO_PULL_BITS: u8 = 8;

/// The delays (d1, d2, d3) of [`pio_program`]'s `set pins, 1`, `mov pins,
/// x` and `set pins, 0`, or `None` when one is out of range. One bit takes
/// `1 + (1 + d1) + (1 + d2) + (1 + d3)` cycles (`out` has no delay); the
/// line is high for `1 + d1` (a 0) or `(1 + d1) + (1 + d2)` (a 1). So
/// d1 = T0H - 1, d2 = T1H - T0H - 1, d3 = period - T1H - 2.
fn pio_delays(t: &Timing) -> Option<(u16, u16, u16)> {
    let (p, h0, h1) = (u32::from(t.period), u32::from(t.t0h), u32::from(t.t1h));
    let d1 = h0.checked_sub(1)?;
    let d2 = h1.checked_sub(h0)?.checked_sub(1)?;
    let d3 = p.checked_sub(h1)?.checked_sub(2)?;
    let ok = |d: u32| {
        u16::try_from(d)
            .ok()
            .filter(|d| u32::from(*d) <= PIO_MAX_DELAY)
    };
    Some((ok(d1)?, ok(d2)?, ok(d3)?))
}

/// The LED program for one PIO state machine, loaded at instruction 0
/// and run with wrap bottom 0, wrap top 3 (one pass = one bit):
///
/// ```text
/// 0: out  x, 1            ; next bit (MSB first) from the OSR; autopull
///                         ; at 8 bits; stalls with the line low when the
///                         ; FIFO is empty (between frames)
/// 1: set  pins, 1   [d1]  ; line high: T0H in all
/// 2: mov  pins, x   [d2]  ; a 1 stays high (T1H in all), a 0 goes low
/// 3: set  pins, 0   [d3]  ; line low for the rest of the period
/// ```
///
/// Its configuration: SET and OUT both mapped to the one data pin (count
/// 1), no side-set (so 5 delay bits), OUT shift left with autopull at a
/// threshold of 8, TX FIFO joined. Each FIFO word carries one colour byte
/// in its top 8 bits (the DMA writes bytes, which the bus replicates to
/// all four lanes: datasheet 2.1.4, printed p. 18).
///
/// Encodings (datasheet 3.4, Table 373, printed p. 312; fields in 3.4.5
/// OUT, printed pp. 315-316; 3.4.8 MOV, printed p. 318; 3.4.10 SET,
/// printed pp. 319-320): bits 15:13 the opcode (OUT 011, MOV 101, SET
/// 111), 12:8 the delay, 7:5 the destination (PINS 000, X 001), then OUT's
/// bit count, MOV's operation (00 none) and source (X 001), SET's data.
pub fn pio_program(t: &Timing) -> Option<[u16; 4]> {
    let (d1, d2, d3) = pio_delays(t)?;
    Some([
        PIO_OUT_X_1,
        PIO_SET_PINS_1 | (d1 << 8),
        PIO_MOV_PINS_X | (d2 << 8),
        PIO_SET_PINS_0 | (d3 << 8),
    ])
}

/// `out x, 1`.
const PIO_OUT_X_1: u16 = 0x6021; // 011 00000 001 00001
/// `set pins, 1`.
const PIO_SET_PINS_1: u16 = 0xE001; // 111 00000 000 00001
/// `mov pins, x`.
const PIO_MOV_PINS_X: u16 = 0xA001; // 101 00000 000 00 001
/// `set pins, 0`.
const PIO_SET_PINS_0: u16 = 0xE000; // 111 00000 000 00000
/// `set pindirs, 1`: executed once through the state machine's INSTR
/// register before it starts, to make the data pin a PIO output.
pub const PIO_SET_PINDIRS_1: u16 = 0xE081; // 111 00000 100 00001
/// `set pins, 0` without delay, executed the same way: the PIO's level of
/// the pin low before the pin is handed to the PIO.
pub const PIO_SET_PINS_LOW: u16 = PIO_SET_PINS_0;
/// `jmp 0` (JMP 000, condition always 000, address 0): the program
/// counter to the program's first instruction.
pub const PIO_JMP_0: u16 = 0;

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

    /// What [`run_pio`] saw.
    struct Run {
        /// The line level of every state machine cycle until the `out`
        /// that stalls.
        levels: Vec<bool>,
        /// The cycle of the `out` on which the last byte left the TX FIFO
        /// (the FIFO reads empty from then on).
        last_pop: usize,
    }

    /// Run [`pio_program`]'s words as a state machine would (an
    /// interpreter of the instruction fields of datasheet Table 373, for
    /// the instructions the program may hold), with the shift register and
    /// the autopull of datasheet 3.5.4.2: a 32-bit OSR, shifted left or
    /// right as [`PIO_OUT_SHIFT_RIGHT`] says, refilled from the FIFO when
    /// the shift count reaches [`PIO_PULL_BITS`]. `bytes` go into the FIFO
    /// as the DMA writes them: a byte write is replicated on all four byte
    /// lanes (`b * 0x01010101`, datasheet 2.1.4). The FIFO is never empty
    /// mid-frame; the run ends at the `out` that would stall.
    fn run_pio(prog: &[u16; 4], bytes: &[u8]) -> Run {
        let (mut pc, mut x, mut pin) = (0usize, 0u32, false);
        let mut fifo = bytes.iter().map(|b| u32::from(*b) * 0x0101_0101);
        // A restarted state machine has an empty OSR (count 32).
        let (mut osr, mut count) = (0u32, 32u32);
        let (mut levels, mut last_pop) = (Vec::new(), 0usize);
        loop {
            let w = prog[pc];
            let (op, delay, dst) = (w >> 13, (w >> 8) & 31, (w >> 5) & 7);
            match op {
                // OUT X, 1
                0b011 => {
                    assert_eq!((dst, w & 31), (0b001, 1), "{w:#06x}");
                    if count >= u32::from(PIO_PULL_BITS) {
                        // OSR empty: pull first, stall when there is
                        // nothing.
                        match fifo.next() {
                            Some(v) => (osr, count, last_pop) = (v, 0, levels.len()),
                            None => return Run { levels, last_pop },
                        }
                    }
                    if PIO_OUT_SHIFT_RIGHT {
                        x = osr & 1;
                        osr >>= 1;
                    } else {
                        x = osr >> 31;
                        osr <<= 1;
                    }
                    count += 1;
                    // The refill that comes with the `out` that empties
                    // the OSR, when the FIFO has a word.
                    if count >= u32::from(PIO_PULL_BITS) {
                        let mut peek = fifo.clone();
                        if let Some(v) = peek.next() {
                            fifo = peek;
                            (osr, count, last_pop) = (v, 0, levels.len());
                        }
                    }
                }
                // MOV PINS, X (no operation)
                0b101 => {
                    assert_eq!((dst, (w >> 3) & 3, w & 7), (0b000, 0, 0b001), "{w:#06x}");
                    pin = x & 1 != 0;
                }
                // SET PINS, data
                0b111 => {
                    assert_eq!(dst, 0b000, "{w:#06x}");
                    pin = w & 1 != 0;
                }
                _ => panic!("unexpected instruction {w:#06x}"),
            }
            for _ in 0..=delay {
                levels.push(pin);
            }
            // Wrap top 3, bottom 0.
            pc = if pc == 3 { 0 } else { pc + 1 };
        }
    }

    #[test]
    fn pio_timing_at_125_mhz() {
        let t = Timing::for_pio(125_000_000).unwrap();
        assert_eq!(
            t,
            Timing {
                psc: 2,
                period: 52,
                t0h: 15,
                t1h: 29,
                count_hz: 41_666_666
            }
        );
        assert_eq!(t.pio_div(), 3);
        // 24 ns per cycle.
        assert_eq!(t.ns(52), 1_248);
        assert_eq!(t.ns(15), 360); // T0H
        assert_eq!(t.ns(29), 696); // T1H
        assert_eq!(t.ns(52 - 15), 888); // T0L
        assert_eq!(t.ns(52 - 29), 552); // T1L
        assert!(t.fits(&WS2812B) && t.fits(&SK6812));
        // Divider 2 (16 ns) misses only the delay field: period 78, T1H
        // 44, so the low delay would be 32.
        let two = Timing {
            psc: 1,
            period: 78,
            t0h: 22,
            t1h: 44,
            count_hz: 62_500_000,
        };
        assert!(two.fits_all() && pio_delays(&two).is_none());
        // Two bytes' time (about 20 µs) are added to the reset gap; the
        // test of the gap itself is `pio_reset_gap_after_the_last_falling_edge`.
        assert_eq!(t.frame_ns(2), 19_968);
        assert_eq!(t.pio_reset_gap_us(), 500 + 20 + 1);
    }

    #[test]
    fn pio_program_encoding() {
        let t = Timing::for_pio(125_000_000).unwrap();
        // d1 = 14, d2 = 13, d3 = 21.
        assert_eq!(
            pio_program(&t),
            Some([
                0x6021,
                0xE001 | (14 << 8),
                0xA001 | (13 << 8),
                0xE000 | (21 << 8)
            ])
        );
        assert_eq!(PIO_SET_PINDIRS_1, 0xE081);
        assert_eq!(PIO_SET_PINS_LOW, 0xE000);
        assert_eq!(PIO_JMP_0, 0x0000);
        // Not encodable: a delay above 31, a 0 not shorter than a 1, no
        // room for the low part.
        let mut bad = t;
        bad.period = 29 + 2 + 32;
        assert_eq!(pio_program(&bad), None);
        bad = t;
        bad.t1h = bad.t0h;
        assert_eq!(pio_program(&bad), None);
        bad = t;
        bad.period = u16::from(bad.t1h) + 1;
        assert_eq!(pio_program(&bad), None);
        bad = t;
        bad.t0h = 0;
        assert_eq!(pio_program(&bad), None);
    }

    #[test]
    fn pio_waveform_reads_back_for_both_parts() {
        // The RP2040's 125 MHz, its 133 MHz rating, and others.
        for hz in [
            125_000_000,
            133_000_000,
            48_000_000,
            200_000_000,
            100_000_000,
        ] {
            let t = Timing::for_pio(hz).unwrap_or_else(|| panic!("{hz}"));
            assert!(t.fits_all(), "{hz}: {t:?}");
            let prog = pio_program(&t).unwrap();
            let frame: [u8; 256] = core::array::from_fn(|i| (i as u8).wrapping_mul(37));
            let Run { levels, .. } = run_pio(&prog, &frame);
            // Runs of the line: (high cycles, low cycles) per bit; the
            // line starts and ends low.
            assert!(!levels[0] && !levels[levels.len() - 1]);
            let mut runs: Vec<(u32, u32)> = Vec::new();
            let mut i = 0;
            // The first `out` cycle: low before the first high.
            while !levels[i] {
                i += 1;
            }
            assert_eq!(i, 1, "{hz}: one `out` cycle before the first bit");
            while i < levels.len() {
                let h = levels[i..].iter().take_while(|l| **l).count();
                let l = levels[i + h..].iter().take_while(|l| !**l).count();
                runs.push((h as u32, l as u32));
                i += h + l;
            }
            assert_eq!(runs.len(), 2048, "{hz}");
            let p = u32::from(t.period);
            for (k, (h, l)) in runs.iter().enumerate() {
                assert!(
                    *h == u32::from(t.t0h) || *h == u32::from(t.t1h),
                    "{hz}: bit {k}"
                );
                // Every period exact; the last bit's low ends at the stall
                // (one cycle short: the stalled `out` is not counted).
                if k + 1 < runs.len() {
                    assert_eq!(h + l, p, "{hz}: bit {k}");
                } else {
                    assert_eq!(h + l + 1, p, "{hz}: last bit");
                }
            }
            // The high times as compare words: what an LED reads.
            let mut wave: Vec<u8> = runs.iter().map(|(h, _)| *h as u8).collect();
            wave.push(0);
            for w in PARTS {
                let mut back = [0u8; 256];
                assert_eq!(decode(&wave, &t, &w, &mut back), Ok(256), "{hz}");
                assert_eq!(back, frame, "{hz}");
            }
        }
    }

    /// The bytes of a frame whose last two bytes end on a 0 and on a 1.
    fn gap_frames() -> [Vec<u8>; 4] {
        [
            vec![0x80, 0x01, 0x0f],
            vec![0x00, 0x00],
            vec![0xff, 0xff, 0xff, 0xff],
            (0..=255u8).map(|i| i.wrapping_mul(37)).collect(),
        ]
    }

    #[test]
    fn pio_reset_gap_after_the_last_falling_edge() {
        for hz in [
            125_000_000,
            133_000_000,
            48_000_000,
            200_000_000,
            100_000_000,
        ] {
            let t = Timing::for_pio(hz).unwrap_or_else(|| panic!("{hz}"));
            let prog = pio_program(&t).unwrap();
            for frame in gap_frames() {
                let Run { levels, last_pop } = run_pio(&prog, &frame);
                // The cycle on which the last high ends (the line falls).
                let fall = levels
                    .windows(2)
                    .rposition(|w| w[0] && !w[1])
                    .map(|i| i + 1)
                    .unwrap();
                // What is still to go when the FIFO reads empty: at least
                // the rest of one bit and the last byte, so more than 8
                // bit periods.
                let to_go = t.ns(u32::try_from(levels.len() - last_pop).unwrap());
                assert!(to_go >= t.frame_ns(1), "{hz}: {to_go}");
                assert!(
                    to_go <= u64::from(t.pio_reset_gap_us() - RESET_GAP_US - 1) * 1_000,
                    "{hz}: the tail is longer than the gap adds"
                );
                // The firmware sees an empty FIFO on the `out` that took
                // the last byte at the earliest, waits the gap, and the
                // next frame's first high comes one cycle after its first
                // `out`.
                let rise = t.ns(u32::try_from(last_pop).unwrap())
                    + u64::from(t.pio_reset_gap_us()) * 1_000
                    + t.ns(1);
                let low = rise - t.ns(u32::try_from(fall).unwrap());
                assert!(
                    low >= u64::from(RESET_GAP_US) * 1_000,
                    "{hz}, {} bytes: low {low} ns",
                    frame.len()
                );
            }
        }
    }

    #[test]
    fn pio_clocks_too_slow_are_refused() {
        assert!(Timing::for_pio(2_000_000).is_none());
        assert!(Timing::for_pio(0).is_none());
        for hz in (3_000_000..300_000_000).step_by(1_000_003) {
            if let Some(t) = Timing::for_pio(hz) {
                assert!(t.fits_all() && pio_program(&t).is_some(), "{hz}");
            }
        }
    }

    #[test]
    fn frame_time() {
        let t = Timing::for_clock(64_000_000).unwrap();
        // 256 bytes: 2048 bits of 1.25 µs = 2.56 ms.
        assert_eq!(t.frame_ns(256), 2_560_000);
    }
}
