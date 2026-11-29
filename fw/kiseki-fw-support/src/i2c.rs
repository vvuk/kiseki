// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Generic I2C bus logic for device drivers (HAL-independent, host-tested):
//! bus timing and frame times, the build's bus against the configured pins,
//! bus health and retry pacing, stuck-bus recovery (9 clocks then STOP) and
//! the NACK/timeout error mapping. Chip register logic stays in the chip's
//! module ([`crate::ldc1612`]); the board code does the transfers
//! (`kiseki-fw-stm32/src/i2c_bus.rs`).
//!
//! Timing figures cite TI's LDC1612/LDC1614 datasheet SNOSCY9A, the only
//! I2C device so far; they hold for any 400 kHz device with 16-bit
//! registers.

use kiseki_proto::{ProbeBus, ProbeError};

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

/// I2C clock, Hz: fast mode. Every device on the bus must support it (the
/// LDC1612's maximum, SNOSCY9A §7.5.1).
pub const I2C_HZ: u32 = 400_000;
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

    #[test]
    fn frames() {
        assert_eq!(write_frame(0x1C, 0x8000), [0x1C, 0x80, 0x00]);
        assert_eq!(read_value([0x54, 0x49]), 0x5449);
    }

    #[test]
    fn timing_numbers() {
        assert_eq!(read_us(), 118);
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
