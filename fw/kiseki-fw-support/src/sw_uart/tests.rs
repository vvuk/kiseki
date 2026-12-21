// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The DMA-timed single-wire UART against a simulated line and TMC2209,
//! in ticks of the timers' kernel clock (200 MHz, as on the H723).
//!
//! The model: our transmit levels change at `(k + 1) bit` after the
//! transmit timer starts (`tx_offset` ticks after the sampling timer); the
//! MCU releases the line `release_delay` ticks after the trailing level.
//! The chip measures its bit time from our sync byte (auto-baud,
//! datasheet Rev. 1.09 p. 18) times `1 + clk_err`, decodes the request at
//! its own bit centres and answers a read SENDDELAY of its bit times after
//! the request's last stop bit. The capture samples the line at `(k + 1)
//! sample` (plus jitter, minus dropped samples, as a late DMA would).
extern crate std;
use super::*;
use kiseki_fw_core::tmc_uart;
use std::vec;
use std::vec::Vec;

const CLK: u32 = 200_000_000;
const BAUD: u32 = 115_200;

fn timing() -> Timing {
    Timing::for_clock(CLK, BAUD).unwrap()
}

/// Deterministic pseudo-random numbers (xorshift).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    /// Uniform in `-a ..= a`.
    fn pm(&mut self, a: i64) -> i64 {
        if a == 0 {
            return 0;
        }
        (self.next() % (2 * a as u64 + 1)) as i64 - a
    }
}

#[derive(Clone)]
struct Model {
    t: Timing,
    tx: Vec<u8>,
    /// Transmit timer start after the sampling timer's, ticks.
    tx_offset: f64,
    /// Release after the trailing level, ticks.
    release_delay: f64,
    /// Chip bit time error on top of what it measures.
    clk_err: f64,
    /// Chip SENDDELAY, bit times.
    senddelay: f64,
    present: bool,
    /// Value the chip returns for a read.
    value: u32,
    /// Reply tampering: truncate to n bytes, stop bit of byte i low,
    /// replace the reply bytes.
    truncate: Option<usize>,
    break_stop: Option<usize>,
    reply_override: Option<Vec<u8>>,
    /// The line forced low from the start (a module or short holding it).
    stuck_low: bool,
    /// Forced levels: (from, to, level), ticks.
    force: Vec<(f64, f64, bool)>,
    /// Sampling jitter, +- ticks, seed; samples dropped (late DMA).
    jitter: i64,
    seed: u64,
    drop: Vec<usize>,
    /// Edge times are offset by this (counter wrap).
    base: u32,
    /// Capture length override (samples).
    samples: Option<usize>,
    /// The MCU still drives the line when the reply starts (a late release
    /// at SENDDELAY 0..1): what the line reads while both drive it. `None`:
    /// the model refuses such a run.
    overlap: Option<Overlap>,
    /// A driven line on a board that pulls it down: the MCU holds it high
    /// [`HOLD_BITS`] past the trailing level (a read; a write never
    /// releases), the line reads low whenever nobody drives it, and the
    /// module drives it high `chip_lead` ticks before its start bit until
    /// four of its bit times after its last stop bit.
    driven: bool,
    chip_lead: f64,
}

/// The line level while the MCU's push-pull high and the module's reply
/// both drive it (not specified: either side may win, or neither).
#[derive(Clone, Copy)]
enum Overlap {
    /// The MCU wins: reads high.
    Ours,
    /// The module wins: reads the reply.
    Theirs,
    /// Undefined: pseudo-random per tick from this seed.
    Random(u64),
}

impl Model {
    fn read(reg: u8) -> Self {
        let tx = tmc_uart::build(0, tmc_uart::Op::Read { reg })
            .unwrap()
            .bytes()
            .to_vec();
        Self {
            t: timing(),
            tx,
            tx_offset: 12.0,
            release_delay: 400.0,
            clk_err: 0.0,
            senddelay: 24.0,
            present: true,
            value: 0x1234_5678,
            truncate: None,
            break_stop: None,
            reply_override: None,
            stuck_low: false,
            force: Vec::new(),
            jitter: 0,
            seed: 0x9E37_79B9_7F4A_7C15,
            drop: Vec::new(),
            base: 1_000,
            samples: None,
            overlap: None,
            driven: false,
            chip_lead: 0.0,
        }
    }

    fn write() -> Self {
        let mut m = Self::read(0);
        m.tx = tmc_uart::build(
            0,
            tmc_uart::Op::Write {
                reg: 0x00,
                value: 0x1C0,
            },
        )
        .unwrap()
        .bytes()
        .to_vec();
        m
    }

    fn is_read(&self) -> bool {
        self.tx.len() == tmc_uart::READ_REQUEST_LEN
    }

    fn levels(&self) -> Vec<bool> {
        let mut v = Vec::new();
        let n = if self.driven && self.is_read() {
            tx_levels_held(&self.tx, HOLD_BITS, |l| v.push(l))
        } else {
            tx_levels(&self.tx, |l| v.push(l))
        };
        assert_eq!(n, v.len());
        v
    }

    /// Our driven level at `x` (before the release).
    fn ours(&self, x: f64) -> bool {
        let lv = self.levels();
        let bit = self.t.bit as f64;
        let k = ((x - self.tx_offset) / bit).floor() as i64 - 1;
        if k < 0 {
            true
        } else {
            lv.get(k as usize).copied().unwrap_or(true)
        }
    }

    fn tx_end(&self) -> f64 {
        self.tx_offset + (self.levels().len() as f64) * self.t.bit as f64
    }

    fn release(&self) -> f64 {
        if self.driven && !self.is_read() {
            return f64::INFINITY;
        }
        self.tx_end() + self.release_delay
    }

    /// What the chip decodes from our transmission (its own sampling).
    fn chip_decoded(&self) -> (Vec<u8>, f64, f64) {
        let bit = self.t.bit as f64;
        // Our first start edge.
        let first = self.tx_offset + (RECOVERY_BITS as f64 + 1.0) * bit;
        // Auto-baud: the sync nibble's edges, then the chip's own error.
        let cb = bit * (1.0 + self.clk_err);
        let mut out = Vec::new();
        let mut t0 = first;
        let mut last_stop_end = first;
        for _ in 0..self.tx.len() {
            // Find the start edge (scan at fine steps from t0).
            let mut s = t0;
            while self.ours(s) && s < t0 + 3.0 * bit {
                s += 1.0;
            }
            let mut b = 0u8;
            for k in 0..8 {
                if self.ours(s + (1.5 + k as f64) * cb) {
                    b |= 1 << k;
                }
            }
            out.push(b);
            last_stop_end = s + 10.0 * cb;
            t0 = s + 9.5 * cb;
        }
        (out, last_stop_end, cb)
    }

    fn reply_bytes(&self) -> Vec<u8> {
        if let Some(r) = &self.reply_override {
            return r.clone();
        }
        let (dec, _, _) = self.chip_decoded();
        match tmc_uart::parse_request(&dec) {
            Some(tmc_uart::Request::Read { reg, .. }) if self.present => {
                let mut r = tmc_uart::build_reply(reg, self.value).to_vec();
                if let Some(n) = self.truncate {
                    r.truncate(n);
                }
                r
            }
            _ => Vec::new(),
        }
    }

    /// The line at `x`, ticks from the sampling timer's start.
    fn line(&self, x: f64, reply: &[u8], reply_start: f64, cb: f64) -> bool {
        for &(a, b, l) in &self.force {
            if x >= a && x < b {
                return l;
            }
        }
        if self.stuck_low {
            return false;
        }
        if x < self.release() {
            return match self.overlap {
                Some(Overlap::Theirs) if x >= reply_start => {
                    self.reply_level(x, reply, reply_start, cb)
                }
                Some(Overlap::Random(seed)) if x >= reply_start => {
                    Rng(seed ^ (x as u64).wrapping_mul(0x9E37_79B9) | 1).next() & 1 != 0
                }
                _ => self.ours(x),
            };
        }
        if self.driven {
            // Released: the board's pull-down, unless the module drives.
            let reply_end = reply_start + (reply.len() as f64 * 10.0 + 4.0) * cb;
            if reply.is_empty() || x < reply_start - self.chip_lead || x >= reply_end {
                return false;
            }
        }
        self.reply_level(x, reply, reply_start, cb)
    }

    /// The module's level at `x` (idle high outside its reply).
    fn reply_level(&self, x: f64, reply: &[u8], reply_start: f64, cb: f64) -> bool {
        let rel = x - reply_start;
        if rel < 0.0 {
            return true;
        }
        let i = (rel / (10.0 * cb)).floor() as usize;
        let Some(&b) = reply.get(i) else {
            return true;
        };
        let k = ((rel - i as f64 * 10.0 * cb) / cb).floor() as usize;
        match k {
            0 => false,
            1..=8 => (b >> (k - 1)) & 1 != 0,
            _ => self.break_stop != Some(i),
        }
    }

    fn run(&self) -> (Result<(), DriverError>, Vec<u8>) {
        let t = self.t;
        let reply = self.reply_bytes();
        let (_, stop_end, cb) = self.chip_decoded();
        let reply_start = if self.reply_override.is_some() {
            // The chip's own decoding is not what is tested: answer after
            // our transmission.
            self.tx_end() + self.senddelay * cb
        } else {
            stop_end + self.senddelay * cb
        };
        if !reply.is_empty() && self.overlap.is_none() {
            assert!(
                reply_start > self.release(),
                "the chip replied while the MCU still drove the line"
            );
        }
        let rx_n = if self.is_read() {
            tmc_uart::REPLY_LEN
        } else {
            0
        };
        let n = self
            .samples
            .unwrap_or_else(|| rx_samples(&t, self.tx.len(), rx_n));
        assert!(n <= rx_samples_bound(self.tx.len(), rx_n));
        let mut rng = Rng(self.seed);
        let mut samples = Vec::with_capacity(n);
        let mut k = 0usize;
        while samples.len() < n {
            let x = ((k + 1) as f64) * t.sample as f64 + rng.pm(self.jitter) as f64;
            if !self.drop.contains(&k) {
                samples.push(self.line(x, &reply, reply_start, cb));
            }
            k += 1;
        }
        let end = (n as u32) * t.sample;
        let (first, edges) = sample_edges(samples, t.sample);
        let base = self.base;
        let edges = edges.map(move |e| Edge {
            t: e.t.wrapping_add(base),
            high: e.high,
        });
        let mut rx = vec![0u8; rx_n];
        let r = if self.driven {
            // The last sample taken while the MCU drove the line (sample
            // k at (k + 1) sample, strictly before the release).
            let rel = self.release();
            let released_at = if rel.is_finite() {
                ((rel / t.sample as f64).ceil() as u32 - 1) * t.sample
            } else {
                end
            };
            decode_released(&t, base, end, first, edges, &self.tx, &mut rx, released_at)
        } else {
            decode(&t, base, end, first, edges, &self.tx, &mut rx)
        };
        (r, rx)
    }

    fn read_value(&self) -> Result<u32, DriverError> {
        let (r, rx) = self.run();
        r?;
        let rx: [u8; tmc_uart::REPLY_LEN] = rx.try_into().unwrap();
        tmc_uart::parse_reply(0x06, &rx)
    }
}

#[test]
fn timing_for_the_h723_timer_clock() {
    let t = timing();
    // 200 MHz / 115200 = 1736.1; / (16 x 115200) = 108.5 -> 109.
    assert_eq!(
        t,
        Timing {
            bit: 1736,
            sample: 109
        }
    );
    assert_eq!(t.half_bits(1), 868);
    assert_eq!(Timing::for_clock(CLK, 0), None);
    // A clock too slow for 2-tick samples, or too fast for a 16-bit period.
    assert_eq!(Timing::for_clock(3_000_000, BAUD), None);
    assert_eq!(Timing::for_clock(u32::MAX, 9_000), None);
    // Every accepted timing stays inside the static buffer bound.
    for clk in [
        32_000_000u32,
        64_000_000,
        100_000_000,
        200_000_000,
        275_000_000,
    ] {
        for baud in [9_000u32, 57_600, 115_200, 250_000, 500_000] {
            if let Some(t) = Timing::for_clock(clk, baud) {
                for (tx, rx) in [(4, 8), (8, 0)] {
                    assert!(
                        rx_samples(&t, tx, rx) <= rx_samples_bound(tx, rx),
                        "{clk} {baud} {tx} {rx}"
                    );
                }
            }
        }
    }
}

/// The STM32F4 and GD32F425 lines (`socket_bus_f4.rs`): TIM1 and TIM8 at
/// the 144 MHz APB2 timer clock. The bit is exact, the sample 0.16 %
/// short of a sixteenth; reads and writes decode there with the chip off
/// by +-4 % and with DMA jitter, as at the H7's 200 MHz.
#[test]
fn timing_and_round_trips_at_the_f4_timer_clock() {
    let t = Timing::for_clock(144_000_000, BAUD).unwrap();
    // 144 MHz / 115200 = 1250 exactly; / (16 x 115200) = 78.125 -> 78.
    assert_eq!(
        t,
        Timing {
            bit: 1250,
            sample: 78
        }
    );
    // A read's capture: 208 bit times, 3 335 samples, inside the bound.
    assert_eq!(capture_bits(4, 8), 208);
    assert_eq!(rx_samples(&t, 4, 8), 3335);
    assert!(rx_samples(&t, 4, 8) <= rx_samples_bound(4, 8));
    assert!(rx_samples(&t, 8, 0) <= rx_samples_bound(8, 0));
    for e in [-0.04, 0.0, 0.04] {
        let mut m = Model::read(0x06);
        m.t = t;
        m.clk_err = e;
        // About 0.5 us of DMA latency on every sample.
        m.jitter = 72;
        assert_eq!(m.read_value(), Ok(0x1234_5678), "{e}");
        let mut w = Model::write();
        w.t = t;
        w.clk_err = e;
        let (dec, _, _) = w.chip_decoded();
        assert_eq!(dec, w.tx, "{e}");
        assert_eq!(w.run().0, Ok(()), "{e}");
    }
}

#[test]
fn transmit_levels_are_recovery_frames_and_a_trailing_high() {
    let mut v = Vec::new();
    let n = tx_levels(&[0x05, 0xA0], |l| v.push(l));
    assert_eq!(n, tx_len(2));
    assert_eq!(n, 12 + 20 + 1);
    assert!(v[..12].iter().all(|&l| l), "recovery idle high");
    // 0x05: start 0, bits 1 0 1 0 0 0 0 0 (LSB first), stop 1.
    let f0: Vec<bool> = [0, 1, 0, 1, 0, 0, 0, 0, 0, 1]
        .iter()
        .map(|&b| b == 1)
        .collect();
    assert_eq!(&v[12..22], &f0[..]);
    // 0xA0: 0 0 0 0 0 1 0 1.
    let f1: Vec<bool> = [0, 0, 0, 0, 0, 0, 1, 0, 1, 1]
        .iter()
        .map(|&b| b == 1)
        .collect();
    assert_eq!(&v[22..32], &f1[..]);
    assert!(v[32], "trailing high");
    let t = timing();
    assert_eq!(tx_ticks(&t, 2), 33 * 1736);
}

#[test]
fn read_round_trip() {
    let m = Model::read(0x06);
    let (dec, _, _) = m.chip_decoded();
    assert_eq!(dec, m.tx, "the chip decodes our request");
    assert_eq!(m.read_value(), Ok(0x1234_5678));
}

#[test]
fn write_is_decoded_by_the_chip_and_its_echo_checked() {
    let m = Model::write();
    let (dec, _, _) = m.chip_decoded();
    assert_eq!(dec, m.tx);
    assert_eq!(m.run().0, Ok(()));
}

#[test]
fn every_byte_value_decodes_with_sampling_jitter_and_counter_wrap() {
    // DMA request latency: +-0.5 us = 100 ticks of jitter on every sample;
    // the counter wraps in the middle of the transaction.
    for v in 0..=255u32 {
        let mut m = Model::read(0x06);
        m.value = v | (v << 8) | ((255 - v) << 16) | (v.rotate_left(3) << 24);
        m.jitter = 100;
        m.seed ^= u64::from(v) * 0x1_0001;
        m.base = u32::MAX - 150_000;
        assert_eq!(m.read_value(), Ok(m.value), "{v}");
    }
}

#[test]
fn dropped_samples_shift_the_timing_but_a_few_are_tolerated() {
    // Late DMA requests (each drops one sample: the rest come one period
    // early, cumulatively). Each byte re-synchronises on its start edge,
    // so only the drops inside one byte add up: one every 40 samples (4 a
    // byte, a quarter bit at the stop bit) is still read correctly.
    let mut m = Model::read(0x06);
    m.drop = (900..3400).step_by(40).collect();
    assert_eq!(m.read_value(), Ok(0x1234_5678));
    // One every 6 samples (2.7 a bit): the bits slide off and the read
    // fails, never with data.
    let mut m = Model::read(0x06);
    m.drop = (900..4000).step_by(6).collect();
    let r = m.read_value();
    assert!(r.is_err(), "{r:?}");
}

#[test]
fn receiver_tolerates_four_percent_and_fails_beyond_its_limit() {
    for e in [-0.04, -0.02, 0.0, 0.02, 0.04] {
        let mut m = Model::read(0x06);
        m.clk_err = e;
        assert_eq!(m.read_value(), Ok(0x1234_5678), "{e}");
    }
    for e in [-0.08, 0.08] {
        let mut m = Model::read(0x06);
        m.clk_err = e;
        // The chip's own decoding of our request fails too at this error;
        // force the reply so the receiver alone is tested.
        m.reply_override = Some(tmc_uart::build_reply(0x06, 0x0F0F_0F0F).to_vec());
        assert!(m.read_value().is_err(), "{e}");
    }
}

#[test]
fn a_reply_at_the_wrong_baud_is_an_error_not_data() {
    for e in [-0.5, 1.0] {
        let mut m = Model::read(0x06);
        m.clk_err = e;
        m.reply_override = Some(tmc_uart::build_reply(0x06, 0x55AA_33CC).to_vec());
        let r = m.read_value();
        assert!(r.is_err(), "{e}: {r:?}");
    }
}

#[test]
fn errors() {
    // No module: no start bit in the window.
    let mut m = Model::read(0x06);
    m.present = false;
    assert_eq!(m.read_value(), Err(DriverError::NoReply));
    // Truncated reply.
    let mut m = Model::read(0x06);
    m.truncate = Some(5);
    assert_eq!(m.read_value(), Err(DriverError::NoReply));
    // Capture shorter than the reply.
    let mut m = Model::read(0x06);
    m.samples = Some(rx_samples(&m.t, 4, 8) - 900);
    assert_eq!(m.read_value(), Err(DriverError::NoReply));
    // A stop bit low.
    let mut m = Model::read(0x06);
    m.break_stop = Some(3);
    assert_eq!(m.read_value(), Err(DriverError::Bus));
    // Line held low: our transmission does not read back.
    let mut m = Model::read(0x06);
    m.stuck_low = true;
    assert_eq!(m.read_value(), Err(DriverError::BadEcho));
    let mut m = Model::write();
    m.stuck_low = true;
    assert_eq!(m.run().0, Err(DriverError::BadEcho));
    // Something pulls one of our bits the wrong way.
    let mut m = Model::write();
    let bit = m.t.bit as f64;
    let at = m.tx_offset + (12.0 + 1.0 + 25.5) * bit;
    m.force = vec![(at - 300.0, at + 300.0, !m.ours(at))];
    assert_eq!(m.run().0, Err(DriverError::BadEcho));
    // A wrong register in the reply: the codec refuses it.
    let mut m = Model::read(0x06);
    m.reply_override = Some(tmc_uart::build_reply(0x07, 1).to_vec());
    assert_eq!(m.read_value(), Err(DriverError::BadReply));
    // Empty transmission.
    let t = timing();
    assert_eq!(
        decode(&t, 0, 100_000, true, core::iter::empty(), &[], &mut []),
        Err(DriverError::Bus)
    );
}

#[test]
fn a_glitch_before_the_reply_is_a_bus_error() {
    let mut m = Model::read(0x06);
    let (_, stop_end, _) = m.chip_decoded();
    // A 1 us low pulse 5 bit times after our stop bit, before the reply.
    let at = stop_end + 5.0 * m.t.bit as f64;
    m.force = vec![(at, at + 200.0, false)];
    assert_eq!(m.read_value(), Err(DriverError::Bus));
}

#[test]
fn a_corrupted_reply_is_never_returned_as_data() {
    // One or two short glitches (1/4 bit) anywhere in the reply: the read
    // either still decodes the true value (a glitch between sample
    // points) or fails; it never returns another value.
    let base = Model::read(0x06);
    let (_, stop_end, cb) = base.chip_decoded();
    let reply_start = stop_end + base.senddelay * cb;
    let span = 80.0 * cb;
    let mut rng = Rng(12345);
    let (mut ok, mut err) = (0, 0);
    for i in 0..600 {
        let mut m = base.clone();
        let glitches = 1 + (i % 2);
        for _ in 0..glitches {
            let at = reply_start + (rng.next() % span as u64) as f64;
            let level = rng.next() & 1 == 0;
            m.force.push((at, at + cb / 4.0, level));
        }
        match m.read_value() {
            Ok(v) => {
                assert_eq!(v, 0x1234_5678, "glitches {:?}", m.force);
                ok += 1;
            }
            Err(_) => err += 1,
        }
    }
    assert!(ok > 0 && err > 0, "ok {ok} err {err}");
}

#[test]
fn a_late_release_still_receives_and_the_capture_covers_the_slowest_reply() {
    // Released 50 us after the trailing level (a motion tick in between):
    // the reply (SENDDELAY 24 bit times = 208 us) still finds the line free.
    let mut m = Model::read(0x06);
    m.release_delay = 10_000.0;
    assert_eq!(m.read_value(), Ok(0x1234_5678));
    // The slowest reply the window allows (SENDDELAY 3 x 8 + 16 bit times
    // of margin) fits the capture.
    let mut m = Model::read(0x06);
    m.senddelay = REPLY_START_BITS as f64 - 1.0;
    assert_eq!(m.read_value(), Ok(0x1234_5678));
    let mut m = Model::read(0x06);
    m.senddelay = REPLY_START_BITS as f64 + 2.0;
    assert_eq!(m.read_value(), Err(DriverError::NoReply));
}

#[test]
fn sample_edges_places_changes_between_samples() {
    let s = [true, true, false, false, true];
    let (first, e) = sample_edges(s, 10);
    let e: Vec<Edge> = e.collect();
    assert!(first);
    assert_eq!(
        e,
        vec![Edge { t: 25, high: false }, Edge { t: 45, high: true }]
    );
    let (first, e) = sample_edges(core::iter::empty(), 10);
    assert!(!first);
    assert_eq!(e.count(), 0);
}

#[test]
fn dropped_samples_at_any_spacing_never_give_wrong_data() {
    // Every 3rd to every 60th sample dropped (late DMA requests merged by
    // the timer), from five start offsets: some reads succeed, the others
    // fail; none returns another value.
    let (mut ok, mut err) = (0, 0);
    for step in 3..=60usize {
        for start in [0usize, 7, 300, 900, 1500] {
            let mut m = Model::read(0x06);
            m.drop = (start..4000).step_by(step).collect();
            match m.read_value() {
                Ok(v) => {
                    assert_eq!(v, 0x1234_5678, "step {step} start {start}");
                    ok += 1;
                }
                Err(_) => err += 1,
            }
        }
    }
    assert!(ok > 0 && err > 0, "ok {ok} err {err}");
}

#[test]
fn long_glitches_in_and_around_the_reply_never_give_wrong_data() {
    // 1 to 3 forced levels of 0.3 to 2.3 bit times anywhere from 5 bit
    // times before the reply to its end, random values.
    let base = Model::read(0x06);
    let (_, stop_end, cb) = base.chip_decoded();
    let reply_start = stop_end + base.senddelay * cb;
    let span = 90.0 * cb;
    let mut rng = Rng(777);
    let (mut ok, mut err) = (0, 0);
    for i in 0..3000 {
        let mut m = base.clone();
        m.value = (rng.next() as u32) ^ 0xA5A5_0F0F;
        for _ in 0..1 + (i % 3) {
            let at = reply_start - 5.0 * cb + (rng.next() % span as u64) as f64;
            let len = cb * (0.3 + (rng.next() % 2000) as f64 / 1000.0);
            m.force.push((at, at + len, rng.next() & 1 == 0));
        }
        match m.read_value() {
            Ok(v) => {
                assert_eq!(v, m.value, "case {i}: {:?}", m.force);
                ok += 1;
            }
            Err(_) => err += 1,
        }
    }
    assert!(ok > 0 && err > 0, "ok {ok} err {err}");
}

#[test]
fn at_reset_senddelay_a_release_up_to_68_us_late_still_receives() {
    // A module at its reset SENDDELAY (8 bit times = 69 us after our last
    // stop bit) and a release delayed by preemptions: the line is free in
    // time up to 68 us.
    for us in [10.0, 40.0, 60.0, 68.0] {
        let mut m = Model::read(0x06);
        m.senddelay = 8.0;
        m.release_delay = us * 200.0;
        assert_eq!(m.read_value(), Ok(0x1234_5678), "{us} us");
    }
}

#[test]
fn a_release_after_the_reply_started_is_an_error_never_data() {
    // The same module, the release later than 69 us: the MCU's high and the
    // reply's start bit overlap. Whichever side the line follows meanwhile
    // (the MCU, the module, or neither), the read either succeeds with the
    // right value (the module won) or fails; it never returns another value.
    let mut rng = Rng(31);
    let (mut ok, mut err) = (0, 0);
    for us in [70.0, 75.0, 80.0, 90.0, 100.0, 120.0, 150.0, 200.0] {
        for overlap in [
            Overlap::Ours,
            Overlap::Theirs,
            Overlap::Random(rng.next()),
            Overlap::Random(rng.next()),
        ] {
            for _ in 0..8 {
                let mut m = Model::read(0x06);
                m.senddelay = 8.0;
                m.release_delay = us * 200.0;
                m.value = rng.next() as u32;
                m.overlap = Some(overlap);
                match m.read_value() {
                    Ok(v) => {
                        assert_eq!(v, m.value, "{us} us");
                        ok += 1;
                    }
                    Err(_) => err += 1,
                }
            }
        }
    }
    // With the MCU winning, the start bit is lost: never a success then.
    let mut m = Model::read(0x06);
    m.senddelay = 8.0;
    m.release_delay = 80.0 * 200.0;
    m.overlap = Some(Overlap::Ours);
    assert!(m.read_value().is_err());
    assert!(err > 0, "ok {ok} err {err}");
}

/// The F4 lines' timing (144 MHz timers).
fn f4() -> Timing {
    Timing::for_clock(144_000_000, BAUD).unwrap()
}

/// The F4 line (`socket_bus_f4.rs`) releases when the last stop bit is on
/// the line, a bit time before the trailing level ends; a preemption of
/// `us` delays that. As `Model::release_delay` (after the trailing level).
fn f4_release_after_preemption(us: f64) -> f64 {
    us * 144.0 - f4().bit as f64
}

#[test]
fn f4_release_at_the_last_stop_bit_reads_and_writes() {
    // No preemption: released during our stop bit, the pull-up holding the
    // line high; the echo and the reply decode at both SENDDELAYs.
    for senddelay in [8.0, 24.0] {
        let mut m = Model::read(0x06);
        m.t = f4();
        m.senddelay = senddelay;
        m.jitter = 72;
        m.release_delay = f4_release_after_preemption(0.0);
        assert_eq!(m.read_value(), Ok(0x1234_5678), "{senddelay}");
    }
    let mut w = Model::write();
    w.t = f4();
    w.release_delay = f4_release_after_preemption(0.0);
    assert_eq!(w.run().0, Ok(()));
}

#[test]
fn f4_a_preempted_release_at_senddelay_2_always_receives() {
    // SENDDELAY 2 (every bring-up writes it first): a motion tick of up to
    // 87.5 us (7/8 of the F4's 100 us period) or longer back-to-back
    // preemptions never reach the reply (208 us).
    for us in [0.0, 20.0, 43.75, 87.5, 120.0, 180.0] {
        let mut m = Model::read(0x06);
        m.t = f4();
        m.jitter = 72;
        m.release_delay = f4_release_after_preemption(us);
        assert_eq!(m.read_value(), Ok(0x1234_5678), "{us} us");
    }
}

#[test]
fn f4_late_release_at_reset_senddelay_is_an_error_never_data() {
    // Reset SENDDELAY (8 bit times = 69 us): a preemption up to 82 us
    // still frees the line before the module's start bit is sampled; beyond
    // that the MCU's high and the start bit overlap, and whichever side the
    // line follows the read succeeds with the right value or fails.
    let mut rng = Rng(77);
    let mut us_list: Vec<f64> = (0..=82).map(f64::from).collect();
    let ok_to = us_list.len();
    us_list.extend((0..=40).map(|k| 82.0 + f64::from(k) * 0.25));
    us_list.extend([87.5, 90.0, 100.0, 120.0, 150.0]);
    let mut first_fail = None;
    for (i, &us) in us_list.iter().enumerate() {
        for overlap in [Overlap::Ours, Overlap::Theirs, Overlap::Random(rng.next())] {
            let mut m = Model::read(0x06);
            m.t = f4();
            m.senddelay = 8.0;
            m.release_delay = f4_release_after_preemption(us);
            m.value = rng.next() as u32;
            m.overlap = Some(overlap);
            match m.read_value() {
                Ok(v) => assert_eq!(v, m.value, "{us} us"),
                Err(e) => {
                    assert!(i >= ok_to, "{us} us: {e:?}");
                    first_fail.get_or_insert(us);
                }
            }
        }
    }
    // A full-length tick (87.5 us) can still fail a read at reset
    // SENDDELAY when the MCU wins the overlap.
    let mut m = Model::read(0x06);
    m.t = f4();
    m.senddelay = 8.0;
    m.release_delay = f4_release_after_preemption(87.5);
    m.overlap = Some(Overlap::Ours);
    assert!(m.read_value().is_err());
    assert!(first_fail.is_some());
}

#[test]
fn f4_dropped_samples_and_glitches_never_give_wrong_data() {
    // At 144 MHz, released at the stop bit: drops every 3rd to 60th sample,
    // and 1 to 3 forced levels of 0.1 to 2.1 bit times in and around the
    // reply, with sample jitter.
    let (mut ok, mut err) = (0, 0);
    for step in 3..=60usize {
        for start in [0usize, 7, 300, 900, 1500] {
            let mut m = Model::read(0x06);
            m.t = f4();
            m.release_delay = f4_release_after_preemption(0.0);
            m.drop = (start..4000).step_by(step).collect();
            match m.read_value() {
                Ok(v) => {
                    assert_eq!(v, 0x1234_5678, "step {step} start {start}");
                    ok += 1;
                }
                Err(_) => err += 1,
            }
        }
    }
    assert!(ok > 0 && err > 0, "drops: ok {ok} err {err}");
    let mut base = Model::read(0x06);
    base.t = f4();
    base.jitter = 72;
    base.release_delay = f4_release_after_preemption(0.0);
    let (_, stop_end, cb) = base.chip_decoded();
    let reply_start = stop_end + base.senddelay * cb;
    let span = 90.0 * cb;
    let mut rng = Rng(9191);
    let (mut ok, mut err) = (0, 0);
    for i in 0..3000 {
        let mut m = base.clone();
        m.value = (rng.next() as u32) ^ 0x0F0F_A5A5;
        m.seed ^= i as u64;
        for _ in 0..1 + (i % 3) {
            let at = reply_start - 5.0 * cb + (rng.next() % span as u64) as f64;
            let len = cb * (0.1 + (rng.next() % 2000) as f64 / 1000.0);
            m.force.push((at, at + len, rng.next() & 1 == 0));
        }
        match m.read_value() {
            Ok(v) => {
                assert_eq!(v, m.value, "case {i}: {:?}", m.force);
                ok += 1;
            }
            Err(_) => err += 1,
        }
    }
    assert!(ok > 0 && err > 0, "glitches: ok {ok} err {err}");
}

#[test]
fn decode_never_panics_on_garbage() {
    // Random edge streams, timings, lengths and bounds (overflow checks on
    // in the test build).
    let t = timing();
    let mut rng = Rng(4242);
    for _ in 0..20_000 {
        let n = (rng.next() % 64) as usize;
        let mut tt = rng.next() as u32;
        let mut edges = Vec::new();
        let mut h = rng.next() & 1 == 0;
        for _ in 0..n {
            tt = tt.wrapping_add((rng.next() % 5000) as u32);
            h = if rng.next() % 4 == 0 { h } else { !h };
            edges.push(Edge { t: tt, high: h });
        }
        let tx: Vec<u8> = (0..rng.next() % 9).map(|_| rng.next() as u8).collect();
        let mut rx = vec![0u8; (rng.next() % 10) as usize];
        let start = rng.next() as u32;
        let end = rng.next() as u32;
        let first = rng.next() & 1 == 0;
        let _ = decode(&t, start, end, first, edges.into_iter(), &tx, &mut rx);
        let tw = Timing {
            bit: (rng.next() as u32) | 1,
            sample: rng.next() as u32,
        };
        let _ = decode(
            &tw,
            start,
            u32::MAX,
            true,
            core::iter::empty(),
            &[1, 2],
            &mut rx,
        );
        let _ = rx_samples(&tw, usize::MAX, usize::MAX);
        let _ = capture_bits(usize::MAX, usize::MAX);
        let _ = rx_samples_bound(usize::MAX, usize::MAX);
    }
}

// ------------------------------------------------------------ driven lines

/// A driven line's timing constants: the release comes after our stop bit
/// and well before the earliest reply (8 bit times, SENDDELAY 0..1), and
/// the re-drive after the latest end of the module's drive.
#[test]
fn driven_line_constants() {
    const { assert!(HOLD_BITS >= 1 && HOLD_BITS < RELEASE_LIMIT_BITS && RELEASE_LIMIT_BITS < 8) };
    const { assert!(REDRIVE_BITS >= 15 * 8 + 8 * 10 + 4) };
    let t = timing();
    let n = tmc_uart::READ_REQUEST_LEN;
    // The held levels: the plain ones, then HOLD_BITS highs.
    let (mut plain, mut held) = (Vec::new(), Vec::new());
    tx_levels(&[0x55, 0x0F], |l| plain.push(l));
    let k = tx_levels_held(&[0x55, 0x0F], HOLD_BITS, |l| held.push(l));
    assert_eq!(k, tx_len_held(2, HOLD_BITS));
    assert_eq!(held.len(), plain.len() + HOLD_BITS as usize);
    assert_eq!(&held[..plain.len()], &plain[..]);
    assert!(held[plain.len()..].iter().all(|&l| l));
    // The write fits the transmit buffer the firmware sizes for a write.
    assert!(tx_len_held(n, HOLD_BITS) <= tx_len(tmc_uart::WRITE_LEN));
    // Late: past RELEASE_LIMIT_BITS after the nominal stop-bit end.
    let stop_end = tx_ticks(&t, n);
    assert!(!release_late(&t, n, stop_end + t.bits(HOLD_BITS)));
    assert!(!release_late(&t, n, stop_end + t.bits(RELEASE_LIMIT_BITS)));
    assert!(release_late(
        &t,
        n,
        stop_end + t.bits(RELEASE_LIMIT_BITS) + 1
    ));
    assert_eq!(redrive_ticks(&t, n), stop_end + t.bits(REDRIVE_BITS));
    // The capture covers the release window.
    assert!(
        rx_samples(&t, n, tmc_uart::REPLY_LEN) as u32 * t.sample
            > stop_end + t.bits(RELEASE_LIMIT_BITS)
    );
}

fn driven_read() -> Model {
    let mut m = Model::read(0x06);
    m.driven = true;
    m.release_delay = 200.0;
    m.chip_lead = 2.0 * m.t.bit as f64;
    m
}

/// A driven read on a pulled-down line: the reply is found after the line
/// goes high again, at both SENDDELAYs, across release delays up to the
/// limit and the module driving high from one sample before its start bit,
/// at the H7's and the F4's timer clocks.
#[test]
fn driven_read_decodes_after_the_release() {
    let mut ran = 0;
    // The H7's and the F4's timer clocks (driven lines are built on the F4).
    for clock in [timing(), f4()] {
        let bit = clock.bit as f64;
        let sample = clock.sample as f64;
        for senddelay in [8.0, 24.0] {
            for delay in [0.0, 200.0, 2.0 * bit, 4.5 * bit] {
                for lead in [sample, 0.5 * bit, 2.0 * bit, 6.0 * bit] {
                    let mut m = driven_read();
                    m.t = clock;
                    m.senddelay = senddelay;
                    m.release_delay = delay;
                    m.chip_lead = lead;
                    if m.release() >= m.tx_end() - HOLD_BITS as f64 * bit + senddelay * bit - lead {
                        // The module would drive before our release.
                        continue;
                    }
                    assert_eq!(
                        m.read_value(),
                        Ok(0x1234_5678),
                        "sd {senddelay} delay {delay} lead {lead}"
                    );
                    ran += 1;
                }
            }
        }
    }
    assert!(ran >= 40, "{ran}");
    // The plain decoder takes the fall at the release for a start bit.
    let m = driven_read();
    let mut plain = m.clone();
    plain.driven = false;
    let (r, _) = {
        // Same line, plain decode: emulate with the driven model's line.
        let t = m.t;
        let reply = m.reply_bytes();
        let (_, stop_end, cb) = m.chip_decoded();
        let reply_start = stop_end + m.senddelay * cb;
        let n = rx_samples(&t, m.tx.len(), tmc_uart::REPLY_LEN);
        let samples: Vec<bool> = (0..n)
            .map(|k| m.line(((k + 1) as f64) * t.sample as f64, &reply, reply_start, cb))
            .collect();
        let (first, edges) = sample_edges(samples, t.sample);
        let mut rx = vec![0u8; tmc_uart::REPLY_LEN];
        let r = decode(&t, 0, n as u32 * t.sample, first, edges, &m.tx, &mut rx);
        (r, rx)
    };
    assert!(r.is_err(), "{r:?}");
}

/// A driven write never releases; its echo and the stop bit after it read
/// back high.
#[test]
fn driven_write_holds_the_line() {
    let mut m = Model::write();
    m.driven = true;
    assert_eq!(m.run().0, Ok(()));
}

/// The line falling before the release (after the last stop bit's centre,
/// while the MCU still drives it high) is `BadEcho`, for a read and for a
/// write.
#[test]
fn driven_line_pulled_low_before_the_release_is_bad_echo() {
    let bit = timing().bit as f64;
    let mut m = driven_read();
    let end = m.tx_end() - HOLD_BITS as f64 * bit;
    // The second half of the last stop bit.
    m.force = vec![(end - 0.3 * bit, end, false)];
    assert_eq!(m.run().0, Err(DriverError::BadEcho));
    // During the hold bit.
    let mut m = driven_read();
    m.force = vec![(end + 0.2 * bit, end + 0.6 * bit, false)];
    assert_eq!(m.run().0, Err(DriverError::BadEcho));
    // A write: one bit after the stop bit.
    let mut w = Model::write();
    w.driven = true;
    let end = w.tx_end();
    w.force = vec![(end - 0.5 * bit, end + 0.5 * bit, false)];
    assert_eq!(w.run().0, Err(DriverError::BadEcho));
    // The plain write decoder samples only the stop bit's centre.
    w.driven = false;
    w.force = vec![(end - 0.3 * bit, end, false)];
    assert_eq!(w.run().0, Ok(()));
}

/// A release later than RELEASE_LIMIT_BITS after the stop bit fails the
/// read (`Bus`), even when the reply would decode.
#[test]
fn driven_late_release_fails() {
    let bit = timing().bit as f64;
    let mut m = driven_read();
    m.senddelay = 24.0;
    m.release_delay = (RELEASE_LIMIT_BITS - HOLD_BITS) as f64 * bit + 300.0;
    assert_eq!(m.run().0, Err(DriverError::Bus));
}

/// A module that never drives the line high before its start bit (or does
/// not answer): an error, never data.
#[test]
fn driven_read_without_a_high_lead_is_an_error() {
    for lead in [0.0, 10.0] {
        let mut m = driven_read();
        m.chip_lead = lead;
        assert!(m.read_value().is_err(), "lead {lead}");
    }
    let mut m = driven_read();
    m.present = false;
    assert_eq!(m.run().0, Err(DriverError::NoReply));
}

/// The STM32F103 high-density lines' timing (`socket_bus_f1hd.rs`): TIM6
/// and TIM7 at the 72 MHz APB1 timer clock.
fn f1hd() -> Timing {
    Timing::for_clock(72_000_000, BAUD).unwrap()
}

/// The F103 high-density lines: the bit exact at 72 MHz, the sample 0.16 %
/// short of a sixteenth; reads and writes decode with the chip off by
/// +-4 % and with DMA jitter, the capture inside the static bound.
#[test]
fn timing_and_round_trips_at_the_f103_timer_clock() {
    let t = f1hd();
    // 72 MHz / 115200 = 625 exactly; / (16 x 115200) = 39.06 -> 39.
    assert_eq!(
        t,
        Timing {
            bit: 625,
            sample: 39
        }
    );
    // A read's capture: 208 bit times, 3 335 samples, inside the bound.
    assert_eq!(rx_samples(&t, 4, 8), 3335);
    assert!(rx_samples(&t, 4, 8) <= rx_samples_bound(4, 8));
    assert!(rx_samples(&t, 8, 0) <= rx_samples_bound(8, 0));
    for e in [-0.04, 0.0, 0.04] {
        let mut m = Model::read(0x06);
        m.t = t;
        m.clk_err = e;
        // About 0.5 us of DMA latency on every sample.
        m.jitter = 36;
        assert_eq!(m.read_value(), Ok(0x1234_5678), "{e}");
        let mut w = Model::write();
        w.t = t;
        w.clk_err = e;
        let (dec, _, _) = w.chip_decoded();
        assert_eq!(dec, w.tx, "{e}");
        assert_eq!(w.run().0, Ok(()), "{e}");
    }
}

#[test]
fn f103_every_byte_value_decodes_with_jitter() {
    for v in 0..=255u32 {
        let mut m = Model::read(0x06);
        m.t = f1hd();
        m.jitter = 36;
        m.value = v | (v << 8) | (v << 16) | (v << 24);
        assert_eq!(m.read_value(), Ok(m.value), "{v:#x}");
    }
}

#[test]
fn f103_a_preempted_release_at_senddelay_2_always_receives() {
    // SENDDELAY 2 (every bring-up writes it first): the release delayed by
    // a motion tick (at most 87.5 us of the F103's 100 us period) or by
    // longer back-to-back preemptions never reaches the reply (208 us).
    for us in [0.0, 20.0, 43.75, 87.5, 120.0, 180.0] {
        let mut m = Model::read(0x06);
        m.t = f1hd();
        m.jitter = 36;
        m.release_delay = us * 72.0;
        assert_eq!(m.read_value(), Ok(0x1234_5678), "{us} us");
    }
}

#[test]
fn f103_late_release_at_reset_senddelay_is_an_error_never_data() {
    // Reset SENDDELAY (8 bit times = 69 us): up to 68 us late the read
    // succeeds; later the MCU's high and the module's start bit overlap,
    // and the read returns the right value or fails, never another value.
    let mut rng = Rng(53);
    for us in [10.0, 40.0, 68.0] {
        let mut m = Model::read(0x06);
        m.t = f1hd();
        m.senddelay = 8.0;
        m.release_delay = us * 72.0;
        assert_eq!(m.read_value(), Ok(0x1234_5678), "{us} us");
    }
    for us in [70.0, 80.0, 87.5, 100.0, 150.0] {
        for overlap in [Overlap::Ours, Overlap::Theirs, Overlap::Random(rng.next())] {
            let mut m = Model::read(0x06);
            m.t = f1hd();
            m.senddelay = 8.0;
            m.release_delay = us * 72.0;
            m.value = rng.next() as u32;
            m.overlap = Some(overlap);
            if let Ok(v) = m.read_value() {
                assert_eq!(v, m.value, "{us} us");
            }
        }
    }
    let mut m = Model::read(0x06);
    m.t = f1hd();
    m.senddelay = 8.0;
    m.release_delay = 80.0 * 72.0;
    m.overlap = Some(Overlap::Ours);
    assert!(m.read_value().is_err());
}
