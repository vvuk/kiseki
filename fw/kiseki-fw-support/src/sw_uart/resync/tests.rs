// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The F103's line against a simulated timer, line and TMC2209, tick by
//! tick at the 72 MHz timer clock.
//!
//! The model: the counter starts at 0 and wraps every bit period; our
//! level `k` is written `TX_COMPARE + tx_lat` ticks into period `k` (the
//! DMA's latency); a sample is the line `rx_lat` ticks after the counter
//! reaches the sample compare. From `sync_at` (the CPU's write of the
//! reset mode after the transmission) a falling edge on the line restarts
//! the counter `filter` ticks later (the ETR filter and synchroniser). The
//! MCU releases the line `release_delay` ticks after the trailing level.
//! The chip answers a read SENDDELAY of its bit times after our last stop
//! bit, its bit time ours times `1 + clk_err`.
extern crate std;
use super::super::tx_levels;
use super::*;
use kiseki_fw_core::tmc_uart;
use std::vec;
use std::vec::Vec;

const CLK: u32 = 72_000_000;
const BAUD: u32 = 115_200;
const REG: u8 = 0x06;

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
}

#[derive(Clone)]
struct Model {
    bit: u32,
    tx: Vec<u8>,
    /// DMA latencies, ticks.
    tx_lat: u32,
    rx_lat: u32,
    /// The reset mode switched on this long after the trailing level.
    sync_delay: u32,
    /// The line released this long after the trailing level.
    release_delay: u32,
    /// ETR filter and synchroniser delay, ticks.
    filter: u32,
    clk_err: f64,
    /// Chip SENDDELAY, bit times.
    senddelay: f64,
    present: bool,
    value: u32,
    truncate: Option<usize>,
    break_stop: Option<usize>,
    reply_override: Option<Vec<u8>>,
    stuck_low: bool,
    /// Forced levels: (from, to, level), ticks.
    force: Vec<(u64, u64, bool)>,
    /// While both drive the line (a late release): the chip wins.
    theirs_wins: bool,
    samples: Option<usize>,
}

impl Model {
    fn read() -> Self {
        let tx = tmc_uart::build(0, tmc_uart::Op::Read { reg: REG })
            .unwrap()
            .bytes()
            .to_vec();
        Self {
            bit: bit_ticks(CLK, BAUD).unwrap(),
            tx,
            tx_lat: 3,
            rx_lat: 3,
            sync_delay: 200,
            release_delay: 300,
            filter: 10,
            clk_err: 0.0,
            senddelay: 24.0,
            present: true,
            value: 0x1234_5678,
            truncate: None,
            break_stop: None,
            reply_override: None,
            stuck_low: false,
            force: Vec::new(),
            theirs_wins: false,
            samples: None,
        }
    }

    fn write() -> Self {
        let mut m = Self::read();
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

    fn rx_n(&self) -> usize {
        if self.tx.len() == tmc_uart::READ_REQUEST_LEN {
            tmc_uart::REPLY_LEN
        } else {
            0
        }
    }

    fn levels(&self) -> Vec<bool> {
        let mut v = Vec::new();
        let n = tx_levels(&self.tx, |l| v.push(l));
        assert_eq!(n, v.len());
        v
    }

    /// When level `k` is written.
    fn written(&self, k: usize) -> u64 {
        k as u64 * u64::from(self.bit) + u64::from(TX_COMPARE + self.tx_lat)
    }

    fn reply_bytes(&self) -> Vec<u8> {
        if let Some(r) = &self.reply_override {
            return r.clone();
        }
        if !self.present || self.rx_n() == 0 {
            return Vec::new();
        }
        let mut r = tmc_uart::build_reply(REG, self.value).to_vec();
        if let Some(n) = self.truncate {
            r.truncate(n);
        }
        r
    }

    /// The samples the hardware takes.
    fn capture(&self) -> Vec<bool> {
        let lv = self.levels();
        let tx_done = self.written(lv.len() - 1);
        let sync_at = tx_done + u64::from(self.sync_delay);
        let release = tx_done + u64::from(self.release_delay);
        let reply = self.reply_bytes();
        let cb = f64::from(self.bit) * (1.0 + self.clk_err);
        let reply_start = tx_done as f64 + self.senddelay * cb;
        let reply_level = |x: u64| -> bool {
            let rel = x as f64 - reply_start;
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
        };
        let first = self.written(0);
        let ours = |x: u64| -> bool {
            if x < first {
                return true;
            }
            let k = ((x - first) / u64::from(self.bit)) as usize;
            lv.get(k).copied().unwrap_or(true)
        };
        let line = |x: u64| -> bool {
            for &(a, b, l) in &self.force {
                if x >= a && x < b {
                    return l;
                }
            }
            if self.stuck_low {
                return false;
            }
            if x < release {
                if self.theirs_wins && (x as f64) >= reply_start {
                    return reply_level(x);
                }
                return ours(x);
            }
            reply_level(x)
        };
        let n = self
            .samples
            .unwrap_or_else(|| samples(self.tx.len(), self.rx_n()));
        let sc = sample_compare(self.bit);
        let mut out = Vec::with_capacity(n);
        let mut c = 0u32;
        let mut prev = true;
        // Pending counter resets, in time order.
        let mut resets = std::collections::VecDeque::new();
        let mut t = 0u64;
        while out.len() < n {
            let l = line(t);
            if prev && !l {
                resets.push_back(t + u64::from(self.filter));
            }
            prev = l;
            if resets.front() == Some(&t) {
                resets.pop_front();
                if t >= sync_at {
                    c = 0;
                }
            }
            if c == sc {
                out.push(line(t + u64::from(self.rx_lat)));
            }
            c += 1;
            if c == self.bit {
                c = 0;
            }
            t += 1;
        }
        out
    }

    fn run(&self) -> (Result<(), DriverError>, Vec<u8>) {
        let mut rx = vec![0u8; self.rx_n()];
        let r = decode(self.capture(), &self.tx, &mut rx);
        (r, rx)
    }

    fn read_value(&self) -> Result<u32, DriverError> {
        let (r, rx) = self.run();
        r?;
        let rx: [u8; tmc_uart::REPLY_LEN] = rx.try_into().unwrap();
        tmc_uart::parse_reply(REG, &rx)
    }
}

#[test]
fn bit_period_for_the_f103_timer_clocks() {
    // 72 MHz / 115200 = 625 exactly; the fallback tree's 64 MHz: 555.6.
    assert_eq!(bit_ticks(72_000_000, 115_200), Some(625));
    assert_eq!(bit_ticks(64_000_000, 115_200), Some(556));
    assert_eq!(sample_compare(625), 312);
    assert_eq!(bit_ticks(72_000_000, 0), None);
    assert_eq!(bit_ticks(1_000_000, 115_200), None);
    assert_eq!(bit_ticks(72_000_000, 1_000), None);
    assert_eq!(bit_ticks(65_536 * 1_000, 1_000), Some(65_536));
}

#[test]
fn capture_spans_the_same_bits_as_the_h7_capture() {
    let n = samples(tmc_uart::READ_REQUEST_LEN, tmc_uart::REPLY_LEN);
    assert_eq!(
        n,
        capture_bits(tmc_uart::READ_REQUEST_LEN, tmc_uart::REPLY_LEN) as usize + 1
    );
    assert!(samples(tmc_uart::WRITE_LEN, 0) <= n);
    assert_eq!(n, 209);
}

#[test]
fn read_round_trip() {
    for senddelay in [8.0, 24.0] {
        let mut m = Model::read();
        m.senddelay = senddelay;
        assert_eq!(m.read_value(), Ok(0x1234_5678), "senddelay {senddelay}");
    }
}

#[test]
fn write_echo_is_checked() {
    let (r, rx) = Model::write().run();
    assert_eq!(r, Ok(()));
    assert!(rx.is_empty());
}

#[test]
fn every_byte_value_decodes() {
    // After the sync byte, which a reply always starts with.
    let all: Vec<u8> = (0..=255u8).collect();
    for (i, chunk) in all.chunks(tmc_uart::REPLY_LEN - 1).enumerate() {
        let mut reply = vec![0x05];
        reply.extend_from_slice(chunk);
        reply.resize(tmc_uart::REPLY_LEN, 0xA5);
        let mut m = Model::read();
        m.reply_override = Some(reply.clone());
        // The reply's phase against our counter: a fraction of a bit.
        m.senddelay = 10.0 + (i as f64 * 0.137) % 1.0;
        let (r, rx) = m.run();
        assert_eq!(r, Ok(()), "chunk {i}");
        assert_eq!(rx, reply, "chunk {i}");
    }
}

#[test]
fn the_reply_decodes_at_every_phase_of_its_first_edge() {
    // Tick by tick through one bit: the first edge before, inside and
    // after the reset's latency ahead of a sample (the start bit read
    // twice there), at both latency extremes.
    for (filter, rx_lat) in [(10, 3), (3, 20)] {
        let m0 = Model::read();
        let bit = f64::from(m0.bit);
        for k in (0..m0.bit).step_by(4) {
            let mut m = m0.clone();
            m.filter = filter;
            m.rx_lat = rx_lat;
            m.senddelay = 12.0 + f64::from(k) / bit;
            assert_eq!(
                m.read_value(),
                Ok(0x1234_5678),
                "phase {k} filter {filter} latency {rx_lat}"
            );
        }
    }
}

#[test]
fn receiver_tolerates_four_percent_either_way() {
    for e in [-0.04, -0.02, 0.0, 0.02, 0.04] {
        let m0 = Model::read();
        let bit = f64::from(m0.bit);
        // Every third tick of the reply's first-edge phase.
        for k in (0..m0.bit).step_by(3) {
            let mut m = m0.clone();
            m.clk_err = e;
            m.senddelay = 12.0 + f64::from(k) / bit;
            assert_eq!(m.read_value(), Ok(0x1234_5678), "error {e} phase {k}");
        }
    }
}

#[test]
fn a_reply_at_the_wrong_baud_is_an_error_not_data() {
    for e in [-0.3, -0.2, -0.12, -0.08, 0.08, 0.12, 0.2, 0.3] {
        let mut m = Model::read();
        m.clk_err = e;
        let r = m.read_value();
        assert!(r.is_err() || r == Ok(0x1234_5678), "error {e}: {r:?}");
    }
}

#[test]
fn dma_latency_and_filter_delay_are_tolerated() {
    for (tx_lat, rx_lat, filter) in [(0, 0, 0), (40, 3, 10), (3, 60, 10), (3, 3, 120)] {
        let mut m = Model::read();
        m.tx_lat = tx_lat;
        m.rx_lat = rx_lat;
        m.filter = filter;
        assert_eq!(
            m.read_value(),
            Ok(0x1234_5678),
            "latencies {tx_lat}/{rx_lat}/{filter}"
        );
    }
}

#[test]
fn errors() {
    let mut m = Model::read();
    m.present = false;
    assert_eq!(m.run().0, Err(DriverError::NoReply));

    let mut m = Model::read();
    m.stuck_low = true;
    assert_eq!(m.run().0, Err(DriverError::BadEcho));

    let mut m = Model::read();
    m.truncate = Some(5);
    assert_eq!(m.run().0, Err(DriverError::NoReply));

    let mut m = Model::read();
    m.break_stop = Some(3);
    assert_eq!(m.run().0, Err(DriverError::Bus));

    // Later than the reply window.
    let mut m = Model::read();
    m.senddelay = f64::from(REPLY_START_BITS) + 3.0;
    assert_eq!(m.run().0, Err(DriverError::NoReply));

    // A bit of our own transmission flipped on the wire.
    let mut m = Model::write();
    // The sync byte's first data bit, a 1.
    let at = m.written(RECOVERY_BITS as usize + 1) + 20;
    m.force = vec![(at, at + 500, false)];
    assert_eq!(m.run().0, Err(DriverError::BadEcho));

    // A capture cut short.
    let mut m = Model::read();
    m.samples = Some(150);
    assert_eq!(m.run().0, Err(DriverError::NoReply));

    // Nothing to send.
    assert_eq!(decode([true; 4], &[], &mut []), Err(DriverError::Bus));
}

#[test]
fn a_late_reset_mode_or_release_is_an_error_never_data() {
    // The CPU switches the reset mode on and releases the line late,
    // after the reply started (thread mode preempted): either it still
    // reads right or it fails.
    let bit = Model::read().bit;
    let mut ok = 0;
    for senddelay in [8.0, 8.3, 8.6] {
        for late in (0..14 * bit).step_by(97) {
            for theirs_wins in [false, true] {
                let mut m = Model::read();
                m.senddelay = senddelay;
                m.sync_delay = late;
                m.release_delay = late;
                m.theirs_wins = theirs_wins;
                let r = m.read_value();
                assert!(
                    r.is_err() || r == Ok(0x1234_5678),
                    "late {late} senddelay {senddelay}: {r:?}"
                );
                ok += usize::from(r.is_ok());
            }
        }
    }
    assert!(ok > 0);
}

#[test]
fn glitches_in_and_around_the_reply_never_give_wrong_data() {
    let m0 = Model::read();
    let tx_done = m0.written(m0.levels().len() - 1);
    let bit = u64::from(m0.bit);
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for _ in 0..400 {
        let mut m = Model::read();
        let at = tx_done + rng.next() % (110 * bit);
        let len = 1 + rng.next() % (3 * bit);
        let level = rng.next() & 1 != 0;
        m.force = vec![(at, at + len, level)];
        let r = m.read_value();
        assert!(
            r.is_err() || r == Ok(0x1234_5678),
            "glitch at {at} for {len} to {level}: {r:?}"
        );
    }
}

#[test]
fn decode_never_panics_on_garbage() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let tx = Model::read().tx;
    for len in [0usize, 1, 13, 60, 209, 400] {
        for _ in 0..50 {
            let s: Vec<bool> = (0..len).map(|_| rng.next() & 1 != 0).collect();
            let mut rx = [0u8; tmc_uart::REPLY_LEN];
            let _ = decode(s.iter().copied(), &tx, &mut rx);
        }
    }
}
