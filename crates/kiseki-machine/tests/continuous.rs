// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The print-time queue on the simulator, in virtual time: continuous
//! streams across moves, input pauses, flush points.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_machine::sim::SimPrinter;
use kiseki_machine::*;
use std::time::Duration;

fn bring_up_with(
    cfg: &kiseki_config::PrinterConfig,
    so: &kiseki_machine::sim::SimOptions,
    q: QueueOptions,
) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, so).unwrap();
    let opts = MachineOptions {
        queue: q,
        ..MachineOptions::default()
    };
    let m = Machine::start(cfg.clone(), links, opts).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    (m, sim)
}

/// A zig-zag over the bed with small corners.
fn zigzag(n: usize) -> Vec<[f64; 3]> {
    (0..n)
        .map(|i| {
            let x = 30.0 + 150.0 * ((i % 2) as f64);
            let y = 30.0 + 2.0 * i as f64;
            [x, y, 5.0]
        })
        .collect()
}

fn check_end(m: &Machine, sim: &SimPrinter, t: [f64; 3]) {
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "simulated motors vs host");
    assert_eq!(m.motor_targets(t), host, "host vs kinematic targets");
}

#[test]
fn stop_at_corners_streams_every_move_in_one_run() {
    let cfg = config("ender3-skr-mini.kdl");
    let so = sim_opts([100.0, 100.0, 20.0]);
    let q = QueueOptions {
        stop_at_corners: true,
        ..QueueOptions::default()
    };
    let (m, sim) = bring_up_with(&cfg, &so, q);
    m.move_to([None, None, Some(5.0)], 5.0).unwrap();
    let before = m.motion_stats();
    let t0 = m.clock().now();
    let pts = zigzag(40);
    for p in &pts {
        m.queue_move([Some(p[0]), Some(p[1]), None], None, 150.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    let took = m.clock().elapsed(t0);
    let st = m.motion_stats();
    assert_eq!(m.state(), State::Ready);
    assert_eq!(st.runs - before.runs, 1, "one run: {st:?}");
    assert_eq!(st.moves - before.moves, 40);
    // Stop at corners: every move after the first starts from rest.
    assert_eq!(st.stops - before.stops, 39);
    check_end(&m, &sim, *pts.last().unwrap());
    println!(
        "stop-at-corners: 40 moves in {:.3} s (planned {:.3} s), segments {:?}",
        took.as_secs_f64(),
        st.planned_s - before.planned_s,
        st.per_device
    );
    // Single moves, each its own stream (the old path), for comparison.
    let t1 = m.clock().now();
    for p in pts.iter().rev() {
        m.move_to([Some(p[0]), Some(p[1]), None], 150.0).unwrap();
    }
    let single = m.clock().elapsed(t1);
    println!(
        "same path as 40 single moves: {:.3} s",
        single.as_secs_f64()
    );
    assert!(took < single);
    m.shutdown().unwrap();
}

#[test]
fn lookahead_keeps_speed_through_shallow_corners() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let so = sim_opts([150.0, 150.0, 20.0]);
    let (m, sim) = bring_up_with(&cfg, &so, QueueOptions::default());
    // A circle of 200 chords (r = 40 mm, 1.26 mm chords) at 200 mm/s.
    let n = 200;
    let pts: Vec<[f64; 3]> = (0..=n)
        .map(|i| {
            let a = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
            [150.0 + 40.0 * a.cos(), 150.0 + 40.0 * a.sin(), 20.0]
        })
        .collect();
    m.move_to([Some(pts[0][0]), Some(pts[0][1]), None], 100.0)
        .unwrap();
    let before = m.motion_stats();
    let t0 = m.clock().now();
    for p in &pts[1..] {
        m.queue_move([Some(p[0]), Some(p[1]), None], None, 200.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    let took = m.clock().elapsed(t0).as_secs_f64();
    let st = m.motion_stats();
    assert_eq!(st.runs - before.runs, 1);
    assert_eq!(st.stops - before.stops, 0, "{st:?}");
    let circ = 2.0 * std::f64::consts::PI * 40.0;
    // Junction speed of a 1.8° corner at 3000 mm/s^2 with 5 mm/s square
    // corners: about 90 mm/s.
    println!(
        "circle: {took:.3} s for {circ:.1} mm, mean junction {:.1} mm/s, max {:.1}",
        (st.sum_junction - before.sum_junction) / n as f64,
        st.max_junction
    );
    let z = m.queued_pose()[2];
    check_end(&m, &sim, [pts[n][0], pts[n][1], z]);
    m.shutdown().unwrap();
}

#[test]
fn input_pause_ends_the_run_at_rest_and_resumes_with_a_new_one() {
    let cfg = config("ender3-skr-mini.kdl");
    let so = sim_opts([100.0, 100.0, 20.0]);
    let (m, sim) = bring_up_with(&cfg, &so, QueueOptions::default());
    let pts = zigzag(10);
    let before = m.motion_stats();
    for p in &pts[..5] {
        m.queue_move([Some(p[0]), Some(p[1]), Some(5.0)], None, 100.0)
            .unwrap();
    }
    // The input pauses (a slow host program, an operator): the queued
    // path runs to its end at rest, the streams end cleanly.
    // (5 moves of about 150 mm at 100 mm/s: about 8 s.)
    m.clock().sleep(Duration::from_secs(12));
    assert_eq!(m.state(), State::Ready);
    let mid = m.motion_stats();
    assert_eq!(mid.runs - before.runs, 1);
    check_end(&m, &sim, pts[4]);
    for p in &pts[5..] {
        m.queue_move([Some(p[0]), Some(p[1]), None], None, 100.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    let st = m.motion_stats();
    assert_eq!(st.runs - before.runs, 2);
    check_end(&m, &sim, pts[9]);
    m.shutdown().unwrap();
}

#[test]
fn step_rate_and_segment_length_limits_hold_in_continuous_runs() {
    // CoreXY with 256 microsteps on the belts: 1280 µsteps/mm, so the
    // device's 8 steps per motion tick (about 159 k µsteps/s) allow 124 mm/s
    // of belt. The axes are limited to 120 mm/s (bring-up checks that), but
    // a diagonal move at 120 mm/s per axis turns one belt at 170 mm/s: only
    // the planner's per-motor step limit keeps it below the device limit.
    // The simulator faults (`Late`) on any sample above it.
    let text = std::fs::read_to_string(root().join("printers/corexy-4z-ebb36.kdl")).unwrap();
    let text = text
        .replace(
            "microsteps 16\n    run-current 0.8",
            "microsteps 256\n    run-current 0.8",
        )
        .replace(
            "position-max 300\n    endstop",
            "position-max 300\n    max-velocity 120\n    endstop",
        );
    assert_eq!(text.matches("microsteps 256").count(), 2);
    assert_eq!(text.matches("max-velocity 120").count(), 2);
    let cfg = config_text("step-rate", &text);
    let so = sim_opts([150.0, 150.0, 20.0]);
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let before = m.motion_stats();
    let t0 = m.clock().now();
    let mut dist = 0.0;
    let mut prev = m.queued_pose();
    for i in 0..12 {
        let (x, y) = if i % 2 == 0 {
            (250.0, 250.0)
        } else {
            (50.0, 50.0 + f64::from(i))
        };
        m.queue_move([Some(x), Some(y), None], None, 300.0).unwrap();
        dist += ((x - prev[0]).powi(2) + (y - prev[1]).powi(2)).sqrt();
        prev = m.queued_pose();
    }
    m.wait_idle().unwrap();
    let took = m.clock().elapsed(t0).as_secs_f64();
    assert_eq!(m.state(), State::Ready, "no Late fault");
    let st = m.motion_stats();
    let segs = st.per_device[0].0 - before.per_device.first().map_or(0, |p| p.0);
    println!(
        "{dist:.0} mm of diagonals in {took:.2} s ({:.0} mm/s average), {segs} segments",
        dist / took
    );
    // Belt A at most 124 mm/s: the toolhead along the diagonal at most
    // 124 / sqrt(2) = 88 mm/s.
    assert!(dist / took < 88.0);
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host);
    m.shutdown().unwrap();
}

/// The periodic host task (thermal control's seam) keeps running while the
/// motion thread streams, and while idle.
#[test]
fn periodic_task_runs_during_queued_motion() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let cfg = config("ender3-skr-mini.kdl");
    let (m, _sim) = bring_up_with(
        &cfg,
        &sim_opts([100.0, 100.0, 20.0]),
        QueueOptions::default(),
    );
    let n = std::sync::Arc::new(AtomicU64::new(0));
    let c = n.clone();
    m.add_periodic(
        Duration::from_millis(250),
        Box::new(move |ctx| {
            assert!(!ctx.devices.is_empty());
            c.fetch_add(1, Ordering::Relaxed);
        }),
    );
    let t0 = m.clock().now();
    for p in zigzag(20) {
        m.queue_move([Some(p[0]), Some(p[1]), None], None, 100.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    let run = m.clock().elapsed(t0).as_secs_f64();
    let during = n.load(Ordering::Relaxed);
    m.clock().sleep(Duration::from_secs(2));
    let after = n.load(Ordering::Relaxed);
    println!(
        "periodic: {during} calls in {run:.1} s of motion, {} more in 2 s idle",
        after - during
    );
    assert!(during as f64 >= run / 0.25 - 2.0, "{during} in {run}");
    assert!(after - during >= 7);
    m.shutdown().unwrap();
}
