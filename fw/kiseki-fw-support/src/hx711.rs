// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! HX711 load-cell reader (`docs/load-cell.md` "Firmware"): the decisions
//! of the reader task, independent of the chip's pins and of the clock,
//! so the host tests run them against a simulated chip.
//!
//! Chip facts (Avia Semiconductor HX711 datasheet, English, 2009-06):
//!
//! - DOUT high: no conversion ready; DOUT low: ready. 25 to 27 PD_SCK
//!   pulses shift out 24 bits MSB first; the 25th pulls DOUT high again
//!   (p. 4).
//! - Pulses per reading choose the next conversion's input: 25 channel A
//!   gain 128, 26 channel B gain 32, 27 channel A gain 64 (p. 4, Table 3).
//! - PD_SCK high time 0.2 µs min, 1 µs typical, 50 µs max (T3); low time
//!   0.2 µs min (T4); data valid at most 0.1 µs after the rising edge (T2)
//!   (p. 5).
//! - PD_SCK high for more than 60 µs powers the chip down; returning low
//!   resets it to channel A gain 128 (p. 5).
//! - Settling after a reset or a gain change: 400 ms at 10 SPS, 50 ms at
//!   80 SPS (p. 3): four conversion periods at either rate.
//!
//! The board code supplies one pulse ([`Hx711Bus::pulse`]): high for a few
//! µs (well under 50 µs) with interrupts masked only while PD_SCK is high
//! (an interrupt can never stretch a high phase towards the power-down),
//! DOUT sampled at the end of the high phase, then low for at least 1 µs
//! with interrupts on.

use kiseki_proto::{LoadCellFailure, LoadCellReading};

/// DOUT poll period while waiting for data-ready, µs. A reading is stamped
/// when its data-ready is seen, so this is the stamp's spread (0.5 ms is
/// 1.5 µm at 3 mm/s).
pub const POLL_US: u32 = 500;

/// Poll period with no configuration, µs.
pub const IDLE_US: u32 = 10_000;

/// PD_SCK held high for a reset, µs: well over the 60 µs power-down
/// (p. 5).
pub const RESET_HIGH_US: u32 = 200;

/// Readings dropped after a reset and again after a gain change: the
/// settling time is four conversion periods (p. 3).
pub const SETTLE_READINGS: u8 = 4;

/// The first data-ready after a reset may take this many ready timeouts
/// (settling, and a first conversion that starts only at the reset).
pub const FIRST_READY_TIMEOUTS: u32 = 3;

/// The chip's two lines as the board code drives them.
pub trait Hx711Bus {
    /// DOUT reads high (no conversion ready).
    fn dout_high(&mut self) -> bool;
    /// Drive PD_SCK (a reset holds it high).
    fn set_sck(&mut self, high: bool);
    /// One clock pulse: PD_SCK high for a few µs with interrupts masked,
    /// DOUT sampled before it falls, then low for at least 1 µs. Returns
    /// the DOUT level sampled (`true` = 1).
    fn pulse(&mut self) -> bool;
}

/// What the reader runs under: the fw-core configuration's parts the
/// reader needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReaderConfig {
    /// Pulses per reading (`LoadCellGain::pulses`, 25 to 27).
    pub pulses: u8,
    /// No data-ready for this long is `NoDataReady`, µs.
    pub ready_timeout_us: u32,
    /// The configuration's generation (`LinkCtx::load_cell_config`).
    pub generation: u32,
}

/// The result of one [`Reader::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// A reading for fw-core, with the generation it was read under.
    pub reading: Option<(u32, LoadCellReading)>,
    /// Call again after this long, µs.
    pub wait_us: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Not configured: PD_SCK low, the chip left alone.
    Idle,
    /// PD_SCK high since `since` (power-down for the reset).
    Reset { since: u32 },
    /// Waiting for data-ready since `since`; `first` until the first
    /// reading after the reset.
    Waiting { since: u32, first: bool },
}

/// The reader's state (one per chip).
#[derive(Debug, Clone, Copy)]
pub struct Reader {
    phase: Phase,
    generation: Option<u32>,
    /// Good readings still to drop (settling).
    discard: u8,
    /// The gain's settling is still to come (a gain other than A128: the
    /// first reading's pulses switch it).
    gain_switch: bool,
}

impl Default for Reader {
    fn default() -> Self {
        Self::new()
    }
}

impl Reader {
    /// Idle, PD_SCK assumed low.
    pub const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            generation: None,
            discard: 0,
            gain_switch: false,
        }
    }

    /// One step at time `now_us` (a free-running µs counter; wrapping is
    /// fine) under `cfg` (`None`: not configured).
    pub fn step(
        &mut self,
        now_us: u32,
        cfg: Option<ReaderConfig>,
        bus: &mut impl Hx711Bus,
    ) -> Step {
        let Some(cfg) = cfg else {
            if self.phase != Phase::Idle {
                bus.set_sck(false);
            }
            *self = Self::new();
            return Step {
                reading: None,
                wait_us: IDLE_US,
            };
        };
        if self.generation != Some(cfg.generation) {
            // A new configuration: reset the chip (power-down, then low).
            bus.set_sck(true);
            self.generation = Some(cfg.generation);
            self.phase = Phase::Reset { since: now_us };
            return Step {
                reading: None,
                wait_us: RESET_HIGH_US,
            };
        }
        match self.phase {
            Phase::Idle => {
                // Configured with this generation but idle cannot happen
                // (the generation is cleared with the phase); start over.
                self.generation = None;
                Step {
                    reading: None,
                    wait_us: POLL_US,
                }
            }
            Phase::Reset { since } => {
                if now_us.wrapping_sub(since) < RESET_HIGH_US {
                    return Step {
                        reading: None,
                        wait_us: RESET_HIGH_US.saturating_sub(now_us.wrapping_sub(since)),
                    };
                }
                bus.set_sck(false);
                self.phase = Phase::Waiting {
                    since: now_us,
                    first: true,
                };
                self.discard = SETTLE_READINGS;
                self.gain_switch = cfg.pulses != 25;
                Step {
                    reading: None,
                    wait_us: POLL_US,
                }
            }
            Phase::Waiting { since, first } => {
                if !bus.dout_high() {
                    let reading = read(bus, cfg.pulses);
                    self.phase = Phase::Waiting {
                        since: now_us,
                        first: false,
                    };
                    let reading = match reading {
                        LoadCellReading::Raw(_) if self.discard > 0 => {
                            self.discard = self.discard.saturating_sub(1);
                            if self.discard == 0 && self.gain_switch {
                                // The first reading's pulses switched the
                                // gain: settle again.
                                self.gain_switch = false;
                                self.discard = SETTLE_READINGS;
                            }
                            None
                        }
                        r => Some((cfg.generation, r)),
                    };
                    return Step {
                        reading,
                        wait_us: POLL_US,
                    };
                }
                let timeout = if first {
                    cfg.ready_timeout_us.saturating_mul(FIRST_READY_TIMEOUTS)
                } else {
                    cfg.ready_timeout_us
                };
                if now_us.wrapping_sub(since) > timeout {
                    // Reported once per timeout while it lasts.
                    self.phase = Phase::Waiting {
                        since: now_us,
                        first: false,
                    };
                    return Step {
                        reading: Some((
                            cfg.generation,
                            LoadCellReading::Failed(LoadCellFailure::NoDataReady),
                        )),
                        wait_us: POLL_US,
                    };
                }
                Step {
                    reading: None,
                    wait_us: POLL_US,
                }
            }
        }
    }
}

/// Clock one conversion out (DOUT read low): 24 bits MSB first, then the
/// pulses up to `pulses` (25 to 27, clamped) that choose the next
/// conversion's gain. DOUT must read high after the last pulse; if it does
/// not, the line is held low (an open input on a pull-down reads "ready"
/// and all zeros) and the reading is `DoutStuckLow`.
pub fn read(bus: &mut impl Hx711Bus, pulses: u8) -> LoadCellReading {
    let mut v: u32 = 0;
    for _ in 0..24 {
        v = (v << 1) | u32::from(bus.pulse());
    }
    for _ in 24..pulses.clamp(25, 27) {
        bus.pulse();
    }
    if !bus.dout_high() {
        return LoadCellReading::Failed(LoadCellFailure::DoutStuckLow);
    }
    // 24-bit two's complement, sign-extended.
    LoadCellReading::Raw(((v << 8) as i32) >> 8)
}

#[cfg(test)]
#[allow(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::unwrap_used
)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// A simulated chip: conversions every `period_us`, DOUT low while one
    /// is ready, shifted out by pulses; PD_SCK high for a reset powers it
    /// down; the pulses after the 24th set the next gain.
    struct Chip {
        now: u32,
        period_us: u32,
        value: i32,
        ready: bool,
        next_at: u32,
        shift: u32,
        pulses: u8,
        sck: bool,
        sck_high_since: u32,
        powered_down: bool,
        resets: u32,
        gain_pulses: Vec<u8>,
        /// DOUT held low whatever the chip does (open input, pull-down).
        stuck_low: bool,
        /// No conversions at all.
        silent: bool,
        /// Every time PD_SCK was held high through `set_sck`, µs.
        highs: Vec<u32>,
        /// A pulse was asked for while PD_SCK was held high.
        pulse_while_high: bool,
    }

    impl Chip {
        fn new(period_us: u32) -> Self {
            Chip {
                now: 0,
                period_us,
                value: 0,
                ready: false,
                next_at: period_us,
                shift: 0,
                pulses: 0,
                sck: false,
                sck_high_since: 0,
                powered_down: false,
                resets: 0,
                gain_pulses: Vec::new(),
                stuck_low: false,
                silent: false,
                highs: Vec::new(),
                pulse_while_high: false,
            }
        }

        fn advance(&mut self, to: u32) {
            self.now = to;
            if self.sck && self.now - self.sck_high_since > 60 {
                self.powered_down = true;
            }
            if !self.powered_down && !self.silent && self.now >= self.next_at {
                // A conversion not read in time is replaced by the next.
                self.ready = true;
                self.shift = (self.value as u32) & 0xFF_FFFF;
                self.pulses = 0;
                while self.next_at <= self.now {
                    self.next_at += self.period_us;
                }
            }
        }
    }

    impl Hx711Bus for Chip {
        fn dout_high(&mut self) -> bool {
            if self.stuck_low {
                return false;
            }
            !self.ready
        }
        fn set_sck(&mut self, high: bool) {
            if high && !self.sck {
                self.sck_high_since = self.now;
            }
            if !high && self.sck {
                self.highs.push(self.now - self.sck_high_since);
            }
            if !high && self.sck && self.powered_down {
                self.powered_down = false;
                self.resets += 1;
                self.ready = false;
                self.next_at = self.now + self.period_us;
            }
            self.sck = high;
        }
        fn pulse(&mut self) -> bool {
            self.pulse_while_high |= self.sck;
            if self.stuck_low {
                return false;
            }
            self.pulses += 1;
            let bit = if self.pulses <= 24 {
                (self.shift >> (24 - u32::from(self.pulses))) & 1 == 1
            } else {
                true
            };
            if self.pulses == 25 {
                self.ready = false;
            }
            if self.pulses >= 25 {
                if self.pulses == 25 {
                    self.gain_pulses.push(25);
                } else if let Some(g) = self.gain_pulses.last_mut() {
                    *g = self.pulses;
                }
            }
            bit
        }
    }

    const CFG: ReaderConfig = ReaderConfig {
        pulses: 25,
        ready_timeout_us: 37_500,
        generation: 7,
    };

    /// Run the reader against `chip` until `until` µs; the readings.
    fn run(
        r: &mut Reader,
        chip: &mut Chip,
        cfg: Option<ReaderConfig>,
        until: u32,
    ) -> Vec<(u32, u32, LoadCellReading)> {
        let mut out = Vec::new();
        let mut n = 0;
        while chip.now < until && n < 1_000_000 {
            n += 1;
            let s = r.step(chip.now, cfg, chip);
            if let Some((g, x)) = s.reading {
                out.push((chip.now, g, x));
            }
            let t = chip.now + s.wait_us;
            chip.advance(t);
        }
        out
    }

    #[test]
    fn values_are_sign_extended_24_bit() {
        for v in [0, 1, -1, 0x7F_FFFF, -0x80_0000, 123_456, -200_000] {
            let mut c = Chip::new(12_500);
            c.value = v;
            c.advance(12_500);
            assert_eq!(read(&mut c, 25), LoadCellReading::Raw(v), "{v}");
            assert_eq!(c.gain_pulses, [25]);
        }
        let mut c = Chip::new(12_500);
        c.advance(12_500);
        let _ = read(&mut c, 27);
        assert_eq!(c.gain_pulses, [27]);
        // Out-of-range pulse counts are clamped to 25..=27.
        let mut c = Chip::new(12_500);
        c.advance(12_500);
        let _ = read(&mut c, 40);
        assert_eq!(c.gain_pulses, [27]);
    }

    #[test]
    fn a_configuration_resets_the_chip_and_drops_the_settling_readings() {
        let mut c = Chip::new(12_500);
        c.value = -200_000;
        let mut r = Reader::new();
        let out = run(&mut r, &mut c, Some(CFG), 200_000);
        assert_eq!(c.resets, 1);
        // Readings from about 5 periods after the reset (4 dropped).
        let (t0, g, x) = out[0];
        assert_eq!(g, 7);
        assert_eq!(x, LoadCellReading::Raw(-200_000));
        assert!((62_500..=63_200).contains(&t0), "{t0}");
        assert!(out.windows(2).all(|w| w[1].0 - w[0].0 == 12_500));
        // A new generation resets again.
        let cfg = ReaderConfig {
            generation: 8,
            ..CFG
        };
        let out = run(&mut r, &mut c, Some(cfg), 400_000);
        assert_eq!(c.resets, 2);
        assert!(out.iter().all(|o| o.1 == 8));
        assert!(out.len() >= 10);
    }

    #[test]
    fn another_gain_settles_twice() {
        let mut c = Chip::new(12_500);
        let mut r = Reader::new();
        let cfg = ReaderConfig { pulses: 26, ..CFG };
        let out = run(&mut r, &mut c, Some(cfg), 300_000);
        // Eight dropped: the reset's settling, then the gain switch's.
        assert!(out[0].0 >= 9 * 12_500, "{}", out[0].0);
        assert!(c.gain_pulses.iter().all(|g| *g == 26));
    }

    #[test]
    fn a_line_held_low_is_dout_stuck_low() {
        let mut c = Chip::new(12_500);
        c.stuck_low = true;
        let mut r = Reader::new();
        let out = run(&mut r, &mut c, Some(CFG), 10_000);
        assert!(!out.is_empty());
        assert!(
            out.iter()
                .all(|o| o.2 == LoadCellReading::Failed(LoadCellFailure::DoutStuckLow))
        );
    }

    #[test]
    fn no_data_ready_is_reported_after_the_timeout() {
        let mut c = Chip::new(12_500);
        c.silent = true;
        let mut r = Reader::new();
        let out = run(&mut r, &mut c, Some(CFG), 300_000);
        // First after three timeouts (the reset), then one per timeout.
        assert_eq!(
            out[0].2,
            LoadCellReading::Failed(LoadCellFailure::NoDataReady)
        );
        assert!(
            out[0].0 > 3 * 37_500 && out[0].0 < 3 * 37_500 + 2_000,
            "{}",
            out[0].0
        );
        assert!(out[1].0 - out[0].0 > 37_500 && out[1].0 - out[0].0 <= 38_500);
        // A chip that comes back reads again.
        c.silent = false;
        c.value = 5;
        let out = run(&mut r, &mut c, Some(CFG), 400_000);
        assert!(out.iter().any(|o| o.2 == LoadCellReading::Raw(5)));
    }

    #[test]
    fn unconfigured_leaves_the_clock_low() {
        let mut c = Chip::new(12_500);
        let mut r = Reader::new();
        let _ = run(&mut r, &mut c, Some(CFG), 50);
        assert!(c.sck);
        let out = run(&mut r, &mut c, None, 100_000);
        assert!(out.is_empty());
        assert!(!c.sck);
    }

    #[test]
    fn the_clock_is_never_high_long_but_for_the_reset() {
        // A reading's pulses are the bus's own; the reader holds PD_SCK
        // high only for a reset, and for at least RESET_HIGH_US.
        let mut c = Chip::new(12_500);
        c.value = 42;
        let mut r = Reader::new();
        let out = run(&mut r, &mut c, Some(CFG), 100_000);
        assert!(!c.sck);
        assert_eq!(c.resets, 1);
        assert!(out.iter().any(|o| o.2 == LoadCellReading::Raw(42)));
        // Two more configurations: one more reset each, nothing else.
        for generation in [8, 9] {
            let cfg = ReaderConfig { generation, ..CFG };
            let until = c.now + 100_000;
            let _ = run(&mut r, &mut c, Some(cfg), until);
        }
        assert_eq!(c.resets, 3);
        assert_eq!(c.highs.len(), 3, "{:?}", c.highs);
        assert!(c.highs.iter().all(|h| *h >= RESET_HIGH_US), "{:?}", c.highs);
        // Every pulse started with PD_SCK low.
        assert!(!c.pulse_while_high);
    }
}
