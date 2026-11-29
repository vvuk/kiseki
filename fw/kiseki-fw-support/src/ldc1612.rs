// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! LDC1612 register logic, the sampling policy and I2C bus recovery
//! (HAL-independent, host-tested; `docs/eddy-probe.md`).
//!
//! Written from TI's LDC1612/LDC1614 datasheet SNOSCY9A; every register
//! fact cites its section, table or figure there. The board code does the
//! bus transfers; this module says which registers to write and read, what
//! a STATUS word means, how to combine DATA, how long a transaction may
//! take, when to recover the bus, and how (9 clocks then STOP).

use kiseki_proto::{ProbeBus, ProbeChipId, ProbeClock, ProbeConfig, ProbeError, ProbeReading};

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
pub fn config_value(c: &ProbeConfig, sleep: bool) -> u16 {
    use config_bits::*;
    let mut v = (u16::from(c.channel & 1) << ACTIVE_CHAN_SHIFT)
        | RP_OVERRIDE_EN
        | AUTO_AMP_DIS
        | INTB_DIS
        | RESERVED;
    if c.clock == ProbeClock::External {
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
pub fn init_writes(c: &ProbeConfig) -> [(u8, u16); 8] {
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
pub fn check_ids(manufacturer: u16, device: u16) -> Result<ProbeChipId, ProbeError> {
    if manufacturer == MANUFACTURER_TI && device == DEVICE_LDC161X {
        Ok(ProbeChipId {
            manufacturer,
            device,
        })
    } else {
        Err(ProbeError::WrongChip(
            (u32::from(manufacturer) << 16) | u32::from(device),
        ))
    }
}

/// A write of register `r`: address byte then the value MSB first
/// (§7.5.1, Fig. 11).
pub fn write_frame(r: u8, value: u16) -> [u8; 3] {
    let [hi, lo] = value.to_be_bytes();
    [r, hi, lo]
}

/// A register's value from the two bytes read (MSB first, Fig. 12).
pub fn read_value(b: [u8; 2]) -> u16 {
    u16::from_be_bytes(b)
}

/// The 32-bit reading from `DATAx_MSB` (read first) and `DATAx_LSB`
/// (Tables 1 and 2; §7.5.3: MSB first gives a coherent pair): flags in
/// 31:28, the conversion in 27:0. This is [`ProbeReading::Data`]'s value.
pub fn data(msb: u16, lsb: u16) -> u32 {
    (u32::from(msb) << 16) | u32::from(lsb)
}

/// What a STATUS word asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusAction {
    /// No new conversion and no error.
    Idle,
    /// A fatal error bit is set: push [`ProbeReading::Status`] (reading
    /// STATUS cleared it, §8.1.8). A pending conversion is read on the next
    /// poll.
    Error(ProbeReading),
    /// A new conversion on our channel: read DATA MSB then LSB and push
    /// [`StatusLatch::reading`].
    ReadData,
}

/// The STATUS error bits since the last DATA read that the configuration
/// tolerates as "far" (`ProbeConfig::far_status`, only ERR_AHE): the next
/// conversion read is then pushed as [`ProbeReading::Far`], never as a
/// value, so a tolerated flag can only ever mean "far" (it cannot count
/// toward a trigger). A fresh latch per configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatusLatch {
    far: u16,
}

impl StatusLatch {
    /// Decide from a STATUS word (Table 25), for channel `ch`, with the
    /// tolerated bits `far_mask` (anything outside
    /// [`kiseki_proto::PROBE_FAR_ALLOWED`] is fatal regardless).
    pub fn on_status(&mut self, status_word: u16, ch: u8, far_mask: u16) -> StatusAction {
        let errs = status_word & status::ERRORS;
        let tolerated = far_mask & kiseki_proto::PROBE_FAR_ALLOWED;
        if errs & !tolerated != 0 {
            self.far = 0;
            StatusAction::Error(ProbeReading::Status(status_word))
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
    pub fn reading(&mut self, msb: u16, lsb: u16) -> ProbeReading {
        if self.far != 0 {
            let f = self.far;
            self.far = 0;
            ProbeReading::Far(f)
        } else {
            ProbeReading::Data(data(msb, lsb))
        }
    }
}

/// I2C clock, Hz: the chip's maximum (fast mode, §7.5.1).
pub const I2C_HZ: u32 = 400_000;
/// Poll period, µs (STATUS read; conversions are 4 ms at the default
/// 250 samples/s).
pub const POLL_US: u32 = 1_000;
/// Bit times of one register read (Fig. 12): START, address+W (9),
/// register (9), repeated START, address+R (9), two bytes (18), STOP: 47
/// including the START/STOP conditions.
pub const READ_BITS: u32 = 47;
/// Bit times of one register write (Fig. 11): START, address (9), register
/// (9), two bytes (18), STOP.
pub const WRITE_BITS: u32 = 38;

/// Wire time of a register read at [`I2C_HZ`], µs (rounded up): 118 µs.
pub const fn read_us() -> u32 {
    (READ_BITS * 1_000_000).div_ceil(I2C_HZ)
}

/// Timeout of one bus transaction, µs. A read takes [`read_us`] on the
/// wire; the motion interrupt can delay the driver's steps between the
/// DMA phases, so allow about 8 times that. The firmware wraps every
/// await on the bus in `with_timeout` of this, and embassy's own busy waits
/// on BUSY/START use it as their deadline, so a stuck bus costs at most
/// this long per attempt. PROPOSED.
pub const TRANSACTION_TIMEOUT_US: u32 = 1_000;

/// After a bus failure: wait this long before the next attempt, µs
/// (a dead bus costs at most one timeout per this period). PROPOSED.
pub const RETRY_US: u32 = 10_000;

/// Delay after `RESET_DEV` before the next transaction, µs. The datasheet
/// gives none; 1 ms is margin. PROPOSED (hardware test queue).
pub const RESET_DELAY_US: u32 = 1_000;

/// Map one failed bus transfer to a configuration error: no acknowledge
/// = no chip; anything else (arbitration, bus error, timeout) = `Bus`.
pub fn config_error(nack: bool) -> ProbeError {
    if nack {
        ProbeError::NoChip
    } else {
        ProbeError::Bus
    }
}

/// The I2C bus this image was built for (`KISEKI_PROBE`): the hardware
/// bus is fixed at build time, so the host's requested bus is only checked
/// against it ([`check_bus`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltBus {
    /// Its number among the board's `i2c-bus` nodes, if it is one.
    pub board_index: Option<u8>,
    /// SCL pin code `(port << 4) | number` (port A = 0).
    pub scl: u8,
    /// SDA pin code.
    pub sda: u8,
}

/// Does the host's requested bus name the one this image drives? A board
/// bus by its number; pins by both codes (so a config naming the pins of
/// the board's own bus matches too). An unresolvable pin
/// (the host sends 0xFF) never matches.
pub fn bus_matches(built: &BuiltBus, requested: ProbeBus) -> bool {
    match requested {
        ProbeBus::Board(n) => built.board_index == Some(n),
        ProbeBus::Pins { scl, sda } => scl == built.scl && sda == built.sda,
    }
}

/// [`bus_matches`] as a configuration result: a mismatch is
/// [`ProbeError::Bus`], refused before any bus traffic.
pub fn check_bus(built: &BuiltBus, requested: ProbeBus) -> Result<(), ProbeError> {
    if bus_matches(built, requested) {
        Ok(())
    } else {
        Err(ProbeError::Bus)
    }
}

/// Bus health between attempts: every failure is followed by a recovery
/// (re-initialised peripheral, 9 clocks if a line is low) and a pause of
/// [`RETRY_US`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BusHealth {
    /// Consecutive failed attempts (saturating).
    pub failures: u16,
}

impl BusHealth {
    /// A transfer succeeded.
    pub fn ok(&mut self) {
        self.failures = 0;
    }

    /// A transfer failed: returns the pause before the next attempt, µs.
    pub fn failed(&mut self) -> u32 {
        self.failures = self.failures.saturating_add(1);
        RETRY_US
    }

    /// Log the failure (first one and then every 100th), not each one.
    pub fn should_log(&self) -> bool {
        self.failures == 1 || self.failures.is_multiple_of(100)
    }
}

/// Two open-drain lines driven by GPIO for bus recovery.
pub trait OpenDrainPair {
    /// Release (true) or pull low (false) SCL.
    fn scl(&mut self, release: bool);
    /// Release or pull low SDA.
    fn sda(&mut self, release: bool);
    /// SCL reads high.
    fn scl_high(&self) -> bool;
    /// SDA reads high.
    fn sda_high(&self) -> bool;
    /// Wait half a bit time (at least 5 µs: 100 kHz standard mode, which
    /// any I2C device accepts; preemption only makes it longer, which I2C
    /// tolerates because the master owns SCL).
    fn half_bit(&mut self);
}

/// Result of [`recover`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Recovery {
    /// Both lines high after the clocks and a STOP.
    Free,
    /// SCL is held low by something else (or shorted): cannot clock.
    SclStuck,
    /// SDA stays low after 9 clocks (a device holding it, unpowered chip
    /// clamping it, short).
    SdaStuck,
}

/// Standard bus clear: with both lines released, clock SCL up to 9 times
/// until SDA is released (a slave stuck mid-byte finishes it and sees a
/// NACK), then a STOP condition. Bounded: at most 9 clocks + STOP, about
/// 22 half bits (~110 µs at 5 µs).
pub fn recover(p: &mut impl OpenDrainPair) -> Recovery {
    p.sda(true);
    p.scl(true);
    p.half_bit();
    if !p.scl_high() {
        return Recovery::SclStuck;
    }
    for _ in 0..9 {
        if p.sda_high() {
            break;
        }
        p.scl(false);
        p.half_bit();
        p.scl(true);
        p.half_bit();
    }
    if !p.sda_high() {
        return Recovery::SdaStuck;
    }
    // STOP: SDA low while SCL low, SCL high, then SDA high.
    p.scl(false);
    p.half_bit();
    p.sda(false);
    p.half_bit();
    p.scl(true);
    p.half_bit();
    p.sda(true);
    p.half_bit();
    if p.sda_high() && p.scl_high() {
        Recovery::Free
    } else {
        Recovery::SdaStuck
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::arithmetic_side_effects)]
mod tests {
    use super::*;

    const SKR_PINS: BuiltBus = BuiltBus {
        board_index: None,
        scl: 0x18,
        sda: 0x19,
    };
    const SKR_BOARD: BuiltBus = BuiltBus {
        board_index: Some(0),
        scl: 0x16,
        sda: 0x17,
    };

    #[test]
    fn bus_check_pins() {
        let pins = |scl, sda| ProbeBus::Pins { scl, sda };
        assert_eq!(check_bus(&SKR_PINS, pins(0x18, 0x19)), Ok(()));
        // Swapped, other pins, unresolved pin, a board bus the image is not.
        assert_eq!(check_bus(&SKR_PINS, pins(0x19, 0x18)), Err(ProbeError::Bus));
        assert_eq!(check_bus(&SKR_PINS, pins(0x16, 0x17)), Err(ProbeError::Bus));
        assert_eq!(check_bus(&SKR_PINS, pins(0xFF, 0xFF)), Err(ProbeError::Bus));
        assert_eq!(
            check_bus(&SKR_PINS, ProbeBus::Board(0)),
            Err(ProbeError::Bus)
        );
    }

    #[test]
    fn bus_check_board_bus() {
        assert_eq!(check_bus(&SKR_BOARD, ProbeBus::Board(0)), Ok(()));
        assert_eq!(
            check_bus(&SKR_BOARD, ProbeBus::Board(1)),
            Err(ProbeError::Bus)
        );
        // The config may name the board bus's own pins (PB6/PB7).
        assert!(bus_matches(
            &SKR_BOARD,
            ProbeBus::Pins {
                scl: 0x16,
                sda: 0x17
            }
        ));
        assert!(!bus_matches(
            &SKR_BOARD,
            ProbeBus::Pins {
                scl: 0x18,
                sda: 0x19
            }
        ));
    }

    fn cfg(ch: u8, clock: ProbeClock) -> ProbeConfig {
        ProbeConfig {
            probe: 0,
            bus: ProbeBus::Board(0),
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
            far_status: kiseki_proto::PROBE_STATUS_AHE,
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
        let w = init_writes(&cfg(0, ProbeClock::External));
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
        let w = init_writes(&cfg(1, ProbeClock::Internal));
        assert_eq!(w[7].1, 0x4000 | 0x1000 | 0x0400 | 0x0080 | 0x0001);
        assert_eq!(w[1].0, 0x09);
    }

    #[test]
    fn ids() {
        assert_eq!(
            check_ids(0x5449, 0x3055),
            Ok(ProbeChipId {
                manufacturer: 0x5449,
                device: 0x3055
            })
        );
        assert_eq!(
            check_ids(0xFFFF, 0x3055),
            Err(ProbeError::WrongChip(0xFFFF_3055))
        );
    }

    #[test]
    fn frames_and_data() {
        assert_eq!(write_frame(0x1C, RESET_VALUE), [0x1C, 0x80, 0x00]);
        assert_eq!(read_value([0x54, 0x49]), 0x5449);
        assert_eq!(data(0x1234, 0x5678), 0x1234_5678);
        assert_eq!(
            ProbeReading::Data(data(0x0234, 0x5678)).value(),
            Some(0x0234_5678)
        );
        assert_eq!(ProbeReading::Data(data(0x8234, 0x5678)).value(), None);
    }

    #[test]
    fn status_decisions() {
        const AHE: u16 = kiseki_proto::PROBE_STATUS_AHE;
        let mut l = StatusLatch::default();
        assert_eq!(l.on_status(0x0000, 0, AHE), StatusAction::Idle);
        assert_eq!(l.on_status(0x0008, 0, AHE), StatusAction::ReadData);
        assert_eq!(l.reading(0x0123, 0x4567), ProbeReading::Data(0x0123_4567));
        assert_eq!(l.on_status(0x0004, 0, AHE), StatusAction::Idle);
        assert_eq!(l.on_status(0x0004, 1, AHE), StatusAction::ReadData);
        // DRDY alone is not ours to act on.
        assert_eq!(l.on_status(0x0040, 0, AHE), StatusAction::Idle);
        // A fatal error wins over a pending conversion (ERR_ALE, ERR_ZC,
        // ERR_UR, ERR_OR, ERR_WD), also next to a tolerated AHE.
        for bit in [0x0200u16, 0x0100, 0x2000, 0x1000, 0x0800] {
            assert_eq!(
                l.on_status(bit | 0x0008, 0, AHE),
                StatusAction::Error(ProbeReading::Status(bit | 0x0008))
            );
            assert_eq!(
                l.on_status(bit | AHE | 0x0008, 0, AHE),
                StatusAction::Error(ProbeReading::Status(bit | AHE | 0x0008))
            );
        }
        // AHE tolerated: the conversion is read but pushed as Far.
        assert_eq!(l.on_status(AHE | 0x0008, 0, AHE), StatusAction::ReadData);
        assert_eq!(l.reading(0x0123, 0x4567), ProbeReading::Far(AHE));
        assert_eq!(l.reading(0x0123, 0x4567), ProbeReading::Data(0x0123_4567));
        // AHE before its conversion shows: the next read is still Far.
        assert_eq!(l.on_status(AHE, 0, AHE), StatusAction::Idle);
        assert_eq!(l.on_status(0x0008, 0, AHE), StatusAction::ReadData);
        assert_eq!(l.reading(1, 2), ProbeReading::Far(AHE));
        // Not tolerated (mask 0): AHE is fatal.
        assert_eq!(
            l.on_status(AHE | 0x0008, 0, 0),
            StatusAction::Error(ProbeReading::Status(AHE | 0x0008))
        );
        // A mask beyond AHE is ignored: ALE stays fatal.
        assert_eq!(
            l.on_status(0x0208, 0, 0xFFFF),
            StatusAction::Error(ProbeReading::Status(0x0208))
        );
    }

    #[test]
    fn timing_numbers() {
        assert_eq!(read_us(), 118);
        // Three reads per conversion fit the poll period with margin.
        assert!(3 * read_us() < POLL_US);
        assert!(TRANSACTION_TIMEOUT_US >= 8 * read_us());
        assert_eq!(config_error(true), ProbeError::NoChip);
        assert_eq!(config_error(false), ProbeError::Bus);
    }

    #[test]
    fn bus_health() {
        let mut h = BusHealth::default();
        assert_eq!(h.failed(), RETRY_US);
        assert!(h.should_log());
        assert!(!{
            h.failed();
            h.should_log()
        });
        h.ok();
        assert_eq!(h.failures, 0);
    }

    /// A simulated bus: a slave that holds SDA low for `hold` more SCL
    /// rising edges; `scl_short` = SCL held low.
    struct Bus {
        scl_rel: bool,
        sda_rel: bool,
        hold: u32,
        scl_short: bool,
        sda_short: bool,
        clocks: u32,
        stop: bool,
        halves: u32,
    }

    impl Bus {
        fn new(hold: u32) -> Self {
            Self {
                scl_rel: true,
                sda_rel: true,
                hold,
                scl_short: false,
                sda_short: false,
                clocks: 0,
                stop: false,
                halves: 0,
            }
        }
    }

    impl OpenDrainPair for Bus {
        fn scl(&mut self, release: bool) {
            if release && !self.scl_rel && !self.scl_short {
                self.clocks += 1;
                self.hold = self.hold.saturating_sub(1);
            }
            self.scl_rel = release;
        }
        fn sda(&mut self, release: bool) {
            if release && !self.sda_rel && self.scl_high() && self.sda_high_now(true) {
                self.stop = true;
            }
            self.sda_rel = release;
        }
        fn scl_high(&self) -> bool {
            self.scl_rel && !self.scl_short
        }
        fn sda_high(&self) -> bool {
            self.sda_high_now(self.sda_rel)
        }
        fn half_bit(&mut self) {
            self.halves += 1;
        }
    }

    impl Bus {
        fn sda_high_now(&self, rel: bool) -> bool {
            rel && self.hold == 0 && !self.sda_short
        }
    }

    #[test]
    fn recovery_frees_a_stuck_slave_and_sends_stop() {
        let mut b = Bus::new(0);
        assert_eq!(recover(&mut b), Recovery::Free);
        assert_eq!(b.clocks, 1); // only the STOP's SCL rise
        assert!(b.stop);
        let mut b = Bus::new(5);
        assert_eq!(recover(&mut b), Recovery::Free);
        assert_eq!(b.clocks, 5 + 1);
        assert!(b.stop);
        assert!(b.halves <= 22);
    }

    #[test]
    fn recovery_is_bounded_and_reports_stuck_lines() {
        let mut b = Bus::new(100);
        assert_eq!(recover(&mut b), Recovery::SdaStuck);
        assert_eq!(b.clocks, 9);
        let mut b = Bus::new(0);
        b.sda_short = true;
        assert_eq!(recover(&mut b), Recovery::SdaStuck);
        let mut b = Bus::new(0);
        b.scl_short = true;
        assert_eq!(recover(&mut b), Recovery::SclStuck);
        assert_eq!(b.clocks, 0);
    }
}
