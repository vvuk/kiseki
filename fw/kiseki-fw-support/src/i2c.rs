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

use kiseki_proto::{ProbeBus, ProbeBusMode, ProbeError};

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

/// Bus timing from the bus clock (kHz): one definition shared with the
/// host's latency budget ([`kiseki_proto::probe_timing`]): register read
/// time ([`read_us`]: 118 µs at 400 kHz, 470 µs at 100 kHz), poll period,
/// per-transaction timeout ([`transaction_timeout_us`]: about eight reads
/// on the wire, since the motion interrupt can delay the driver's steps
/// between the DMA phases; the firmware wraps every await on the bus in
/// `with_timeout` of this, and embassy's own busy waits on BUSY/START use
/// it as their deadline, so a stuck bus costs at most this long per
/// attempt: 1 ms at 400 kHz, 4 ms at 100 kHz; PROPOSED).
pub use kiseki_proto::probe_timing::{READ_BITS, poll_us, read_us, transaction_timeout_us};
/// Bit times of one register write (Fig. 11): START, address (9), register
/// (9), two bytes (18), STOP.
pub const WRITE_BITS: u32 = 38;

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
    /// Clock and pull-ups (`KISEKI_PROBE_KHZ`, `KISEKI_PROBE_PULLUPS`).
    pub mode: ProbeBusMode,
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

/// [`bus_matches`] and the same clock and pull-ups (`mode`, the wire byte
/// [`ProbeBusMode::code`]), as a configuration
/// result: a mismatch is [`ProbeError::Bus`], refused before any bus
/// traffic.
pub fn check_bus(built: &BuiltBus, requested: ProbeBus, mode: u8) -> Result<(), ProbeError> {
    if bus_matches(built, requested) && built.mode.code() == mode {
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
    fn scl_high(&mut self) -> bool;
    /// SDA reads high.
    fn sda_high(&mut self) -> bool;
    /// Busy-wait at least `us` µs (preemption only makes it longer, which
    /// I2C tolerates because the master owns SCL).
    fn delay_us(&mut self, us: u32);
}

/// Half a bit of the bus clear, µs: 100 kHz standard mode, which any I2C
/// device accepts. Counted from the moment SCL is seen high (a high half)
/// or from the pull-down (a low half).
pub const HALF_BIT_US: u32 = 5;

/// Longest wait for a released line to read high, µs (ksk-yr89): the
/// internal pull-ups (25-55 kOhm against 30-100 pF, RC up to 5.5 µs, about
/// 6.6 µs to 0.7 VDD) are far inside it; a line still low after it is held
/// by something else. PROPOSED.
pub const RISE_WAIT_US: u32 = 50;

/// Wait (bounded by [`RISE_WAIT_US`]) for a released line to read high.
fn rise<P: OpenDrainPair>(p: &mut P, high: fn(&mut P) -> bool) -> bool {
    for _ in 0..RISE_WAIT_US {
        if high(p) {
            return true;
        }
        p.delay_us(1);
    }
    high(p)
}

/// Release SCL and wait for it to rise, then hold the high half.
fn scl_high_half(p: &mut impl OpenDrainPair) -> bool {
    p.scl(true);
    if !rise(p, |p| p.scl_high()) {
        return false;
    }
    p.delay_us(HALF_BIT_US);
    true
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
/// NACK), then a STOP condition. Every SCL release waits for the line to
/// read high (at most [`RISE_WAIT_US`]) before its high half is counted,
/// so the clocks register at the slave on slow pull-ups too (ksk-yr89).
/// Bounded: at most 9 clocks + STOP, 22 half bits (~110 µs at 5 µs) plus
/// the rise times (at most [`RISE_WAIT_US`] each, 11 SCL rises and the
/// last SDA rise, about 0.7 ms in the worst case).
pub fn recover(p: &mut impl OpenDrainPair) -> Recovery {
    p.sda(true);
    if !scl_high_half(p) {
        return Recovery::SclStuck;
    }
    for _ in 0..9 {
        if p.sda_high() {
            break;
        }
        p.scl(false);
        p.delay_us(HALF_BIT_US);
        if !scl_high_half(p) {
            return Recovery::SclStuck;
        }
    }
    if !p.sda_high() {
        return Recovery::SdaStuck;
    }
    // STOP: SDA low while SCL low, SCL high, then SDA high.
    p.scl(false);
    p.delay_us(HALF_BIT_US);
    p.sda(false);
    p.delay_us(HALF_BIT_US);
    if !scl_high_half(p) {
        return Recovery::SclStuck;
    }
    p.sda(true);
    let sda = rise(p, |p| p.sda_high());
    p.delay_us(HALF_BIT_US);
    if sda && p.scl_high() {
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
        mode: ProbeBusMode::DEFAULT,
    };
    const SKR_BOARD: BuiltBus = BuiltBus {
        board_index: Some(0),
        scl: 0x16,
        sda: 0x17,
        mode: ProbeBusMode::DEFAULT,
    };
    const D: u8 = 0;

    #[test]
    fn bus_check_pins() {
        let pins = |scl, sda| ProbeBus::Pins { scl, sda };
        assert_eq!(check_bus(&SKR_PINS, pins(0x18, 0x19), D), Ok(()));
        // Swapped, other pins, unresolved pin, a board bus the image is not.
        assert_eq!(
            check_bus(&SKR_PINS, pins(0x19, 0x18), D),
            Err(ProbeError::Bus)
        );
        assert_eq!(
            check_bus(&SKR_PINS, pins(0x16, 0x17), D),
            Err(ProbeError::Bus)
        );
        assert_eq!(
            check_bus(&SKR_PINS, pins(0xFF, 0xFF), D),
            Err(ProbeError::Bus)
        );
        assert_eq!(
            check_bus(&SKR_PINS, ProbeBus::Board(0), D),
            Err(ProbeError::Bus)
        );
    }

    #[test]
    fn bus_check_board_bus() {
        assert_eq!(check_bus(&SKR_BOARD, ProbeBus::Board(0), D), Ok(()));
        assert_eq!(
            check_bus(&SKR_BOARD, ProbeBus::Board(1), D),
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
    fn bus_check_mode() {
        // The first-run SKR bus: EXP1.8/EXP1.6 (PA9/PA10), 100 kHz,
        // internal pull-ups. The config must say the same.
        let slow = ProbeBusMode {
            khz: kiseki_proto::PROBE_I2C_KHZ_STANDARD,
            internal_pull_ups: true,
        };
        let built = BuiltBus {
            board_index: None,
            scl: 0x09,
            sda: 0x0A,
            mode: slow,
        };
        let pins = ProbeBus::Pins {
            scl: 0x09,
            sda: 0x0A,
        };
        assert_eq!(slow.code(), 3);
        assert_eq!(ProbeBusMode::DEFAULT.code(), 0);
        assert_eq!(check_bus(&built, pins, slow.code()), Ok(()));
        assert_eq!(check_bus(&built, pins, D), Err(ProbeError::Bus));
        let no_pu = ProbeBusMode {
            internal_pull_ups: false,
            ..slow
        };
        assert_eq!(check_bus(&built, pins, no_pu.code()), Err(ProbeError::Bus));
        let fast_pu = ProbeBusMode { khz: 400, ..slow };
        assert_eq!(
            check_bus(&built, pins, fast_pu.code()),
            Err(ProbeError::Bus)
        );
    }

    #[test]
    fn frames() {
        assert_eq!(write_frame(0x1C, 0x8000), [0x1C, 0x80, 0x00]);
        assert_eq!(read_value([0x54, 0x49]), 0x5449);
    }

    #[test]
    fn timing_numbers() {
        // 400 kHz: unchanged from the fixed values before the bus clock
        // became an option.
        assert_eq!(read_us(400), 118);
        assert_eq!(poll_us(400), 1_000);
        assert_eq!(transaction_timeout_us(400), 1_000);
        // 100 kHz: a poll (three reads, 1.41 ms) fits the 2 ms period, the
        // timeout is eight reads rounded up.
        assert_eq!(read_us(100), 470);
        assert_eq!(poll_us(100), 2_000);
        assert_eq!(transaction_timeout_us(100), 4_000);
        for khz in [100, 400] {
            assert!(transaction_timeout_us(khz) >= 8 * read_us(khz));
            assert!(4 * 3 * read_us(khz) <= 3 * poll_us(khz));
        }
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
        /// Time a released SCL needs to read high, µs (slow pull-up).
        rise_us: u32,
        /// µs since SCL was last released.
        since_rel: u32,
        /// Shortest time SCL read high before being pulled low again
        /// (after its rise), µs.
        min_high: u32,
        now: u32,
        high_at: Option<u32>,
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
                rise_us: 0,
                since_rel: 0,
                min_high: u32::MAX,
                now: 0,
                high_at: None,
            }
        }
    }

    impl OpenDrainPair for Bus {
        fn scl(&mut self, release: bool) {
            if release && !self.scl_rel && !self.scl_short {
                self.clocks += 1;
                self.hold = self.hold.saturating_sub(1);
                self.since_rel = 0;
            }
            if !release && self.scl_rel {
                if let Some(t) = self.high_at.take() {
                    self.min_high = self.min_high.min(self.now - t);
                }
            }
            self.scl_rel = release;
        }
        fn sda(&mut self, release: bool) {
            if release && !self.sda_rel && self.scl_high() && self.sda_high_now(true) {
                self.stop = true;
            }
            self.sda_rel = release;
        }
        fn scl_high(&mut self) -> bool {
            let h = self.scl_rel && !self.scl_short && self.since_rel >= self.rise_us;
            if h && self.high_at.is_none() {
                self.high_at = Some(self.now);
            }
            h
        }
        fn sda_high(&mut self) -> bool {
            self.sda_high_now(self.sda_rel)
        }
        fn delay_us(&mut self, us: u32) {
            if us == HALF_BIT_US {
                self.halves += 1;
            }
            self.now += us;
            self.since_rel = self.since_rel.saturating_add(us);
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

    #[test]
    fn recovery_waits_for_a_slow_scl_rise() {
        // 12 µs to VIH (slower than the documented worst case): every high
        // half still lasts a full half bit after SCL reads high.
        let mut b = Bus::new(5);
        b.rise_us = 12;
        assert_eq!(recover(&mut b), Recovery::Free);
        assert_eq!(b.clocks, 5 + 1);
        assert!(b.stop);
        assert!(b.min_high >= HALF_BIT_US, "high half {} µs", b.min_high);
        // Within the bound: a rise slower than RISE_WAIT_US is a held line.
        let mut b = Bus::new(0);
        b.rise_us = RISE_WAIT_US + 1;
        assert_eq!(recover(&mut b), Recovery::SclStuck);
        assert!(b.now <= RISE_WAIT_US + 1);
    }
}
