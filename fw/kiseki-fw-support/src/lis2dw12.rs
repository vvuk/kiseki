// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ST LIS2DW12 accelerometer over 4-wire SPI: the frames, the register
//! values and the decoding the sampling task (`accel_task`) uses, as its
//! [`AccelChip`] ([`Lis2dw12`]). Pure (no bus, no time); host-tested
//! (`lis2dw12_task_tests` runs the task against a register-level model).
//!
//! Every fact is from the ST LIS2DW12 datasheet **DS11811 Rev 9**
//! (September 2024; `~/proj/kiseki-docs/lis2dw12_datasheet_rev9.pdf`),
//! page given on each item. The values the wire, the simulator and the
//! host share are in [`kiseki_proto::lis2dw12`].
//!
//! The setup: high-performance mode (14-bit, the only mode with 800 and
//! 1600 Hz, Table 10 p. 14), low-noise on, the low-pass path at ODR/2
//! (400 Hz at 1600 Hz, Table 41 p. 41), the FIFO in continuous mode (the
//! newest 32 samples kept, section 5.3.3 p. 24), every interrupt output and
//! function off, I²C off, block data update on, the address incremented in
//! a multiple-byte read (so one 7-byte read takes OUT_X_L..OUT_Z_H, which
//! in FIFO mode is the oldest sample set, section 5.3 p. 23).

use crate::accel_chip::{AccelChip, ENTRY_FRAME, Regs};
use kiseki_proto::{AccelConfig, AccelKind, AccelRange, AccelRate};

/// Register WHO_AM_I, reads [`kiseki_proto::lis2dw12::WHO_AM_I`] (Table 21
/// p. 33; section 8.3 p. 35).
pub const REG_WHO_AM_I: u8 = 0x0F;
/// Register CTRL1: ODR[3:0] bits 7:4, MODE[1:0] bits 3:2, LP_MODE[1:0]
/// bits 1:0 (section 8.4 p. 36). Reset value 0x00: power-down (Table 21
/// p. 33, Table 29 p. 36).
pub const REG_CTRL1: u8 = 0x20;
/// Register CTRL2: BOOT 7, SOFT_RESET 6, (0) 5, CS_PU_DISC 4, BDU 3,
/// IF_ADD_INC 2, I2C_DISABLE 1, SIM 0 (Table 32 p. 37). Reset value 0x04
/// (Table 21 p. 33).
pub const REG_CTRL2: u8 = 0x21;
/// Register CTRL3: self-test, interrupt pad and single-conversion bits
/// (Table 33 p. 38); 0 is every one off (its reset value).
pub const REG_CTRL3: u8 = 0x22;
/// Register CTRL4_INT1_PAD_CTRL: what goes to INT1 (section 8.7 p. 39); 0:
/// nothing (the pins are not used).
pub const REG_CTRL4: u8 = 0x23;
/// Register CTRL5_INT2_PAD_CTRL: what goes to INT2 (section 8.8 p. 40); 0:
/// nothing.
pub const REG_CTRL5: u8 = 0x24;
/// Register CTRL6: BW_FILT[1:0] bits 7:6, FS[1:0] bits 5:4, FDS 3,
/// LOW_NOISE 2, bits 1:0 zero (Table 40 p. 41).
pub const REG_CTRL6: u8 = 0x25;
/// First output register OUT_X_L; OUT_X_L..OUT_Z_H are 0x28..0x2D, X, Y, Z
/// each least significant byte first, two's complement, left justified
/// (Table 21 p. 33; sections 8.12 to 8.17 pp. 43-44).
pub const REG_OUT_X_L: u8 = 0x28;
/// Register FIFO_CTRL: FMode[2:0] bits 7:5, FTH[4:0] bits 4:0 (Table 53
/// p. 44).
pub const REG_FIFO_CTRL: u8 = 0x2E;
/// Register FIFO_SAMPLES: FIFO_FTH 7, FIFO_OVR 6, Diff[5:0] (Table 56
/// p. 45).
pub const REG_FIFO_SAMPLES: u8 = 0x2F;
/// Register CTRL7: DRDY_PULSED, INT2_ON_INT1, INTERRUPTS_ENABLE, the user
/// offset and filter bits (Table 91 p. 55); 0 is every one off.
pub const REG_CTRL7: u8 = 0x3F;

/// First byte, bit 7: read when 1, write when 0 (the RW bit, sent first;
/// section 6.2 p. 29, Figures 13 and 15 pp. 30-31).
pub const SPI_READ: u8 = 0x80;
/// First byte, bits 6:0: the register address (AD6..AD0, section 6.2
/// p. 29). Further bytes in one transaction go to the next addresses while
/// CTRL2 IF_ADD_INC is 1 (p. 29).
pub const SPI_ADDR: u8 = 0x7F;
/// The SPI clock the firmware asks for, Hz: under the chip's 10 MHz maximum
/// ([`SPI_MAX_HZ`]); the same 4 MHz the ADXL345 uses (a 64 MHz bus clock
/// divided by 16).
pub const SPI_HZ: u32 = 4_000_000;
/// The chip's maximum SPI clock, Hz (Table 6 p. 9, `fc(SPC)`, from
/// characterisation).
pub const SPI_MAX_HZ: u32 = 10_000_000;
/// Mode 3: "SPC ... is stopped high when CS is high", data "driven at the
/// falling edge of SPC and ... captured at the rising edge" (section 6.2
/// p. 29): clock idle high, capture on the second edge.
pub const SPI_CPOL_IDLE_HIGH: bool = true;
/// See [`SPI_CPOL_IDLE_HIGH`].
pub const SPI_CPHA_SECOND_EDGE: bool = true;

/// CTRL1 MODE[1:0] = 01: high-performance mode, 14-bit (Table 30 p. 36);
/// LP_MODE[1:0] stays 00 (it selects only among the low-power modes,
/// Table 31 p. 36).
pub const CTRL1_HIGH_PERFORMANCE: u8 = 0b01 << 2;
/// CTRL1 ODR[3:0] for 800 and 1600 Hz in high-performance mode: 0b1000,
/// 0b1001 (Table 29 p. 36).
pub const ODR_800: u8 = 0b1000;
/// See [`ODR_800`].
pub const ODR_1600: u8 = 0b1001;
/// CTRL2: BDU (bit 3: output registers not updated until both bytes are
/// read, p. 37), IF_ADD_INC (bit 2, its reset value), I2C_DISABLE (bit 1:
/// the chip is on SPI only). SIM (bit 0) 0: 4-wire SPI. CS_PU_DISC (bit 4)
/// 0: the CS pull-up stays. SOFT_RESET and BOOT 0. Bit 5 must be 0 (Table
/// 32 note 1).
pub const CTRL2: u8 = 0b0000_1110;
/// CTRL6 LOW_NOISE (bit 2): the lower-noise setting (Table 11 p. 15: 90
/// against 110 µg/√Hz at 200 Hz in high-performance mode). BW_FILT 00:
/// bandwidth ODR/2, 400 Hz at 1600 Hz (Table 41 p. 41); FDS 0: the
/// low-pass path.
pub const CTRL6_LOW_NOISE: u8 = 0b0000_0100;
/// FIFO_CTRL in bypass mode (FMode 000): the FIFO off and emptied ("Bypass
/// mode is also used to reset the FIFO", section 5.3.1 p. 24).
pub const FIFO_CTRL_BYPASS: u8 = 0x00;
/// FIFO_CTRL in continuous mode (FMode 110, bits 7:5): when full, the newest
/// sample overwrites the oldest (Table 55 p. 44; section 5.3.3 p. 24). FTH
/// 0 (no threshold; the FIFO_FTH flag then stays 0, section 5.3 p. 23).
pub const FIFO_CTRL_CONTINUOUS: u8 = 0b110 << 5;
/// FIFO_SAMPLES bits 5:0, Diff: unread samples, 0 to 32 (Table 57 p. 45).
pub const FIFO_DIFF: u8 = 0x3F;
/// FIFO_SAMPLES bit 6, FIFO_OVR: "FIFO is completely filled and at least
/// one sample has been overwritten" (Table 57 p. 45).
pub const FIFO_OVR: u8 = 0x40;
/// Most unread samples (Table 57 p. 45: 100000 = full). A larger count is
/// not the chip (a floating or stuck-high MISO line reads 0xFF: 63).
pub const MAX_ENTRIES: u8 = kiseki_proto::lis2dw12::FIFO_DEPTH;
/// Samples read and dropped after a stream start: on leaving power-down
/// the output settles over 2 samples at 1600 Hz and 1 at 800 Hz in
/// high-performance mode with BW_FILT 00 (Table 13 p. 22), and "the first
/// sample acquired must be discarded" when switching into the FIFO
/// (section 5.3 p. 23). 3 covers both at every rate whether or not they
/// are the same samples (2 ms at 1600 Hz).
pub const START_DISCARD: u8 = 3;

/// Byte that reads register `reg` (one byte follows; more read the next
/// registers).
pub const fn read_cmd(reg: u8) -> u8 {
    SPI_READ | (reg & SPI_ADDR)
}

/// A single-byte register write: the first byte, then the value.
pub const fn write_frame(reg: u8, value: u8) -> [u8; 2] {
    [reg & SPI_ADDR, value]
}

/// The frame that reads one FIFO entry: OUT_X_L..OUT_Z_H in one
/// multiple-byte read (the address increments with IF_ADD_INC; it rolls
/// back to 0x28 after 0x2D, section 5.3 p. 23).
pub const fn entry_frame() -> [u8; ENTRY_FRAME] {
    [read_cmd(REG_OUT_X_L), 0, 0, 0, 0, 0, 0]
}

/// CTRL1 measuring at `rate` (high-performance mode). 3200 Hz has no code:
/// the task refuses that rate before any write ([`AccelKind::has_rate`]);
/// were it asked anyway, 1600 Hz.
pub const fn ctrl1(rate: AccelRate) -> u8 {
    let odr = match rate {
        AccelRate::Hz800 => ODR_800,
        AccelRate::Hz1600 | AccelRate::Hz3200 => ODR_1600,
    };
    (odr << 4) | CTRL1_HIGH_PERFORMANCE
}

/// CTRL6 for `range`: FS[1:0] = 00, 01, 10, 11 for ±2, ±4, ±8, ±16 g
/// (Table 42 p. 41), low-noise on.
pub const fn ctrl6(range: AccelRange) -> u8 {
    let fs = match range {
        AccelRange::G2 => 0,
        AccelRange::G4 => 1,
        AccelRange::G8 => 2,
        AccelRange::G16 => 3,
    };
    (fs << 4) | CTRL6_LOW_NOISE
}

/// The write that ends a stream (and the idle state): CTRL1 = 0,
/// power-down (Table 29 p. 36).
pub const STANDBY: (u8, u8) = (REG_CTRL1, 0);

/// The writes of a configuration, in order: power-down first, the
/// interface, every interrupt and function off, range and filter, FIFO in
/// bypass (empty). The chip stays powered down.
pub fn config_writes(cfg: &AccelConfig) -> [(u8, u8); 8] {
    [
        STANDBY,
        (REG_CTRL2, CTRL2),
        (REG_CTRL3, 0),
        (REG_CTRL4, 0),
        (REG_CTRL5, 0),
        (REG_CTRL7, 0),
        (REG_CTRL6, ctrl6(cfg.range)),
        (REG_FIFO_CTRL, FIFO_CTRL_BYPASS),
    ]
}

/// What a stream start writes after [`config_writes`] (which leaves the
/// FIFO empty): continuous mode, then measuring.
pub fn start_writes(cfg: &AccelConfig) -> [(u8, u8); 2] {
    [
        (REG_FIFO_CTRL, FIFO_CTRL_CONTINUOUS),
        (REG_CTRL1, ctrl1(cfg.rate)),
    ]
}

/// FIFO_SAMPLES as (entries, overflow), or `None` when it cannot come from
/// the chip (more than 32 unread). Overflow: FIFO_OVR, or a full FIFO
/// (conservative, as for the ADXL345: a full FIFO may lose the next
/// sample). FIFO_FTH (bit 7) is not looked at.
pub const fn fifo(status: u8) -> Option<(u8, bool)> {
    let n = status & FIFO_DIFF;
    if n > MAX_ENTRIES {
        None
    } else {
        Some((n, status & FIFO_OVR != 0 || n >= MAX_ENTRIES))
    }
}

/// The LIS2DW12 as the sampling task's chip.
#[derive(Debug, Clone, Copy)]
pub struct Lis2dw12;

impl AccelChip for Lis2dw12 {
    const KIND: AccelKind = AccelKind::Lis2dw12;
    const NAME: &'static str = "lis2dw12";
    const SPI_HZ: u32 = SPI_HZ;
    const SPI_MAX_HZ: u32 = SPI_MAX_HZ;
    const SPI_CPOL_IDLE_HIGH: bool = SPI_CPOL_IDLE_HIGH;
    const SPI_CPHA_SECOND_EDGE: bool = SPI_CPHA_SECOND_EDGE;
    const ID_REG: u8 = REG_WHO_AM_I;
    const FIFO_STATUS_REG: u8 = REG_FIFO_SAMPLES;
    /// The datasheet states no gap between FIFO reads.
    const FIFO_POP_US: u32 = 0;
    const START_DISCARD: u8 = START_DISCARD;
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
    /// CTRL2 and CTRL6 (CTRL2's reset value differs from the one written).
    fn config_check(cfg: &AccelConfig) -> Regs {
        Regs::of(&[(REG_CTRL2, CTRL2), (REG_CTRL6, ctrl6(cfg.range))])
    }
    fn start_writes(cfg: &AccelConfig) -> Regs {
        Regs::of(&config_writes(cfg)).then(&start_writes(cfg))
    }
    /// CTRL2, CTRL6, CTRL7, FIFO_CTRL, CTRL1.
    fn start_check(cfg: &AccelConfig) -> Regs {
        let [fifo, measure] = start_writes(cfg);
        Regs::of(&[
            (REG_CTRL2, CTRL2),
            (REG_CTRL6, ctrl6(cfg.range)),
            (REG_CTRL7, 0),
            fifo,
            measure,
        ])
    }
    /// CTRL1 and FIFO_CTRL: a chip back in its reset state is powered down
    /// with the FIFO in bypass (Table 21 p. 33).
    fn stall_check(cfg: &AccelConfig) -> Regs {
        let [fifo, measure] = start_writes(cfg);
        Regs::of(&[measure, fifo])
    }
    fn fifo(status: u8) -> Option<(u8, bool)> {
        fifo(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accel_chip::MAX_REGS;

    fn cfg(rate: AccelRate, range: AccelRange) -> AccelConfig {
        AccelConfig {
            accel: 0,
            kind: AccelKind::Lis2dw12,
            rate,
            range,
        }
    }

    #[test]
    fn frames_follow_the_datasheet() {
        // Bit 7 read, bits 6:0 the address; no multiple-byte bit.
        assert_eq!(read_cmd(REG_WHO_AM_I), 0x8F);
        assert_eq!(read_cmd(REG_FIFO_SAMPLES), 0xAF);
        assert_eq!(entry_frame(), [0xA8, 0, 0, 0, 0, 0, 0]);
        assert_eq!(write_frame(REG_CTRL1, 0x94), [0x20, 0x94]);
        for r in 0..=0xFFu8 {
            assert_eq!(write_frame(r, 0)[0] & SPI_READ, 0);
        }
        assert!(SPI_HZ <= SPI_MAX_HZ);
        assert!(SPI_CPOL_IDLE_HIGH && SPI_CPHA_SECOND_EDGE);
    }

    #[test]
    fn configuration_values() {
        assert_eq!(ctrl1(AccelRate::Hz800), 0x84);
        assert_eq!(ctrl1(AccelRate::Hz1600), 0x94);
        assert_eq!(ctrl6(AccelRange::G2), 0x04);
        assert_eq!(ctrl6(AccelRange::G4), 0x14);
        assert_eq!(ctrl6(AccelRange::G8), 0x24);
        assert_eq!(ctrl6(AccelRange::G16), 0x34);
        // CTRL2 bit 5 must be 0; no soft reset, no boot, 4-wire.
        assert_eq!(CTRL2 & 0b1110_0001, 0);
        assert_eq!(FIFO_CTRL_CONTINUOUS, 0xC0);
        let c = cfg(AccelRate::Hz1600, AccelRange::G16);
        assert_eq!(
            config_writes(&c),
            [
                (0x20, 0),
                (0x21, 0x0E),
                (0x22, 0),
                (0x23, 0),
                (0x24, 0),
                (0x3F, 0),
                (0x25, 0x34),
                (0x2E, 0)
            ]
        );
        assert_eq!(start_writes(&c), [(0x2E, 0xC0), (0x20, 0x94)]);
        // The trait's lists: the whole configuration then the start, the
        // read-backs within what was written.
        let w = Lis2dw12::start_writes(&c);
        assert_eq!(w.as_slice().len(), 10);
        assert!(w.as_slice().len() <= MAX_REGS);
        assert!(w.is_complete());
        assert!(Lis2dw12::start_check(&c).is_complete());
        assert!(Lis2dw12::config_check(&c).is_complete());
        assert!(Lis2dw12::config_writes(&c).is_complete());
        assert!(Lis2dw12::stall_check(&c).is_complete());
        assert_eq!(w.as_slice().last(), Some(&(0x20, 0x94)));
        for (r, v) in Lis2dw12::start_check(&c).as_slice() {
            assert_eq!(
                w.as_slice().iter().rfind(|(a, _)| a == r).map(|x| x.1),
                Some(*v)
            );
        }
        for (r, v) in Lis2dw12::config_check(&c).as_slice() {
            let cw = Lis2dw12::config_writes(&c);
            assert_eq!(
                cw.as_slice().iter().rfind(|(a, _)| a == r).map(|x| x.1),
                Some(*v)
            );
        }
        // A chip in its reset state (CTRL1 0, FIFO_CTRL 0) fails the stall check.
        assert!(
            Lis2dw12::stall_check(&c)
                .as_slice()
                .iter()
                .all(|(_, v)| *v != 0)
        );
    }

    #[test]
    fn fifo_samples_decoding() {
        assert_eq!(fifo(0), Some((0, false)));
        assert_eq!(fifo(8), Some((8, false)));
        assert_eq!(fifo(31), Some((31, false)));
        assert_eq!(fifo(32), Some((32, true)));
        assert_eq!(fifo(0x40 | 32), Some((32, true)));
        assert_eq!(fifo(0x80 | 5), Some((5, false)));
        assert_eq!(fifo(33), None);
        assert_eq!(fifo(0xFF), None);
        for b in 0..=0xFFu8 {
            assert!(fifo(b).is_none_or(|(n, _)| n <= 32));
        }
    }
}
