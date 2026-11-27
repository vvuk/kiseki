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
