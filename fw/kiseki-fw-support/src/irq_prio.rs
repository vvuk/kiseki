// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Interrupt priority scheme (`docs/firmware-contexts-proposal.md`
//! section 2, step 1 of its migration plan).
//!
//! Logical levels, the same on every chip family:
//!
//! | level | what |
//! |---|---|
//! | 0 (highest) | [`MOTION`]: the motion tick (SysTick) |
//! | 1 | [`HOUSEKEEPING`]: reserved for the future pended housekeeping interrupt (step 4); nothing uses it yet |
//! | 2 | [`HAL`]: every NVIC line (USB, FDCAN, embassy's time driver, UART, I2C, DMA, ...) |
//! | 3 | [`SPARE`]: reserved (a future interrupt executor for link work) |
//!
//!
//! **Timed step output** (`KISEKI_STEP_OUTPUT=timed`, G0 only; bean
//! ksk-3kkc, `docs/step-timing-proposal.md` section 3(a), user decision
//! 2026-11-29): the step event interrupt (TIM2 compare) takes level 0
//! and the motion tick moves to level 1 ([`Scheme::timed`]):
//!
//! | level | what (timed) |
//! |---|---|
//! | 0 | [`STEP_EVENTS`]: the step event interrupt (TIM2 compare, one NVIC line) |
//! | 1 | [`MOTION_TIMED`]: the motion tick (SysTick) |
//! | 2 | [`HAL`]: every other NVIC line (and the future housekeeping interrupt) |
//! | 3 | [`SPARE`] |
//!
//! A chip with `prio_bits` implemented priority bits stores level `n` as
//! `n << (8 - prio_bits)` (the NVIC and SCB use the top bits of each
//! byte): the G0B1 (Cortex-M0+, 2 bits) as 0x00/0x40/0x80/0xC0, the H723
//! (Cortex-M7, 4 bits of 16 levels) as 0x00/0x10/0x20/0x30, its top four
//! levels. embassy-hal-internal 0.5.0 `Priority::P<n>` encodes the same
//! way, so `Priority::P2` is level 2 on both.

/// The motion tick (SysTick).
pub const MOTION: u8 = 0;
/// Reserved for the housekeeping interrupt (not used yet).
pub const HOUSEKEEPING: u8 = 1;
/// Every peripheral (NVIC) interrupt.
pub const HAL: u8 = 2;
/// Reserved below the HAL interrupts (not used yet).
pub const SPARE: u8 = 3;

/// Timed step output: the step event interrupt.
pub const STEP_EVENTS: u8 = 0;
/// Timed step output: the motion tick, below the step events.
pub const MOTION_TIMED: u8 = 1;

/// The levels a build expects: SysTick's, and the one NVIC line above
/// [`HAL`] (the step event interrupt) if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scheme {
    /// SysTick's level.
    pub systick: u8,
    /// (line, level) of the step event interrupt.
    pub event_line: Option<(u16, u8)>,
}

impl Scheme {
    /// Burst step output (the default build): SysTick at [`MOTION`],
    /// every NVIC line at [`HAL`].
    pub const BURST: Scheme = Scheme {
        systick: MOTION,
        event_line: None,
    };

    /// Timed step output with its event interrupt on NVIC line `line`:
    /// that line at [`STEP_EVENTS`], SysTick at [`MOTION_TIMED`], every
    /// other line at [`HAL`].
    pub const fn timed(line: u16) -> Scheme {
        Scheme {
            systick: MOTION_TIMED,
            event_line: Some((line, STEP_EVENTS)),
        }
    }

    /// The level line `n` must have.
    pub const fn line_level(&self, n: u16) -> u8 {
        match self.event_line {
            Some((l, lv)) if l == n => lv,
            _ => HAL,
        }
    }
}

/// Register value of logical `level` on a chip with `prio_bits`
/// implemented bits (2..=8). Levels beyond the chip's range saturate at
/// the lowest priority.
pub const fn encode(level: u8, prio_bits: u8) -> u8 {
    let bits = if prio_bits < 2 {
        2
    } else if prio_bits > 8 {
        8
    } else {
        prio_bits
    };
    let max = (1u16 << bits).wrapping_sub(1);
    let l = if (level as u16) > max {
        max
    } else {
        level as u16
    };
    (l << 8u8.wrapping_sub(bits)) as u8
}

/// Logical level of register value `raw` (the inverse of [`encode`];
/// unimplemented low bits are ignored).
pub const fn decode(raw: u8, prio_bits: u8) -> u8 {
    let bits = if prio_bits < 2 {
        2
    } else if prio_bits > 8 {
        8
    } else {
        prio_bits
    };
    raw >> 8u8.wrapping_sub(bits)
}

/// The priorities read back from the registers at boot, as logical levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Readback {
    /// SysTick's level.
    pub systick: u8,
    /// Lowest and highest level over every NVIC line checked.
    pub lines_min: u8,
    /// See `lines_min`.
    pub lines_max: u8,
    /// Lines checked.
    pub lines: u16,
    /// Lines not at their level ([`Scheme::line_level`]).
    pub wrong: u16,
    /// The first such line.
    pub first_wrong: Option<u16>,
    /// The scheme checked against.
    pub scheme: Scheme,
}

impl Readback {
    /// Summarise raw register values: SysTick's and one per NVIC line
    /// (line 0 first), against [`Scheme::BURST`].
    pub fn from_raw(systick_raw: u8, lines_raw: impl Iterator<Item = u8>, prio_bits: u8) -> Self {
        Self::from_raw_for(systick_raw, lines_raw, prio_bits, Scheme::BURST)
    }

    /// [`Readback::from_raw`] against `scheme`.
    pub fn from_raw_for(
        systick_raw: u8,
        lines_raw: impl Iterator<Item = u8>,
        prio_bits: u8,
        scheme: Scheme,
    ) -> Self {
        let mut r = Self {
            systick: decode(systick_raw, prio_bits),
            lines_min: u8::MAX,
            lines_max: 0,
            lines: 0,
            wrong: 0,
            first_wrong: None,
            scheme,
        };
        for raw in lines_raw {
            let l = decode(raw, prio_bits);
            r.lines_min = r.lines_min.min(l);
            r.lines_max = r.lines_max.max(l);
            if l != scheme.line_level(r.lines) {
                r.wrong = r.wrong.saturating_add(1);
                if r.first_wrong.is_none() {
                    r.first_wrong = Some(r.lines);
                }
            }
            r.lines = r.lines.saturating_add(1);
        }
        if r.lines == 0 {
            r.lines_min = 0;
        }
        r
    }

    /// The scheme holds: SysTick at its level, every line at its level
    /// (burst: SysTick at [`MOTION`], every line at [`HAL`]).
    pub fn ok(&self) -> bool {
        self.systick == self.scheme.systick && self.lines > 0 && self.wrong == 0
    }
}

/// Priority byte of each of the first `lines` lines from ARMv6-M IPR
/// words (four lines per 32-bit word, line `4k` in bits 7:0 of word `k`,
/// little endian). Lines past the words read as 0.
pub fn word_lines(words: &[u32], lines: u16) -> impl Iterator<Item = u8> + '_ {
    (0..usize::from(lines)).map(move |n| {
        let w = words.get(n / 4).copied().unwrap_or(0);
        (w >> ((n % 4) << 3)) as u8
    })
}

/// Fault `detail` for a failed check: `0x8000_0000` if SysTick is wrong,
/// plus the first wrong line + 1 in the low 16 bits (0: none);
/// `0xFFFF_FFFF` when the check could not run at all.
pub fn fault_detail(r: Option<&Readback>) -> u32 {
    match r {
        None => u32::MAX,
        Some(r) => {
            let top = if r.systick == r.scheme.systick {
                0
            } else {
                0x8000_0000
            };
            let line = r.first_wrong.map_or(0, |l| u32::from(l).saturating_add(1));
            top | line
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_ordered_and_distinct() {
        const { assert!(MOTION < HOUSEKEEPING && HOUSEKEEPING < HAL && HAL < SPARE) };
    }

    #[test]
    fn encode_per_chip() {
        // G0B1: 2 bits.
        assert_eq!([0, 1, 2, 3].map(|l| encode(l, 2)), [0x00, 0x40, 0x80, 0xC0]);
        // H723: 4 bits, the top four of 16 levels.
        assert_eq!([0, 1, 2, 3].map(|l| encode(l, 4)), [0x00, 0x10, 0x20, 0x30]);
        // Saturates on a 2-bit chip.
        assert_eq!(encode(7, 2), 0xC0);
        for bits in [2, 3, 4, 8] {
            for l in 0..4 {
                assert_eq!(decode(encode(l, bits), bits), l);
            }
        }
        // Unimplemented low bits read as zero but are ignored anyway.
        assert_eq!(decode(0x8F, 2), 2);
    }

    #[test]
    fn readback_ok_and_wrong() {
        let good = Readback::from_raw(0, [0x80u8; 31].into_iter(), 2);
        assert!(good.ok());
        assert_eq!((good.lines, good.lines_min, good.lines_max), (31, 2, 2));
        let mut raw = [0x20u8; 163];
        raw[52] = 0x00;
        let bad = Readback::from_raw(0, raw.into_iter(), 4);
        assert!(!bad.ok());
        assert_eq!(
            (bad.wrong, bad.first_wrong, bad.lines_min),
            (1, Some(52), 0)
        );
        let late_systick = Readback::from_raw(0x80, [0x80u8; 31].into_iter(), 2);
        assert!(!late_systick.ok());
        assert!(!Readback::from_raw(0, core::iter::empty(), 2).ok());
    }

    #[test]
    fn g0_words_split_into_lines() {
        let mut it = word_lines(&[0x00_80_40_C0, 0x8080_8080], 6).map(|b| decode(b, 2));
        let levels: [u8; 6] = core::array::from_fn(|_| it.next().unwrap_or(9));
        assert_eq!(it.next(), None);
        assert_eq!(levels, [3, 1, 2, 0, 2, 2]);
        // Beyond the words: 0.
        assert_eq!(word_lines(&[0x8080_8080], 5).last(), Some(0));
    }

    #[test]
    fn timed_scheme() {
        const { assert!(STEP_EVENTS < MOTION_TIMED && MOTION_TIMED < HAL) };
        let sch = Scheme::timed(15);
        let mut raw = [0x80u8; 31];
        raw[15] = encode(STEP_EVENTS, 2);
        let good = Readback::from_raw_for(encode(MOTION_TIMED, 2), raw.into_iter(), 2, sch);
        assert!(good.ok(), "{good:?}");
        assert_eq!((good.lines_min, good.lines_max), (0, 2));
        // The burst check of the same registers fails (line 15, SysTick).
        let burst = Readback::from_raw(encode(MOTION_TIMED, 2), raw.into_iter(), 2);
        assert!(!burst.ok());
        assert_eq!(fault_detail(Some(&burst)), 0x8000_0010);
        // Line 15 left at HAL, or SysTick at 0: refused.
        let mut low = raw;
        low[15] = 0x80;
        let r = Readback::from_raw_for(encode(MOTION_TIMED, 2), low.into_iter(), 2, sch);
        assert_eq!((r.ok(), r.first_wrong), (false, Some(15)));
        let r = Readback::from_raw_for(0, raw.into_iter(), 2, sch);
        assert!(!r.ok());
        assert_eq!(fault_detail(Some(&r)), 0x8000_0000);
    }

    #[test]
    fn detail_encoding() {
        let ok = Readback::from_raw(0, [0x80u8; 31].into_iter(), 2);
        assert_eq!(fault_detail(Some(&ok)), 0);
        let mut raw = [0x80u8; 31];
        raw[4] = 0;
        let bad = Readback::from_raw(0x80, raw.into_iter(), 2);
        assert_eq!(fault_detail(Some(&bad)), 0x8000_0005);
        assert_eq!(fault_detail(None), u32::MAX);
    }
}
