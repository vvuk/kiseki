// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The clock model over the wrap of the device's 32-bit tick. On CAN the
//! answers just after it are a frame shorter; on every other link the model
//! does what it always did, bit for bit.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::World;
use kiseki_host::clock::ClockModel;
use std::time::{Duration, Instant};

struct Lcg(u64);

impl Lcg {
    fn f(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
    }
}

const WRAP: f64 = 4_294_967_296.0;

/// Bytes of a tick on the wire.
fn len(tick: u32) -> u32 {
    (32 - tick.leading_zeros()).div_ceil(7).max(1)
}

#[derive(Debug, Clone, Copy)]
struct Case {
    hz: f64,
    can: u32,
    /// Bit times that the second frame of an answer really takes.
    frame: f64,
    /// Bit times of a byte.
    byte: f64,
    /// Replies wait for a frame of 1 ms (else 0 to 20 µs each way).
    grid: bool,
    seed: u64,
}

struct Rig {
    c: Case,
    m: ClockModel,
    g: Lcg,
    base: Instant,
    /// Tick at time 0.
    first: f64,
    /// Figure and error over it, worst.
    figure: f64,
    ratio: f64,
}

impl Rig {
    /// The tick wraps `wrap` seconds after the start.
    fn new(c: Case, wrap: f64) -> Self {
        let w = World::new(c.seed);
        let m = ClockModel::new(c.hz as u32, &w).on_can(Some(c.can));
        let first = (WRAP - wrap * c.hz * (1.0 + 37e-6)).rem_euclid(WRAP);
        let g = Lcg(c.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        Rig {
            c,
            m,
            g,
            base: w.now() + Duration::from_millis(1),
            first,
            figure: 0.0,
            ratio: 0.0,
        }
    }

    fn at(&self, t: f64) -> Instant {
        self.base + Duration::from_secs_f64(t)
    }

    fn truth(&self, t: f64) -> f64 {
        self.first + self.c.hz * (1.0 + 37e-6) * t
    }

    /// One exchange sent at about `t`, some of them lost or late.
    fn sample(&mut self, t: f64, trouble: bool) {
        let bit = 1.0 / f64::from(self.c.can);
        // Both ways the same for an answer of full length.
        let way = 100e-6 + (135.0 + self.c.frame) * bit;
        let t0 = t + self.g.f() * 1e-3;
        let j = if self.c.grid { 0.0 } else { 20e-6 };
        let read = t0 + way + self.g.f() * j;
        let tick = self.truth(read).rem_euclid(WRAP) as u32;
        let n = len(tick);
        let lacks = match n {
            4 | 5 => f64::from(5 - n) * self.c.byte,
            _ => self.c.frame + f64::from(3 - n) * self.c.byte,
        };
        let mut back = read + way - lacks * bit + self.g.f() * j;
        if self.c.grid {
            back = (back / 1e-3).ceil() * 1e-3;
        }
        let luck = self.g.f();
        if trouble && luck < 0.1 {
            return;
        }
        if trouble && luck < 0.15 {
            back += 30e-3 * self.g.f();
        }
        let (a, b) = (self.at(t0), self.at(back));
        self.m.add(a, tick, b);
        for q in [back, back + 0.1] {
            self.check(q);
        }
    }

    fn check(&mut self, t: f64) {
        let err = (self.m.tick_at_f64(self.at(t)) - self.truth(t)).abs() / self.c.hz;
        let u = self.m.uncertainty(self.at(t)).as_secs_f64();
        assert!(
            err <= u,
            "{:?}, tick {:.0}: {:.1} us off, figure {:.1}",
            self.c,
            self.truth(t).rem_euclid(WRAP),
            err * 1e6,
            u * 1e6
        );
        self.figure = self.figure.max(u);
        self.ratio = self.ratio.max(err / u);
    }
}

fn cases() -> Vec<Case> {
    let mut v = Vec::new();
    for hz in [1e6, 8e6, 10e6, 64e6] {
        for can in [250_000, 500_000, 1_000_000] {
            // An RP2040 at once, an STM32 after its look, the simulator.
            for (frame, byte) in [(79.0, 8.0), (95.0, 10.0), (225.0, 9.0), (270.0, 0.0)] {
                for grid in [false, true] {
                    let seed = v.len() as u64 + 1;
                    v.push(Case {
                        hz,
                        can,
                        frame,
                        byte,
                        grid,
                        seed,
                    });
                }
            }
        }
    }
    v
}

/// Over three wraps the figure covers the error at every sample and 0.1 s
/// on, and stays well within the 350 µs that a move wants, but for what the
/// link adds; with samples lost and late.
#[test]
fn over_the_wraps_the_figure_holds() {
    let mut worst = (0.0f64, 0.0f64);
    for c in cases() {
        let period = WRAP / (c.hz * (1.0 + 37e-6));
        // 18 s fill the window; then the wrap, at another place each time.
        let mut r = Rig::new(c, 19.0 + 0.0137 * c.seed as f64);
        for wrap in 0..3 {
            let from = f64::from(wrap) * period;
            let mut t = from;
            // The clock is not looked at in between for longer than it may:
            // the model starts over, as after a pause.
            while t < from + 25.0 {
                if t - from < 18.0 {
                    (r.figure, r.ratio) = (0.0, r.ratio);
                }
                r.sample(t, true);
                t += 0.1;
            }
            // The replies of a USB adapter wait for its frame, which alone
            // makes up to 373 µs here.
            let most = if c.grid { 450e-6 } else { 100e-6 };
            assert!(r.figure < most, "{c:?}: {:.1} us", r.figure * 1e6);
            worst = (worst.0.max(r.figure), worst.1.max(r.ratio));
            // Now and then a sample keeps the count of the wraps.
            let step = period / 9.0;
            while t < from + period - step {
                t += step;
                r.sample(t, false);
            }
        }
    }
    println!(
        "figure up to {:.0} us, error over it {:.2}",
        worst.0 * 1e6,
        worst.1
    );
}

/// A model that begins just before or after the wrap, with the burst that a
/// connection takes, covers its error too, and is good soon after.
#[test]
fn a_model_that_begins_at_the_wrap_holds() {
    let mut worst = 0.0f64;
    for c in cases() {
        for wrap in [-1.0, -0.2, -0.05, 0.0, 0.01, 0.03, 0.06, 0.2, 1.0] {
            let mut r = Rig::new(c, wrap);
            for i in 0..24 {
                r.sample(f64::from(i) * 0.002, false);
            }
            for i in 0..100 {
                let t = 0.1 + f64::from(i) * 0.1;
                if t < 3.5 {
                    r.figure = 0.0;
                }
                r.sample(t, false);
            }
            if c.grid {
                continue;
            }
            assert!(r.figure < 350e-6, "{c:?}: {:.1} us", r.figure * 1e6);
            worst = worst.max(r.figure);
        }
    }
    println!("figure from 3.5 s on up to {:.0} us", worst * 1e6);
}

/// What a sequence of samples makes of a model, as one number.
fn print_of(hz: u32, seed: u64) -> u64 {
    let w = World::new(seed);
    let mut m = ClockModel::new(hz, &w);
    let base = w.now() + Duration::from_millis(1);
    let mut g = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix = |v: u64| h = (h ^ v).wrapping_mul(0x0000_0100_0000_01B3);
    let first = WRAP - 6.0 * f64::from(hz);
    let mut t = 0.0;
    for i in 0..400 {
        t += if i < 24 { 0.002 } else { 0.1 };
        if i == 250 {
            // A pause after which it starts over.
            t += WRAP / f64::from(hz) / 7.0;
        }
        let t0 = t + g.f() * 1e-3;
        let read = t0 + 60e-6 + g.f() * 80e-6;
        let mut back = read + 60e-6;
        if seed.is_multiple_of(2) {
            back = (back / 1e-3).ceil() * 1e-3;
        }
        if g.f() < 0.05 {
            back += 5e-3 * g.f();
        }
        let tick = (first + f64::from(hz) * (1.0 + 41e-6) * read).rem_euclid(WRAP) as u32;
        let at = |s: f64| base + Duration::from_nanos((s * 1e9) as u64);
        m.add(at(t0), tick, at(back));
        let q = at(back + 0.1);
        for v in [m.rate, m.offset, m.tick_at_f64(q)] {
            mix(v.to_bits());
        }
        mix(m.uncertainty(q).as_nanos() as u64);
        for d in [m.min_rtt(), m.recent_rtt(), m.last_rtt()] {
            mix(d.unwrap().as_nanos() as u64);
        }
        mix(m.len() as u64);
    }
    h
}

/// Without a CAN bus the model is bit for bit what it was before it knew of
/// short answers: these numbers were made by the code without it.
#[test]
fn a_model_without_can_is_unchanged() {
    let mut got = Vec::new();
    for hz in [1_000_000, 8_000_000, 10_000_000, 64_000_000] {
        for seed in 1..=4 {
            got.push(print_of(hz, seed));
        }
    }
    assert_eq!(got, BEFORE, "{got:#x?}");
}

const BEFORE: [u64; 16] = [
    0x1470_cc8c_ae20_054a,
    0x36f0_b4af_2485_b6b1,
    0xcaa4_9cbe_2545_43c4,
    0x8dde_0049_d1be_0209,
    0x6445_ffd5_a01f_b54a,
    0xcd4d_3714_c027_8024,
    0x0a4e_6141_4c2c_e122,
    0x08be_41f7_8c00_f239,
    0x9c9a_b5f9_3100_ad88,
    0x8803_17b4_ebf5_9844,
    0x199c_dda5_a909_3e7b,
    0xfae1_05b2_c10a_627d,
    0x1c0a_3749_ebb6_0568,
    0x00f9_7d06_4f3a_05e0,
    0x6f10_c1ba_e06c_dc09,
    0x1003_6811_40a4_5e0c,
];
