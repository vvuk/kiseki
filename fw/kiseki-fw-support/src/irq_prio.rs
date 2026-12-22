// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Interrupt priority scheme (`docs/proposals/firmware-contexts-proposal.md`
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
//! **Precise-ring step output** (`step-output "precise-ring"`, G0 and H7;
//! user decision 2026-11-29): the step event interrupt (TIM2 compare)
//! takes level 0 and the motion tick moves to level 1
//! ([`Scheme::precise_ring`]):
//!
//! | level | what (precise-ring) |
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
//! levels.
//!
//! **Never name an embassy-stm32 `Priority::P<n>`** (bean ksk-azro).
//! embassy-stm32 0.6.0 enables embassy-hal-internal's `prio-bits-4` for
//! every chip (its `Cargo.toml`, dependency `embassy-hal-internal`,
//! features `prio-bits-4`), so `Priority::P<n>` is the byte `n << 4`
//! whatever the chip implements: right on the H723, but on the G0B1
//! (2 bits) `P2` = 0x20 is stored as 0x00, level 0, above SysTick. Take
//! an embassy-stm32 priority from [`embassy_stm32_byte`] instead
//! (`Priority::from(embassy_stm32_byte(HAL, PRIO_BITS))`). embassy-rp
//! 0.10.0 enables `prio-bits-2`, matching the RP2040, but the firmware
//! encodes through [`encode`] there too.

/// The motion tick (SysTick).
pub const MOTION: u8 = 0;
/// Reserved for the housekeeping interrupt (not used yet).
pub const HOUSEKEEPING: u8 = 1;
/// Every peripheral (NVIC) interrupt.
pub const HAL: u8 = 2;
/// Reserved below the HAL interrupts (not used yet).
pub const SPARE: u8 = 3;

/// The CAN controller's interrupt of an RP2040 image with a CAN link, above
/// every other line of core 0: the motion tick is core 1's.
pub const RP2040_CAN: u8 = 0;

/// Precise-ring step output: the step event interrupt.
pub const STEP_EVENTS: u8 = 0;
/// Precise-ring step output: the motion tick, below the step events.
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

    /// Precise-ring step output with its event interrupt on NVIC line `line`:
    /// that line at [`STEP_EVENTS`], SysTick at [`MOTION_TIMED`], every
    /// other line at [`HAL`].
    pub const fn precise_ring(line: u16) -> Scheme {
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

/// Priority bits embassy-stm32's `Priority` enum is built for
/// (`prio-bits-4` on every chip; see the module docs).
pub const EMBASSY_STM32_ENUM_BITS: u8 = 4;

/// The byte embassy-stm32's `Priority` enum value `P<n>` stands for
/// (`n << 4`, see [`EMBASSY_STM32_ENUM_BITS`]).
pub const fn embassy_stm32_named(n: u8) -> u8 {
    encode(n, EMBASSY_STM32_ENUM_BITS)
}

/// The byte to hand embassy-stm32 (`Priority::from(byte)`) for logical
/// `level` on a chip with `prio_bits` implemented bits: [`encode`], which
/// `Priority::from` keeps unchanged as long as the chip has at most
/// [`EMBASSY_STM32_ENUM_BITS`] bits (it masks to the enum's top four).
/// `None` if the enum cannot carry it (a chip with more bits).
pub const fn embassy_stm32_byte(level: u8, prio_bits: u8) -> Option<u8> {
    let b = encode(level, prio_bits);
    if b & enum_mask() == b { Some(b) } else { None }
}

/// embassy-hal-internal's `PRIO_MASK` for [`EMBASSY_STM32_ENUM_BITS`].
const fn enum_mask() -> u8 {
    !(0xFFu8 >> EMBASSY_STM32_ENUM_BITS)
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

/// The STM32G0B1 NVIC lines the drivers of some image bind or enable after
/// boot (vector name in stm32-metapac 21.0.0 `stm32g0b1re`, line): USB
/// link, DMA, embassy's time driver, CAN link (both FDCAN lines, shared
/// with TIM16/TIM17), eddy-probe I2C, TMC UARTs. Every one must be at
/// [`HAL`] in both schemes (the precise-ring scheme's TIM2, line 15, is set by
/// boot only and is not a driver line). `chip/g0.rs` checks each line
/// number against embassy-stm32's `Interrupt` at compile time; the tests
/// below check a driver's own store on each against the scheme.
pub const G0B1_DRIVER_LINES: [(&str, u16); 12] = [
    ("USB_UCPD1_2", 8),
    ("DMA1_CHANNEL1", 9),
    ("DMA1_CHANNEL2_3", 10),
    ("DMA1_CH4_7_DMA2_CH1_5_DMAMUX1_OVR", 11),
    ("TIM3_TIM4", 16),
    ("TIM16_FDCAN_IT0", 21),
    ("TIM17_FDCAN_IT1", 22),
    ("I2C1", 23),
    ("I2C2_3", 24),
    ("USART1", 27),
    ("USART2_LPUART2", 28),
    ("USART3_4_5_6_LPUART1", 29),
];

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
    fn precise_ring_scheme() {
        const { assert!(STEP_EVENTS < MOTION_TIMED && MOTION_TIMED < HAL) };
        let sch = Scheme::precise_ring(15);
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

    /// What an NVIC priority byte holds after a store of `byte` on a chip
    /// with `prio_bits` bits (unimplemented low bits read as zero).
    fn stored(byte: u8, prio_bits: u8) -> u8 {
        byte & !(0xFFu8 >> prio_bits)
    }

    /// embassy-hal-internal's `Priority::from(u8)` under `prio-bits-4`.
    fn through_enum(byte: u8) -> u8 {
        byte & 0xF0
    }

    #[test]
    fn embassy_stm32_bytes_per_chip() {
        // Named variants are 4-bit encodings on every chip: right on the
        // H723, wrong on the G0B1 (`P2` lands at level 0).
        assert_eq!(embassy_stm32_named(2), 0x20);
        assert_eq!(decode(stored(embassy_stm32_named(HAL), 4), 4), HAL);
        assert_eq!(decode(stored(embassy_stm32_named(HAL), 2), 2), MOTION);
        // The byte from `embassy_stm32_byte` survives the enum and the
        // register at every level on both chips.
        for bits in [2, 4] {
            for level in [MOTION, HOUSEKEEPING, HAL, SPARE] {
                let b = embassy_stm32_byte(level, bits).unwrap_or(0xFF);
                assert_eq!(through_enum(b), b);
                assert_eq!(decode(stored(through_enum(b), bits), bits), level);
            }
        }
        assert_eq!(embassy_stm32_byte(HAL, 2), Some(0x80));
        assert_eq!(embassy_stm32_byte(HAL, 4), Some(0x20));
        // A chip with more bits than the enum: refused, not truncated.
        assert_eq!(embassy_stm32_byte(1, 8), None);
    }

    /// The G0B1 boot, then a driver's own priority store on `line`, then
    /// the re-check.
    fn g0_after_store(scheme: Scheme, line: u16, byte: u8) -> Readback {
        let mut raw: [u8; 31] = core::array::from_fn(|n| encode(scheme.line_level(n as u16), 2));
        raw[usize::from(line)] = stored(through_enum(byte), 2);
        Readback::from_raw_for(encode(scheme.systick, 2), raw.into_iter(), 2, scheme)
    }

    #[test]
    fn g0_can_image_lines_after_driver_start() {
        for scheme in [Scheme::BURST, Scheme::precise_ring(15)] {
            for (name, line) in G0B1_DRIVER_LINES {
                assert_eq!(scheme.line_level(line), HAL, "{name}");
                let b = embassy_stm32_byte(HAL, 2).unwrap_or(0);
                let r = g0_after_store(scheme, line, b);
                assert!(r.ok(), "{name}: {r:?}");
            }
            // The fault seen on the EBB36 (ksk-azro, hwtest 268): the CAN
            // link storing `Priority::P2` on TIM16_FDCAN_IT0 latches
            // detail 22 with SysTick correct.
            let r = g0_after_store(scheme, 21, embassy_stm32_named(HAL));
            assert!(!r.ok());
            assert_eq!(fault_detail(Some(&r)), 22);
        }
    }

    #[test]
    fn h7_named_p2_is_hal() {
        let mut raw = [encode(HAL, 4); 163];
        raw[21] = stored(through_enum(embassy_stm32_named(HAL)), 4);
        assert!(Readback::from_raw(0, raw.into_iter(), 4).ok());
    }

    /// Every priority store in the firmware goes through
    /// `chip::hal_priority()` or the boot scheme's `encode` (module docs,
    /// ksk-azro): a named embassy `Priority::P<n>` is the wrong level on the
    /// G0B1. Checked at the sinks (`set_priority(`, `set_priority_with_cs(`,
    /// `_interrupt_priority`) and for any use of the type name `Priority`
    /// (`use ...::Priority::*`, `Priority as Pr`, `Priority::from(..)`),
    /// outside `chip/mod.rs` (where `hal_priority` is defined). Each such
    /// line must contain `hal_priority()` or be the boot scheme's
    /// `SCB.set_priority(` (its `encode` is on the next line).
    #[cfg(feature = "build")]
    #[test]
    fn priority_stores_go_through_hal_priority() {
        fn scan(p: &std::path::Path, hits: &mut Vec<String>, files: &mut usize) {
            if p.is_dir() {
                for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
                    scan(&e.path(), hits, files);
                }
            } else if p.extension().is_some_and(|x| x == "rs") {
                *files += 1;
                let s = std::fs::read_to_string(p).unwrap_or_default();
                for (i, l) in s.lines().enumerate() {
                    let code = l.split("//").next().unwrap_or("");
                    if p.ends_with("chip/mod.rs") {
                        continue;
                    }
                    let b = code.as_bytes();
                    let word = code.match_indices("Priority").any(|(i, _)| {
                        let before =
                            i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
                        let after = b
                            .get(i + 8)
                            .is_none_or(|c| !(c.is_ascii_alphanumeric() || *c == b'_'));
                        before && after && !code[..i].ends_with("TxBufferMode::")
                    });
                    let sink = [
                        "set_priority(",
                        "set_priority_with_cs(",
                        "_interrupt_priority",
                    ]
                    .iter()
                    .any(|k| code.contains(k));
                    let ok = code.contains("hal_priority()") || code.contains("SCB.set_priority(");
                    if (word || sink) && !ok {
                        hits.push(format!("{}:{}: {l}", p.display(), i + 1));
                    }
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut hits = Vec::new();
        let mut files = 0;
        for c in ["kiseki-fw-stm32", "kiseki-fw-rp"] {
            let d = root.join(c).join("src");
            assert!(d.is_dir(), "{} missing", d.display());
            scan(&d, &mut hits, &mut files);
            scan(&root.join(c).join("build.rs"), &mut hits, &mut files);
        }
        // can_link.rs, main.rs, chip/g0.rs, ... were read.
        assert!(files > 10, "{files} files scanned");
        assert!(
            hits.is_empty(),
            "priority stores not through hal_priority(): {hits:#?}"
        );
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
