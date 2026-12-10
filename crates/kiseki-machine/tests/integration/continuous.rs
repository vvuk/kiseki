// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The print-time queue on the simulator, in virtual time: continuous
//! streams across moves, input pauses, flush points.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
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
    assert_eq!(
        m.motor_targets(t).unwrap(),
        host,
        "host vs kinematic targets"
    );
}

#[test]
fn stop_at_corners_streams_every_move_in_one_run() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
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
    let z = m.queued_pose().unwrap()[2];
    check_end(&m, &sim, [pts[n][0], pts[n][1], z]);
    m.shutdown().unwrap();
}

#[test]
fn input_pause_ends_the_run_at_rest_and_resumes_with_a_new_one() {
    let cfg = config("ender3-skr-mini-test-fixture.kdl");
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
    // CoreXY with 256 microsteps on the belts: 1280 µsteps/mm, so a
    // device limit of 8 steps per motion tick (set here; the default
    // simulator takes 25 like the STM32 firmware), about 159 k µsteps/s,
    // allows 124 mm/s
    // of belt. The axes are limited to 120 mm/s (bring-up checks that), but
    // a diagonal move at 120 mm/s per axis turns one belt at 170 mm/s: only
    // the planner's per-motor step limit keeps it below the device limit.
    // The simulator faults (`Late`) on any sample above it.
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl")).unwrap();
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
    let mut so = sim_opts([150.0, 150.0, 20.0]);
    so.max_steps_per_tick = Some(8);
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let before = m.motion_stats();
    let t0 = m.clock().now();
    let mut dist = 0.0;
    let mut prev = m.queued_pose().unwrap();
    for i in 0..12 {
        let (x, y) = if i % 2 == 0 {
            (250.0, 250.0)
        } else {
            (50.0, 50.0 + f64::from(i))
        };
        m.queue_move([Some(x), Some(y), None], None, 300.0).unwrap();
        dist += ((x - prev[0]).powi(2) + (y - prev[1]).powi(2)).sqrt();
        prev = m.queued_pose().unwrap();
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

/// The periodic host task (thermal control's seam): a 250 ms task never
/// waits much longer than its period across a whole session (bring-up,
/// homing incl. triggered approaches, single moves, queued runs, idle); an
/// `Err` faults the machine and drops the queue; actions of dropped moves
/// never fire.
#[test]
fn periodic_task_contract() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    let cfg = config("corexy-4z-ebb36.kdl");
    let so = sim_opts([150.0, 150.0, 20.0]);
    let (sim, links) = SimPrinter::spawn(&cfg, &so).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    let times = std::sync::Arc::new(Mutex::new(Vec::new()));
    let fail = std::sync::Arc::new(AtomicBool::new(false));
    let (t, f) = (times.clone(), fail.clone());
    m.add_periodic(
        Duration::from_millis(250),
        Box::new(move |ctx| {
            t.lock().unwrap().push(ctx.now);
            if f.load(Ordering::Relaxed) {
                return Err("heater 0 above its maximum".into());
            }
            Ok(())
        }),
    );
    m.enable().unwrap();
    m.home(&[]).unwrap();
    m.move_to([Some(20.0), Some(20.0), Some(30.0)], 30.0)
        .unwrap();
    for p in zigzag(10) {
        m.queue_move([Some(p[0] + 40.0), Some(p[1]), None], None, 150.0)
            .unwrap();
    }
    m.wait_idle().unwrap();
    m.clock().sleep(Duration::from_secs(1));
    let ts = times.lock().unwrap().clone();
    let gap = ts.windows(2).map(|w| w[1] - w[0]).max().unwrap();
    println!("periodic: {} calls, max gap {gap:?}", ts.len());
    assert!(gap <= Duration::from_millis(300), "max gap {gap:?}");
    // An error faults the machine and drops the queue; the actions queued
    // behind the dropped moves never run.
    let fired = std::sync::Arc::new(AtomicBool::new(false));
    for p in zigzag(10) {
        m.queue_move([Some(p[0] + 40.0), Some(p[1]), None], None, 150.0)
            .unwrap();
    }
    let fd = fired.clone();
    m.queue_action(
        Duration::ZERO,
        Box::new(move |_| {
            fd.store(true, Ordering::Relaxed);
            Ok(())
        }),
    )
    .unwrap();
    m.clock().sleep(Duration::from_millis(500));
    fail.store(true, Ordering::Relaxed);
    let r = m.wait_idle();
    assert!(
        matches!(&r, Err(MachineError::Faulted(s)) if s.contains("heater 0")),
        "{r:?}"
    );
    assert!(matches!(m.state(), State::Faulted(_)));
    m.clock().sleep(Duration::from_secs(3));
    assert!(
        !fired.load(Ordering::Relaxed),
        "action of a dropped move ran"
    );
    fail.store(false, Ordering::Relaxed);
    assert_eq!(m.recover().unwrap(), State::Ready);
    let host: Vec<i64> = m.position().motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host);
    m.shutdown().unwrap();
}

/// Dense and sparse stretches alternate: the throughput and queue-time
/// limits neither stop the toolhead between them nor let the device queues
/// run low.
#[test]
fn segment_rate_limits_neither_oscillate_nor_starve() {
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, _sim) = bring_up_with(
        &cfg,
        &sim_opts([150.0, 150.0, 20.0]),
        QueueOptions::default(),
    );
    m.move_to([Some(100.0), Some(100.0), Some(5.0)], 100.0)
        .unwrap();
    let before = m.motion_stats();
    let mut x = 100.0;
    for k in 0..6 {
        // 200 chords of 0.05 mm with a slight wiggle, then a 40 mm line.
        for i in 0..200 {
            x += 0.05;
            let y = 100.0 + 0.02 * f64::from(i % 4 - 2) + f64::from(k) * 3.0;
            m.queue_move([Some(x), Some(y), None], None, 150.0).unwrap();
        }
        x += 40.0 * if k % 2 == 0 { 1.0 } else { -1.0 } / 4.0;
        m.queue_move(
            [Some(x), Some(100.0 + f64::from(k) * 3.0 + 1.5), None],
            None,
            150.0,
        )
        .unwrap();
    }
    m.wait_idle().unwrap();
    let st = m.motion_stats();
    println!(
        "dense/sparse: stops {}, least queued {:?} ms",
        st.stops - before.stops,
        st.min_buffered
            .iter()
            .map(|b| (b * 1e3).round())
            .collect::<Vec<_>>()
    );
    for b in &st.min_buffered {
        assert!(*b >= 0.1, "{b}");
    }
    m.shutdown().unwrap();
}

/// An optional per-stepper acceleration limit (CoreXY belts see up to √2
/// times the per-axis acceleration on diagonals) slows diagonal moves.
#[test]
fn per_stepper_accel_limit() {
    let text = std::fs::read_to_string(root().join("configs/sim/corexy-4z-ebb36.kdl")).unwrap();
    let limited = text.replacen(
        "stepper \"belt-a\" motor=\"main:X\" {",
        "stepper \"belt-a\" motor=\"main:X\" {\n    max-accel 1000",
        1,
    );
    let mut t = Vec::new();
    for (name, txt) in [("free", text.clone()), ("limited", limited)] {
        let cfg = config_text(&format!("accel-{name}"), &txt);
        let (m, _sim) = bring_up_with(
            &cfg,
            &sim_opts([150.0, 150.0, 20.0]),
            QueueOptions::default(),
        );
        let b = m.motion_stats().planned_s;
        m.queue_move([Some(250.0), Some(250.0), None], None, 300.0)
            .unwrap();
        m.wait_idle().unwrap();
        t.push(m.motion_stats().planned_s - b);
        m.shutdown().unwrap();
    }
    println!(
        "diagonal: {:.3} s free, {:.3} s with belt A at 1000 mm/s^2",
        t[0], t[1]
    );
    assert!(t[1] > t[0] * 1.2);
}
