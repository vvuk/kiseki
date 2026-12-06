// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Clock model against a link whose replies wait for a 1 ms poll frame
//! (ksk-23tv): a full-speed USB device behind a hub's transaction
//! translator answers at the host's next poll, so the round trip is the
//! base delay plus a wait of 0 to 1 ms that depends on the phase of the
//! request within the frame, and the wait is all on the reply side.
//!
//! Sampled at a fixed period, every request meets the same phase: every
//! round trip is the same, the fit's residuals are tiny, and the midpoint
//! is late by half the wait. No estimator can see that from such samples;
//! the host therefore dithers every sample instant
//! (`kiseki_host::clock::sample_dither`). These tests show the hazard with
//! undithered samples and that the host's own sampling covers it.
//!
//! One virtual-time world per test; truth is the simulated device clock.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use kiseki_host::clock::ClockModel;
use kiseki_host::trigger::Device;
use kiseki_host::{Client, World};
use kiseki_link::vlink::{VirtualLink, link_pair};
use kiseki_sim::{SimConfig, SimHandle, spawn_virtual};
use std::time::Duration;

const FRAME: Duration = Duration::from_millis(1);

/// A device on a link with `base` delay each way and the replies on a
/// 1 ms frame grid (or `jitter` each way and no grid, `frame` false).
fn link(seed: u64, base: Duration, jitter: Duration, frame: bool) -> (VirtualLink, SimHandle) {
    let clock = World::new(seed);
    let (h, d) = link_pair(&clock, 255, seed);
    h.delay_handle().set(base);
    d.delay_handle().set(base);
    h.jitter_handle().set(jitter);
    d.jitter_handle().set(jitter);
    if frame {
        d.frame_handle().set(FRAME);
    }
    let sim = spawn_virtual(
        d,
        SimConfig {
            drift_ppm: 41.0,
            initial_tick: 0xF000_0000,
            ..SimConfig::default()
        },
    );
    (h, sim)
}

/// The model's error at `now` (seconds) against the simulated device.
fn error(m: &ClockModel, sim: &SimHandle) -> f64 {
    let now = m.host_clock().now();
    let truth = m.extend_near(sim.device_now(), now) as f64;
    (m.tick_at_f64(now) - truth) / sim.clock().true_rate()
}

/// Undithered samples at a fixed 2 ms period, each sent 200 µs after a
/// frame boundary: every reply waits about 680 µs, the midpoint is about
/// 340 µs late, and the model's figure (residuals and RTT spread, both
/// near zero) does not show it. This is the case the old estimator
/// reported as 60 to 120 µs on the Trident while the truth was ~400 µs;
/// it is the reason for the dither, not something an estimator can fix.
#[test]
fn phase_locked_samples_hide_the_reply_wait() {
    let (h, sim) = link(3, Duration::from_micros(60), Duration::ZERO, true);
    let mut c = Client::new(h);
    let clk = c.clock().clone();
    let w = clk.world().cloned().unwrap();
    let info = c.identify().unwrap();
    let mut m = ClockModel::new(info.caps.tick_rate_hz, &clk);
    let mut next_ms = w.ns_of(clk.now()) / 1_000_000 + 2;
    for _ in 0..64 {
        clk.sleep_until(w.instant(next_ms * 1_000_000 + 200_000));
        let (t0, tick, t1) = c.clock_sample().unwrap();
        m.add(t0, tick, t1);
        next_ms += 2;
    }
    let err = error(&m, &sim);
    let u = m.uncertainty(clk.now()).as_secs_f64();
    println!(
        "phase-locked: error {:.1} us, figure {:.1} us",
        err * 1e6,
        u * 1e6
    );
    assert!(err.abs() > 250e-6, "the slot is late: {err:e}");
    assert!(err.abs() > u, "undithered, the figure misses it");
}

/// The host's own sampling on the same link: the connect, re-sync bursts
/// of 8 samples 2 ms apart (`ensure_clock`) started on a fixed grid, and
/// the background service's single samples on a fixed 100 ms grid, all
/// through `Device::sync_clock` (dithered). The figure covers the error
/// at every check, from the first burst on, and is under the 350 µs limit
/// once 50 background samples (5 s) are in.
#[test]
fn dithered_sampling_covers_a_frame_locked_link() {
    let (h, sim) = link(5, Duration::from_micros(60), Duration::ZERO, true);
    let mut dev = Device::connect(Client::new(h), 24).unwrap();
    let clk = dev.client.clock().clone();
    let w = clk.world().cloned().unwrap();
    let mut worst_ratio = 0.0f64;
    let mut worst_settled = 0.0f64;
    let mut check = |dev: &Device<VirtualLink>, settled: bool| {
        // At the sample and 100 ms on (the oldest a model gets idle).
        for ahead in [Duration::ZERO, Duration::from_millis(100)] {
            if !ahead.is_zero() {
                clk.sleep(ahead);
            }
            let err = error(&dev.clock, &sim);
            let u = dev.clock.uncertainty(clk.now()).as_secs_f64();
            worst_ratio = worst_ratio.max(err.abs() / u);
            assert!(
                err.abs() <= u,
                "error {:.1} us > figure {:.1} us",
                err * 1e6,
                u * 1e6
            );
            if settled {
                worst_settled = worst_settled.max(u);
                assert!(u <= 350e-6, "figure {:.1} us over the limit", u * 1e6);
            }
        }
    };
    check(&dev, false);
    // Three re-sync bursts, each started on a whole millisecond.
    for _ in 0..3 {
        let ms = w.ns_of(clk.now()) / 1_000_000 + 1;
        clk.sleep_until(w.instant(ms * 1_000_000));
        dev.sync_clock(8, Duration::from_millis(2)).unwrap();
        check(&dev, false);
    }
    // The background service: one sample per 100 ms grid point.
    let first = w.ns_of(clk.now()) / 100_000_000 + 1;
    for (i, grid) in (first..first + 300).enumerate() {
        clk.sleep_until(w.instant(grid * 100_000_000));
        dev.sync_clock(1, Duration::ZERO).unwrap();
        if i % 10 == 9 {
            check(&dev, i >= 50);
        }
        // A re-sync burst now and then, as `ensure_clock` would.
        if i % 97 == 96 {
            dev.sync_clock(8, Duration::from_millis(2)).unwrap();
            check(&dev, true);
        }
    }
    let rtt = dev.clock.min_rtt().unwrap();
    println!(
        "dithered on a 1 ms frame: worst error / figure {worst_ratio:.2}, worst figure settled {:.0} us, least RTT {rtt:?}",
        worst_settled * 1e6
    );
}

/// A symmetric low-jitter link (the SKR Mini's USB on the Ender 3 host:
/// round trips within some tens of µs; the old estimator said 75 to 97 µs
/// there on hardware): the figure stays tight and covers the error. The
/// comparison with the old rule on such a link is the unit test
/// `symmetric_low_jitter_no_worse_than_the_old_rule` in `clock.rs`.
#[test]
fn symmetric_low_jitter_link_stays_tight() {
    let (h, sim) = link(
        7,
        Duration::from_micros(100),
        Duration::from_micros(20),
        false,
    );
    let mut dev = Device::connect(Client::new(h), 24).unwrap();
    let clk = dev.client.clock().clone();
    let w = clk.world().cloned().unwrap();
    let first = w.ns_of(clk.now()) / 100_000_000 + 1;
    let mut worst = 0.0f64;
    for (i, grid) in (first..first + 200).enumerate() {
        clk.sleep_until(w.instant(grid * 100_000_000));
        dev.sync_clock(1, Duration::ZERO).unwrap();
        clk.sleep(Duration::from_millis(99));
        let err = error(&dev.clock, &sim);
        let u = dev.clock.uncertainty(clk.now()).as_secs_f64();
        assert!(err.abs() <= u, "sample {i}: error {err:e} > figure {u:e}");
        if i >= 50 {
            worst = worst.max(u);
        }
    }
    println!("symmetric 20 us jitter: worst figure {:.1} us", worst * 1e6);
    assert!(worst < 60e-6, "figure {:.1} us", worst * 1e6);
}
