// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! LDC1612 register logic and the sampling policy (HAL-independent,
//! host-tested; `docs/eddy-probe.md`). The generic I2C bus parts (timing,
//! bus matching, health, recovery, frames) are in [`crate::i2c`].
//!
//! Written from TI's LDC1612/LDC1614 datasheet SNOSCY9A; every register
//! fact cites its section, table or figure there. The board code does the
//! bus transfers; this module says which registers to write and read, what
//! a STATUS word means and how to combine DATA.

use kiseki_proto::{
    EddyProbeChipId, EddyProbeClock, EddyProbeConfig, EddyProbeError, EddyProbeReading,
};

/// Register addresses (register map, Fig. 14). Per-channel registers take
/// the channel (0 or 1) as an offset.
pub mod reg {
    /// `DATAx_MSB`: 0x00 (ch 0), 0x02 (ch 1).
    pub const fn data_msb(ch: u8) -> u8 {
        (ch & 1) << 1
    }
    /// `DATAx_LSB`: 0x01, 0x03.
    pub const fn data_lsb(ch: u8) -> u8 {
        ((ch & 1) << 1) | 1
    }
    /// `RCOUNTx`: 0x08, 0x09.
    pub const fn rcount(ch: u8) -> u8 {
        0x08 | (ch & 1)
    }
    /// `SETTLECOUNTx`: 0x10, 0x11.
    pub const fn settlecount(ch: u8) -> u8 {
        0x10 | (ch & 1)
    }
    /// `CLOCK_DIVIDERSx`: 0x14, 0x15.
    pub const fn clock_dividers(ch: u8) -> u8 {
        0x14 | (ch & 1)
    }
    /// `DRIVE_CURRENTx`: 0x1E, 0x1F.
    pub const fn drive_current(ch: u8) -> u8 {
        0x1E | (ch & 1)
    }
    /// `STATUS` (Table 25).
    pub const STATUS: u8 = 0x18;
    /// `ERROR_CONFIG` (Table 26).
    pub const ERROR_CONFIG: u8 = 0x19;
    /// `CONFIG` (Table 27).
    pub const CONFIG: u8 = 0x1A;
    /// `MUX_CONFIG` (Table 28).
    pub const MUX_CONFIG: u8 = 0x1B;
    /// `RESET_DEV` (Table 29).
    pub const RESET_DEV: u8 = 0x1C;
    /// `MANUFACTURER_ID`.
    pub const MANUFACTURER_ID: u8 = 0x7E;
    /// `DEVICE_ID`.
    pub const DEVICE_ID: u8 = 0x7F;
}

/// `MANUFACTURER_ID` of TI (Fig. 14).
pub const MANUFACTURER_TI: u16 = 0x5449;
/// `DEVICE_ID` of the LDC1612/LDC1614 (Fig. 14).
pub const DEVICE_LDC161X: u16 = 0x3055;
/// `RESET_DEV.RESET_DEV` (bit 15, Table 29): writing it resets every
/// register to its default.
pub const RESET_VALUE: u16 = 0x8000;

/// `ERROR_CONFIG` (Table 26): UR, OR, WD reported in the DATA words
/// (bits 15:13, `*_ERR2OUT`: the conversion itself is invalid) and UR, OR,
/// WD, AH, AL, ZC in STATUS (bits 7:2, `*_ERR2INT`; STATUS error bits only
/// update when unmasked here). AH_ERR2OUT and AL_ERR2OUT (bits 12, 11) are
/// off: the amplitude flags are told apart in STATUS only (DATA's single
/// ERR_AE bit cannot say high from low), so a tolerated amplitude-high
/// ([`StatusLatch`]) never hides an amplitude-low. DRDY_2INT (bit 0) off;
/// bits 10:8 and 1 reserved 0.
pub const ERROR_CONFIG_VALUE: u16 = 0xE0FC;

/// `MUX_CONFIG` without DEGLITCH (Table 28): AUTOSCAN_EN 0 (single
/// channel, the one in `CONFIG.ACTIVE_CHAN`), RR_SEQUENCE 00, reserved
/// bits 12:3 = 00 0100 0001.
pub const MUX_CONFIG_BASE: u16 = 0x0208;

/// `CONFIG` bits (Table 27).
pub mod config_bits {
    /// ACTIVE_CHAN, bits 15:14.
    pub const ACTIVE_CHAN_SHIFT: u16 = 14;
    /// SLEEP_MODE_EN, bit 13: 1 = sleep (configure here, §7.4.1).
    pub const SLEEP_MODE_EN: u16 = 1 << 13;
    /// RP_OVERRIDE_EN, bit 12: use IDRIVE from DRIVE_CURRENTx (Table 30).
    pub const RP_OVERRIDE_EN: u16 = 1 << 12;
    /// AUTO_AMP_DIS, bit 10: fixed drive current (no amplitude correction,
    /// so the reading depends on distance only).
    pub const AUTO_AMP_DIS: u16 = 1 << 10;
    /// REF_CLK_SRC, bit 9: 1 = CLKIN pin, 0 = internal oscillator.
    pub const REF_CLK_SRC: u16 = 1 << 9;
    /// INTB_DIS, bit 7: INTB pin not driven (the firmware polls).
    pub const INTB_DIS: u16 = 1 << 7;
    /// Reserved bits 5:0 = 00 0001; bit 8 = 0.
    pub const RESERVED: u16 = 0x0001;
}

/// STATUS bits (Table 25).
pub mod status {
    /// ERR_UR, ERR_OR, ERR_WD, ERR_AHE, ERR_ALE, ERR_ZC (bits 13:8).
    pub const ERRORS: u16 = 0x3F00;
    /// UNREADCONV0 is bit 3, UNREADCONV1 bit 2 (bits 3:0 = channels 0..3).
    pub const fn unreadconv(ch: u8) -> u16 {
        0x0008 >> (ch & 3)
    }
}

/// The `CONFIG` word for `c`: its channel active, IDRIVE override, fixed
/// amplitude, its clock source, INTB off; asleep or converting.
pub fn config_value(c: &EddyProbeConfig, sleep: bool) -> u16 {
    use config_bits::*;
    let mut v = (u16::from(c.channel & 1) << ACTIVE_CHAN_SHIFT)
        | RP_OVERRIDE_EN
        | AUTO_AMP_DIS
        | INTB_DIS
        | RESERVED;
    if c.clock == EddyProbeClock::External {
        v |= REF_CLK_SRC;
    }
    if sleep {
        v |= SLEEP_MODE_EN;
    }
    v
}

/// Register writes that configure the chip after `RESET_DEV`, in order:
/// first CONFIG with SLEEP_MODE_EN (registers are written in sleep mode,
/// §7.4.1), the channel's counts, dividers and drive current
/// (`IDRIVE` in 15:11, `INIT_IDRIVE` 10:6 written 0, Table 30), the error
/// routing and the mux, and last CONFIG with sleep cleared, which starts
/// conversions (§7.4.2).
pub fn init_writes(c: &EddyProbeConfig) -> [(u8, u16); 8] {
    let ch = c.channel & 1;
    [
        (reg::CONFIG, config_value(c, true)),
        (reg::rcount(ch), c.rcount),
        (reg::settlecount(ch), c.settlecount),
        (reg::clock_dividers(ch), c.clock_dividers),
        (reg::drive_current(ch), u16::from(c.idrive & 0x1F) << 11),
        (reg::ERROR_CONFIG, ERROR_CONFIG_VALUE),
        (
            reg::MUX_CONFIG,
            MUX_CONFIG_BASE | u16::from(c.deglitch & 0x7),
        ),
        (reg::CONFIG, config_value(c, false)),
    ]
}

/// Check the ids read back (Fig. 14).
pub fn check_ids(manufacturer: u16, device: u16) -> Result<EddyProbeChipId, EddyProbeError> {
    if manufacturer == MANUFACTURER_TI && device == DEVICE_LDC161X {
        Ok(EddyProbeChipId {
            manufacturer,
            device,
        })
    } else {
        Err(EddyProbeError::WrongChip(
            (u32::from(manufacturer) << 16) | u32::from(device),
        ))
    }
}

/// The 32-bit reading from `DATAx_MSB` (read first) and `DATAx_LSB`
/// (Tables 1 and 2; §7.5.3: MSB first gives a coherent pair): flags in
/// 31:28, the conversion in 27:0. This is [`EddyProbeReading::Data`]'s value.
pub fn data(msb: u16, lsb: u16) -> u32 {
    (u32::from(msb) << 16) | u32::from(lsb)
}

/// What a STATUS word asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusAction {
    /// No new conversion and no error.
    Idle,
    /// A fatal error bit is set: push [`EddyProbeReading::Status`] (reading
    /// STATUS cleared it, §8.1.8). A pending conversion is read on the next
    /// poll.
    Error(EddyProbeReading),
    /// A new conversion on our channel: read DATA MSB then LSB and push
    /// [`StatusLatch::reading`].
    ReadData,
}

/// The STATUS error bits since the last DATA read that the configuration
/// tolerates as "far" (`EddyProbeConfig::far_status`, only ERR_AHE): the next
/// conversion read is then pushed as [`EddyProbeReading::Far`], never as a
/// value, so a tolerated flag can only ever mean "far" (it cannot count
/// toward a trigger). A fresh latch per configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatusLatch {
    far: u16,
}

impl StatusLatch {
    /// Decide from a STATUS word (Table 25), for channel `ch`, with the
    /// tolerated bits `far_mask` (anything outside
    /// [`kiseki_proto::EDDY_PROBE_FAR_ALLOWED`] is fatal regardless).
    pub fn on_status(&mut self, status_word: u16, ch: u8, far_mask: u16) -> StatusAction {
        let errs = status_word & status::ERRORS;
        let tolerated = far_mask & kiseki_proto::EDDY_PROBE_FAR_ALLOWED;
        if errs & !tolerated != 0 {
            self.far = 0;
            StatusAction::Error(EddyProbeReading::Status(status_word))
        } else {
            self.far |= errs;
            if status_word & status::unreadconv(ch) != 0 {
                StatusAction::ReadData
            } else {
                StatusAction::Idle
            }
        }
    }

    /// The reading of the DATA words just read (MSB, LSB): `Far` (the
    /// latched bits) if a tolerated flag came since the last read, else
    /// `Data`.
    pub fn reading(&mut self, msb: u16, lsb: u16) -> EddyProbeReading {
        if self.far != 0 {
            let f = self.far;
            self.far = 0;
            EddyProbeReading::Far(f)
        } else {
            EddyProbeReading::Data(data(msb, lsb))
        }
    }
}

/// Poll period, µs, for a bus at `khz` (STATUS read; conversions are 4 ms
/// at the default 250 samples/s): 1 ms at 400 kHz, 2 ms at 100 kHz
/// ([`crate::i2c::poll_us`]).
pub const fn poll_us(khz: u16) -> u32 {
    crate::i2c::poll_us(khz)
}

/// Least idle time between the end of one poll and the start of the next,
/// µs: a quarter of [`poll_us`] (250 µs at 400 kHz, 500 µs at 100 kHz). A
/// poll that takes more than three quarters of the period (slow edges on
/// internal pull-ups) stretches the period by this rule instead of
/// running polls back to back (`ldc1612_task::next_poll`, ksk-yr89).
/// PROPOSED.
pub const fn poll_gap_us(khz: u16) -> u32 {
    poll_us(khz) / 4
}
/// Delay after `RESET_DEV` before the next transaction, µs. The datasheet
/// gives none; 1 ms is margin. PROPOSED (hardware test queue).
pub const RESET_DELAY_US: u32 = 1_000;

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
mod tests {
    use super::*;

    fn cfg(ch: u8, clock: EddyProbeClock) -> EddyProbeConfig {
        EddyProbeConfig {
            eddy_probe: 0,
            bus: kiseki_proto::EddyProbeBus::Board(0),
            bus_mode: 0,
            address: 0x2A,
            channel: ch,
            rcount: 2999,
            settlecount: 750,
            clock_dividers: 0x2001,
            idrive: 15,
            clock,
            deglitch: 5,
            sample_offset_ticks: 0,
            stale_ticks: 80_000,
            far_status: kiseki_proto::EDDY_PROBE_STATUS_AHE,
        }
    }

    #[test]
    fn bus_use() {
        // The reset write as it goes on the wire.
        assert_eq!(
            crate::i2c::write_frame(reg::RESET_DEV, RESET_VALUE),
            [0x1C, 0x80, 0x00]
        );
        // Three reads per conversion fit the poll period with margin, and
        // a poll period is well inside the 4 ms conversion at both clocks.
        for khz in [100, 400] {
            assert!(3 * crate::i2c::read_us(khz) < poll_us(khz));
            assert!(poll_us(khz) <= 2_000);
        }
    }

    #[test]
    fn register_addresses_follow_the_map() {
        assert_eq!((reg::data_msb(0), reg::data_lsb(0)), (0x00, 0x01));
        assert_eq!((reg::data_msb(1), reg::data_lsb(1)), (0x02, 0x03));
        assert_eq!((reg::rcount(1), reg::settlecount(1)), (0x09, 0x11));
        assert_eq!(
            (reg::clock_dividers(1), reg::drive_current(1)),
            (0x15, 0x1F)
        );
    }

    #[test]
    fn init_sequence_sleeps_first_and_wakes_last() {
        let w = init_writes(&cfg(0, EddyProbeClock::External));
        assert_eq!(w[0].0, reg::CONFIG);
        // ch 0, sleep, RP override, AUTO_AMP_DIS, CLKIN, INTB_DIS, reserved.
        assert_eq!(w[0].1, 0x2000 | 0x1000 | 0x0400 | 0x0200 | 0x0080 | 0x0001);
        assert_eq!(w[1], (0x08, 2999));
        assert_eq!(w[2], (0x10, 750));
        assert_eq!(w[3], (0x14, 0x2001));
        assert_eq!(w[4], (0x1E, 15 << 11));
        assert_eq!(w[5], (0x19, 0xE0FC));
        assert_eq!(w[6], (0x1B, 0x020D));
        assert_eq!(w[7], (reg::CONFIG, w[0].1 & !0x2000));
        let w = init_writes(&cfg(1, EddyProbeClock::Internal));
        assert_eq!(w[7].1, 0x4000 | 0x1000 | 0x0400 | 0x0080 | 0x0001);
        assert_eq!(w[1].0, 0x09);
    }

    #[test]
    fn ids() {
        assert_eq!(
            check_ids(0x5449, 0x3055),
            Ok(EddyProbeChipId {
                manufacturer: 0x5449,
                device: 0x3055
            })
        );
        assert_eq!(
            check_ids(0xFFFF, 0x3055),
            Err(EddyProbeError::WrongChip(0xFFFF_3055))
        );
    }

    #[test]
    fn data_words() {
        assert_eq!(data(0x1234, 0x5678), 0x1234_5678);
        assert_eq!(
            EddyProbeReading::Data(data(0x0234, 0x5678)).value(),
            Some(0x0234_5678)
        );
        assert_eq!(EddyProbeReading::Data(data(0x8234, 0x5678)).value(), None);
    }

    #[test]
    fn status_decisions() {
        const AHE: u16 = kiseki_proto::EDDY_PROBE_STATUS_AHE;
        let mut l = StatusLatch::default();
        assert_eq!(l.on_status(0x0000, 0, AHE), StatusAction::Idle);
        assert_eq!(l.on_status(0x0008, 0, AHE), StatusAction::ReadData);
        assert_eq!(
            l.reading(0x0123, 0x4567),
            EddyProbeReading::Data(0x0123_4567)
        );
        assert_eq!(l.on_status(0x0004, 0, AHE), StatusAction::Idle);
        assert_eq!(l.on_status(0x0004, 1, AHE), StatusAction::ReadData);
        // DRDY alone is not ours to act on.
        assert_eq!(l.on_status(0x0040, 0, AHE), StatusAction::Idle);
        // A fatal error wins over a pending conversion (ERR_ALE, ERR_ZC,
        // ERR_UR, ERR_OR, ERR_WD), also next to a tolerated AHE.
        for bit in [0x0200u16, 0x0100, 0x2000, 0x1000, 0x0800] {
            assert_eq!(
                l.on_status(bit | 0x0008, 0, AHE),
                StatusAction::Error(EddyProbeReading::Status(bit | 0x0008))
            );
            assert_eq!(
                l.on_status(bit | AHE | 0x0008, 0, AHE),
                StatusAction::Error(EddyProbeReading::Status(bit | AHE | 0x0008))
            );
        }
        // AHE tolerated: the conversion is read but pushed as Far.
        assert_eq!(l.on_status(AHE | 0x0008, 0, AHE), StatusAction::ReadData);
        assert_eq!(l.reading(0x0123, 0x4567), EddyProbeReading::Far(AHE));
        assert_eq!(
            l.reading(0x0123, 0x4567),
            EddyProbeReading::Data(0x0123_4567)
        );
        // AHE before its conversion shows: the next read is still Far.
        assert_eq!(l.on_status(AHE, 0, AHE), StatusAction::Idle);
        assert_eq!(l.on_status(0x0008, 0, AHE), StatusAction::ReadData);
        assert_eq!(l.reading(1, 2), EddyProbeReading::Far(AHE));
        // Not tolerated (mask 0): AHE is fatal.
        assert_eq!(
            l.on_status(AHE | 0x0008, 0, 0),
            StatusAction::Error(EddyProbeReading::Status(AHE | 0x0008))
        );
        // A mask beyond AHE is ignored: ALE stays fatal.
        assert_eq!(
            l.on_status(0x0208, 0, 0xFFFF),
            StatusAction::Error(EddyProbeReading::Status(0x0208))
        );
    }
}
