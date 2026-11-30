// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Input shaping and pressure advance on the simulator in virtual time
//! (`docs/host-architecture.md`, "Input shaping and pressure advance"):
//! the segments the devices receive are captured and evaluated with the
//! canonical evaluator, tick by tick.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod common;
use common::*;
use kiseki_config::{Axis, PrinterConfig, ShaperConfig, ShaperKind};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_motion_eval::{ONE, Segment, state_after};
use kiseki_proto::WireSegment;
use std::sync::Arc;

fn up(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    let (sim, links) = SimPrinter::spawn(cfg, so).unwrap();
    let m = Machine::start(
        cfg.clone(),
        links,
        MachineOptions {
            queue: QueueOptions {
                capture: true,
                ..QueueOptions::default()
            },
            ..MachineOptions::default()
        },
    )
    .unwrap();
    m.set_extrusion_guard(Arc::new(AllowExtrusion));
    m.enable().unwrap();
    m.home(&[]).unwrap();
    (m, sim)
}

fn shaper(kind: ShaperKind, frequency: f64) -> ShaperConfig {
    ShaperConfig {
        kind,
        frequency,
        damping: 0.1,
    }
}

/// The example printer with shapers and pressure advance set.
fn shaped(name: &str, x: ShaperKind, y: ShaperKind, advance: f64) -> PrinterConfig {
    let mut cfg = config(name);
    cfg.axes[0].input_shaper = Some(shaper(x, 47.0));
    cfg.axes[1].input_shaper = Some(shaper(y, 38.0));
    let e = cfg.extruder.as_mut().unwrap();
    e.pressure_advance = advance;
    e.pressure_advance_smooth_time = 0.02;
    cfg
}

fn e_index(m: &Machine) -> usize {
    m.config().extruder.as_ref().unwrap().stepper
}

fn e_spm(m: &Machine) -> f64 {
    m.config().steppers[e_index(m)].steps_per_mm()
}

/// Simulated motors, the host's mirror and the kinematic targets of the
/// queued pose agree exactly (E included).
fn check_all(m: &Machine, sim: &SimPrinter) {
    let p = m.position();
    let host: Vec<i64> = p.motors.iter().map(|x| x.usteps).collect();
    assert_eq!(sim.motor_steps(), host, "simulated motors vs host mirror");
    let q = m.queued_pose().unwrap();
    let mut want = m.motor_targets([q[0], q[1], q[2]]);
    want[e_index(m)] = (q[3] * e_spm(m)).round() as i64;
    assert_eq!(host, want, "motors vs kinematic targets (E included)");
}

/// A small print: per layer a travel, an unretract, a circle perimeter, a
/// zig-zag infill with travels, a retraction.
fn print(m: &Machine, c: [f64; 2], r: f64, chords: usize, layers: usize) {
    let mut e = m.queued_pose().unwrap()[3];
    let ex = 0.033;
    for layer in 0..layers {
        let z = 0.2 + 0.2 * layer as f64;
        let start = [c[0] + r, c[1]];
        m.queue_move([Some(start[0]), Some(start[1]), Some(z + 0.4)], None, 150.0)
            .unwrap();
        m.queue_move([None, None, Some(z)], None, 10.0).unwrap();
        e += 0.8;
        m.queue_move([None, None, None], Some(e), 30.0).unwrap();
        let mut p = start;
        for i in 1..=chords {
            let a = 2.0 * std::f64::consts::PI * i as f64 / chords as f64;
            let q = [c[0] + r * a.cos(), c[1] + r * a.sin()];
            e += ex * ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
            m.queue_move([Some(q[0]), Some(q[1]), None], Some(e), 80.0)
                .unwrap();
            p = q;
        }
        for k in 0..10 {
            let y = c[1] - r * 0.6 + 0.12 * r * k as f64;
            let (x0, x1) = (c[0] - r * 0.6, c[0] + r * 0.6);
            let (a, b) = if k % 2 == 0 { (x0, x1) } else { (x1, x0) };
            m.queue_move([Some(a), Some(y), None], None, 150.0).unwrap();
            e += ex * (b - a).abs();
            m.queue_move([Some(b), Some(y), None], Some(e), 100.0)
                .unwrap();
        }
        e -= 0.8;
        m.queue_move([None, None, None], Some(e), 40.0).unwrap();
    }
}

/// Seconds per motion tick of the device that drives motor `i`.
fn tick_period(m: &Machine, i: usize) -> f64 {
    let name = m.position().motors[i].device.clone();
    let d = m
        .config()
        .devices
        .iter()
        .position(|d| d.name == name)
        .unwrap();
    m.with_devices(|devs, _| f64::from(devs[d].info.caps.motion_tick_ticks) / devs[d].clock.rate)
}

/// The position of motor `i` (microsteps, relative to where it stood)
/// after every motion tick of the captured segments, evaluated with the
/// canonical evaluator. Element 0 is the start.
fn trace(segs: &[(usize, WireSegment)], i: usize) -> Vec<f64> {
    let mut pos: i128 = i128::from(ONE / 2);
    let start = pos;
    let mut out = vec![0.0];
    for (_, w) in segs.iter().filter(|(m, _)| *m == i) {
        let s = Segment {
            duration: w.duration,
            d1: w.d1,
            d2: w.d2,
            d3: w.d3,
        };
        for k in 1..=w.duration {
            let st = state_after(pos, &s, k).unwrap();
            out.push((st.position - start) as f64 / ONE as f64);
        }
        pos = state_after(pos, &s, w.duration).unwrap().position;
    }
    out
}

/// Vibration amplitude (same unit as `u`) of a mode `f` Hz, damping
/// `zeta`, driven by the position command `u` (one value per `dt`), at
/// the end of the command: `y'' = -2 ζ ω y' - ω² (y - u)`, RK4 with the
/// command linear between samples.
fn residual_amplitude(u: &[f64], dt: f64, f: f64, zeta: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * f;
    let acc = |y: f64, v: f64, u: f64| -2.0 * zeta * w * v - w * w * (y - u);
    let (mut y, mut v) = (u[0], 0.0);
    for p in u.windows(2) {
        let (u0, um, u1) = (p[0], (p[0] + p[1]) / 2.0, p[1]);
        let (k1y, k1v) = (v, acc(y, v, u0));
        let (k2y, k2v) = (
            v + dt / 2.0 * k1v,
            acc(y + dt / 2.0 * k1y, v + dt / 2.0 * k1v, um),
        );
        let (k3y, k3v) = (
            v + dt / 2.0 * k2v,
            acc(y + dt / 2.0 * k2y, v + dt / 2.0 * k2v, um),
        );
        let (k4y, k4v) = (v + dt * k3v, acc(y + dt * k3y, v + dt * k3v, u1));
        y += dt / 6.0 * (k1y + 2.0 * k2y + 2.0 * k3y + k4y);
        v += dt / 6.0 * (k1v + 2.0 * k2v + 2.0 * k3v + k4v);
    }
    let d = y - u[u.len() - 1];
    let wd = w * (1.0 - zeta * zeta).sqrt();
    (d * d + ((v + zeta * w * d) / wd).powi(2)).sqrt()
}

#[test]
fn shaped_prints_end_exactly_on_every_target() {
    for (name, start) in [
        ("ender3-skr-mini.kdl", [100.0, 100.0, 20.0]),
        ("corexy-4z-ebb36.kdl", [150.0, 150.0, 20.0]),
    ] {
        let mut ends = Vec::new();
        for on in [false, true] {
            let cfg = if on {
                shaped(name, ShaperKind::Mzv, ShaperKind::Zv, 0.04)
            } else {
                config(name)
            };
            let mut so = sim_opts(start);
            if name.starts_with("corexy") {
                so.drift_ppm = vec![95.0, -120.0];
                so.can_bus = true;
            }
            let (m, sim) = up(&cfg, &so);
            assert_eq!(m.shaping().active(), on);
            let t0 = m.clock().now();
            print(&m, [start[0] + 10.0, start[1] + 10.0], 15.0, 120, 2);
            m.wait_idle().unwrap();
            let st = m.motion_stats();
            println!(
                "{name} shaping {on}: {:.2} s, {} moves, {} segments ({} merged), worst end error {:.4} ustep, min buffered {:?}, below guarantee {:?}",
                m.clock().elapsed(t0).as_secs_f64(),
                st.moves,
                st.generated,
                st.merged,
                st.worst_end_error,
                st.min_buffered,
                st.below_guarantee,
            );
            assert_eq!(m.state(), State::Ready);
            check_all(&m, &sim);
            assert!(st.worst_end_error < 0.01, "{}", st.worst_end_error);
            ends.push(sim.motor_steps());
            m.shutdown().unwrap();
        }
        assert_eq!(ends[0], ends[1], "{name}: final motor positions");
    }
}

/// Settings turned on and off again at run time leave no trace: the wire
/// segments of the same moves are bit-identical to a machine that never
/// had them.
#[test]
fn disabled_shaping_is_bit_identical() {
    let cfg = config("ender3-skr-mini.kdl");
    let mut runs = Vec::new();
    for toggled in [false, true] {
        let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 20.0]));
        if toggled {
            m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Zvd, 40.0)))
                .unwrap();
            m.set_pressure_advance(Some(0.08), Some(0.01)).unwrap();
            assert!(m.shaping().active());
            m.set_input_shaper(Axis::X, None).unwrap();
            m.set_pressure_advance(Some(0.0), None).unwrap();
            assert!(!m.shaping().active());
        }
        m.take_captured_segments();
        print(&m, [110.0, 110.0], 15.0, 90, 1);
        m.wait_idle().unwrap();
        check_all(&m, &sim);
        runs.push(m.take_captured_segments());
        m.shutdown().unwrap();
    }
    assert!(runs[0].len() > 300);
    assert_eq!(runs[0], runs[1]);
}

/// The residual vibration of a simulated resonant mode driven by the X
/// motor's actual wire trajectory: every shaper set to the mode's
/// frequency removes it; without one (or far off frequency) it rings.
#[test]
fn shaper_removes_the_residual_vibration_of_its_mode() {
    let (f, zeta) = (47.0, 0.1);
    let run = |sh: Option<ShaperConfig>| -> f64 {
        let mut cfg = config("ender3-skr-mini.kdl");
        cfg.axes[0].input_shaper = sh;
        let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 20.0]));
        m.queue_move([Some(100.0), Some(100.0), None], None, 100.0)
            .unwrap();
        m.wait_idle().unwrap();
        m.take_captured_segments();
        // 2000 mm/s^2 to 150 mm/s: ramps of 75 ms, 3.5 periods of the mode.
        m.queue_move([Some(160.0), None, None], None, 150.0)
            .unwrap();
        m.wait_idle().unwrap();
        check_all(&m, &sim);
        let segs = m.take_captured_segments();
        let u = trace(&segs, 0);
        let spm = spm(&cfg, Axis::X);
        assert_eq!((u[u.len() - 1].abs() / spm).round(), 60.0);
        let a = residual_amplitude(&u, tick_period(&m, 0), f, zeta) / spm;
        m.shutdown().unwrap();
        a
    };
    let plain = run(None);
    println!("unshaped residual {:.4} mm", plain);
    assert!(plain > 0.01, "the move must excite the mode: {plain}");
    for (kind, _) in ShaperKind::ALL {
        let a = run(Some(ShaperConfig {
            kind,
            frequency: f,
            damping: zeta,
        }));
        println!("{kind:?} residual {a:.6} mm ({:.2} %)", 100.0 * a / plain);
        assert!(a < 0.02 * plain, "{kind:?}: {a} vs {plain}");
    }
    // A shaper for another resonance does much less.
    let off = run(Some(ShaperConfig {
        kind: ShaperKind::Zv,
        frequency: 2.0 * f,
        damping: zeta,
    }));
    println!("ZV at twice the frequency: {off:.4} mm");
    assert!(off > 0.3 * plain);
}

/// One long extruding move: the extruder leads the planned filament
/// position by `K` times the filament speed while accelerating and at
/// cruise, and ends exactly on its target.
#[test]
fn advance_is_the_coefficient_times_the_filament_speed() {
    let (k, r, v) = (0.05, 0.04, 100.0);
    for x_shaper in [None, Some(shaper(ShaperKind::Mzv, 40.0))] {
        let mut cfg = config("ender3-skr-mini.kdl");
        cfg.axes[0].input_shaper = x_shaper;
        let x = cfg.extruder.as_mut().unwrap();
        x.pressure_advance = k;
        x.pressure_advance_smooth_time = 0.02;
        let (m, sim) = up(&cfg, &sim_opts([60.0, 100.0, 20.0]));
        m.queue_move([Some(60.0), Some(100.0), None], None, 100.0)
            .unwrap();
        m.wait_idle().unwrap();
        let e0 = m.queued_pose().unwrap()[3];
        m.take_captured_segments();
        m.queue_move([Some(160.0), None, None], Some(e0 + r * 100.0), v)
            .unwrap();
        m.wait_idle().unwrap();
        check_all(&m, &sim);
        let segs = m.take_captured_segments();
        let (sx, se) = (spm(&cfg, Axis::X), e_spm(&m));
        let ei = e_index(&m);
        let dt = tick_period(&m, 0);
        let xs: Vec<f64> = trace(&segs, 0).iter().map(|u| u.abs() / sx).collect();
        let es: Vec<f64> = trace(&segs, ei).iter().map(|u| u.abs() / se).collect();
        assert_eq!(xs.len(), es.len());
        let n = xs.len();
        // The lead over the filament the toolhead's position asks for.
        let lead = |i: usize| es[i] - r * xs[i];
        let speed = |i: usize| (xs[i + 20] - xs[i - 20]) / (40.0 * dt);
        // Cruise (the middle of the move): K r v.
        let mid = n / 2;
        assert!((speed(mid) - v).abs() < 0.05, "{}", speed(mid));
        assert!(
            (lead(mid) - k * r * v).abs() < 0.002,
            "cruise lead {} vs {}",
            lead(mid),
            k * r * v
        );
        // Half way up the acceleration ramp (2000 mm/s^2: 50 ms long,
        // the 20 ms window lies inside it; with the X shaper the
        // toolhead's own ramp is smoothed, so only the unshaped case is
        // checked to the same tolerance).
        let half = (0..n).find(|&i| i > 20 && speed(i) >= v / 2.0).unwrap();
        let tol = if x_shaper.is_some() { 0.02 } else { 0.002 };
        assert!(
            (lead(half) - k * r * speed(half)).abs() < tol,
            "ramp lead {} vs {}",
            lead(half),
            k * r * speed(half)
        );
        // Never negative by more than rounding, never above the cruise
        // lead: no overshoot.
        let (lo, hi) = (0..n).fold((f64::MAX, f64::MIN), |(lo, hi), i| {
            (lo.min(lead(i)), hi.max(lead(i)))
        });
        assert!(lo > -0.002 && hi < k * r * v + 0.002, "{lo} {hi}");
        // At rest on the target: the lead is gone.
        assert!(lead(n - 1).abs() < 1.0 / se, "{}", lead(n - 1));
        m.shutdown().unwrap();
    }
}

/// Retraction, travel, unretraction and a corner between two extruding
/// moves of different extrusion ratios: extrude-only moves are not
/// advanced, the extruder stays within its limits, everything ends on
/// target.
#[test]
fn advance_across_junctions_and_retractions() {
    let k = 0.05;
    let mut cfg = config("ender3-skr-mini.kdl");
    let x = cfg.extruder.as_mut().unwrap();
    x.pressure_advance = k;
    x.pressure_advance_smooth_time = 0.02;
    let (v_max, v_only) = (x.max_velocity, x.max_only_velocity);
    let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 0.3]));
    m.queue_move([Some(100.0), Some(100.0), None], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    let mut e = m.queued_pose().unwrap()[3];
    m.take_captured_segments();
    // Perimeter leg, a 90 degree corner into a fatter line, stop.
    e += 0.03 * 30.0;
    m.queue_move([Some(130.0), None, None], Some(e), 80.0)
        .unwrap();
    e += 0.06 * 30.0;
    m.queue_move([None, Some(130.0), None], Some(e), 80.0)
        .unwrap();
    // Retract, travel, unretract, print on.
    e -= 1.0;
    m.queue_move([None, None, None], Some(e), 40.0).unwrap();
    m.queue_move([Some(100.0), Some(100.0), None], None, 150.0)
        .unwrap();
    e += 1.0;
    m.queue_move([None, None, None], Some(e), 40.0).unwrap();
    e += 0.03 * 30.0;
    m.queue_move([Some(130.0), None, None], Some(e), 80.0)
        .unwrap();
    m.wait_idle().unwrap();
    assert_eq!(m.state(), State::Ready);
    check_all(&m, &sim);
    let segs = m.take_captured_segments();
    let se = e_spm(&m);
    let ei = e_index(&m);
    let dt = tick_period(&m, ei);
    let raw = trace(&segs, ei);
    let dir = raw[raw.len() - 1].signum();
    let es: Vec<f64> = raw.iter().map(|u| dir * u / se).collect();
    // Filament speed per tick.
    let vs: Vec<f64> = es.windows(2).map(|p| (p[1] - p[0]) / dt).collect();
    let vmax = vs.iter().fold(0.0f64, |a, v| a.max(*v));
    let vmin = vs.iter().fold(0.0f64, |a, v| a.min(*v));
    println!("extruder speed {vmin:.2} .. {vmax:.2} mm/s");
    assert!(vmax <= v_max.max(v_only) * 1.001 && -vmin <= v_only * 1.001);
    // The advance leads, then comes back: the peak is above the printed
    // filament by less than K times the largest printing filament speed
    // (0.06 x 80 mm/s), and the retraction takes exactly 1 mm off the
    // printed length (no advance on extrude-only moves: no undershoot).
    let printed = 0.03 * 30.0 + 0.06 * 30.0;
    // Lowest point between the two printed stretches: the retracted
    // position.
    let first_reach = es.iter().position(|v| *v >= printed - 0.5).unwrap();
    let low = es[first_reach..]
        .iter()
        .take_while(|v| **v < printed + 0.5)
        .fold(f64::MAX, |a, v| a.min(*v));
    assert!(
        (low - (printed - 1.0)).abs() < 2.0 / se,
        "retracted to {low}, planned {}",
        printed - 1.0
    );
    // While the first two moves print, the extruder is never behind the
    // plan and never more than K v_e ahead of the stretch's end.
    let lead_cap = k * 0.06 * 80.0;
    let over = es[..first_reach + 1]
        .iter()
        .fold(f64::MIN, |a, v| a.max(*v));
    assert!(over <= printed + lead_cap, "{over}");
    m.shutdown().unwrap();
}

/// A large advance on a slow extruder: the planner slows the moves instead
/// of clipping the advance or exceeding the extruder's limits.
#[test]
fn a_large_advance_slows_the_moves_within_the_extruder_limits() {
    let mut times = Vec::new();
    for k in [0.0, 0.5] {
        let mut cfg = config("ender3-skr-mini.kdl");
        let x = cfg.extruder.as_mut().unwrap();
        x.max_velocity = 8.0;
        x.pressure_advance = k;
        x.pressure_advance_smooth_time = 0.04;
        let v_lim = x.max_velocity;
        let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 0.3]));
        let mut e = m.queued_pose().unwrap()[3];
        m.take_captured_segments();
        let t0 = m.clock().now();
        for i in 0..6 {
            let xx = if i % 2 == 0 { 140.0 } else { 100.0 };
            e += 0.05 * 40.0;
            m.queue_move([Some(xx), Some(100.0 + i as f64), None], Some(e), 120.0)
                .unwrap();
        }
        m.wait_idle().unwrap();
        times.push(m.clock().elapsed(t0).as_secs_f64());
        assert_eq!(m.state(), State::Ready);
        check_all(&m, &sim);
        let segs = m.take_captured_segments();
        let ei = e_index(&m);
        let (se, dt) = (e_spm(&m), tick_period(&m, ei));
        let es = trace(&segs, ei);
        let vmax = es
            .windows(2)
            .map(|p| ((p[1] - p[0]) / se / dt).abs())
            .fold(0.0f64, f64::max);
        println!(
            "K {k}: {:.2} s, extruder peak {vmax:.2} mm/s",
            times[times.len() - 1]
        );
        assert!(vmax <= v_lim * 1.02, "{vmax} > {v_lim}");
        m.shutdown().unwrap();
    }
    assert!(times[1] > times[0] * 1.2, "{times:?}");
}

/// A stop request in the middle of a shaped, advanced print: the toolhead
/// and the extruder come to rest exactly on the pose the queue reports,
/// and printing can go on from there. A dwell inside a run likewise.
#[test]
fn stops_and_dwells_end_at_rest_on_the_commanded_pose() {
    let cfg = shaped(
        "corexy-4z-ebb36.kdl",
        ShaperKind::Zvd,
        ShaperKind::Mzv,
        0.04,
    );
    let (m, sim) = up(&cfg, &sim_opts([150.0, 150.0, 20.0]));
    let m = Arc::new(m);
    let (m2, clk) = (m.clone(), m.clock().clone());
    let stopper = clk
        .spawn("stopper", move || {
            m2.clock().sleep(std::time::Duration::from_millis(1500));
            m2.stop_motion("test").unwrap();
        })
        .unwrap();
    let mut refused = false;
    let mut e = m.queued_pose().unwrap()[3];
    'outer: for _ in 0..20 {
        for (x, y) in [
            (190.0, 150.0),
            (190.0, 190.0),
            (150.0, 190.0),
            (150.0, 150.0),
        ] {
            e += 0.033 * 40.0;
            if m.queue_move([Some(x), Some(y), None], Some(e), 120.0)
                .is_err()
            {
                refused = true;
                break 'outer;
            }
        }
    }
    stopper.join().unwrap();
    assert!(refused, "the stop must arrive while moves are being queued");
    let _ = m.wait_idle();
    assert_eq!(m.state(), State::Ready);
    check_all(&m, &sim);
    // On from the stop, with a dwell in the run.
    let q = m.queued_pose().unwrap();
    m.queue_move([Some(160.0), Some(160.0), None], Some(q[3] + 0.5), 100.0)
        .unwrap();
    m.queue_dwell(std::time::Duration::from_millis(50)).unwrap();
    m.queue_move([Some(170.0), Some(150.0), None], Some(q[3] + 1.0), 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    check_all(&m, &sim);
    m.shutdown().unwrap();
}

/// The setters wait for the queue, refuse bad values, and take effect on
/// the next run.
#[test]
fn run_time_setters() {
    let cfg = config("ender3-skr-mini.kdl");
    let (m, sim) = up(&cfg, &sim_opts([100.0, 100.0, 20.0]));
    assert!(!m.shaping().active());
    assert!(
        m.set_input_shaper(Axis::Z, Some(shaper(ShaperKind::Zv, 40.0)))
            .is_err()
    );
    assert!(
        m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Zv, 1.0)))
            .is_err()
    );
    assert!(m.set_pressure_advance(Some(-0.1), None).is_err());
    assert!(m.set_pressure_advance(Some(0.05), Some(1.0)).is_err());
    assert!(!m.shaping().active());
    m.queue_move([Some(140.0), None, None], None, 100.0)
        .unwrap();
    let t0 = m.clock().now();
    m.set_input_shaper(Axis::X, Some(shaper(ShaperKind::Mzv, 40.0)))
        .unwrap();
    // It waited for the move.
    assert!(m.clock().elapsed(t0).as_secs_f64() > 0.3);
    m.set_pressure_advance(Some(0.03), None).unwrap();
    let s = m.shaping();
    assert_eq!(s.x.unwrap().kind, ShaperKind::Mzv);
    assert_eq!(s.advance, 0.03);
    assert_eq!(
        s.smooth_time,
        kiseki_config::PRESSURE_ADVANCE_SMOOTH_DEFAULT
    );
    let e = m.queued_pose().unwrap()[3];
    m.queue_move([Some(100.0), Some(120.0), None], Some(e + 1.5), 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    check_all(&m, &sim);
    m.shutdown().unwrap();
}
