// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The two halves of a device build hash (user decision 2026-12-10, K-622).
//!
//! The 64-bit hash an image reports in identify (`Identity::build_hash`,
//! `DeviceInfo::board_hash`) is one `u64` on the wire. Its upper 32 bits are
//! the **must-match word**, decoded from tables:
//!
//! | bits  | width | field |
//! |-------|-------|-------|
//! | 31-26 | 6 | reserved, 0 |
//! | 25-18 | 8 | board-name hash ([`board_name_hash`], seeded with the CPU code) |
//! | 17-10 | 8 | CPU ([`CPUS`]) |
//! | 9-6   | 4 | variant: STM32 flash size ([`STM32_FLASH_ROWS`]), RP2040 boot2 ([`RP_BOOT2_ROWS`]) |
//! | 5-2   | 4 | bootloader offset ([`BOOTLOADER_ROWS`]) |
//! | 1-0   | 2 | link kind ([`LinkCode`]) |
//!
//! The lower 32 bits are the **config hash**: everything else that shapes
//! the image (the board file, the link's name, the firmware options, the
//! cargo features beyond the chip's, the bench terms), hashed.
//!
//! The codes are a stable table: a code once given is never reused for
//! another meaning (an image built today must decode the same later).

use crate::model::{Bootloader, LinkKind};

/// The reserved bits of the must-match word (must be 0).
pub const RESERVED_MASK: u32 = 0xFC00_0000;

/// One CPU row: code, the name shown, and the board-file `mcu` chip prefix
/// that selects it (case-insensitive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cpu {
    /// Code in bits 17-10; 0 is invalid.
    pub code: u8,
    /// Name shown in messages.
    pub name: &'static str,
    /// Chip-name prefix of a board file's `mcu` (`""`: matches no chip).
    pub prefix: &'static str,
    /// What the variant field means for this CPU.
    pub variant: VariantKind,
}

/// What the variant field of a CPU means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VariantKind {
    /// The flash size the image was linked for ([`STM32_FLASH_ROWS`]).
    Flash,
    /// The external-flash boot setup ([`RP_BOOT2_ROWS`]).
    Boot2,
    /// No variant (0).
    None,
}

/// The CPU table. Codes are stable; the STM32F4 parts have board files and
/// no firmware yet; the RP2350 is reserved (not ported); 255 is the
/// simulator (reserved: a simulated device reports the word of the image
/// it stands in for).
pub const CPUS: &[Cpu] = &[
    Cpu {
        code: 1,
        name: "STM32F103",
        prefix: "STM32F103",
        variant: VariantKind::Flash,
    },
    Cpu {
        code: 2,
        name: "STM32G0B1",
        prefix: "STM32G0B1",
        variant: VariantKind::Flash,
    },
    Cpu {
        code: 3,
        name: "STM32H723",
        prefix: "STM32H723",
        variant: VariantKind::Flash,
    },
    Cpu {
        code: 4,
        name: "STM32H750",
        prefix: "STM32H750",
        variant: VariantKind::Flash,
    },
    Cpu {
        code: 5,
        name: "RP2040",
        prefix: "RP2040",
        variant: VariantKind::Boot2,
    },
    Cpu {
        code: 6,
        name: "RP2350",
        prefix: "RP2350",
        variant: VariantKind::Boot2,
    },
    Cpu {
        code: 7,
        name: "STM32F407",
        prefix: "STM32F407",
        variant: VariantKind::Flash,
    },
    Cpu {
        code: 8,
        name: "STM32F429",
        prefix: "STM32F429",
        variant: VariantKind::Flash,
    },
    Cpu {
        code: 9,
        name: "STM32F446",
        prefix: "STM32F446",
        variant: VariantKind::Flash,
    },
    Cpu {
        code: 10,
        name: "STM32H743",
        prefix: "STM32H743",
        variant: VariantKind::Flash,
    },
    Cpu {
        code: 255,
        name: "simulator",
        prefix: "",
        variant: VariantKind::None,
    },
];

/// The STM32 variant rows: (code, flash KiB the image was linked for).
/// Code 0: a size not in the table (the config hash still holds the exact
/// value). Every image of one CPU links the same RAM today, so RAM is not a
/// row dimension.
pub const STM32_FLASH_ROWS: &[(u8, u32)] = &[
    (1, 64),
    (2, 128),
    (3, 256),
    (4, 384),
    (5, 512),
    (6, 768),
    (7, 1024),
    (8, 1536),
    (9, 2048),
];

/// The RP2040/RP2350 variant rows: (code, the second-stage bootloader the
/// image carries and its flash clock divider). The flash is assumed larger
/// than 1 MB; its size is not encoded. Code 0 is invalid (unknown). Only
/// the boot2 the images use has a row (user decision 2026-12-10); choosing
/// the boot2 (K-623) adds rows.
pub const RP_BOOT2_ROWS: &[(u8, &str)] = &[(1, "GENERIC_03h boot2, flash clock divider 2")];

/// The boot2 row of every RP2040 image today: embassy-rp 0.10's
/// `boot2-generic-03h`, the prebuilt blob of rp2040-boot2 0.3.0, assembled
/// with `PICO_FLASH_SPI_CLKDIV=2` (its `build.rs`; the blob sets the SSI
/// BAUDR to 2). Choosing the boot2 is K-623. Pinned against the firmware's
/// `Cargo.toml` and `Cargo.lock` by a kiseki-board test.
pub const RP2040_IMAGE_BOOT2: u8 = 1;

/// The bootloader-offset rows: (code, offset in bytes). Code 0 is no
/// bootloader; 15 an offset not in the table (the config hash holds it).
pub const BOOTLOADER_ROWS: &[(u8, u32)] = &[
    (0, 0),
    (1, 8 * 1024),
    (2, 16 * 1024),
    (3, 28 * 1024),
    (4, 32 * 1024),
    (5, 64 * 1024),
    (6, 128 * 1024),
];

/// The bootloader code of an offset not in [`BOOTLOADER_ROWS`].
pub const BOOTLOADER_OTHER: u8 = 15;

/// The link kind (bits 1-0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkCode {
    /// USB (CDC-ACM).
    Usb = 0,
    /// CAN.
    Can = 1,
    /// UART.
    Uart = 2,
    /// Simulator (reserved, as CPU 255).
    Sim = 3,
}

impl LinkCode {
    /// The code of a board-file link.
    pub fn of(kind: &LinkKind) -> LinkCode {
        match kind {
            LinkKind::Usb { .. } => LinkCode::Usb,
            LinkKind::Can { .. } => LinkCode::Can,
            LinkKind::Uart(_) => LinkCode::Uart,
            // Nothing is built for it.
            LinkKind::Process => LinkCode::Sim,
        }
    }

    fn from_bits(b: u8) -> LinkCode {
        match b & 3 {
            0 => LinkCode::Usb,
            1 => LinkCode::Can,
            2 => LinkCode::Uart,
            _ => LinkCode::Sim,
        }
    }

    /// Name shown in messages.
    pub fn name(self) -> &'static str {
        match self {
            LinkCode::Usb => "USB",
            LinkCode::Can => "CAN",
            LinkCode::Uart => "UART",
            LinkCode::Sim => "simulated link",
        }
    }
}

/// The CPU row of a board-file chip name (`None`: not in the table).
pub fn cpu_of_chip(chip: &str) -> Option<&'static Cpu> {
    let c = chip.to_ascii_uppercase();
    CPUS.iter()
        .find(|r| !r.prefix.is_empty() && c.starts_with(r.prefix))
}

/// The CPU row of a code.
pub fn cpu_of_code(code: u8) -> Option<&'static Cpu> {
    CPUS.iter().find(|r| r.code == code)
}

/// The 8-bit board-name hash: FNV-1a 32 over the CPU code then the board id,
/// folded to 8 bits. Seeded with the CPU code so two boards that collide on
/// one CPU need not collide on another.
pub fn board_name_hash(cpu: u8, board_id: &str) -> u8 {
    let mut h: u32 = 0x811c_9dc5;
    for b in core::iter::once(cpu).chain(board_id.bytes()) {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    let [a, b, c, d] = h.to_be_bytes();
    a ^ b ^ c ^ d
}

/// The decoded must-match word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word {
    /// Board-name hash.
    pub board: u8,
    /// CPU code.
    pub cpu: u8,
    /// Variant row (4 bits).
    pub variant: u8,
    /// Bootloader-offset row (4 bits).
    pub bootloader: u8,
    /// Link kind.
    pub link: LinkCode,
}

impl Word {
    /// The word of an image for `chip` with `flash_kib` of flash, behind
    /// `bootloader`, on a link of `link` kind, from board `board_id`. A chip
    /// not in [`CPUS`] gives CPU code 0 (the word decodes as invalid: no
    /// image is built for it).
    pub fn new(
        chip: &str,
        flash_kib: u32,
        bootloader: &Bootloader,
        link: LinkCode,
        board_id: &str,
    ) -> Word {
        let cpu = cpu_of_chip(chip);
        let code = cpu.map_or(0, |c| c.code);
        let variant = match cpu.map(|c| c.variant) {
            Some(VariantKind::Flash) => STM32_FLASH_ROWS
                .iter()
                .find(|r| r.1 == flash_kib)
                .map_or(0, |r| r.0),
            Some(VariantKind::Boot2) => RP2040_IMAGE_BOOT2,
            Some(VariantKind::None) | None => 0,
        };
        let offset = match bootloader {
            Bootloader::None => 0,
            Bootloader::Kind { offset, .. } => *offset,
        };
        let bl = BOOTLOADER_ROWS
            .iter()
            .find(|r| r.1 == offset)
            .map_or(BOOTLOADER_OTHER, |r| r.0);
        Word {
            board: board_name_hash(code, board_id),
            cpu: code,
            variant,
            bootloader: bl,
            link,
        }
    }

    /// The 32-bit encoding.
    pub fn encode(self) -> u32 {
        (u32::from(self.board) << 18)
            | (u32::from(self.cpu) << 10)
            | (u32::from(self.variant & 0xF) << 6)
            | (u32::from(self.bootloader & 0xF) << 2)
            | self.link as u32
    }

    /// Decodes the upper half of a build hash; `None` for an old-format
    /// value (reserved bits set, or a CPU code not in [`CPUS`]).
    pub fn decode(hash: u64) -> Option<Word> {
        // The upper half of a u64 fits u32.
        let w = (hash >> 32) as u32;
        if w & RESERVED_MASK != 0 {
            return None;
        }
        let cpu = ((w >> 10) & 0xFF) as u8;
        cpu_of_code(cpu)?;
        Some(Word {
            board: ((w >> 18) & 0xFF) as u8,
            cpu,
            variant: ((w >> 6) & 0xF) as u8,
            bootloader: ((w >> 2) & 0xF) as u8,
            link: LinkCode::from_bits((w & 3) as u8),
        })
    }

    /// The board ids among `known` whose name hash on this CPU is this
    /// word's.
    pub fn board_candidates<'a>(&self, known: &'a [String]) -> Vec<&'a str> {
        known
            .iter()
            .filter(|id| board_name_hash(self.cpu, id) == self.board)
            .map(String::as_str)
            .collect()
    }

    /// The word in words: `STM32G0B1 (512 KiB flash), no bootloader, USB,
    /// board btt-skr-mini-e3-v3.0`. `board` names the board when the caller
    /// knows it (the config's); otherwise the board is looked up among
    /// `known` board ids ("probably X") or shown as its hash.
    pub fn describe(&self, board: Option<&str>, known: &[String]) -> String {
        let cpu = cpu_of_code(self.cpu);
        let name = cpu.map_or("an unknown CPU", |c| c.name);
        let variant = match cpu.map(|c| c.variant) {
            Some(VariantKind::Flash) => STM32_FLASH_ROWS
                .iter()
                .find(|r| r.0 == self.variant)
                .map_or_else(
                    || " (a flash size not in the table)".to_string(),
                    |r| format!(" ({} KiB flash)", r.1),
                ),
            Some(VariantKind::Boot2) => RP_BOOT2_ROWS
                .iter()
                .find(|r| r.0 == self.variant)
                .map_or_else(
                    || format!(" (boot2 row {})", self.variant),
                    |r| format!(" ({})", r.1),
                ),
            _ => String::new(),
        };
        let bl = match BOOTLOADER_ROWS.iter().find(|r| r.0 == self.bootloader) {
            Some((0, _)) => "no bootloader".to_string(),
            Some((_, off)) => format!("bootloader at {} KiB", off / 1024),
            None => "bootloader at an offset not in the table".to_string(),
        };
        let board = match board {
            Some(b) => format!("board {b}"),
            None => match self.board_candidates(known).as_slice() {
                [] if known.is_empty() => format!("board hash {:#04x}", self.board),
                [] => format!("board hash {:#04x} (no known board file)", self.board),
                [one] => format!("board probably {one}"),
                many => format!("board probably one of {}", many.join(", ")),
            },
        };
        format!("{name}{variant}, {bl}, {}, {board}", self.link.name())
    }
}

/// The lower half of a build hash.
pub fn config_hash(hash: u64) -> u32 {
    // Truncation intended: the lower half.
    hash as u32
}

/// `word` and `config` joined into a build hash.
pub fn join(word: u32, config: u32) -> u64 {
    (u64::from(word) << 32) | u64::from(config)
}

/// How two build hashes differ, in the tiers the checks act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difference {
    /// The same hash.
    None,
    /// Only the config hash differs.
    Config,
    /// The link kind differs (and perhaps the config hash).
    LinkKind,
    /// The CPU, variant, bootloader offset or board-name hash differs.
    Hardware,
    /// One of them is not in this format (an older firmware's hash).
    OldFormat,
}

/// The tier of the difference between `want` and `got`.
pub fn difference(want: u64, got: u64) -> Difference {
    if want == got {
        return Difference::None;
    }
    let (Some(w), Some(g)) = (Word::decode(want), Word::decode(got)) else {
        return Difference::OldFormat;
    };
    if (w.cpu, w.variant, w.bootloader, w.board) != (g.cpu, g.variant, g.bootloader, g.board) {
        Difference::Hardware
    } else if w.link != g.link {
        Difference::LinkKind
    } else {
        Difference::Config
    }
}

/// The difference between `want` (`want_label`, as "the config's build is";
/// its board, when known, is `want_board`) and `got` (`got_label`, as "the
/// device runs") in words. `known`: board ids to look a board-name hash up
/// among.
pub fn explain(
    want: u64,
    want_label: &str,
    want_board: Option<&str>,
    got: u64,
    got_label: &str,
    known: &[String],
) -> String {
    match (Word::decode(want), Word::decode(got)) {
        (_, None) => format!(
            "{got_label} an image built by an older firmware (build hash {got:#018x}, not in the \
             current format); reflash"
        ),
        (None, Some(_)) => format!(
            "{want_label} {want:#018x}, a build hash not in the current format (an older build \
             tool?)"
        ),
        (Some(w), Some(g)) if w == g => format!(
            "the CPU, flash, bootloader, board and link match and the config hash differs \
             ({:#010x} against {:#010x}): other firmware options, board-file contents, link \
             name, cargo features or bench options",
            config_hash(want),
            config_hash(got)
        ),
        (Some(w), Some(g)) => {
            let mut fields = Vec::new();
            if w.cpu != g.cpu {
                fields.push("CPU");
            }
            if w.variant != g.variant {
                fields.push(match cpu_of_code(w.cpu).map(|c| c.variant) {
                    Some(VariantKind::Boot2) => "boot2",
                    _ => "flash size",
                });
            }
            if w.bootloader != g.bootloader {
                fields.push("bootloader");
            }
            if w.board != g.board {
                fields.push("board");
            }
            if w.link != g.link {
                fields.push("link kind");
            }
            let got_board = (w.cpu == g.cpu && w.board == g.board)
                .then_some(want_board)
                .flatten();
            format!(
                "the {} differ{}: {want_label} {}; {got_label} {}",
                fields.join(", "),
                if fields.len() == 1 { "s" } else { "" },
                w.describe(want_board, known),
                g.describe(got_board, known)
            )
        }
    }
}

/// The board ids (`<id>.board.kdl` stems) in the directories of a board
/// search path, for [`Word::describe`]'s lookup; unreadable directories
/// are skipped.
pub fn known_board_ids(dirs: &[std::path::PathBuf]) -> Vec<String> {
    let mut v = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else {
            continue;
        };
        for e in rd.flatten() {
            if let Ok(n) = e.file_name().into_string()
                && let Some(id) = n.strip_suffix(crate::FILE_SUFFIX)
            {
                v.push(id.to_string());
            }
        }
    }
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bl(off: u32) -> Bootloader {
        if off == 0 {
            Bootloader::None
        } else {
            Bootloader::Kind {
                kind: "katapult".into(),
                offset: off,
            }
        }
    }

    #[test]
    fn encode_decode_round_trip() {
        let w = Word::new("STM32F103CB", 128, &bl(0x7000), LinkCode::Can, "x");
        assert_eq!(w.cpu, 1);
        assert_eq!(w.variant, 2);
        assert_eq!(w.bootloader, 3);
        let h = join(w.encode(), 0xdead_beef);
        assert_eq!(h >> 58, 0, "reserved bits zero");
        assert_eq!(Word::decode(h), Some(w));
        assert_eq!(config_hash(h), 0xdead_beef);
    }

    #[test]
    fn old_format_is_refused() {
        assert_eq!(Word::decode(0x8000_0000_0000_0000), None);
        // CPU code 0 and an unassigned code.
        assert_eq!(Word::decode(0), None);
        assert_eq!(Word::decode(u64::from(200u32 << 10) << 32), None);
        assert_eq!(difference(1, 2), Difference::OldFormat);
        let w = Word::new("RP2040", 2048, &bl(0), LinkCode::Usb, "b");
        let e = explain(
            join(w.encode(), 1),
            "want",
            Some("b"),
            7,
            "the device runs",
            &[],
        );
        assert!(e.contains("older firmware"), "{e}");
    }

    #[test]
    fn tiers() {
        let a = Word::new("STM32G0B1RE", 512, &bl(0x2000), LinkCode::Usb, "skr");
        let h = |w: Word, c| join(w.encode(), c);
        assert_eq!(difference(h(a, 1), h(a, 1)), Difference::None);
        assert_eq!(difference(h(a, 1), h(a, 2)), Difference::Config);
        let can = Word {
            link: LinkCode::Can,
            ..a
        };
        assert_eq!(difference(h(a, 1), h(can, 1)), Difference::LinkKind);
        for other in [
            Word::new("STM32H750VB", 512, &bl(0x2000), LinkCode::Usb, "skr"),
            Word::new("STM32G0B1RE", 256, &bl(0x2000), LinkCode::Usb, "skr"),
            Word::new("STM32G0B1RE", 512, &bl(0), LinkCode::Usb, "skr"),
            Word::new("STM32G0B1RE", 512, &bl(0x2000), LinkCode::Usb, "ebb"),
            Word::new("STM32G0B1RE", 512, &bl(0), LinkCode::Can, "skr"),
        ] {
            assert_eq!(difference(h(a, 1), h(other, 1)), Difference::Hardware);
        }
    }

    #[test]
    fn messages_decode_the_word() {
        let want = Word::new("STM32F103RE", 512, &bl(0x2000), LinkCode::Usb, "mine");
        let got = Word::new("STM32H750VB", 128, &bl(0), LinkCode::Can, "other");
        let known = vec!["other".to_string()];
        let e = explain(
            join(want.encode(), 1),
            "the config's build is",
            Some("mine"),
            join(got.encode(), 1),
            "the device runs",
            &known,
        );
        assert_eq!(
            e,
            "the CPU, flash size, bootloader, board, link kind differ: the config's build is \
             STM32F103 (512 KiB flash), bootloader at 8 KiB, USB, board mine; the device runs STM32H750 (128 KiB \
             flash), no bootloader, CAN, board probably other"
        );
        let rp = Word::new("RP2040", 2048, &bl(0), LinkCode::Usb, "eddy");
        assert_eq!(
            rp.describe(Some("eddy"), &[]),
            "RP2040 (GENERIC_03h boot2, flash clock divider 2), no bootloader, USB, board eddy"
        );
        let c = explain(
            join(rp.encode(), 1),
            "want",
            Some("eddy"),
            join(rp.encode(), 2),
            "the device runs",
            &[],
        );
        assert!(c.contains("config hash differs"), "{c}");
    }

    #[test]
    fn tables_have_unique_codes() {
        let mut c: Vec<u8> = CPUS.iter().map(|r| r.code).collect();
        c.sort_unstable();
        c.dedup();
        assert_eq!(c.len(), CPUS.len());
        assert!(!c.contains(&0));
        for rows in [
            STM32_FLASH_ROWS.iter().map(|r| r.0).collect::<Vec<_>>(),
            RP_BOOT2_ROWS.iter().map(|r| r.0).collect(),
            BOOTLOADER_ROWS.iter().map(|r| r.0).collect(),
        ] {
            let mut s = rows.clone();
            s.sort_unstable();
            s.dedup();
            assert_eq!(s.len(), rows.len());
            assert!(rows.iter().all(|r| *r < 16));
        }
        assert!(!BOOTLOADER_ROWS.iter().any(|r| r.0 == BOOTLOADER_OTHER));
    }
}
