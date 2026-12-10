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

/// The I2C bus this image was built for (`i2c-bus`): the pins
/// are fixed at build time, so the host's requested bus is only checked
/// against them ([`check_bus`]). Clock and pull-ups are not part of the
/// build: the device applies the requested mode at run time (user
/// decision 2026-12-02).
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
pub fn bus_matches(built: &BuiltBus, requested: EddyProbeBus) -> bool {
    match requested {
        EddyProbeBus::Board(n) => built.board_index == Some(n),
        EddyProbeBus::Pins { scl, sda } => scl == built.scl && sda == built.sda,
    }
}

/// [`bus_matches`] and a mode byte this protocol defines
/// ([`EddyProbeBusMode::from_code`]), as a configuration result: the mode to
/// drive the bus at, or [`EddyProbeError::Bus`], refused before any bus
/// traffic.
pub fn check_bus(
    built: &BuiltBus,
    requested: EddyProbeBus,
    mode: u8,
) -> Result<EddyProbeBusMode, EddyProbeError> {
    match EddyProbeBusMode::from_code(mode) {
        Some(m) if bus_matches(built, requested) => Ok(m),
        _ => Err(EddyProbeError::Bus),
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
    /// A line the MCU pulls low still reads high
    /// ([`busy_flag_sequence`]'s checks): the pin does not reach the line.
    NotDriven,
}

/// The STM32F1 I2C errata's GPIO sequence that unlocks the analog filter
/// holding BUSY set: ST errata ES0340 Rev 17 (STM32F101xC/D/E,
/// STM32F103xC/D/E) section 2.9.7, p. 23, and ES096 Rev 15
/// (STM32F10xx8/B medium density) section 2.8.7, p. 20, the same text.
/// Its steps 2 to 11, on the pins as open-drain GPIOs with the peripheral
/// off (step 1 is the caller's): both lines released and checked high,
/// SDA low and checked (a START), SCL low and checked, SCL released and
/// checked (one clock), SDA released and checked (a STOP). Steps 12 to 15
/// (pins back to the peripheral, SWRST, PE) are the driver's.
///
/// The errata lists the steps with no timing; done back to back they are
/// a START, a clock and a STOP a few hundred ns apart, which some devices
/// miss or take as a STOP in the middle of a byte and are left out of
/// step (an LDC1612 then NACKs the first real transfer, K-614). So every
/// step here is followed by at least [`HALF_BIT_US`] ([`wait_us`]), every
/// released line is given [`RISE_WAIT_US`] to read high (as in
/// [`recover`]), and the caller follows with [`recover_full`].
///
/// A failed check stops the sequence with both lines released: a line
/// that does not read high is held ([`Recovery::SclStuck`],
/// [`Recovery::SdaStuck`]), one that does not read low when pulled low is
/// [`Recovery::NotDriven`]. Bounded: 5 half bits plus at most 4 rise
/// waits, under about 0.25 ms.
pub fn busy_flag_sequence(p: &mut impl OpenDrainPair) -> Recovery {
    let r = busy_flag_steps(p);
    if r != Recovery::Free {
        p.scl(true);
        p.sda(true);
    }
    r
}

fn busy_flag_steps(p: &mut impl OpenDrainPair) -> Recovery {
    // 2, 3: both released, both high.
    p.scl(true);
    p.sda(true);
    if !rise(p, |p| p.scl_high()) {
        return Recovery::SclStuck;
    }
    if !rise(p, |p| p.sda_high()) {
        return Recovery::SdaStuck;
    }
    wait_us(p, HALF_BIT_US);
    // 4, 5: SDA low (START).
    // A line pulled low is checked after its half bit (the input
    // synchroniser and the fall are then long past).
    p.sda(false);
    wait_us(p, HALF_BIT_US);
    if p.sda_high() {
        return Recovery::NotDriven;
    }
    // 6, 7: SCL low.
    p.scl(false);
    wait_us(p, HALF_BIT_US);
    if p.scl_high() {
        return Recovery::NotDriven;
    }
    // 8, 9: SCL released (the clock's high half).
    p.scl(true);
    if !rise(p, |p| p.scl_high()) {
        return Recovery::SclStuck;
    }
    wait_us(p, HALF_BIT_US);
    // 10, 11: SDA released while SCL is high (STOP).
    p.sda(true);
    if !rise(p, |p| p.sda_high()) {
        return Recovery::SdaStuck;
    }
    wait_us(p, HALF_BIT_US);
    Recovery::Free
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
    clear(p, false)
}

/// Full bus recovery: like [`recover`], but always 9 clocks with SDA
/// released, whatever SDA reads, then the STOP. A device left mid-byte
/// with SDA released (it is receiving, or sending a 1) is not seen by
/// [`recover`], which only clocks while SDA reads low; the 9 clocks run
/// any such byte and its acknowledge slot out (the master's released SDA
/// is a NACK to a sending device), and the STOP that follows then comes
/// at a byte boundary, which every device takes as the end of the
/// transfer. Bounds as [`recover`] (9 clocks + STOP: about 0.2 ms on a
/// healthy bus, at most about 0.7 ms). Used on the STM32F1 after
/// [`busy_flag_sequence`] (K-614).
pub fn recover_full(p: &mut impl OpenDrainPair) -> Recovery {
    clear(p, true)
}

/// The bus clear of [`recover`] (`always` false: clock while SDA reads
/// low) and [`recover_full`] (`always` true: 9 clocks regardless).
fn clear(p: &mut impl OpenDrainPair, always: bool) -> Recovery {
    p.sda(true);
    if !scl_high_half(p) {
        return Recovery::SclStuck;
    }
    for _ in 0..9 {
        if !always && p.sda_high() {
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
    };
    const SKR_BOARD: BuiltBus = BuiltBus {
        board_index: Some(0),
        scl: 0x16,
        sda: 0x17,
    };
    const D: u8 = 0;

    #[test]
    fn bus_check_pins() {
        let pins = |scl, sda| EddyProbeBus::Pins { scl, sda };
        assert_eq!(
            check_bus(&SKR_PINS, pins(0x18, 0x19), D),
            Ok(EddyProbeBusMode::DEFAULT)
        );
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
        assert_eq!(
            check_bus(&SKR_BOARD, EddyProbeBus::Board(0), D),
            Ok(EddyProbeBusMode::DEFAULT)
        );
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
        // Every defined mode is accepted on the built bus and decoded; an
        // undefined bit is refused.
        let pins = EddyProbeBus::Pins {
            scl: 0x18,
            sda: 0x19,
        };
        for khz in [100, 400] {
            for internal_pull_ups in [false, true] {
                let m = EddyProbeBusMode {
                    khz,
                    internal_pull_ups,
                };
                assert_eq!(check_bus(&SKR_PINS, pins, m.code()), Ok(m));
                assert_eq!(EddyProbeBusMode::from_code(m.code()), Some(m));
            }
        }
        assert_eq!(EddyProbeBusMode::DEFAULT.code(), 0);
        for bad in [4u8, 0x80, 0xFF] {
            assert_eq!(check_bus(&SKR_PINS, pins, bad), Err(EddyProbeError::Bus));
        }
        // A wrong bus is refused whatever the mode.
        assert_eq!(
            check_bus(&SKR_PINS, EddyProbeBus::Board(0), 3),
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

    #[test]
    fn full_recovery_always_clocks_nine_times() {
        // Idle bus: `recover` sends only the STOP, `recover_full` 9 clocks
        // and the STOP.
        let mut b = Bus::new(0);
        assert_eq!(recover_full(&mut b), Recovery::Free);
        assert_eq!(b.clocks, 9 + 1);
        assert!(b.stop);
        assert!(b.min_high >= 5_000 && b.min_low >= 5_000);
        // A device holding SDA for 3 clocks: still 9.
        let mut b = Bus::new(3);
        assert_eq!(recover_full(&mut b), Recovery::Free);
        assert_eq!(b.clocks, 9 + 1);
        // Stuck lines, bounded as `recover`.
        let mut b = Bus::new(100);
        assert_eq!(recover_full(&mut b), Recovery::SdaStuck);
        assert_eq!(b.clocks, 9);
        let mut b = Bus::new(0);
        b.scl_short = true;
        assert_eq!(recover_full(&mut b), Recovery::SclStuck);
        assert!(b.now_ns < 53_000, "{} ns", b.now_ns);
    }

    /// One line change seen by [`Pins`]: (time ns, line, released).
    type Edge = (u64, char, bool);

    /// Two lines with external pull-ups that record every change of
    /// what the MCU drives; `rise_ns` to read high after release;
    /// `held` = a line held low by something else; `undriven` = a line
    /// that reads high whatever the MCU drives.
    struct Pins {
        now_ns: u64,
        step_ns: u64,
        rise_ns: u64,
        scl_rel: bool,
        sda_rel: bool,
        scl_at: u64,
        sda_at: u64,
        held: Option<char>,
        undriven: Option<char>,
        edges: Vec<Edge>,
    }

    impl Pins {
        fn new() -> Self {
            Self {
                now_ns: 333,
                step_ns: 250,
                rise_ns: 0,
                scl_rel: true,
                sda_rel: true,
                scl_at: 0,
                sda_at: 0,
                held: None,
                undriven: None,
                edges: Vec::new(),
            }
        }
        fn reads(&self, line: char, rel: bool, at: u64) -> bool {
            if self.undriven == Some(line) {
                return true;
            }
            rel && self.held != Some(line) && self.now_ns - at >= self.rise_ns
        }
    }

    impl OpenDrainPair for Pins {
        fn scl(&mut self, release: bool) {
            if release != self.scl_rel {
                self.edges.push((self.now_ns, 'C', release));
                self.scl_at = self.now_ns;
            }
            self.scl_rel = release;
        }
        fn sda(&mut self, release: bool) {
            if release != self.sda_rel {
                self.edges.push((self.now_ns, 'D', release));
                self.sda_at = self.now_ns;
            }
            self.sda_rel = release;
        }
        fn scl_high(&mut self) -> bool {
            self.reads('C', self.scl_rel, self.scl_at)
        }
        fn sda_high(&mut self) -> bool {
            self.reads('D', self.sda_rel, self.sda_at)
        }
        fn now_us(&mut self) -> u64 {
            self.now_ns += self.step_ns;
            self.now_ns / 1_000
        }
    }

    #[test]
    fn busy_flag_sequence_is_start_clock_stop_with_half_bits() {
        for step_ns in [1, 250, 999, 1_700] {
            for rise_ns in [0, 12_000] {
                let mut p = Pins::new();
                p.step_ns = step_ns;
                p.rise_ns = rise_ns;
                let t0 = p.now_ns;
                assert_eq!(busy_flag_sequence(&mut p), Recovery::Free);
                let order: Vec<(char, bool)> = p.edges.iter().map(|e| (e.1, e.2)).collect();
                // START (SDA low, SCL high), SCL low, SCL high, STOP.
                assert_eq!(
                    order,
                    [('D', false), ('C', false), ('C', true), ('D', true)]
                );
                // At least a half bit before the first edge (both lines
                // seen high), between edges (plus the rise of a released
                // line), and after the STOP.
                let half = u64::from(HALF_BIT_US) * 1_000;
                assert!(p.edges[0].0 - t0 >= half);
                for w in p.edges.windows(2) {
                    let rise = if w[0].2 { rise_ns } else { 0 };
                    assert!(
                        w[1].0 - w[0].0 >= half + rise,
                        "{w:?} ({step_ns}, {rise_ns})"
                    );
                }
                assert!(p.now_ns - p.edges[3].0 >= half + rise_ns);
                // Both released at the end; bounded.
                assert!(p.scl_rel && p.sda_rel);
                assert!(p.now_ns - t0 < 250_000, "{} ns", p.now_ns - t0);
            }
        }
    }

    #[test]
    fn busy_flag_sequence_stops_on_a_failed_check_with_lines_released() {
        for (held, undriven, want, edges) in [
            // Held low before the start: nothing driven.
            (Some('C'), None, Recovery::SclStuck, 0),
            (Some('D'), None, Recovery::SdaStuck, 0),
            // A pin that cannot pull its line low.
            (None, Some('D'), Recovery::NotDriven, 2),
            (None, Some('C'), Recovery::NotDriven, 4),
        ] {
            let mut p = Pins::new();
            p.held = held;
            p.undriven = undriven;
            let t0 = p.now_ns;
            assert_eq!(busy_flag_sequence(&mut p), want, "{held:?} {undriven:?}");
            assert_eq!(p.edges.len(), edges, "{:?}", p.edges);
            assert!(p.scl_rel && p.sda_rel);
            // At most the rise waits and half bits.
            assert!(p.now_ns - t0 < 250_000);
        }
        // A line held for longer than the rise wait gives up after it.
        let mut p = Pins::new();
        p.rise_ns = u64::MAX / 2;
        let t0 = p.now_ns;
        assert_eq!(busy_flag_sequence(&mut p), Recovery::SclStuck);
        assert!((50_000..53_000).contains(&(p.now_ns - t0)));
    }
}
