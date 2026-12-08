// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The data bytes of a received classic CAN frame, for every CAN backend
//! of the STM32 firmware (`can_link.rs`).
//!
//! A classic frame's DLC field is 4 bits: 0..=8 is the byte count, and
//! 9..=15 are legal on the wire and also mean 8 bytes (ISO 11898-1; Linux
//! sends them with `cc-len8-dlc`). The FDCAN driver of embassy-stm32 0.6
//! maps 9..=15 to 8 itself, its bxCAN driver does not: its frame keeps
//! the raw DLC as the length, and `Frame::data()` then slices its 8-byte
//! buffer past the end (a panic in device firmware from bus input; review
//! of ksk-ve3r, finding 1). The receive loop therefore never calls
//! `data()`: it takes the 8-byte buffer and the length through
//! [`classic_payload`].

/// Data bytes in a classic frame.
pub const CLASSIC_DATA: usize = 8;

/// The payload of a classic frame whose header says `dlc` (the raw 4-bit
/// field, or any larger value) over the controller's data buffer `raw`:
/// the first `min(dlc, 8)` bytes, never more than `raw` holds.
pub fn classic_payload(dlc: u8, raw: &[u8]) -> &[u8] {
    let n = usize::from(dlc).min(CLASSIC_DATA).min(raw.len());
    raw.get(..n).unwrap_or(&[])
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

    #[test]
    fn length_codes_up_to_8_are_the_byte_count() {
        assert_eq!(classic_payload(0, &RAW), &[] as &[u8]);
        assert_eq!(classic_payload(3, &RAW), &[1, 2, 3]);
        assert_eq!(classic_payload(8, &RAW), &RAW);
    }

    #[test]
    fn length_codes_9_to_15_mean_8_bytes() {
        for dlc in 9..=15 {
            assert_eq!(classic_payload(dlc, &RAW), &RAW, "DLC {dlc}");
        }
        assert_eq!(classic_payload(u8::MAX, &RAW), &RAW);
    }

    #[test]
    fn a_short_buffer_is_never_overrun() {
        assert_eq!(classic_payload(15, &RAW[..5]), &RAW[..5]);
        assert_eq!(classic_payload(8, &[]), &[] as &[u8]);
    }

    /// The receive loop's path for a DLC 15 frame from the bus (the
    /// reviewer's case: `cansend can0 7E0##F...` with `cc-len8-dlc`):
    /// payload, then the link's frame, which the CAN port takes.
    #[test]
    fn a_dlc_15_discovery_frame_becomes_an_8_byte_link_frame() {
        let f = kiseki_link::can::CanFrame::new(0x7E0, classic_payload(15, &RAW))
            .expect("8 bytes fit a classic frame");
        assert_eq!((f.id, f.len), (0x7E0, 8));
        assert_eq!(f.bytes(), &RAW);
        // And the port the firmware runs takes it without fault.
        let mut port = kiseki_fw_core::can_port::CanPort::new(1, 2);
        let _ = port.on_frame(&f, false);
    }
}
