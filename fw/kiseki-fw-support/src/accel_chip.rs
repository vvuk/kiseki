// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the accelerometer sampling task (`accel_task`) needs to know of a
//! chip, as data: its SPI frames, the register writes of a configuration
//! and of a stream start, the registers read back, how its FIFO count reads.
//! Pure (no bus, no time); each chip's module implements [`AccelChip`]
//! (`adxl345`, `lis2dw12`) and is host-tested against its datasheet. The
//! task itself (`accel_task`) is the same for every chip
//! (`docs/resonance-measurement-proposal.md` "As built: slice 5" and
//! "LIS2DW12").

use kiseki_proto::{AccelConfig, AccelError, AccelKind, AccelRate};

/// Most register writes or read-backs of one step.
pub const MAX_REGS: usize = 12;

/// A short list of (register, value) pairs, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Regs {
    regs: [(u8, u8); MAX_REGS],
    len: u8,
    /// A pair did not fit and was left out.
    truncated: bool,
}

impl Regs {
    /// The pairs of `v` (at most [`MAX_REGS`]; any beyond are left out and
    /// [`Regs::is_complete`] is false; every chip module's tests assert it
    /// is true for every list it builds).
    pub fn of(v: &[(u8, u8)]) -> Self {
        let mut r = Self {
            regs: [(0, 0); MAX_REGS],
            len: 0,
            truncated: v.len() > MAX_REGS,
        };
        for (slot, x) in r.regs.iter_mut().zip(v) {
            *slot = *x;
            r.len = r.len.saturating_add(1);
        }
        r
    }

    /// `self` then `more`.
    pub fn then(self, more: &[(u8, u8)]) -> Self {
        let mut r = self;
        for x in more {
            if let Some(slot) = r.regs.get_mut(usize::from(r.len)) {
                *slot = *x;
                r.len = r.len.saturating_add(1);
            } else {
                r.truncated = true;
            }
        }
        r
    }

    /// No pair was left out for want of room.
    pub fn is_complete(&self) -> bool {
        !self.truncated
    }

    /// The pairs.
    pub fn as_slice(&self) -> &[(u8, u8)] {
        self.regs.get(..usize::from(self.len)).unwrap_or(&[])
    }
}

/// Bytes of one FIFO entry read: the first byte and the six data bytes
/// (X, Y, Z, each least significant byte first) of every chip built.
pub const ENTRY_FRAME: usize = 7;

/// Nominal samples between two polls: a quarter of the FIFO, so a poll may
/// be 24 sample periods late before the FIFO is full
/// (`docs/resonance-measurement-proposal.md` 3.3).
pub const POLL_SAMPLES: u32 = 8;

/// The poll period at `rate`, µs: [`POLL_SAMPLES`] nominal sample periods
/// (5 ms at 1600 Hz), as the simulator's task polls.
pub const fn poll_us(rate: AccelRate) -> u32 {
    match rate {
        AccelRate::Hz800 => POLL_SAMPLES * 1_250,
        AccelRate::Hz1600 => POLL_SAMPLES * 625,
        // 312.5 µs a sample: 2 500 µs exactly.
        AccelRate::Hz3200 => POLL_SAMPLES * 625 / 2,
    }
}

/// The SPI clock to ask for on an STM32 SPI clocked at `kernel_hz`: the
/// fastest the baud-rate divider makes (the kernel clock / 2, 4, ... 256;
/// SPI_CR1 BR; on the F1 RM0008 Rev 21, section 25.5.1, pp. 742-743)
/// at or below `at_most` (the chip's [`AccelChip::SPI_HZ`]). An exact
/// divider, so the HAL's rounding (embassy-stm32 0.6.0 `compute_baud_rate`
/// rounds to the nearest divider, and from 36 MHz would give 4.5 MHz for a
/// 4 MHz request) cannot go above it. The slowest divider (256) when even
/// that is too fast, which no STM32 kernel clock up to 1 GHz is for any
/// `at_most` of 4 MHz. 1 for a kernel clock below 2 Hz (never 0).
pub fn spi_clock_at_most(kernel_hz: u32, at_most: u32) -> u32 {
    let mut div: u32 = 2;
    while div < 256 && kernel_hz.checked_div(div).unwrap_or(0) > at_most {
        div = div.wrapping_mul(2);
    }
    kernel_hz.checked_div(div).unwrap_or(0).max(1)
}

/// The result of an id read: no chip when nothing drives MISO (0x00 or
/// 0xFF), another chip for any other value but `want`.
pub fn check_id(id: u8, want: u8) -> Result<(), AccelError> {
    if id == want {
        Ok(())
    } else if id == 0x00 || id == 0xFF {
        Err(AccelError::NoChip)
    } else {
        Err(AccelError::WrongChip(id))
    }
}

/// A chip the sampling task reads. Every item is a datasheet fact or a
/// sequence built from them; the task does the bus work.
pub trait AccelChip {
    /// The kind on the wire ([`AccelConfig::kind`]); a configuration of
    /// another kind is refused ([`AccelError::WrongChip`] with the id read).
    const KIND: AccelKind;
    /// Name for the log.
    const NAME: &'static str;
    /// The SPI clock the firmware asks for, Hz.
    const SPI_HZ: u32;
    /// The chip's maximum SPI clock, Hz.
    const SPI_MAX_HZ: u32;
    /// SPI mode: clock idle high (CPOL 1).
    const SPI_CPOL_IDLE_HIGH: bool;
    /// SPI mode: capture on the second edge (CPHA 1).
    const SPI_CPHA_SECOND_EDGE: bool;
    /// The id register (its value is [`AccelKind::chip_id`] of [`Self::KIND`]).
    const ID_REG: u8;
    /// The register whose read gives the FIFO count ([`Self::fifo`]).
    const FIFO_STATUS_REG: u8;
    /// Least time from the end of an entry read to the next FIFO or FIFO
    /// count read, µs (0: none).
    const FIFO_POP_US: u32;
    /// FIFO entries read after a stream start and not pushed: samples the
    /// chip gives before its output settles.
    const START_DISCARD: u8;
    /// The write that stops measuring (boot, end of a stream).
    const STANDBY: (u8, u8);

    /// The byte that reads register `reg` (one byte follows).
    fn read_cmd(reg: u8) -> u8;
    /// A single-byte register write: the first byte, then the value.
    fn write_frame(reg: u8, value: u8) -> [u8; 2];
    /// The frame that reads (and pops) one FIFO entry.
    fn entry_frame() -> [u8; ENTRY_FRAME];
    /// The writes of a configuration job, in order (the chip left not
    /// measuring, its FIFO empty).
    fn config_writes(cfg: &AccelConfig) -> Regs;
    /// What a configuration job reads back after [`Self::config_writes`]
    /// (a mismatch: the chip did not take the writes, `Bus`).
    fn config_check(cfg: &AccelConfig) -> Regs;
    /// The writes of a stream start: the whole configuration again, then
    /// FIFO and measuring on.
    fn start_writes(cfg: &AccelConfig) -> Regs;
    /// What a stream start reads back (a mismatch: `NotConfigured`).
    fn start_check(cfg: &AccelConfig) -> Regs;
    /// What a chip that delivers too little is checked for (after its id):
    /// one of these not holding is a chip back in its reset state,
    /// `NotConfigured`.
    fn stall_check(cfg: &AccelConfig) -> Regs;
    /// The FIFO count register as (entries, overflow), or `None` when the
    /// byte cannot come from the chip.
    fn fifo(status: u8) -> Option<(u8, bool)>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_past_the_capacity_is_marked_incomplete() {
        let full = [(1u8, 1u8); MAX_REGS];
        assert!(Regs::of(&full).is_complete());
        assert!(!Regs::of(&[(1, 1); MAX_REGS + 1]).is_complete());
        assert!(!Regs::of(&full).then(&[(2, 2)]).is_complete());
        assert!(Regs::of(&[(1, 1)]).then(&[(2, 2)]).is_complete());
    }

    /// The SPI clock never above what is asked, a power-of-two divider of
    /// the kernel clock, and the fastest such: the G0's 64 MHz bus gives
    /// 4 MHz (/16), the F103's 36 MHz APB1 2.25 MHz (/16; /8 would be
    /// 4.5 MHz), its 32 MHz fallback APB1 4 MHz (/8).
    #[test]
    fn the_spi_clock_is_the_fastest_divider_at_or_below_the_target() {
        assert_eq!(spi_clock_at_most(64_000_000, 4_000_000), 4_000_000);
        assert_eq!(spi_clock_at_most(36_000_000, 4_000_000), 2_250_000);
        assert_eq!(spi_clock_at_most(32_000_000, 4_000_000), 4_000_000);
        assert_eq!(spi_clock_at_most(8_000_000, 10_000_000), 4_000_000);
        assert_eq!(spi_clock_at_most(1_000_000_000, 1), 1_000_000_000 / 256);
        assert_eq!(spi_clock_at_most(0, 4_000_000), 1);
        for k in [
            8_000_000u32,
            16_000_000,
            32_000_000,
            36_000_000,
            48_000_000,
            64_000_000,
            72_000_000,
            137_500_000,
        ] {
            for t in [1_000_000u32, 2_000_000, 4_000_000, 5_000_000, 10_000_000] {
                let f = spi_clock_at_most(k, t);
                let div = k / f;
                assert!(
                    f <= t && div.is_power_of_two() && (2..=256).contains(&div),
                    "{k} {t}"
                );
                assert!(div == 2 || k / (div / 2) > t, "{k} {t}: /{} fits", div / 2);
            }
        }
    }
}
