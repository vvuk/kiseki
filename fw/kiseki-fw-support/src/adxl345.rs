// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ADXL345 accelerometer over 4-wire SPI: the frames, the register values
//! and the decoding the sampling task (`accel_task`, for this chip
//! `adxl345_task`) uses, as its [`AccelChip`] ([`Adxl345`]). Pure (no bus,
//! no time); host-tested.
//!
//! Every fact is from the Analog Devices ADXL345 datasheet **Rev. 0**
//! (2009), the only revision at hand (`docs/resonance-measurement-proposal.md`
//! "As built: slice 5" lists what rests on it alone). Register addresses
//! and the values slice 3 already uses live in [`kiseki_proto::adxl345`];
//! the ones only a driver needs are here.

use crate::accel_chip::{AccelChip, Regs};
pub use crate::accel_chip::{ENTRY_FRAME, POLL_SAMPLES, poll_us};
use kiseki_proto::{AccelConfig, AccelError, AccelKind, AccelRange, AccelRate, adxl345 as dev};

/// Register DEVID (Rev. 0, Table 16 p. 14).
pub const REG_DEVID: u8 = 0x00;
/// Register INT_ENABLE: every interrupt output off with 0 (Rev. 0, Table
/// 16 p. 14; "Register 0x2E" p. 17). The INT pins are not used.
pub const REG_INT_ENABLE: u8 = 0x2E;

/// First byte of a transfer, bit 7: read (`R` in Figure 6, `W` in
/// Figure 5, Rev. 0 p. 9). The text does not spell the polarity out; 1 =
/// read is the figures' order (`R/W` in Figure 7) and what a DEVID read
/// checks on hardware (hwtest).
pub const SPI_READ: u8 = 0x80;
/// First byte, bit 6: multiple-byte transfer (`MB`, Rev. 0 p. 8 "SPI",
/// Figures 5 to 7 p. 9): the address increments with every further byte
/// while CS stays low.
pub const SPI_MULTI: u8 = 0x40;
/// First byte, bits 5:0: the register address (Figures 5 to 7, `A5..A0`).
pub const SPI_ADDR: u8 = 0x3F;
/// The SPI clock the firmware asks for, Hz: under the chip's 5 MHz maximum
/// (Rev. 0 Table 9 p. 8, `fSCLK`); a 64 MHz bus clock divided by 16.
pub const SPI_HZ: u32 = 4_000_000;
/// The chip's maximum SPI clock, Hz (Rev. 0 Table 9 p. 8).
pub const SPI_MAX_HZ: u32 = 5_000_000;
/// Clock polarity 1 (idle high) and phase 1 (capture on the second edge):
/// "CPOL = 1 and CPHA = 1" (Rev. 0 p. 8, "SPI"), `embedded_hal` mode 3.
pub const SPI_CPOL_IDLE_HIGH: bool = true;
/// See [`SPI_CPOL_IDLE_HIGH`].
pub const SPI_CPHA_SECOND_EDGE: bool = true;

/// POWER_CTL bit 3, `Measure`: 1 = measurement mode, 0 = standby (Rev. 0
/// p. 16). Every other bit stays 0 (no link, no auto sleep, no sleep).
pub const POWER_CTL_MEASURE: u8 = 0x08;
/// DATA_FORMAT bit 3, `FULL_RES` (Rev. 0 p. 17). Bit 6 `SPI` stays 0
/// (4-wire), bit 5 `INT_INVERT` 0, bit 2 `Justify` 0 (right justified,
/// sign extended), bit 7 `SELF_TEST` 0.
pub const DATA_FORMAT_FULL_RES: u8 = 0x08;
/// FIFO_CTL in bypass mode: bits 7:6 = 0b00 (Rev. 0 Table 19 p. 18);
/// "placing the device into bypass mode clears FIFO" (p. 13).
pub const FIFO_CTL_BYPASS: u8 = 0x00;
/// FIFO_CTL in stream mode (bits 7:6 = 0b10, Rev. 0 Table 19 p. 18), the
/// samples bits 0 (a watermark only; not used).
pub const FIFO_CTL_STREAM: u8 = 0x80;
/// FIFO_STATUS bits 5:0, `Entries` (Rev. 0 p. 18).
pub const FIFO_STATUS_ENTRIES: u8 = 0x3F;
/// FIFO_STATUS bit 6: always 0 (Rev. 0 p. 18). Read as 1 it is not the
/// chip answering (a floating or stuck-high MISO line reads 0xFF).
pub const FIFO_STATUS_ZERO: u8 = 0x40;
/// Most entries readable at once: 32 in the FIFO and one in the output
/// filter (Rev. 0 p. 18, "Entries Bits"). A larger count is not the chip.
pub const MAX_ENTRIES: u8 = 33;
/// The FIFO is full at this count: stream mode then overwrites the oldest
/// entry, the `Overrun` bit is set "when FIFO is filled" (Rev. 0 p. 12).
pub const FULL_ENTRIES: u8 = dev::FIFO_DEPTH;
/// Least time from the end of reading the data registers (CS high) to the
/// next read of the FIFO or of FIFO_STATUS, µs (Rev. 0 p. 13: "at least
/// 5 µs"; above 1.6 MHz CS must be deasserted to make it up). The task
/// waits one µs more, since the timer counts whole µs.
pub const FIFO_POP_US: u32 = 5;

/// Byte that reads register `reg` (one byte follows).
pub const fn read_cmd(reg: u8) -> u8 {
    SPI_READ | (reg & SPI_ADDR)
}

/// Byte that reads from register `reg` on in one multiple-byte transfer.
pub const fn read_multi_cmd(reg: u8) -> u8 {
    SPI_READ | SPI_MULTI | (reg & SPI_ADDR)
}

/// A single-byte register write: the first byte, then the value.
pub const fn write_frame(reg: u8, value: u8) -> [u8; 2] {
    [reg & SPI_ADDR, value]
}

/// The frame that reads one FIFO entry: DATAX0..DATAZ1 in one
/// multiple-byte read, which pops one entry (Rev. 0 p. 13, "Retrieving Data
/// from FIFO": a single-byte read loses the rest of the entry).
pub const fn entry_frame() -> [u8; ENTRY_FRAME] {
    [read_multi_cmd(dev::REG_DATAX0), 0, 0, 0, 0, 0, 0]
}

/// BW_RATE for `rate`: the rate code ([`kiseki_proto::adxl345::RATE_CODES`]),
/// `LOW_POWER` (bit 4) off.
pub fn bw_rate(rate: AccelRate) -> u8 {
    let hz = rate.hz();
    dev::RATE_CODES
        .iter()
        .find(|(r, _)| *r == hz)
        .map_or(0x0F, |(_, c)| *c)
}

/// DATA_FORMAT for `range`: full resolution, 4-wire SPI, right justified,
/// range bits 1:0 (Rev. 0 Table 18 p. 17).
pub const fn data_format(range: AccelRange) -> u8 {
    let bits = match range {
        AccelRange::G2 => 0,
        AccelRange::G4 => 1,
        AccelRange::G8 => 2,
        AccelRange::G16 => 3,
    };
    DATA_FORMAT_FULL_RES | bits
}

/// The writes of a configuration, in order: standby first (configure in
/// standby, Rev. 0 p. 6 "Power Sequencing"), interrupt outputs off, rate,
/// format, FIFO in bypass (empty). The chip stays in standby. A stream
/// start writes these again, then [`START_WRITES`].
pub fn config_writes(cfg: &AccelConfig) -> [(u8, u8); 5] {
    [
        (dev::REG_POWER_CTL, 0),
        (REG_INT_ENABLE, 0),
        (dev::REG_BW_RATE, bw_rate(cfg.rate)),
        (dev::REG_DATA_FORMAT, data_format(cfg.range)),
        (dev::REG_FIFO_CTL, FIFO_CTL_BYPASS),
    ]
}

/// What a stream start writes after [`config_writes`] (which leaves the
/// FIFO empty): stream mode, measurement mode. The first samples follow the
/// turn-on time, about `1/rate + 1.1 ms` (Rev. 0 Table 1 note 5, p. 3).
pub const START_WRITES: [(u8, u8); 2] = [
    (dev::REG_FIFO_CTL, FIFO_CTL_STREAM),
    (dev::REG_POWER_CTL, POWER_CTL_MEASURE),
];

/// The write that ends a stream (and the idle state): standby, where
/// "no measurements are made" (Rev. 0 p. 7).
pub const STANDBY: (u8, u8) = (dev::REG_POWER_CTL, 0);

/// The configuration's result for a DEVID read of `id`: no chip when
/// nothing drives MISO (0x00 or 0xFF), another chip for any other value
/// but 0xE5.
pub fn check_devid(id: u8) -> Result<(), AccelError> {
    crate::accel_chip::check_id(id, dev::DEVID)
}

/// The FIFO_STATUS byte as entries, or `None` when it cannot come from the
/// chip (bit 6 set, or more than [`MAX_ENTRIES`]).
pub const fn fifo_entries(status: u8) -> Option<u8> {
    let n = status & FIFO_STATUS_ENTRIES;
    if status & FIFO_STATUS_ZERO != 0 || n > MAX_ENTRIES {
        None
    } else {
        Some(n)
    }
}

/// The ADXL345 as the sampling task's chip.
#[derive(Debug, Clone, Copy)]
pub struct Adxl345;

impl AccelChip for Adxl345 {
    const KIND: AccelKind = AccelKind::Adxl345;
    const NAME: &'static str = "adxl345";
    const SPI_HZ: u32 = SPI_HZ;
    const SPI_MAX_HZ: u32 = SPI_MAX_HZ;
    const SPI_CPOL_IDLE_HIGH: bool = SPI_CPOL_IDLE_HIGH;
    const SPI_CPHA_SECOND_EDGE: bool = SPI_CPHA_SECOND_EDGE;
    const ID_REG: u8 = REG_DEVID;
    const FIFO_STATUS_REG: u8 = dev::REG_FIFO_STATUS;
    const FIFO_POP_US: u32 = FIFO_POP_US;
    const START_DISCARD: u8 = 0;
    const STANDBY: (u8, u8) = STANDBY;

    fn read_cmd(reg: u8) -> u8 {
        read_cmd(reg)
    }
    fn write_frame(reg: u8, value: u8) -> [u8; 2] {
        write_frame(reg, value)
    }
    fn entry_frame() -> [u8; ENTRY_FRAME] {
        entry_frame()
    }
    fn config_writes(cfg: &AccelConfig) -> Regs {
        Regs::of(&config_writes(cfg))
    }
    /// BW_RATE and DATA_FORMAT.
    fn config_check(cfg: &AccelConfig) -> Regs {
        let [_, _, rate, format, _] = config_writes(cfg);
        Regs::of(&[rate, format])
    }
    fn start_writes(cfg: &AccelConfig) -> Regs {
        Regs::of(&config_writes(cfg)).then(&START_WRITES)
    }
    /// INT_ENABLE, BW_RATE, DATA_FORMAT, FIFO_CTL, POWER_CTL.
    fn start_check(cfg: &AccelConfig) -> Regs {
        let [_, int, rate, format, _] = config_writes(cfg);
        let [fifo, power] = START_WRITES;
        Regs::of(&[int, rate, format, fifo, power])
    }
    /// POWER_CTL and BW_RATE: a chip that lost power and came back in its
    /// reset state (standby, 100 Hz).
    fn stall_check(cfg: &AccelConfig) -> Regs {
        let [_, power] = START_WRITES;
        Regs::of(&[power, (dev::REG_BW_RATE, bw_rate(cfg.rate))])
    }
    /// A count of 32 or more (the FIFO full) is an overflow (conservative:
    /// nothing may have been lost yet).
    fn fifo(status: u8) -> Option<(u8, bool)> {
        fifo_entries(status).map(|n| (n, n >= FULL_ENTRIES))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_proto::AccelKind;

    #[test]
    fn every_list_fits_the_regs_capacity() {
        let c = cfg(AccelRate::Hz1600, AccelRange::G16);
        assert!(Adxl345::config_writes(&c).is_complete());
        assert!(Adxl345::config_check(&c).is_complete());
        assert!(Adxl345::start_writes(&c).is_complete());
        assert!(Adxl345::start_check(&c).is_complete());
        assert!(Adxl345::stall_check(&c).is_complete());
    }

    fn cfg(rate: AccelRate, range: AccelRange) -> AccelConfig {
        AccelConfig {
            accel: 0,
            kind: AccelKind::Adxl345,
            rate,
            range,
        }
    }

    #[test]
    fn frames_follow_the_datasheet() {
        // Bit 7 read, bit 6 multiple-byte, bits 5:0 the address.
        assert_eq!(read_cmd(REG_DEVID), 0x80);
        assert_eq!(read_cmd(dev::REG_FIFO_STATUS), 0xB9);
        assert_eq!(entry_frame()[0], 0xF2);
        assert_eq!(write_frame(dev::REG_POWER_CTL, 0x08), [0x2D, 0x08]);
        // A write never sets the read or multiple-byte bit.
        for r in 0..=0xFFu8 {
            assert_eq!(write_frame(r, 0)[0] & (SPI_READ | SPI_MULTI), 0);
        }
        assert!(SPI_HZ <= SPI_MAX_HZ);
        assert!(SPI_CPOL_IDLE_HIGH && SPI_CPHA_SECOND_EDGE);
    }

    #[test]
    fn configuration_values() {
        assert_eq!(bw_rate(AccelRate::Hz800), 0x0D);
        assert_eq!(bw_rate(AccelRate::Hz1600), 0x0E);
        assert_eq!(bw_rate(AccelRate::Hz3200), 0x0F);
        assert_eq!(data_format(AccelRange::G2), 0x08);
        assert_eq!(data_format(AccelRange::G4), 0x09);
        assert_eq!(data_format(AccelRange::G8), 0x0A);
        assert_eq!(data_format(AccelRange::G16), 0x0B);
        let w = config_writes(&cfg(AccelRate::Hz1600, AccelRange::G16));
        assert_eq!(
            w,
            [(0x2D, 0), (0x2E, 0), (0x2C, 0x0E), (0x31, 0x0B), (0x38, 0)]
        );
        assert_eq!(START_WRITES, [(0x38, 0x80), (0x2D, 0x08)]);
        assert_eq!(poll_us(AccelRate::Hz800), 10_000);
        assert_eq!(poll_us(AccelRate::Hz1600), 5_000);
        assert_eq!(poll_us(AccelRate::Hz3200), 2_500);
    }

    #[test]
    fn devid_and_status_decoding() {
        assert_eq!(check_devid(0xE5), Ok(()));
        assert_eq!(check_devid(0x00), Err(AccelError::NoChip));
        assert_eq!(check_devid(0xFF), Err(AccelError::NoChip));
        assert_eq!(check_devid(0x12), Err(AccelError::WrongChip(0x12)));
        assert_eq!(fifo_entries(0), Some(0));
        assert_eq!(fifo_entries(32), Some(32));
        assert_eq!(fifo_entries(33), Some(33));
        assert_eq!(fifo_entries(0x80 | 5), Some(5));
        assert_eq!(fifo_entries(34), None);
        assert_eq!(fifo_entries(0xFF), None);
        assert_eq!(fifo_entries(0x40), None);
        for b in 0..=0xFFu8 {
            assert!(fifo_entries(b).is_none_or(|n| n <= MAX_ENTRIES));
        }
    }
}
