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

use kiseki_proto::{EddyProbeBus, EddyProbeBusMode, EddyProbeError};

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
/// host's latency budget ([`kiseki_proto::eddy_probe_timing`]): register read
/// time ([`read_us`]: 118 µs at 400 kHz, 470 µs at 100 kHz), poll period,
/// per-transaction timeout ([`transaction_timeout_us`]: about eight reads
/// on the wire, since the motion interrupt can delay the driver's steps
/// between the DMA phases; the firmware wraps every await on the bus in
/// `with_timeout` of this, and embassy's own busy waits on BUSY/START use
/// it as their deadline, so a stuck bus costs at most this long per
/// attempt: 1 ms at 400 kHz, 4 ms at 100 kHz; PROPOSED).
pub use kiseki_proto::eddy_probe_timing::{READ_BITS, poll_us, read_us, transaction_timeout_us};
/// Bit times of one register write (Fig. 11): START, address (9), register
/// (9), two bytes (18), STOP.
pub const WRITE_BITS: u32 = 38;

/// After a bus failure: wait this long before the next attempt, µs
/// (a dead bus costs at most one timeout per this period). PROPOSED.
pub const RETRY_US: u32 = 10_000;

/// Map one failed bus transfer to a configuration error: no acknowledge
/// = no chip; anything else (arbitration, bus error, timeout) = `Bus`.
pub fn config_error(nack: bool) -> EddyProbeError {
    if nack {
        EddyProbeError::NoChip
    } else {
        EddyProbeError::Bus
    }
}

/// The I2C bus this image was built for (`KISEKI_EDDY_PROBE`): the hardware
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
    /// Clock and pull-ups (`KISEKI_EDDY_PROBE_KHZ`, `KISEKI_EDDY_PROBE_PULLUPS`).
    pub mode: EddyProbeBusMode,
}

/// Does the host's requested bus name the one this image drives? A board
/// bus by its number; pins by both codes (so a config naming the pins of
/// the board's own bus matches too). An unresolvable pin
/// (the host sends 0xFF) never matches.
pub fn bus_matches(built: &BuiltBus, requested: EddyProbeBus) -> bool {
    match requested {
        EddyProbeBus::Board(n) => built.board_index == Some(n),
        EddyProbeBus::Pins { scl, sda } => scl == built.scl && sda == built.sda,
    }
}

/// [`bus_matches`] and the same clock and pull-ups (`mode`, the wire byte
/// [`EddyProbeBusMode::code`]), as a configuration
/// result: a mismatch is [`EddyProbeError::Bus`], refused before any bus
/// traffic.
pub fn check_bus(
    built: &BuiltBus,
    requested: EddyProbeBus,
    mode: u8,
) -> Result<(), EddyProbeError> {
    if bus_matches(built, requested) && built.mode.code() == mode {
        Ok(())
    } else {
        Err(EddyProbeError::Bus)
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

/// Two open-drain lines driven by GPIO for bus recovery, with the clock
/// every wait of the bus clear is measured on.
pub trait OpenDrainPair {
    /// Release (true) or pull low (false) SCL.
    fn scl(&mut self, release: bool);
    /// Release or pull low SDA.
    fn sda(&mut self, release: bool);
    /// SCL reads high.
    fn scl_high(&mut self) -> bool;
    /// SDA reads high.
    fn sda_high(&mut self) -> bool;
    /// A monotonic count of whole µs (any origin) that advances with real
    /// time at a resolution of 1 µs or finer (embassy-time's 1 MHz tick on
    /// both chips). Every wait below is a deadline on it, so a wait is a
    /// lower bound in time whatever a loop pass costs (`ldc` review
    /// finding 3: a count of 1 µs passes was as short as 25 µs).
    fn now_us(&mut self) -> u64;
}

/// Busy-wait at least `us` µs on the pair's clock: the deadline is one
/// count past `us` from the first reading, since that reading may be up to
/// one count old. Preemption only makes it longer, which I2C tolerates
/// because the master owns SCL.
pub fn wait_us(p: &mut impl OpenDrainPair, us: u32) {
    let end = p.now_us().saturating_add(u64::from(us) + 1);
    while p.now_us() < end {}
}

/// Half a bit of the bus clear, µs: 100 kHz standard mode, which any I2C
/// device accepts; at least this long ([`wait_us`]). Counted from the
/// moment SCL is seen high (a high half) or from the pull-down (a low
/// half).
pub const HALF_BIT_US: u32 = 5;

/// Shortest wait for a released line to read high before it counts as
/// held, µs (ksk-yr89; a lower bound on the clock, at most about 1 µs plus
/// one loop pass more): the internal pull-ups (STM32G0 25-55 kOhm, RP2040
/// 50-80 kOhm, against up to 100 pF: about 6.6 µs and 9.6 µs to 0.7 VDD)
/// are well inside it; a line still low after it is held by something
/// else. Kept by the user 2026-12-01.
pub const RISE_WAIT_US: u32 = 50;

/// Wait (at least [`RISE_WAIT_US`] before giving up) for a released line
/// to read high.
fn rise<P: OpenDrainPair>(p: &mut P, high: fn(&mut P) -> bool) -> bool {
    let end = p.now_us().saturating_add(u64::from(RISE_WAIT_US) + 1);
    loop {
        if high(p) {
            return true;
        }
        if p.now_us() >= end {
            return high(p);
        }
    }
}

/// Release SCL and wait for it to rise, then hold the high half.
fn scl_high_half(p: &mut impl OpenDrainPair) -> bool {
    p.scl(true);
    if !rise(p, |p| p.scl_high()) {
        return false;
    }
    wait_us(p, HALF_BIT_US);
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
/// Bounded: at most 9 clocks + STOP, 22 half bits of at least 5 µs (about
/// 0.13 ms with the 1 µs rounding) plus the rise times (11 SCL rises and
/// the last SDA rise; each ends when the line reads high, or after about
/// [`RISE_WAIT_US`] for a held line): about 0.15-0.2 ms on a healthy bus,
/// at most about 0.7 ms.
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
        wait_us(p, HALF_BIT_US);
        if !scl_high_half(p) {
            return Recovery::SclStuck;
        }
    }
    if !p.sda_high() {
        return Recovery::SdaStuck;
    }
    // STOP: SDA low while SCL low, SCL high, then SDA high.
    p.scl(false);
    wait_us(p, HALF_BIT_US);
    p.sda(false);
    wait_us(p, HALF_BIT_US);
    if !scl_high_half(p) {
        return Recovery::SclStuck;
    }
    p.sda(true);
    let sda = rise(p, |p| p.sda_high());
    wait_us(p, HALF_BIT_US);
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
        mode: EddyProbeBusMode::DEFAULT,
    };
    const SKR_BOARD: BuiltBus = BuiltBus {
        board_index: Some(0),
        scl: 0x16,
        sda: 0x17,
        mode: EddyProbeBusMode::DEFAULT,
    };
    const D: u8 = 0;

    #[test]
    fn bus_check_pins() {
        let pins = |scl, sda| EddyProbeBus::Pins { scl, sda };
        assert_eq!(check_bus(&SKR_PINS, pins(0x18, 0x19), D), Ok(()));
        // Swapped, other pins, unresolved pin, a board bus the image is not.
        assert_eq!(
            check_bus(&SKR_PINS, pins(0x19, 0x18), D),
            Err(EddyProbeError::Bus)
        );
        assert_eq!(
            check_bus(&SKR_PINS, pins(0x16, 0x17), D),
            Err(EddyProbeError::Bus)
        );
        assert_eq!(
            check_bus(&SKR_PINS, pins(0xFF, 0xFF), D),
            Err(EddyProbeError::Bus)
        );
        assert_eq!(
            check_bus(&SKR_PINS, EddyProbeBus::Board(0), D),
            Err(EddyProbeError::Bus)
        );
    }

    #[test]
    fn bus_check_board_bus() {
        assert_eq!(check_bus(&SKR_BOARD, EddyProbeBus::Board(0), D), Ok(()));
        assert_eq!(
            check_bus(&SKR_BOARD, EddyProbeBus::Board(1), D),
            Err(EddyProbeError::Bus)
        );
        // The config may name the board bus's own pins (PB6/PB7).
        assert!(bus_matches(
            &SKR_BOARD,
            EddyProbeBus::Pins {
                scl: 0x16,
                sda: 0x17
            }
        ));
        assert!(!bus_matches(
            &SKR_BOARD,
            EddyProbeBus::Pins {
                scl: 0x18,
                sda: 0x19
            }
        ));
    }

    #[test]
    fn bus_check_mode() {
        // The first-run SKR bus: EXP1.8/EXP1.6 (PA9/PA10), 100 kHz,
        // internal pull-ups. The config must say the same.
        let slow = EddyProbeBusMode {
            khz: kiseki_proto::EDDY_PROBE_I2C_KHZ_STANDARD,
            internal_pull_ups: true,
        };
        let built = BuiltBus {
            board_index: None,
            scl: 0x09,
            sda: 0x0A,
            mode: slow,
        };
        let pins = EddyProbeBus::Pins {
            scl: 0x09,
            sda: 0x0A,
        };
        assert_eq!(slow.code(), 3);
        assert_eq!(EddyProbeBusMode::DEFAULT.code(), 0);
        assert_eq!(check_bus(&built, pins, slow.code()), Ok(()));
        assert_eq!(check_bus(&built, pins, D), Err(EddyProbeError::Bus));
        let no_pu = EddyProbeBusMode {
            internal_pull_ups: false,
            ..slow
        };
        assert_eq!(
            check_bus(&built, pins, no_pu.code()),
            Err(EddyProbeError::Bus)
        );
        let fast_pu = EddyProbeBusMode { khz: 400, ..slow };
        assert_eq!(
            check_bus(&built, pins, fast_pu.code()),
            Err(EddyProbeError::Bus)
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
        assert_eq!(config_error(true), EddyProbeError::NoChip);
        assert_eq!(config_error(false), EddyProbeError::Bus);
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
    /// rising edges; `scl_short` = SCL held low. Real time runs in ns;
    /// the pair's clock is whole µs (floor), like a 1 MHz timer read at
    /// any phase, and each clock reading costs `step_ns` (one loop pass).
    struct Bus {
        scl_rel: bool,
        sda_rel: bool,
        hold: u32,
        scl_short: bool,
        sda_short: bool,
        clocks: u32,
        stop: bool,
        /// Time a released SCL needs to read high, ns (slow pull-up).
        rise_ns: u64,
        /// When SCL was last released, ns.
        rel_at: u64,
        /// Shortest time SCL read high before being pulled low again
        /// (after its rise), and shortest low time, ns.
        min_high: u64,
        min_low: u64,
        now_ns: u64,
        step_ns: u64,
        high_at: Option<u64>,
        low_at: Option<u64>,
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
                rise_ns: 0,
                rel_at: 0,
                min_high: u64::MAX,
                min_low: u64::MAX,
                // An odd phase against the µs clock.
                now_ns: 999,
                step_ns: 250,
                high_at: None,
                low_at: None,
            }
        }
    }

    impl OpenDrainPair for Bus {
        fn scl(&mut self, release: bool) {
            if release && !self.scl_rel && !self.scl_short {
                self.clocks += 1;
                self.hold = self.hold.saturating_sub(1);
                self.rel_at = self.now_ns;
                if let Some(t) = self.low_at.take() {
                    self.min_low = self.min_low.min(self.now_ns - t);
                }
            }
            if !release && self.scl_rel {
                if let Some(t) = self.high_at.take() {
                    self.min_high = self.min_high.min(self.now_ns - t);
                }
                self.low_at = Some(self.now_ns);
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
            let h = self.scl_rel && !self.scl_short && self.now_ns - self.rel_at >= self.rise_ns;
            if h && self.high_at.is_none() {
                self.high_at = Some(self.now_ns);
            }
            h
        }
        fn sda_high(&mut self) -> bool {
            self.sda_high_now(self.sda_rel)
        }
        fn now_us(&mut self) -> u64 {
            self.now_ns += self.step_ns;
            self.now_ns / 1_000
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
        // 9 clocks + STOP at about 10 µs a clock, no rise time.
        assert!(b.now_ns < 200_000, "{} ns", b.now_ns);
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
        b.rise_ns = 12_000;
        assert_eq!(recover(&mut b), Recovery::Free);
        assert_eq!(b.clocks, 5 + 1);
        assert!(b.stop);
        assert!(b.min_high >= 5_000, "high half {} ns", b.min_high);
        // A rise slower than RISE_WAIT_US is a held line.
        let mut b = Bus::new(0);
        b.rise_ns = 1_000_000;
        assert_eq!(recover(&mut b), Recovery::SclStuck);
        assert!(b.now_ns < 53_000, "{} ns", b.now_ns);
    }

    /// The waits are lower bounds in time, whatever a clock reading
    /// costs and wherever in a µs the wait starts (`ldc` review finding 3:
    /// pass-counted waits gave a 4 µs half bit and a 25 µs rise bound).
    #[test]
    fn bus_clear_waits_are_time_lower_bounds() {
        for step_ns in [1, 37, 250, 999, 1_000, 1_700] {
            for phase in [0, 1, 500, 999] {
                // Half bits: both halves of every clock at least 5 µs.
                let mut b = Bus::new(9);
                b.step_ns = step_ns;
                b.now_ns = phase;
                assert_eq!(recover(&mut b), Recovery::Free);
                assert!(b.min_high >= 5_000, "high {} ns ({step_ns})", b.min_high);
                assert!(b.min_low >= 5_000, "low {} ns ({step_ns})", b.min_low);
                // Rise wait: a held SCL is given at least 50 µs.
                let mut b = Bus::new(0);
                b.step_ns = step_ns;
                b.now_ns = phase;
                b.rise_ns = u64::MAX / 2;
                assert_eq!(recover(&mut b), Recovery::SclStuck);
                let waited = b.now_ns - phase;
                assert!(
                    (50_000..53_000 + 2 * step_ns).contains(&waited),
                    "rise wait {waited} ns ({step_ns}, {phase})"
                );
                // Any wait.
                let mut b = Bus::new(0);
                b.step_ns = step_ns;
                b.now_ns = phase;
                wait_us(&mut b, 5);
                assert!(b.now_ns - phase >= 5_000);
            }
        }
    }
}
