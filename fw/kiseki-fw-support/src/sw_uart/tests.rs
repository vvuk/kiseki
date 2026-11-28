// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The software UART against a simulated line and TMC2209 (time in ns).
//!
//! The simulated chip measures its bit time from the sync byte's falling
//! edges (auto-baud, datasheet p. 18), decodes what we sent by sampling at
//! its own bit centres, and answers a read SENDDELAY bit times after the
//! request's last stop bit, at its bit time. Preemption: while not masked,
//! a scheduled interruption jumps time forward (the motion tick).
extern crate std;
use super::*;
use kiseki_fw_core::tmc_uart;
use std::cell::{Cell, RefCell};
use std::vec;
use std::vec::Vec;

const TICK_HZ: u32 = 8_000_000;
const BAUD: u32 = 115_200;
const T: Timing = Timing {
    tick_hz: TICK_HZ,
    baud: BAUD,
};
/// Nominal bit time, ns.
const BIT_NS: f64 = 1e9 / BAUD as f64;

#[derive(Clone)]
struct Reply {
    start_ns: f64,
    bit_ns: f64,
    bytes: Vec<u8>,
}

struct Sim {
    t: Cell<u64>,
    /// Cost of every line/clock call, ns (an H723 loop iteration is
    /// about 0.1 us; 150 is pessimistic).
    cost: u64,
    /// (at, duration) interruptions, ns, taken when not masked.
    preempt: RefCell<Vec<(u64, u64)>>,
    /// Masking works (false: the counterfactual without masking).
    honour_mask: bool,
    masked: Cell<bool>,
    /// (time, Some(level) driven / None released).
    log: RefCell<Vec<(u64, Option<bool>)>>,
    /// Chip: bit time error factor on top of what it measures, SENDDELAY
    /// bit times, and whether it answers at all.
    clk_err: f64,
    senddelay: u32,
    present: bool,
    /// Tamper with the reply: (byte, stop bit low) / truncate to n bytes.
    break_stop: Option<usize>,
    truncate: Option<usize>,
    stuck_low: bool,
    reply: RefCell<Option<Reply>>,
    /// Request bytes as the chip decoded them.
    decoded: RefCell<Vec<u8>>,
    /// Times of reads while released and a reply was on (sampling points).
    samples: RefCell<Vec<u64>>,
    /// The chip started replying while we still drove the line.
    collision: Cell<bool>,
    /// Longest masked stretch, ns.
    masked_since: Cell<u64>,
    masked_max: Cell<u64>,
}

impl Sim {
    fn new() -> Self {
        Self {
            t: Cell::new(1_000),
            cost: 150,
            preempt: RefCell::new(Vec::new()),
            honour_mask: true,
            masked: Cell::new(false),
            log: RefCell::new(vec![(0, None)]),
            clk_err: 0.0,
            senddelay: 24,
            present: true,
            break_stop: None,
            truncate: None,
            stuck_low: false,
            reply: RefCell::new(None),
            decoded: RefCell::new(Vec::new()),
            samples: RefCell::new(Vec::new()),
            collision: Cell::new(false),
            masked_since: Cell::new(0),
            masked_max: Cell::new(0),
        }
    }

    fn tick(&self) {
        let mut t = self.t.get() + self.cost;
        if !(self.masked.get() && self.honour_mask) {
            let mut p = self.preempt.borrow_mut();
            while let Some(&(at, d)) = p.first() {
                if at > t {
                    break;
                }
                t = t.max(at) + d;
                p.remove(0);
            }
        }
        self.t.set(t);
    }

    /// Our drive state at `t`.
    fn ours(&self, t: f64) -> Option<bool> {
        let log = self.log.borrow();
        log.iter()
            .rev()
            .find(|(at, _)| (*at as f64) <= t)
            .and_then(|(_, l)| *l)
    }

    fn level(&self, t: u64) -> bool {
        if self.stuck_low {
            return false;
        }
        if let Some(l) = self.ours(t as f64) {
            return l;
        }
        if let Some(r) = &*self.reply.borrow() {
            let x = (t as f64 - r.start_ns) / r.bit_ns;
            if x >= 0.0 {
                let byte = (x / 10.0) as usize;
                let bit = (x as usize) % 10;
                if let Some(&b) = r.bytes.get(byte) {
                    self.samples.borrow_mut().push(t);
                    return match bit {
                        0 => false,
                        9 => self.break_stop != Some(byte),
                        k => (b >> (k - 1)) & 1 != 0,
                    };
                }
            }
        }
        true
    }

    /// The chip's view of what we transmitted, then its reply.
    fn on_release(&self) {
        let log = self.log.borrow().clone();
        let lvl = |t: f64| {
            log.iter()
                .rev()
                .find(|(at, _)| (*at as f64) <= t)
                .and_then(|(_, l)| *l)
                .unwrap_or(true)
        };
        // Falling edges of our waveform.
        let mut falls = Vec::new();
        let mut prev = true;
        for &(at, l) in &log {
            let l = l.unwrap_or(true);
            if prev && !l {
                falls.push(at as f64);
            }
            prev = l;
        }
        if falls.len() < 3 {
            return;
        }
        // Auto-baud: sync 0x05 has falling edges at 0, 2 and 4 bit times.
        let bit = (falls[2] - falls[0]) / 4.0 * (1.0 + self.clk_err);
        let mut bytes = Vec::new();
        let mut i = 0;
        let mut last_start = 0.0;
        while let Some(&f) = falls.get(i) {
            let mut b = 0u8;
            let ok_start = !lvl(f + 0.5 * bit);
            for k in 0..8 {
                if lvl(f + (k as f64 + 1.5) * bit) {
                    b |= 1 << k;
                }
            }
            let ok_stop = lvl(f + 9.5 * bit);
            if !(ok_start && ok_stop) {
                bytes.push(0xEE); // framing error marker
            } else {
                bytes.push(b);
            }
            last_start = f;
            // Next start edge: the first fall after this stop sample.
            let stop = f + 9.5 * bit;
            i = falls.iter().position(|&x| x > stop).unwrap_or(falls.len());
        }
        *self.decoded.borrow_mut() = bytes.clone();
        if !self.present {
            return;
        }
        if let Some(tmc_uart::Request::Read { reg, .. }) = tmc_uart::parse_request(&bytes) {
            let mut r = tmc_uart::build_reply(reg, 0x2100_0040).to_vec();
            if let Some(n) = self.truncate {
                r.truncate(n);
            }
            let start = last_start + 10.0 * bit + f64::from(self.senddelay) * bit;
            if self.ours(start).is_some() {
                self.collision.set(true);
            }
            *self.reply.borrow_mut() = Some(Reply {
                start_ns: start,
                bit_ns: bit,
                bytes: r,
            });
        }
    }
}

impl Line for Sim {
    fn now(&self) -> u32 {
        self.tick();
        (self.t.get() * u64::from(TICK_HZ) / 1_000_000_000) as u32
    }
    fn drive(&mut self, high: bool) {
        self.tick();
        self.log.borrow_mut().push((self.t.get(), Some(high)));
    }
    fn release(&mut self) {
        self.tick();
        self.log.borrow_mut().push((self.t.get(), None));
        self.on_release();
    }
    fn is_high(&self) -> bool {
        self.tick();
        self.level(self.t.get())
    }
    fn masked<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.masked.set(true);
        self.masked_since.set(self.t.get());
        let r = f(self);
        self.masked.set(false);
        let d = self.t.get() - self.masked_since.get();
        self.masked_max.set(self.masked_max.get().max(d));
        r
    }
}

fn read_req(reg: u8) -> Vec<u8> {
    tmc_uart::build(0, tmc_uart::Op::Read { reg })
        .unwrap()
        .bytes()
        .to_vec()
}

fn write_req() -> Vec<u8> {
    tmc_uart::build(
        0,
        tmc_uart::Op::Write {
            reg: 0x00,
            value: 0x1C0,
        },
    )
    .unwrap()
    .bytes()
    .to_vec()
}

fn read(sim: &mut Sim) -> Result<u32, DriverError> {
    let mut rx = [0u8; tmc_uart::REPLY_LEN];
    transact(sim, &T, &read_req(0x06), &mut rx)?;
    tmc_uart::parse_reply(0x06, &rx)
}

#[test]
fn bit_edges_are_at_their_nominal_times() {
    let mut s = Sim::new();
    transact(&mut s, &T, &[0x05], &mut []).unwrap();
    let log = s.log.borrow();
    // Driven edges after the idle-high: start, 8 data, stop.
    let edges: Vec<(u64, bool)> = log
        .iter()
        .filter_map(|&(t, l)| l.map(|l| (t, l)))
        .skip(1)
        .collect();
    assert_eq!(edges.len(), 10);
    let t0 = edges[0].0 as f64;
    let want = [
        false, true, false, true, false, false, false, false, false, true,
    ];
    for (i, &(t, l)) in edges.iter().enumerate() {
        assert_eq!(l, want[i], "bit {i}");
        let err = (t as f64 - t0) - i as f64 * BIT_NS;
        // Tick rounding (62.5 ns) + one call (150 ns) + one tick read.
        assert!(err.abs() < 0.05 * BIT_NS, "edge {i} off by {err} ns");
    }
    // Idle high for the recovery time before the start bit.
    let idle = log.iter().find(|(_, l)| *l == Some(true)).unwrap().0 as f64;
    assert!(t0 - idle >= f64::from(RECOVERY_BITS) * BIT_NS - 200.0);
    // Released at the end.
    assert_eq!(log.last().unwrap().1, None);
}

#[test]
fn write_is_decoded_by_the_chip() {
    let mut s = Sim::new();
    let w = write_req();
    assert_eq!(transact(&mut s, &T, &w, &mut []), Ok(()));
    assert_eq!(*s.decoded.borrow(), w);
    assert!(s.reply.borrow().is_none());
}

#[test]
fn read_round_trip_samples_at_bit_centres_and_turns_around_in_time() {
    for err in [-0.03, 0.0, 0.03] {
        for senddelay in [8, 24, 32] {
            let mut s = Sim::new();
            s.clk_err = err;
            s.senddelay = senddelay;
            assert_eq!(read(&mut s), Ok(0x2100_0040), "err {err} delay {senddelay}");
            assert!(!s.collision.get());
            // The decoding samples (not the start-edge polls) land within
            // 0.1 .. 0.9 of their bit: count samples near each byte's ten
            // bit positions of the chip's own timing.
            let r = s.reply.borrow().clone().unwrap();
            let samples = s.samples.borrow();
            for byte in 0..8 {
                for bit in 0..10 {
                    let lo = r.start_ns + (byte * 10 + bit) as f64 * r.bit_ns;
                    let hit = samples.iter().any(|&t| {
                        let t = t as f64;
                        t >= lo + 0.1 * r.bit_ns && t <= lo + 0.9 * r.bit_ns
                    });
                    assert!(hit, "err {err}: byte {byte} bit {bit} not sampled inside");
                }
            }
        }
    }
}

#[test]
fn receiver_tolerates_four_percent_and_fails_beyond_its_limit() {
    // Stop-bit sample at 9.5 bit times: 9.5 x e + detection latency must
    // stay under half a bit, so about +-4.9 %; the chip's real error is
    // its auto-baud measurement (~0.3 %). Bounds the margin from both
    // sides so the test would notice a sampling-point change.
    for e in [-0.04, 0.04] {
        let mut s = Sim::new();
        s.clk_err = e;
        assert_eq!(read(&mut s), Ok(0x2100_0040), "{e}");
    }
    for e in [-0.07, 0.07] {
        let mut s = Sim::new();
        s.clk_err = e;
        assert!(read(&mut s).is_err(), "{e}");
    }
}

#[test]
fn errors() {
    let mut s = Sim::new();
    s.present = false;
    assert_eq!(read(&mut s), Err(DriverError::NoReply));
    // Nothing answers: masked at most the last byte + the window.
    let bound = T.masked_read_ticks(0) as f64 * 125.0 + 2_000.0;
    assert!((s.masked_max.get() as f64) < bound);
    let mut s = Sim::new();
    s.truncate = Some(5);
    assert_eq!(read(&mut s), Err(DriverError::NoReply));
    let mut s = Sim::new();
    s.break_stop = Some(3);
    assert_eq!(read(&mut s), Err(DriverError::Bus));
    let mut s = Sim::new();
    s.stuck_low = true;
    assert_eq!(read(&mut s), Err(DriverError::BadEcho));
    assert_eq!(s.log.borrow().last().unwrap().1, None, "released");
    let mut s = Sim::new();
    assert_eq!(transact(&mut s, &T, &[], &mut []), Err(DriverError::Bus));
    // A CRC error is the codec's: flip a data bit in flight.
    let mut s = Sim::new();
    let mut rx = [0u8; 8];
    transact(&mut s, &T, &read_req(0x06), &mut rx).unwrap();
    rx[4] ^= 1;
    assert_eq!(tmc_uart::parse_reply(0x06, &rx), Err(DriverError::BadCrc));
}

/// Interruptions of `dur` ns every `period` ns, phase `phase`.
fn schedule(period: u64, dur: u64, phase: u64) -> Vec<(u64, u64)> {
    (0..400).map(|i| (phase + i * period, dur)).collect()
}

#[test]
fn preemption_between_bytes_is_harmless_when_masked() {
    // The motion tick: 50 us period, up to 40 us long, every phase.
    for phase in (0..50_000).step_by(1_700) {
        let mut s = Sim::new();
        *s.preempt.borrow_mut() = schedule(50_000, 40_000, phase);
        assert_eq!(read(&mut s), Ok(0x2100_0040), "phase {phase}");
        let w = write_req();
        let mut s = Sim::new();
        *s.preempt.borrow_mut() = schedule(50_000, 40_000, phase);
        assert_eq!(transact(&mut s, &T, &w, &mut []), Ok(()));
        assert_eq!(*s.decoded.borrow(), w, "phase {phase}");
    }
}

#[test]
fn without_masking_the_same_preemption_corrupts_transactions() {
    // The counterfactual: why the masked sections exist.
    let mut failures = 0;
    for phase in (0..50_000).step_by(1_700) {
        let mut s = Sim::new();
        s.honour_mask = false;
        *s.preempt.borrow_mut() = schedule(50_000, 40_000, phase);
        if read(&mut s) != Ok(0x2100_0040) {
            failures += 1;
        }
    }
    assert!(failures > 20, "{failures}");
}

#[test]
fn masked_window_bounds() {
    // 115200 baud: a full read's final section, longest gaps: 1.41 ms.
    let ticks = T.masked_read_ticks(8);
    assert_eq!(ticks, 11_250);
    // One transmitted byte: 87 us.
    assert_eq!(T.half_bits(20), 694);
    assert_eq!(T.half_bits(1), 35);
}
