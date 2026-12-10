// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reboot-to-bootloader rules (no_std, host-testable).
//!
//! * The Katapult bootloader-request convention as an interface fact (see
//!   `docs/katapult-interface.md`): a 64-bit request value left in the last
//!   8 bytes of RAM across a system reset.
//! * The USB CDC-ACM "1200-baud touch": the host opens the port, sets the line
//!   coding to [`TOUCH_BAUD`] and closes it (DTR drops). Only that falling DTR
//!   edge while the line coding is 1200 baud asks for the bootloader, so an
//!   ordinary session (any other baud rate, or a 1200-baud port that stays
//!   open) never triggers it.

/// Line coding that marks a bootloader request.
pub const TOUCH_BAUD: u32 = 1200;

/// Katapult's "stay in the bootloader" request value (64 bit).
pub const KATAPULT_REQUEST: u64 = 0x5984_E3FA_6CA1_589B;

/// Bytes at the top of RAM that Katapult reads the request from.
pub const KATAPULT_SLOT_BYTES: u32 = 8;

/// The request as the two little-endian 32-bit words in address order
/// (Cortex-M is little-endian): low word at the slot address, high word 4
/// bytes above.
pub const fn katapult_request_words() -> [u32; 2] {
    [KATAPULT_REQUEST as u32, (KATAPULT_REQUEST >> 32) as u32]
}

/// Address of the request slot for RAM at `origin` of `len` bytes: the last
/// 8 bytes. `None` if RAM is too small or the end would overflow.
pub const fn katapult_slot_addr(origin: u32, len: u32) -> Option<u32> {
    match origin.checked_add(len) {
        Some(end) if len >= KATAPULT_SLOT_BYTES => end.checked_sub(KATAPULT_SLOT_BYTES),
        _ => None,
    }
}

/// A Katapult image's RAM ([`katapult_layout`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KatapultLayout {
    /// Start of the region `.data`, `.bss` and the rest link into (the
    /// linker's `RAM`).
    pub ram_origin: u32,
    /// Its length in bytes.
    pub ram_len: u32,
    /// The request slot's address (8 bytes).
    pub slot: u32,
    /// The stack on its own below the slot, as (lowest address, top =
    /// `slot`), when the application's RAM is above the slot; `None`: the
    /// stack at the end of `RAM` as usual.
    pub stack: Option<(u32, u32)>,
}

/// A Katapult image's RAM: the region the application links into, the
/// request slot and where the stack goes, for a part with `part_len` bytes
/// of RAM at `origin` whose Katapult build was configured with
/// `katapult_len` bytes there (the slot is the last 8 bytes of Katapult's
/// RAM, `docs/katapult-interface.md`).
///
/// * Katapult sized for the whole RAM (every chip with a build row): the RAM
///   less its last 8 bytes, the slot above it, the stack at the top of
///   that RAM (cortex-m-rt's default). No stack region. (Where
///   [`crate::chip::stack_below_statics`] says so, the F103, `build.rs`
///   then puts the stack at the bottom of that RAM instead, K-618.)
/// * Katapult sized for less (its STM32F103 build: 20 KiB on every F103
///   but the x6, while an F103xE has 64; no xE has a build row since the
///   toolhead read as an xB, K-549): both parts are used when the part
///   above Katapult's RAM is the larger (ksk-151w, user 2026-12-08): the
///   application's RAM (`.data`, `.bss`) from the end of Katapult's RAM to
///   the end of the part, and the stack below the slot, from the slot down
///   to `origin`, so a stack overflow runs off the bottom of the SRAM
///   instead of over the statics. Otherwise (a part not larger than twice
///   Katapult's RAM) the part below the slot with the stack at its top, as
///   for the whole RAM.
///
/// `None` if Katapult's RAM is larger than the part's, too small for the
/// slot, or an address would overflow.
pub const fn katapult_layout(
    origin: u32,
    part_len: u32,
    katapult_len: u32,
) -> Option<KatapultLayout> {
    if katapult_len > part_len {
        return None;
    }
    let Some(slot) = katapult_slot_addr(origin, katapult_len) else {
        return None;
    };
    // Neither saturates: `slot` exists, so katapult_len >= 8, and
    // katapult_len <= part_len.
    let below = katapult_len.saturating_sub(KATAPULT_SLOT_BYTES);
    let above = part_len.saturating_sub(katapult_len);
    if above > below {
        match slot.checked_add(KATAPULT_SLOT_BYTES) {
            Some(start) => Some(KatapultLayout {
                ram_origin: start,
                ram_len: above,
                slot,
                // `below` > 0 is not guaranteed (Katapult's RAM of exactly
                // 8 bytes): no stack region then.
                stack: if below > 0 {
                    Some((origin, slot))
                } else {
                    None
                },
            }),
            None => None,
        }
    } else {
        Some(KatapultLayout {
            ram_origin: origin,
            ram_len: below,
            slot,
            stack: None,
        })
    }
}

/// What a control-line change means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineEvent {
    /// DTR changed: a host session opened or closed the port.
    pub session_changed: bool,
    /// The host asked for the bootloader (DTR fell while at 1200 baud).
    pub bootloader_request: bool,
}

/// Tracks DTR across CDC-ACM control changes.
#[derive(Clone, Copy, Debug, Default)]
pub struct TouchDetector {
    dtr: bool,
}

impl TouchDetector {
    /// No session open.
    pub const fn new() -> Self {
        Self { dtr: false }
    }

    /// USB disconnected or reset: forget DTR. A disconnect is never a request.
    pub fn reset(&mut self) {
        self.dtr = false;
    }

    /// The host changed the line coding (`baud`) and/or DTR (`dtr`).
    pub fn update(&mut self, baud: u32, dtr: bool) -> LineEvent {
        let was = core::mem::replace(&mut self.dtr, dtr);
        LineEvent {
            session_changed: was != dtr,
            bootloader_request: was && !dtr && baud == TOUCH_BAUD,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_little_endian_halves() {
        assert_eq!(katapult_request_words(), [0x6CA1_589B, 0x5984_E3FA]);
        let [lo, hi] = katapult_request_words();
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&lo.to_le_bytes());
        b[4..].copy_from_slice(&hi.to_le_bytes());
        assert_eq!(u64::from_le_bytes(b), KATAPULT_REQUEST);
    }

    #[test]
    fn slot_is_last_8_bytes() {
        // STM32G0B1: 144 KiB at 0x2000_0000.
        assert_eq!(
            katapult_slot_addr(0x2000_0000, 144 * 1024),
            Some(0x2002_3FF8)
        );
        assert_eq!(katapult_slot_addr(0x2000_0000, 4), None);
        assert_eq!(katapult_slot_addr(u32::MAX - 3, 16), None);
    }

    fn l(ram_origin: u32, ram_len: u32, slot: u32, stack: Option<(u32, u32)>) -> KatapultLayout {
        KatapultLayout {
            ram_origin,
            ram_len,
            slot,
            stack,
        }
    }

    #[test]
    fn katapult_for_the_whole_ram_puts_the_slot_at_its_end() {
        // STM32G0B1: unchanged from the slot rule above, the stack at the
        // top of RAM (no stack region).
        assert_eq!(
            katapult_layout(0x2000_0000, 144 * 1024, 144 * 1024),
            Some(l(0x2000_0000, 144 * 1024 - 8, 0x2002_3FF8, None))
        );
    }

    #[test]
    fn a_smaller_katapult_ram_uses_both_sides_of_the_slot() {
        // STM32F103xE (64 KiB) with Katapult's F103 build (20 KiB): the
        // slot at 0x2000_4FF8, .data/.bss in the 44 KiB above it, the
        // stack in the 20 KiB below it (ksk-151w).
        assert_eq!(
            katapult_layout(0x2000_0000, 64 * 1024, 20 * 1024),
            Some(l(
                0x2000_5000,
                44 * 1024,
                0x2000_4FF8,
                Some((0x2000_0000, 0x2000_4FF8))
            ))
        );
        // The stack top is the slot (8-aligned, as cortex-m-rt asserts).
        let k = katapult_layout(0x2000_0000, 64 * 1024, 20 * 1024).unwrap();
        assert_eq!(k.stack.unwrap().1 % 8, 0);
        // The same Katapult on a 20 KiB part (F103C8/CB): the old layout.
        assert_eq!(
            katapult_layout(0x2000_0000, 20 * 1024, 20 * 1024),
            Some(l(0x2000_0000, 20 * 1024 - 8, 0x2000_4FF8, None))
        );
        // A small part above a large Katapult RAM: below wins, no stack region.
        assert_eq!(
            katapult_layout(0x2000_0000, 24 * 1024, 20 * 1024),
            Some(l(0x2000_0000, 20 * 1024 - 8, 0x2000_4FF8, None))
        );
        // Katapult's RAM only the slot: nothing below it for a stack.
        assert_eq!(
            katapult_layout(0x2000_0000, 1024, 8),
            Some(l(0x2000_0008, 1016, 0x2000_0000, None))
        );
    }

    #[test]
    fn impossible_katapult_layouts_are_refused() {
        assert_eq!(katapult_layout(0x2000_0000, 20 * 1024, 64 * 1024), None);
        assert_eq!(katapult_layout(0x2000_0000, 1024, 4), None);
        assert_eq!(katapult_layout(u32::MAX - 15, 16, 16), None);
    }

    #[test]
    fn touch_sequence_requests_bootloader() {
        let mut t = TouchDetector::new();
        // Open (DTR up) at the previous rate, set 1200, close.
        assert!(t.update(115_200, true).session_changed);
        assert!(!t.update(1200, true).bootloader_request);
        let e = t.update(1200, false);
        assert!(e.session_changed && e.bootloader_request);
    }

    #[test]
    fn coalesced_change_still_requests() {
        let mut t = TouchDetector::new();
        t.update(9600, true);
        assert!(t.update(1200, false).bootloader_request);
    }

    #[test]
    fn normal_use_never_requests() {
        let mut t = TouchDetector::new();
        for baud in [9600, 115_200, 250_000] {
            assert!(!t.update(baud, true).bootloader_request);
            assert!(!t.update(baud, false).bootloader_request);
        }
        // 1200 set while closed, or opened at 1200 and kept open.
        assert!(!t.update(1200, false).bootloader_request);
        assert!(!t.update(1200, true).bootloader_request);
        assert!(!t.update(1200, true).bootloader_request);
        // Disconnect forgets DTR: re-enumeration is not a close.
        t.reset();
        assert!(!t.update(1200, false).bootloader_request);
    }
}
