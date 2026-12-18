// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The bench diagnostic of the STM32F103 single-wire driver bus (firmware
//! feature `driver-bus-probe`, `kiseki-fw-stm32` `driver_bus.rs`): reads of
//! register numbers the TMC2209 does not have, answered by the firmware
//! itself, so `ks-device driver read <motor> <reg>` shows what the bus pin
//! and the USART did without a wire change, a log or a debug probe.
//!
//! * [`LINE_PROBE`] (0x7C): the bus pin's level in each of the pin states
//!   of [`ProbeState`], 20 us after entering it; bit `i` is state `i`,
//!   bits 8..15 the number of states.
//! * [`CAPTURE`] (0x78): the last real transaction: bits 0..7 the bytes
//!   received (saturating), 8..15 the datagram's length, 16..19 the pin
//!   levels of [`level`], bit 20 the receiver started too late, bit 21 the
//!   receiver was started (a read), 24..31 when it started, in us after
//!   the earliest end of the request's stop bit (saturating).
//! * [`CAPTURE_BYTES`] (0x79..0x7B): the first 12 bytes received, four
//!   per register, the first in bits 0..7.

/// The capture's summary register.
pub const CAPTURE: u8 = 0x78;
/// The capture's received bytes, four per register.
pub const CAPTURE_BYTES: [u8; 3] = [0x79, 0x7A, 0x7B];
/// The line probe register.
pub const LINE_PROBE: u8 = 0x7C;
/// Received bytes kept.
pub const CAPTURED: usize = 12;

/// The pin states of the line probe, in the order it takes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ProbeState {
    /// Input, floating (MODE 00, CNF 01).
    Floating,
    /// Input with pull-up (CNF 10, ODR 1).
    PullUp,
    /// Input with pull-down (CNF 10, ODR 0).
    PullDown,
    /// General-purpose push-pull output, high.
    DrivenHigh,
    /// Alternate function push-pull, the USART in normal mode (HDSEL 0,
    /// TE 1), idle.
    AfNormal,
    /// Alternate function push-pull, the USART in half duplex (HDSEL 1,
    /// TE 1), idle.
    AfHalfDuplex,
}

impl ProbeState {
    /// Every state, in order.
    pub const ALL: [Self; 6] = [
        Self::Floating,
        Self::PullUp,
        Self::PullDown,
        Self::DrivenHigh,
        Self::AfNormal,
        Self::AfHalfDuplex,
    ];
}

/// The line probe's answer: bit `i` the level in [`ProbeState::ALL`]`[i]`.
pub fn line_probe_word(levels: &[bool; ProbeState::ALL.len()]) -> u32 {
    let bits = levels
        .iter()
        .enumerate()
        .fold(0u32, |w, (i, &h)| w | (u32::from(h) << i));
    bits | ((ProbeState::ALL.len() as u32) << 8)
}

/// The pin levels the capture records (bits of [`Capture::levels`]).
pub mod level {
    /// Before the pin went to the USART.
    pub const BEFORE_DRIVE: u8 = 1 << 0;
    /// After it went to the USART, before the first byte.
    pub const AFTER_DRIVE: u8 = 1 << 1;
    /// When the transmission was seen complete (TC), before the switch.
    pub const AT_TC: u8 = 1 << 2;
    /// When the receiver started (a read).
    pub const RECEIVER_ON: u8 = 1 << 3;
}

/// What the last transaction did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capture {
    sent_len: u8,
    count: u8,
    bytes: [u8; CAPTURED],
    levels: u8,
    late: bool,
    receiver_at: Option<u8>,
}

impl Capture {
    /// A new transaction of a `sent_len`-byte datagram: the last one's
    /// record is dropped.
    pub fn start(&mut self, sent_len: usize) {
        *self = Self {
            sent_len: u8::try_from(sent_len).unwrap_or(u8::MAX),
            ..Self::default()
        };
    }

    /// The pin read `high` at the moment `bit` (one of [`level`]).
    pub fn level(&mut self, bit: u8, high: bool) {
        if high {
            self.levels |= bit;
        } else {
            self.levels &= !bit;
        }
    }

    /// The receiver started `after_us` after the earliest end of the
    /// request's stop bit; `late`: the read failed for it.
    pub fn receiver(&mut self, after_us: u64, late: bool) {
        self.receiver_at = Some(u8::try_from(after_us).unwrap_or(u8::MAX));
        self.late = late;
    }

    /// Bytes received.
    pub fn received(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if let Some(slot) = self.bytes.get_mut(usize::from(self.count)) {
                *slot = b;
            }
            self.count = self.count.saturating_add(1);
        }
    }

    /// The answer to a read of `reg`, if it is one of the capture's.
    pub fn register(&self, reg: u8) -> Option<u32> {
        if reg == CAPTURE {
            return Some(
                u32::from(self.count)
                    | u32::from(self.sent_len) << 8
                    | u32::from(self.levels & 0x0F) << 16
                    | u32::from(self.late) << 20
                    | u32::from(self.receiver_at.is_some()) << 21
                    | u32::from(self.receiver_at.unwrap_or(0)) << 24,
            );
        }
        let i = CAPTURE_BYTES.iter().position(|&r| r == reg)?;
        let b = self.bytes.as_chunks::<4>().0.get(i)?;
        Some(u32::from_le_bytes(*b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_probe_packs_one_bit_per_state() {
        assert_eq!(line_probe_word(&[false; 6]), 0x0600);
        assert_eq!(
            line_probe_word(&[false, false, false, true, true, false]),
            0x0618
        );
        assert_eq!(line_probe_word(&[true; 6]), 0x063F);
        // The register numbers are ones the TMC2209 does not have (its
        // highest is 0x72, PWM_AUTO) and the device passes (up to 0x7F).
        for r in [CAPTURE, CAPTURE_BYTES[0], CAPTURE_BYTES[2], LINE_PROBE] {
            assert!(r > 0x72 && r <= 0x7F);
        }
    }

    #[test]
    fn a_read_is_captured() {
        let mut c = Capture::default();
        c.start(4);
        c.level(level::BEFORE_DRIVE, true);
        c.level(level::AFTER_DRIVE, true);
        c.level(level::AT_TC, true);
        c.level(level::RECEIVER_ON, false);
        c.receiver(23, false);
        c.received(&[0x05, 0xFF, 0x02, 0, 0, 0, 0x40, 0x9A]);
        assert_eq!(c.register(CAPTURE), Some(0x1727_0408));
        assert_eq!(c.register(0x79), Some(0x0002_FF05));
        assert_eq!(c.register(0x7A), Some(0x9A40_0000));
        assert_eq!(c.register(0x7B), Some(0));
        assert_eq!(c.register(0x7C), None);
        assert_eq!(c.register(0x06), None);
    }

    #[test]
    fn a_new_transaction_drops_the_last_and_counts_saturate() {
        let mut c = Capture::default();
        c.start(8);
        c.receiver(1_000, true);
        c.received(&[1; 300]);
        assert_eq!(c.register(CAPTURE), Some(0xFF30_08FF));
        assert_eq!(c.register(0x7B), Some(0x0101_0101));
        c.start(4);
        assert_eq!(c.register(CAPTURE), Some(0x0400));
        assert_eq!(c.register(0x79), Some(0));
    }
}
