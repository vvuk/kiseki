// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The limits under input shaping and pressure advance hold **on the
//! wire** for adversarial paths (`docs/host-architecture.md`, "Limits: the
//! proofs"): CoreXY belts under two different shapers stay within their
//! step rate (no fault from path geometry), and the extruder stays within
//! its velocity limits with pressure advance. Virtual time; the captured
//! wire segments are evaluated with the canonical evaluator.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig, ShaperConfig, ShaperKind};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_motion_eval::{ONE, Segment, state_after};
use kiseki_proto::WireSegment;
use std::f64::consts::{FRAC_PI_4, SQRT_2};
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

struct Lcg(u64);
impl Lcg {
    fn f(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
    }
    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[((self.f() * of.len() as f64) as usize).min(of.len() - 1)]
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

/// Motor `i`'s travel in each motion tick of the captured segments,
/// microsteps (canonical evaluator).
fn tick_steps(segs: &[(usize, WireSegment)], i: usize) -> Vec<f64> {
    let mut pos: i128 = i128::from(ONE / 2);
    let mut out = Vec::new();
    for (_, w) in segs.iter().filter(|(m, _)| *m == i) {
        let s = Segment {
            duration: w.duration,
            d1: w.d1,
            d2: w.d2,
            d3: w.d3,
        };
        let mut last = pos;
        for k in 1..=w.duration {
            let p = state_after(pos, &s, k).unwrap().position;
            out.push((p - last) as f64 / ONE as f64);
            last = p;
        }
        pos = last;
    }
    out
}

fn peak(v: &[f64]) -> f64 {
    v.iter().fold(0.0f64, |a, x| a.max(x.abs()))
}

/// The CoreXY example with its `max-velocity` just below the step-rate
/// limit of a simulator that takes `steps` microsteps per tick.
fn corexy_at_the_step_limit(
    scv: f64,
    x: Option<ShaperConfig>,
    y: Option<ShaperConfig>,
) -> PrinterConfig {
    let mut cfg = config("corexy-4z-ebb36.kdl");
    cfg.axes[0].input_shaper = x;
    cfg.axes[1].input_shaper = y;
    cfg.kinematics.square_corner_velocity = scv;
    // The step limit at 1 microstep per 50 us tick is 237.5 mm/s.
    cfg.kinematics.max_velocity = 230.0;
    cfg.axes[0].max_velocity = 230.0;
    cfg.axes[1].max_velocity = 230.0;
    cfg
}

/// Runs `path` (relative moves from (120, 120)); returns the state, the
/// error text, the belt motors' peak microsteps per tick and the device's
/// limit.
fn run_belts(cfg: &PrinterConfig, path: &[[f64; 2]]) -> (State, String, f64, f64) {
    let mut so = sim_opts([120.0, 120.0, 20.0]);
    so.max_steps_per_tick = Some(1);
    let (m, _sim) = up(cfg, &so);
    m.take_captured_segments();
    let mut p = [120.0, 120.0];
    let mut err = String::new();
    for d in path {
        p = [
            (p[0] + d[0]).clamp(5.0, 290.0),
            (p[1] + d[1]).clamp(5.0, 290.0),
        ];
        if let Err(e) = m.queue_move([Some(p[0]), Some(p[1]), None], None, 2000.0) {
            err = e.to_string();
            break;
        }
    }
    if let Err(e) = m.wait_idle() {
        err = e.to_string();
    }
    let segs = m.take_captured_segments();
    let pk = peak(&tick_steps(&segs, 0)).max(peak(&tick_steps(&segs, 1)));
    let st = m.state();
    let _ = m.shutdown();
    (st, err, pk, 0.95)
}

/// The review's counterexample to the former 5 % margin (review finding
/// 1): X shaped with ZV, Y not (or at twice the frequency), a shallow
/// zig-zag about the 45 degree direction whose legs last a quarter of the
/// shaper period, at the step-rate-limited speed. The X impulses see one
/// leg direction while the Y impulse sees the other, so the summing belt
/// motor would run `1 + tan δ` times its planned rate. With the per-axis
/// caps it stays within the device's limit and nothing faults.
#[test]
fn corexy_zigzag_under_different_shapers_stays_within_the_step_rate() {
    let f = 25.0;
    let leg_time = 1.0 / (4.0 * f);
    for (scv, both) in [(10.0, false), (12.0, true), (15.0, false), (20.0, false)] {
        let zv = |f| ShaperConfig {
            kind: ShaperKind::Zv,
            frequency: f,
            damping: 0.0,
        };
        let cfg = corexy_at_the_step_limit(scv, Some(zv(f)), both.then(|| zv(2.0 * f)));
        // The speed the former planner allowed on the diagonal, and the
        // corner half-angle that junction still passes at full speed.
        let period = 50e-6;
        let v = 0.95 * 0.95 / period / spm(&cfg, Axis::X) / SQRT_2;
        let delta = 0.95 * 0.91 * scv / v;
        let l = v * leg_time;
        let path: Vec<[f64; 2]> = (0..150)
            .map(|i| {
                let a = if i % 2 == 0 {
                    FRAC_PI_4 - delta
                } else {
                    FRAC_PI_4 + delta
                };
                [l * a.cos(), l * a.sin()]
            })
            .collect();
        let (st, err, pk, cap) = run_belts(&cfg, &path);
        println!(
            "scv {scv} both {both}: delta {:.2} deg, former excess {:.1} %, peak {pk:.4} of {cap} microsteps/tick, {st} `{err}`",
            delta.to_degrees(),
            100.0 * delta.tan()
        );
        assert_eq!(st, State::Ready, "scv {scv} both {both}: {err}");
        assert!(err.is_empty(), "{err}");
        assert!(pk <= cap, "scv {scv} both {both}: {pk} > {cap}");
        // The cap is used, not just avoided: the run is at the limit.
        assert!(pk > 0.9 * cap, "{pk}");
    }
}

/// Random adversarial paths for CoreXY belts under two different shapers,
/// `max-velocity` at the step limit: zig-zags about every diagonal with
/// leg times around the impulse spacings, axis-aligned sprints, sharp
/// turns. Never a fault, never above the device's step rate.
#[test]
fn corexy_random_paths_under_different_shapers_stay_within_the_step_rate() {
    let kinds = [ShaperKind::Zv, ShaperKind::Mzv, ShaperKind::Zvd];
    for seed in [11u64, 12, 13, 14] {
        let mut r = Lcg(seed);
        let fx = 15.0 + 60.0 * r.f();
        let x = ShaperConfig {
            kind: r.pick(&kinds),
            frequency: fx,
            damping: 0.2 * r.f(),
        };
        let y = (r.f() < 0.6).then(|| ShaperConfig {
            kind: r.pick(&kinds),
            frequency: fx * r.pick(&[0.5, 2.0, 1.37, 3.0]),
            damping: 0.2 * r.f(),
        });
        let scv = 5.0 + 25.0 * r.f();
        let cfg = corexy_at_the_step_limit(scv, Some(x), y);
        let spacing = 0.5 / fx;
        let mut path = Vec::new();
        while path.len() < 160 {
            let c = r.f();
            let v = 60.0 + 180.0 * r.f();
            if c < 0.7 {
                // A zig-zag about a diagonal.
                let diag = FRAC_PI_4 + std::f64::consts::FRAC_PI_2 * (r.f() * 4.0).floor();
                let delta = 0.2 * r.f() * r.f();
                let t = spacing * r.pick(&[0.25, 0.5, 1.0, 2.0]) * (0.9 + 0.2 * r.f());
                let l = v * t;
                for i in 0..(4 + (r.f() * 12.0) as usize) {
                    let a = if i % 2 == 0 {
                        diag - delta
                    } else {
                        diag + delta
                    };
                    path.push([l * a.cos(), l * a.sin()]);
                }
            } else if c < 0.85 {
                // Along one axis, then the other.
                let d = 30.0 * (r.f() - 0.5);
                path.push([d, 0.0]);
                path.push([0.0, -d]);
            } else {
                let a = 2.0 * std::f64::consts::PI * r.f();
                let l = 0.2 + 20.0 * r.f();
                path.push([l * a.cos(), l * a.sin()]);
            }
        }
        let (st, err, pk, cap) = run_belts(&cfg, &path);
        println!(
            "seed {seed}: x {x:?} y {y:?} scv {scv:.1}: peak {pk:.4} of {cap} microsteps/tick, {st}"
        );
        assert_eq!(st, State::Ready, "seed {seed}: {err}");
        assert!(err.is_empty(), "seed {seed}: {err}");
        assert!(pk <= cap, "seed {seed}: {pk} > {cap}");
    }
}

/// The extruder's wire speed (filament mm/s, signed: feeding positive) in
/// every motion tick of a run of `f` on the Ender example with the given
/// extruder settings.
fn extruder_speeds(
    cfg: &PrinterConfig,
    steps: Option<u8>,
    f: impl Fn(&Machine, f64),
) -> (State, Vec<f64>) {
    let mut so = sim_opts([100.0, 100.0, 0.3]);
    so.max_steps_per_tick = steps;
    let (m, _sim) = up(cfg, &so);
    // Homing leaves the toolhead elsewhere.
    m.queue_move([Some(100.0), Some(100.0), None], None, 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    let e0 = m.queued_pose().unwrap()[3];
    m.take_captured_segments();
    f(&m, e0);
    let _ = m.wait_idle();
    let ei = m.config().extruder.as_ref().unwrap().stepper;
    let se = m.config().steppers[ei].steps_per_mm();
    let dt = tick_period(&m, ei);
    let segs = m.take_captured_segments();
    let steps = tick_steps(&segs, ei);
    // The sign of feeding: the run feeds more than it retracts.
    let dir = steps.iter().sum::<f64>().signum();
    let st = m.state();
    let _ = m.shutdown();
    (st, steps.iter().map(|s| dir * s / se / dt).collect())
}

/// Review finding 3: across a junction where the filament speed steps up
/// by the allowed `instantaneous-velocity`, the advance term adds
/// `K/w` times the step on top of a move already cruising near
/// `max-velocity`. The moves are planned with room for it.
#[test]
fn advance_across_a_junction_stays_within_max_velocity() {
    let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
    cfg.kinematics.max_accel = 200.0;
    let x = cfg.extruder.as_mut().unwrap();
    x.max_velocity = 4.0;
    x.max_only_velocity = 4.0;
    x.pressure_advance = 0.04;
    x.pressure_advance_smooth_time = 0.04;
    let lim = x.max_velocity;
    let (st, vs) = extruder_speeds(&cfg, None, |m, e0| {
        // A thin line straight into a thicker one that runs as fast as
        // the extruder allows; the thin one at the same toolhead speed,
        // so that the junction is passed at speed, the filament speed
        // stepping up by 0.9 mm/s.
        let mut e = e0;
        e += 0.03 * 60.0;
        m.queue_move([Some(160.0), None, None], Some(e), 90.0)
            .unwrap();
        e += 0.04 * 60.0;
        m.queue_move([Some(220.0), None, None], Some(e), 400.0)
            .unwrap();
    });
    assert_eq!(st, State::Ready);
    let top = vs.iter().fold(0.0f64, |a, v| a.max(*v));
    println!("extruder peak {top:.3} of {lim} mm/s");
    assert!(top <= lim * 1.005, "{top} > {lim}");
    assert!(top > 0.5 * lim, "the run must come near the limit: {top}");
}

/// Review finding 4: a retraction right after an advanced move, while the
/// advance of the stop is still unwinding, stays within
/// `max-extrude-only-velocity`; at the step-rate limit nothing faults.
#[test]
fn a_retraction_after_an_advanced_move_stays_within_its_limit() {
    for steps in [None, Some(2u8)] {
        let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
        let x = cfg.extruder.as_mut().unwrap();
        x.pressure_advance = 0.1;
        x.pressure_advance_smooth_time = 0.04;
        x.max_only_accel = 20000.0;
        if steps.is_some() {
            // Above what the simulated device's step rate allows.
            x.max_only_velocity = 2000.0;
            x.max_velocity = 2000.0;
        }
        let only = x.max_only_velocity;
        let (st, vs) = extruder_speeds(&cfg, steps, |m, e0| {
            let mut e = e0;
            for i in 0..4 {
                let xx = if i % 2 == 0 { 140.0 } else { 100.0 };
                e += 0.08 * 40.0;
                m.queue_move([Some(xx), None, None], Some(e), 300.0)
                    .unwrap();
                e -= 3.0;
                m.queue_move([None, None, None], Some(e), 5000.0).unwrap();
                e += 2.9;
                m.queue_move([None, None, None], Some(e), 5000.0).unwrap();
            }
        });
        assert_eq!(st, State::Ready, "steps {steps:?}");
        let low = vs.iter().fold(0.0f64, |a, v| a.min(*v));
        let top = vs.iter().fold(0.0f64, |a, v| a.max(*v));
        println!("steps/tick {steps:?}: extruder speed {low:.3} .. {top:.3} mm/s (limit {only})");
        if steps.is_none() {
            assert!(-low <= only * 1.005 && top <= only * 1.005, "{low} {top}");
            assert!(-low > 0.6 * only, "{low}");
        }
    }
}

/// Random extruding paths with pressure advance, both extruder velocity
/// limits equal: staircases of the extrusion ratio over tiny moves,
/// retractions and unretractions between printing moves, wipes that
/// retract while moving, corners. The extruder's wire speed stays within
/// the limit in every tick, at an ordinary and at a large advance.
#[test]
fn advance_random_paths_stay_within_the_extruder_limit() {
    for (seed, k, w) in [(21u64, 0.05, 0.04), (22, 0.6, 0.02), (23, 0.02, 0.1)] {
        let mut cfg = config("ender3-skr-mini-test-fixture.kdl");
        let x = cfg.extruder.as_mut().unwrap();
        x.max_velocity = 12.0;
        x.max_only_velocity = 12.0;
        x.e_jump = 2.0;
        x.pressure_advance = k;
        x.pressure_advance_smooth_time = w;
        let lim = x.max_velocity;
        let (st, vs) = extruder_speeds(&cfg, None, |m, e0| {
            let mut r = Lcg(seed);
            let mut e = e0;
            let mut p = [100.0f64, 100.0f64];
            let mut go = |m: &Machine, d: [f64; 2], ratio: f64, e: &mut f64, feed: f64| {
                let q = [
                    (p[0] + d[0]).clamp(60.0, 180.0),
                    (p[1] + d[1]).clamp(60.0, 180.0),
                ];
                let l = ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
                p = q;
                *e += ratio * l;
                m.queue_move([Some(q[0]), Some(q[1]), None], Some(*e), feed)
                    .unwrap();
            };
            for _ in 0..40 {
                let c = r.f();
                let feed = 40.0 + 260.0 * r.f();
                let a = 2.0 * std::f64::consts::PI * r.f();
                let u = [a.cos(), a.sin()];
                if c < 0.4 {
                    // A staircase of the ratio over short moves.
                    let n = 3 + (r.f() * 10.0) as usize;
                    let l = 0.02 + 2.0 * r.f() * r.f();
                    let up = r.f() < 0.5;
                    for i in 0..n {
                        let s = i as f64 / n as f64;
                        let ratio = 0.01 + 0.09 * if up { s } else { 1.0 - s };
                        go(m, [l * u[0], l * u[1]], ratio, &mut e, feed);
                    }
                } else if c < 0.6 {
                    let l = 5.0 + 30.0 * r.f();
                    go(m, [l * u[0], l * u[1]], 0.02 + 0.08 * r.f(), &mut e, feed);
                } else if c < 0.8 {
                    // Retract, perhaps travel, unretract.
                    e -= 1.0;
                    m.queue_move([None, None, None], Some(e), 500.0).unwrap();
                    if r.f() < 0.5 {
                        go(m, [20.0 * u[0], 20.0 * u[1]], 0.0, &mut e, feed);
                    }
                    e += 1.0;
                    m.queue_move([None, None, None], Some(e), 500.0).unwrap();
                } else if c < 0.9 {
                    // A wipe: retract while moving.
                    go(m, [8.0 * u[0], 8.0 * u[1]], -0.05, &mut e, feed);
                } else {
                    go(m, [15.0 * u[0], 15.0 * u[1]], 0.0, &mut e, feed);
                }
            }
        });
        assert_eq!(st, State::Ready, "seed {seed}");
        let low = vs.iter().fold(0.0f64, |a, v| a.min(*v));
        let top = vs.iter().fold(0.0f64, |a, v| a.max(*v));
        println!("seed {seed} K {k} w {w}: extruder speed {low:.3} .. {top:.3} of {lim} mm/s");
        assert!(
            -low <= lim * 1.005 && top <= lim * 1.005,
            "seed {seed}: {low} {top}"
        );
    }
}

/// What the proven limits cost on the example printers (printed for the
/// docs), and their shape: none without shaping or with one shaper on
/// both axes; per-axis caps whose weighted sum is the belt motors' step
/// limit under two different shapers; a cartesian printer has no caps.
#[test]
fn shaped_limits_of_the_example_printers() {
    let zv = |f| ShaperConfig {
        kind: ShaperKind::Zv,
        frequency: f,
        damping: 0.1,
    };
    for (name, corexy) in [
        ("ender3-skr-mini-test-fixture.kdl", false),
        ("corexy-4z-ebb36.kdl", true),
        ("trident-manta-ebb36.kdl", true),
    ] {
        for (x, y) in [
            (None, None),
            (Some(zv(40.0)), Some(zv(40.0))),
            (Some(zv(40.0)), Some(zv(55.0))),
        ] {
            let mut cfg = config(name);
            cfg.axes[0].input_shaper = x;
            cfg.axes[1].input_shaper = y;
            let e = cfg.extruder.as_mut().unwrap();
            e.pressure_advance = if x.is_some() { 0.05 } else { 0.0 };
            let (sim, links) = SimPrinter::spawn(&cfg, &sim_opts([100.0, 100.0, 20.0])).unwrap();
            let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
            let l = m.shaped_limits();
            let step_limit: Vec<f64> = (0..2)
                .map(|i| {
                    let cap = m.with_devices(|d, _| d[0].info.caps.max_steps_per_tick);
                    0.995 * (f64::from(cap) - 0.05)
                        / tick_period(&m, i)
                        / cfg.steppers[i].steps_per_mm()
                })
                .collect();
            println!(
                "{name} x {:?} y {:?}: max-velocity {} mm/s, belt/axis motor step limits {:.1} / {:.1} mm/s of motor travel, axis caps {:?} mm/s, accel caps {:?}, advance {:?}",
                x.map(|s| s.frequency),
                y.map(|s| s.frequency),
                cfg.kinematics.max_velocity,
                step_limit[0],
                step_limit[1],
                l.axis_velocity,
                l.axis_accel,
                l.advance,
            );
            let mixed = corexy && x != y;
            assert_eq!(l.axis_velocity[0].is_finite(), mixed, "{name}");
            assert_eq!(l.axis_velocity[1].is_finite(), mixed, "{name}");
            assert!(l.axis_velocity[2].is_infinite());
            if mixed {
                let sum = l.axis_velocity[0] + l.axis_velocity[1];
                assert!(
                    sum <= step_limit[0].min(step_limit[1]) * (1.0 + 1e-9),
                    "{sum}"
                );
                let v = cfg.kinematics.max_velocity;
                assert!(l.axis_velocity[0] <= v && l.axis_velocity[1] <= v);
            }
            assert_eq!(l.advance.is_some(), x.is_some());
            if let Some(a) = l.advance {
                let e = cfg.extruder.as_ref().unwrap();
                assert!(a.reserve < 0.75 * a.e_lim.min(a.only_lim) + 1e-9);
                assert!(a.reserve_only < a.only_lim && a.accel_reserve < e.max_only_accel);
                assert!(a.jump <= e.e_jump);
            }
            let _ = m.shutdown();
            sim.stop();
        }
    }
}
