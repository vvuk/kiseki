// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The extruder as a motion axis, cross-device synchronisation, and faults
//! in continuous mode, on the simulator in virtual time.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::sync::Arc;
use std::time::Duration;

fn up(
    cfg: &kiseki_config::PrinterConfig,
    so: &SimOptions,
    q: QueueOptions,
) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, so).unwrap();
    let m = Machine::start(
        cfg.clone(),
        links,
        MachineOptions {
            queue: q,
            ..MachineOptions::default()
        },
    )
    .unwrap();
    // Motion tests: the hotend stays cold (the cold-extrusion guard has
    // its own tests in kiseki-gcode `tests/integration/print.rs`).
    m.set_extrusion_guard(Arc::new(AllowExtrusion));
    m.enable().unwrap();
    m.home(&[]).unwrap();
    (m, sim)
}

/// A small print: `layers` layers of a circle perimeter of `chords` chords
/// (with extrusion), a retraction, a Z hop travel, an unretract, and a
/// zig-zag infill line set. Returns the moves queued.
fn print(m: &Machine, c: [f64; 2], r: f64, chords: usize, layers: usize) -> usize {
    let mut n = 0;
    let mut e = m.queued_pose().unwrap()[3];
    let ex = 0.033; // filament mm per mm of path (0.4 x 0.2 mm line)
    for layer in 0..layers {
        let z = 0.2 + 0.2 * layer as f64;
        let start = [c[0] + r, c[1]];
        m.queue_move([Some(start[0]), Some(start[1]), Some(z + 0.4)], None, 150.0)
            .unwrap();
        m.queue_move([None, None, Some(z)], None, 10.0).unwrap();
        e += 0.8; // unretract
        m.queue_move([None, None, None], Some(e), 30.0).unwrap();
        let mut p = start;
        for i in 1..=chords {
            let a = 2.0 * std::f64::consts::PI * i as f64 / chords as f64;
            let q = [c[0] + r * a.cos(), c[1] + r * a.sin()];
            e += ex * ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
            m.queue_move([Some(q[0]), Some(q[1]), None], Some(e), 80.0)
                .unwrap();
            p = q;
            n += 1;
        }
        // Infill zig-zag inside the circle.
        for k in 0..10 {
            let y = c[1] - r * 0.6 + 0.12 * r * k as f64;
            let (x0, x1) = (c[0] - r * 0.6, c[0] + r * 0.6);
            let (a, b) = if k % 2 == 0 { (x0, x1) } else { (x1, x0) };
            m.queue_move([Some(a), Some(y), None], None, 150.0).unwrap();
            e += ex * (b - a).abs();
            m.queue_move([Some(b), Some(y), None], Some(e), 100.0)
                .unwrap();
            n += 2;
        }
        e -= 0.8; // retract
        m.queue_move([None, None, None], Some(e), 40.0).unwrap();
        n += 4;
    }
    n
}

fn e_spm(m: &Machine) -> f64 {
    let cfg = m.config();
    let x = cfg.extruder().unwrap();
    cfg.steppers[x.steppers[0]].steps_per_mm()
}

fn check_all(m: &Machine, sim: &SimPrinter) {
    let p = m.position();
    let host: Vec<i64> = p.motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "simulated motors vs host mirror");
    let q = m.queued_pose().unwrap();
    let mut want = m.motor_targets([q[0], q[1], q[2]]).unwrap();
    let ei = m.config().extruder().unwrap().steppers[0];
    want[ei] = (q[3] * e_spm(m)).round() as i64;
    assert_eq!(host, want, "motors vs kinematic targets (E included)");
}

#[test]
fn cartesian_print_with_extrusion_ends_on_every_target() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = up(
        &cfg,
        &sim_opts([100.0, 100.0, 20.0]),
        QueueOptions::default(),
    );
    let t0 = m.clock().now();
    let n = print(&m, [110.0, 110.0], 15.0, 180, 3);
    m.wait_idle().unwrap();
    let st = m.motion_stats();
    println!(
        "cartesian: {n} moves in {:.2} s, runs {}, stops {}, mean junction {:.1} mm/s, segments {:?}",
        m.clock().elapsed(t0).as_secs_f64(),
        st.runs,
        st.stops,
        st.mean_junction(),
        st.per_device
    );
    assert_eq!(m.state(), State::Ready);
    check_all(&m, &sim);
    m.shutdown().unwrap();
}

/// CoreXY with E on the CAN toolhead: two devices with clocks drifting
/// apart by 215 ppm. Every sample is planned on each device's own grid from
/// its clock model; the realised instants (simulated truth) of the
/// checkpoints must agree across the devices within the clock models'
/// uncertainty.
#[test]
fn corexy_with_e_on_the_toolhead_stays_synchronised() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.drift_ppm = vec![95.0, -120.0];
    so.delay = vec![Duration::from_micros(150), Duration::from_micros(400)];
    so.jitter = vec![Duration::from_micros(40)];
    // The toolhead on the simulated CAN bus (frames traverse its delivery
    // model, found by discovery as on hardware).
    so.can_bus = true;
    let (m, sim) = up(&cfg, &so, QueueOptions::default());
    let bus0 = sim.can_bus().map(|b| b.frames()).unwrap_or(0);
    let before = m.motion_stats().sync.len();
    let t0 = m.clock().now();
    let n = print(&m, [150.0, 150.0], 20.0, 240, 4);
    m.wait_idle().unwrap();
    let took = m.clock().elapsed(t0).as_secs_f64();
    let st = m.motion_stats();
    assert_eq!(m.state(), State::Ready);
    check_all(&m, &sim);
    // Realised minus planned instant per checkpoint, per device.
    let err = |dev: usize, tick: u32, planned: std::time::Instant| {
        let t = sim.device(dev).clock().instant_of(tick);
        if t > planned {
            (t - planned).as_secs_f64()
        } else {
            -(planned - t).as_secs_f64()
        }
    };
    let mut worst: f64 = 0.0;
    let mut worst_single: f64 = 0.0;
    let s = &st.sync[before..];
    for w in s.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a.0 == 0 && b.0 == 1 {
            let (ea, eb) = (err(0, a.1, a.2), err(1, b.1, b.2));
            worst = worst.max((ea - eb).abs());
            worst_single = worst_single.max(ea.abs()).max(eb.abs());
        }
    }
    let status = m.status();
    let bound: f64 = status
        .devices
        .iter()
        .map(|d| d.uncertainty.as_secs_f64())
        .sum::<f64>();
    println!(
        "corexy + CAN toolhead E: {n} moves in {took:.2} s; {} checkpoints; worst |planned - realised| {:.2} us, cross-device skew {:.2} us (stated bound now {:.1} us)",
        s.len(),
        worst_single * 1e6,
        worst * 1e6,
        bound * 1e6
    );
    println!(
        "segments per device (sent, bytes, CAN frames): {:?}",
        st.per_device
    );
    let frames = sim.can_bus().map(|b| b.frames()).unwrap_or(0) - bus0;
    println!(
        "simulated CAN bus: {frames} frames in {took:.2} s ({:.0}/s, {:.1} % of 1 Mbit/s at 125 bits/frame)",
        frames as f64 / took,
        frames as f64 / took * 125.0 / 1e4
    );
    assert!(frames > 0, "the toolhead went over the simulated bus");
    assert!(s.len() > 20);
    // The models' stated uncertainty, with a floor of 2 device ticks and
    // half the injected jitter for samples the models fit since.
    assert!(worst <= bound.max(2e-7) + 20e-6, "skew {worst}");
    m.shutdown().unwrap();
}

#[test]
fn cold_extrusion_guard_refuses_before_queueing() {
    struct Cold;
    impl ExtrusionGuard for Cold {
        fn may_extrude(&self) -> Result<(), String> {
            Err("hotend at 25 C, below 170 C".into())
        }
    }
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = up(
        &cfg,
        &sim_opts([100.0, 100.0, 20.0]),
        QueueOptions::default(),
    );
    m.set_extrusion_guard(Arc::new(Cold));
    m.queue_move([Some(50.0), None, None], None, 100.0).unwrap();
    let r = m.queue_move([Some(60.0), None, None], Some(1.0), 100.0);
    assert!(
        matches!(&r, Err(MachineError::Refused(s)) if s.contains("170 C")),
        "{r:?}"
    );
    m.queue_move([Some(70.0), None, None], None, 100.0).unwrap();
    m.wait_idle().unwrap();
    assert_eq!(m.queued_pose().unwrap()[3], 0.0);
    check_all(&m, &sim);
    m.set_extrusion_guard(Arc::new(AllowExtrusion));
    m.queue_move([None, None, None], Some(2.0), 20.0).unwrap();
    m.wait_idle().unwrap();
    check_all(&m, &sim);
    m.shutdown().unwrap();
}

#[test]
fn refusal_deep_in_the_queue_leaves_earlier_motion_to_end_at_rest() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
    let (m, sim) = up(
        &cfg,
        &sim_opts([100.0, 100.0, 20.0]),
        QueueOptions::default(),
    );
    for i in 0..20 {
        let x = 20.0 + 10.0 * f64::from(i % 10);
        m.queue_move([Some(x), Some(30.0 + f64::from(i)), None], None, 100.0)
            .unwrap();
    }
    // Out of the bed: refused; nothing else changes.
    let r = m.queue_move([Some(500.0), None, None], None, 100.0);
    assert!(matches!(r, Err(MachineError::OutOfLimits { .. })), "{r:?}");
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    assert_eq!(m.homed(), [true; 3]);
    check_all(&m, &sim);
    m.shutdown().unwrap();
}

#[test]
fn abort_mid_queue_halts_everything_and_loses_homing() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = up(
        &cfg,
        &sim_opts([150.0, 150.0, 20.0]),
        QueueOptions::default(),
    );
    std::thread::scope(|s| {
        let h = m.clock().spawn_scoped(s, "feeder", || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                print(&m, [150.0, 150.0], 30.0, 400, 5)
            }));
            let _ = r;
            m.wait_idle()
        });
        m.clock().sleep(Duration::from_millis(1500));
        m.abort();
        let r = h.unwrap().join().unwrap();
        assert!(matches!(r, Err(MachineError::Faulted(_))), "{r:?}");
    });
    assert!(matches!(m.state(), State::Faulted(ref s) if s.contains("aborted")));
    assert_eq!(m.homed(), [false; 3]);
    // Every motor stopped (the halt), the host's tracking re-anchored by
    // recover equals the simulated motors.
    assert_eq!(m.recover().unwrap(), State::Ready);
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host);
    m.shutdown().unwrap();
}

#[test]
fn device_lost_mid_queue_faults_and_halts_the_other() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = up(
        &cfg,
        &sim_opts([150.0, 150.0, 20.0]),
        QueueOptions::default(),
    );
    let r = std::thread::scope(|s| {
        let h = m.clock().spawn_scoped(s, "feeder", || {
            for i in 0..60 {
                let x = 50.0 + 200.0 * f64::from(i % 2);
                m.queue_move(
                    [Some(x), Some(50.0 + 3.0 * f64::from(i)), None],
                    Some(f64::from(i)),
                    120.0,
                )?;
            }
            m.wait_idle()
        });
        m.clock().sleep(Duration::from_millis(1200));
        sim.device(1).mute(true);
        h.unwrap().join().unwrap()
    });
    println!("toolhead lost mid-queue: {r:?}");
    assert!(matches!(r, Err(MachineError::Faulted(_))), "{r:?}");
    assert!(matches!(m.state(), State::Faulted(_)));
    sim.device(1).mute(false);
    assert_eq!(m.recover().unwrap(), State::Ready);
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host);
    m.shutdown().unwrap();
}

/// Starving the devices: the motion thread stalls (a host too slow) while
/// a run of 0.05 mm chords at 150 mm/s streams (3000 moves/s), on both
/// example printers at both firmware queue depths (127, the full depth,
/// and 64, which the planner charges more cautiously). The planner keeps at
/// least `min_queue_time` (100 ms) queued on every device (merging, and a
/// path speed limit where merging is not enough), so an 80 ms stall is
/// harmless; a much longer one is a device underrun, which faults the
/// machine (halt all, homing lost), never silently.
#[test]
fn host_stall_within_the_queue_time_guarantee_is_harmless_on_both_printers() {
    for (name, depth) in [
        ("ender3-skr-mini-test-fixture.kdl", None),
        ("corexy-4z-ebb36.kdl", None),
        ("ender3-skr-mini-test-fixture.kdl", Some(64)),
        ("corexy-4z-ebb36.kdl", Some(64)),
    ] {
        let cfg = config(name);
        for (stall_ms, ok) in [(80u64, true), (400, false)] {
            let q = QueueOptions {
                test_stall: Some((Duration::from_millis(600), Duration::from_millis(stall_ms))),
                ..QueueOptions::default()
            };
            let mut so = sim_opts([100.0, 100.0, 20.0]);
            so.queue_depth = depth;
            let (m, sim) = up(&cfg, &so, q);
            m.move_to([Some(112.0), Some(110.0), Some(5.0)], 100.0)
                .unwrap();
            let r = (|| {
                let n = (2.0 * std::f64::consts::PI * 2.0 / 0.05).ceil() as usize;
                for lap in 0..12 {
                    for i in 1..=n {
                        let a = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
                        let e = 0.0017 * (lap * n + i) as f64;
                        m.queue_move(
                            [
                                Some(110.0 + 2.0 * a.cos()),
                                Some(110.0 + 2.0 * a.sin()),
                                None,
                            ],
                            Some(e),
                            150.0,
                        )?;
                    }
                }
                m.wait_idle()
            })();
            let st = m.motion_stats();
            println!(
                "{name} depth {depth:?}: stall {stall_ms} ms: {r:?}; least queued {:?} ms",
                st.min_buffered
                    .iter()
                    .map(|b| (b * 1e3).round())
                    .collect::<Vec<_>>()
            );
            if ok {
                r.unwrap();
                check_all(&m, &sim);
                for b in &st.min_buffered {
                    assert!(
                        *b >= 0.1,
                        "least queued time {b} s below the 100 ms guarantee"
                    );
                }
            } else {
                assert!(
                    matches!(&r, Err(MachineError::Faulted(s)) if s.contains("QueueUnderrun")),
                    "{r:?}"
                );
                assert_eq!(m.homed(), [false; 3]);
            }
            m.shutdown().unwrap();
        }
    }
}

/// A 2 mm circle of 0.05 mm chords at 150 mm/s (3000 moves/s) with E on the
/// toolhead on the simulated CAN bus. `exact_ratio`: E per move from the
/// chord lengths actually queued (one extrusion ratio), else E rounded to 5
/// decimals per move as a slicer writes it.
fn arcs(
    bitrate: u32,
    tol: Option<f64>,
    exact_ratio: bool,
    fraction: f64,
    queue_time: Duration,
    depth: Option<usize>,
) -> (f64, u64, u64, f64, f64) {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl"))
        .unwrap()
        .replace(
            "link \"can\" interface=\"can0\" id=\"corexy-tool\"",
            &format!("link \"can\" sim=#true bitrate={bitrate}"),
        )
        .replace("link \"usb\" path=", "link \"usb\" sim=#true //");
    let cfg = config_text(&format!("arcs-{bitrate}-{tol:?}-{exact_ratio}"), &text);
    let mut so = sim_opts([150.0, 150.0, 10.0]);
    so.can_bus = true;
    so.queue_depth = depth;
    let q = QueueOptions {
        merge_tolerance: tol,
        link_fraction: fraction,
        min_queue_time: queue_time,
        ..QueueOptions::default()
    };
    let (m, sim) = up(&cfg, &so, q);
    m.move_to([Some(150.0), Some(150.0), Some(0.3)], 100.0)
        .unwrap();
    let before = m.motion_stats();
    let bus0 = sim.can_bus().unwrap().frames();
    let r = 2.0f64;
    let n = (2.0 * std::f64::consts::PI * r / 0.05).ceil() as usize;
    let mut e = m.queued_pose().unwrap()[3];
    let mut p = [150.0, 150.0];
    for _ in 0..8 {
        for i in 1..=n {
            let a = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
            let q = [150.0 + r * a.cos() - r, 150.0 + r * a.sin()];
            let q = if exact_ratio {
                q
            } else {
                [(q[0] * 1e3).round() / 1e3, (q[1] * 1e3).round() / 1e3]
            };
            let len = ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
            e += if exact_ratio { 0.0333 * len } else { 0.00167 };
            m.queue_move([Some(q[0]), Some(q[1]), None], Some(e), 150.0)
                .unwrap();
            p = q;
        }
    }
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready, "no underrun");
    check_all(&m, &sim);
    let st = m.motion_stats();
    let motion = st.planned_s - before.planned_s;
    let tool = st.per_device[1].0 - before.per_device.get(1).map_or(0, |p| p.0);
    let frames = sim.can_bus().unwrap().frames() - bus0;
    let moves = st.moves - before.moves;
    for b in &st.min_buffered {
        println!("  least queued {:.1} ms", b * 1e3);
        if !queue_time.is_zero() {
            assert!(
                *b >= queue_time.as_secs_f64(),
                "least queued {b} s below the guarantee"
            );
        }
    }
    m.shutdown().unwrap();
    (
        motion,
        tool,
        frames,
        moves as f64 / motion,
        st.worst_end_error,
    )
}

const Q100: Duration = Duration::from_millis(100);

#[test]
fn can_budget_exact_and_tolerance_merging_and_link_limit() {
    let show = |name: &str, r: (f64, u64, u64, f64, f64)| {
        println!(
            "{name}: {:.2} s of motion ({:.0} moves/s), E {} segments ({:.0}/s, {:.2} per move), bus {} frames ({:.0}/s), worst segment-end error {:.1e} µstep",
            r.0,
            r.3,
            r.1,
            r.1 as f64 / r.0,
            r.1 as f64 / (r.3 * r.0),
            r.2,
            r.2 as f64 / r.0,
            r.4
        );
        r
    };
    // Off: no link limit, no tolerance: the old rate (about 1 E segment per move).
    let raw = show(
        "1 Mbit/s, slicer E, merge 0, no link limit",
        arcs(1_000_000, Some(0.0), false, 0.0, Duration::ZERO, None),
    );
    // Item 1: exact ratio, tolerance 0: E merges across moves with zero
    // error (one segment per constant-acceleration stretch).
    let exact = show(
        "1 Mbit/s, exact ratio, merge 0",
        arcs(1_000_000, Some(0.0), true, 0.0, Duration::ZERO, None),
    );
    assert!(exact.1 * 20 < raw.1, "exact merging collapses E segments");
    // Item 2: slicer-rounded E, the CAN default tolerance (0.25 µstep).
    let tol = show(
        "1 Mbit/s, slicer E, merge default (0.25 on CAN)",
        arcs(1_000_000, None, false, 0.6, Q100, None),
    );
    assert!(tol.1 * 10 < raw.1);
    // The queue-time guarantee may slow the start until the segment
    // density is learned.
    assert!(tol.3 > raw.3 * 0.5, "{} vs {} moves/s", tol.3, raw.3);
    // Below the full queue depth the planner charges more cautiously: the
    // guarantee holds (checked in `arcs`); the speed is shown, not bound
    // (about half the unlimited rate, the sustained rate there being 334
    // segments/s per motor while the densities are still at their priors).
    show(
        "1 Mbit/s, slicer E, merge default, queue depth 64",
        arcs(1_000_000, None, false, 0.6, Q100, Some(64)),
    );
    for b in [1_000_000u32, 250_000] {
        let r = show(
            &format!("{} kbit/s, slicer E, merge default", b / 1000),
            arcs(b, None, false, 0.6, Q100, None),
        );
        assert!(
            r.2 as f64 / r.0 < 0.6 * f64::from(b) / 125.0,
            "within the budget"
        );
    }
    // Item 3: at 250 kbit/s without merging the link limit slows the path
    // down so the bus stays within budget (no underrun either way).
    let slow = show(
        "250 kbit/s, slicer E, merge 0, link limit 0.6",
        arcs(250_000, Some(0.0), false, 0.6, Duration::ZERO, None),
    );
    assert!(
        slow.3 < raw.3 * 0.7,
        "slowed down: {} vs {} moves/s",
        slow.3,
        raw.3
    );
    assert!(
        slow.2 as f64 / slow.0 < 0.6 * 250_000.0 / 125.0,
        "bus load within the 60 % budget"
    );
}
