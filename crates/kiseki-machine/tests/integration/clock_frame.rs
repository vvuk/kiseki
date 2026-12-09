// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! ksk-23tv on the simulator: the Trident config (Manta over USB, EBB36
//! toolhead) with every device's replies waiting for a 1 ms poll frame, as
//! full-speed devices behind the Manta's single-TT hub do on the CM5. The
//! daemon's background clock service runs on its fixed grid; its samples
//! are dithered, so the models find the fast slot. Idle for two minutes:
//! each device's uncertainty covers its real error at every check and is
//! under the 350 µs limit once the window has filled; then `enable` is
//! accepted (it was refused on hardware, "clock model too poor").
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use std::time::Duration;

#[test]
fn trident_on_a_frame_locked_link_settles_under_the_limit_and_enables() {
    let cfg = config("trident-manta-ebb36.kdl");
    let mut so = sim_opts([100.0, 100.0, 50.0]);
    so.delay = vec![Duration::from_micros(60)];
    so.frame_up = vec![Duration::from_millis(1)];
    so.drift_ppm = vec![40.0, -25.0];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    let n = cfg.devices.len();
    assert_eq!(n, 2);
    let mut worst = vec![0.0f64; n];
    let mut worst_ratio = 0.0f64;
    for s in 0..120 {
        m.clock().sleep(Duration::from_secs(1));
        // Truth and estimate at one instant, under the machine lock.
        let checks: Vec<(f64, f64)> = m.with_devices(|devs, _| {
            devs.iter()
                .enumerate()
                .map(|(i, d)| {
                    let c = &d.clock;
                    let now = c.host_clock().now();
                    let dev = sim.device(i);
                    let truth = c.extend_near(dev.device_now(), now) as f64;
                    let err = (c.tick_at_f64(now) - truth) / dev.clock().true_rate();
                    (err, c.uncertainty(now).as_secs_f64())
                })
                .collect()
        });
        for (i, (err, u)) in checks.into_iter().enumerate() {
            worst_ratio = worst_ratio.max(err.abs() / u);
            assert!(
                err.abs() <= u,
                "{s} s, device {i}: error {:.1} us > uncertainty {:.1} us",
                err * 1e6,
                u * 1e6
            );
            // The window (128 samples at 100 ms) is full after 13 s.
            if s >= 15 {
                worst[i] = worst[i].max(u);
                assert!(
                    u <= 350e-6,
                    "{s} s, device {i}: uncertainty {:.1} us over the limit",
                    u * 1e6
                );
            }
        }
    }
    println!(
        "frame-locked Trident: worst uncertainty after 15 s {:.0} / {:.0} us, worst error / uncertainty {worst_ratio:.2}",
        worst[0] * 1e6,
        worst[1] * 1e6
    );
    m.enable().unwrap();
    assert_eq!(m.state(), State::Ready);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}

/// ksk-23tv review finding 1: during a print the queue samples each run
/// device asynchronously. On the frame-locked link those samples must
/// still meet random phases of the frame: they used to go out at the
/// engine's next 1 ms pass, every one at the same phase, and with a window
/// full of them the figure said 0.3 µs while the real error was 440 µs.
/// Homed, then a queued run of moves; a checker compares each model with
/// its simulated device every 37 ms: the figure covers the error at every
/// check and stays meaningful (never near zero).
#[test]
fn trident_on_a_frame_locked_link_keeps_its_figure_during_a_print() {
    let cfg = config("trident-manta-ebb36.kdl");
    let mut so = sim_opts([100.0, 100.0, 50.0]);
    so.delay = vec![Duration::from_micros(60)];
    so.frame_up = vec![Duration::from_millis(1)];
    so.drift_ppm = vec![40.0, -25.0];
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.clock().sleep(Duration::from_secs(15));
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    let (least, worst, ratio, checks, samples) = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "op", || {
                // About 30 s of motion: the 12.8 s window is replaced by
                // asynchronous samples twice over.
                for k in 0..24 {
                    let x = if k % 2 == 0 { 50.0 } else { 150.0 };
                    let y = if k % 4 < 2 { 60.0 } else { 140.0 };
                    m.queue_move([Some(x), Some(y), None], None, 30.0).unwrap();
                }
                m.wait_idle().unwrap();
                done.store(true, std::sync::atomic::Ordering::SeqCst);
            })
            .unwrap();
        let (mut least, mut worst, mut ratio, mut checks) = (f64::INFINITY, 0.0f64, 0.0f64, 0);
        for _ in 0..4000 {
            if done.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            m.clock().sleep(Duration::from_millis(37));
            let now_checks: Vec<(f64, f64)> = m.with_devices(|devs, _| {
                devs.iter()
                    .enumerate()
                    .map(|(i, d)| {
                        let c = &d.clock;
                        let now = c.host_clock().now();
                        let dev = sim.device(i);
                        let truth = c.extend_near(dev.device_now(), now) as f64;
                        let err = (c.tick_at_f64(now) - truth) / dev.clock().true_rate();
                        (err, c.uncertainty(now).as_secs_f64())
                    })
                    .collect()
            });
            for (i, (err, u)) in now_checks.into_iter().enumerate() {
                checks += 1;
                least = least.min(u);
                worst = worst.max(u);
                ratio = ratio.max(err.abs() / u);
                assert!(
                    err.abs() <= u,
                    "device {i}: error {:.1} us > uncertainty {:.1} us",
                    err * 1e6,
                    u * 1e6
                );
            }
        }
        h.join().unwrap();
        let samples = m.status().clock_samples;
        (least, worst, ratio, checks, samples)
    });
    println!(
        "frame-locked Trident printing: {checks} checks, uncertainty {:.1} to {:.0} us, worst error / uncertainty {ratio:.2}, {samples} clock samples",
        least * 1e6,
        worst * 1e6
    );
    assert!(checks > 400, "{checks}");
    // On a 1 ms frame grid the best of a window's samples waits several
    // µs: a figure near zero means the samples met one phase.
    assert!(least > 5e-6, "uncertainty fell to {:.2} us", least * 1e6);
    let _ = m.shutdown();
    drop(m);
    sim.stop();
}
