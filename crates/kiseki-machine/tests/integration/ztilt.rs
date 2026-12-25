// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Z tilt levelling on the simulated Voron Trident (three Z motors on the
//! Manta, switch probe on the EBB36: the stop is relayed by the host), in
//! virtual time: convergence from a tilted bed, logical Z afterwards,
//! divergence with mis-declared pivots, and every failure path.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use std::time::Duration;

fn trident_text() -> String {
    std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap()
}

fn trident(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    config_text(test, &edit(trident_text()))
}

/// The Trident with a compact Z tilt geometry (lead screws just outside
/// the bed corners, points near them, as a stock 300 mm Trident): the
/// scenarios tuned to land between max-correction and the descent floor
/// need pivots close to the probe points, which the real printer's are not.
fn compact(t: String) -> String {
    let out = t
        .replace(
            "pivot \"z-front-left\" -52.12 -32.11",
            "pivot \"z-front-left\" -5 25",
        )
        .replace("pivot \"z-rear\" 150.66 344.10", "pivot \"z-rear\" 150 330")
        .replace(
            "pivot \"z-front-right\" 351.20 -33.17",
            "pivot \"z-front-right\" 305 25",
        )
        .replace("point 10 40", "point 30 30")
        .replace("point 150 240", "point 150 295")
        .replace("point 290 40", "point 270 30");
    assert_ne!(out, t);
    out
}

fn tilted(tilt: [f64; 3], noise: f64) -> SimOptions {
    SimOptions {
        bed_tilt: tilt,
        probe_noise: noise,
        ..sim_opts([150.0, 150.0, 50.0])
    }
}

fn up(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    let (m, sim) = bring_up(cfg, so);
    m.home(&[]).unwrap();
    (m, sim)
}

/// Physical gap at the probe with the nozzle at (x, y, z): the bed's
/// height error there (0 = the probe would read the logical Z).
fn gap_at(m: &Machine, sim: &SimPrinter, x: f64, y: f64, z: f64) -> f64 {
    m.move_to([Some(x), Some(y), Some(z)], 100.0).unwrap();
    sim.bed_gap().unwrap()
}

fn run(m: &Machine) -> (Result<ZTiltReport, MachineError>, Vec<ZTiltEvent>) {
    let mut ev = Vec::new();
    let r = m.z_tilt_adjust(&mut |e| {
        println!("{e:?}");
        ev.push(e.clone());
    });
    (r, ev)
}

const TILT: [f64; 3] = [0.0, 0.004, -0.003];

#[test]
fn converges_from_a_tilted_bed_and_z_stays_consistent() {
    let cfg = trident("converge", |t| t);
    let (m, sim) = up(&cfg, &tilted(TILT, 0.0));
    let t = cfg.z_tilt.clone().unwrap();
    let before = gap_at(&m, &sim, 30.0, 5.0, 5.0) - gap_at(&m, &sim, 270.0, 5.0, 5.0);
    assert!(before.abs() > 0.5, "tilted start: {before}");
    let (r, ev) = run(&m);
    let r = r.unwrap();
    println!("{r:?}");
    assert!(r.rounds >= 1 && r.rehome.is_some());
    assert!(*r.spreads.last().unwrap() <= t.tolerance);
    assert!(matches!(ev[0], ZTiltEvent::Probed { round: 0, .. }));
    assert!(
        ev.iter()
            .any(|e| matches!(e, ZTiltEvent::Corrected { round: 1, .. }))
    );
    assert_eq!(m.homed(), [true, true, true]);
    // The motors now differ physically (the correction persists) while
    // the machine reports one Z.
    let mm = sim.motor_mm();
    let z: Vec<f64> = t.pivots.iter().map(|p| mm[p.0]).collect();
    assert!((z[0] - z[2]).abs() > 0.5, "{z:?}");
    let p = m.position();
    let logical: Vec<f64> = t.pivots.iter().map(|p0| p.motors[p0.0].mm).collect();
    assert!(
        logical.iter().all(|v| (v - logical[0]).abs() < 1e-9),
        "{logical:?}"
    );
    // Logical Z is the probe's gap everywhere on the bed now (flat bed,
    // re-homed), within the tolerance and a microstep.
    let us = 1.0 / spm(&cfg, Axis::Z);
    for (x, y) in [
        (30.0, 5.0),
        (150.0, 270.0),
        (270.0, 5.0),
        (150.0, 150.0),
        (60.0, 200.0),
    ] {
        for z in [2.0, 0.5] {
            let g = gap_at(&m, &sim, x, y, z);
            assert!((g - z).abs() <= t.tolerance + us, "X{x} Y{y} Z{z}: gap {g}");
        }
    }
    // A print-style move afterwards keeps the correction (all Z motors move
    // by the same amount).
    let mm0 = sim.motor_mm();
    m.move_to([None, None, Some(20.0)], 10.0).unwrap();
    let mm1 = sim.motor_mm();
    for p0 in &t.pivots {
        assert!((mm1[p0.0] - mm0[p0.0] - 19.5).abs() < 1e-6);
    }
    // Probing again reads level.
    for &(x, y) in &t.points {
        let pp = m.probe_point(x, y).unwrap();
        assert!(pp.z.abs() <= t.tolerance + us, "{pp:?}");
    }
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn converges_with_probe_noise_and_samples() {
    let cfg = trident("noise", |t| t.replace("samples 3", "samples 4"));
    let (m, sim) = up(&cfg, &tilted(TILT, 0.002));
    let (r, _) = run(&m);
    let r = r.unwrap();
    assert!(*r.spreads.last().unwrap() <= 0.01, "{r:?}");
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn already_level_moves_nothing() {
    let cfg = trident("level", |t| t);
    let (m, sim) = up(&cfg, &tilted([0.0; 3], 0.0));
    let (r, _) = run(&m);
    let r = r.unwrap();
    assert_eq!(r.rounds, 0);
    assert!(r.rehome.is_none());
    // Only the common lift moved Z: the three motors moved alike.
    let after = sim.motor_mm();
    assert!((after[2] - after[3]).abs() < 1e-9 && (after[3] - after[4]).abs() < 1e-9);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn swapped_pivots_diverge_and_are_undone() {
    // The machine believes left and right are swapped; the simulated
    // printer has the true geometry.
    let real = trident("swap-real", |t| t);
    let wrong = trident("swap-wrong", |t| {
        t.replace(
            "pivot \"z-front-left\" -52.12 -32.11",
            "pivot \"z-front-left\" 351.20 -33.17",
        )
        .replace(
            "pivot \"z-front-right\" 351.20 -33.17",
            "pivot \"z-front-right\" -52.12 -32.11",
        )
    });
    let (sim, links) = SimPrinter::spawn(&real, &tilted(TILT, 0.0)).unwrap();
    let m = Machine::start(wrong.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let before = sim.motor_mm();
    let (r, ev) = run(&m);
    let e = r.unwrap_err();
    println!("{e}");
    let s = e.to_string();
    assert!(s.contains("diverging") && s.contains("undone"), "{s}");
    assert!(s.contains("pivots"), "{s}");
    // Stopped after the first correction and its check.
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e, ZTiltEvent::Corrected { .. }))
            .count(),
        1
    );
    // Every correction undone: the motors stand as relative to each other
    // as before, and Z stays homed.
    let after = sim.motor_mm();
    let us = 1.0 / spm(&real, Axis::Z);
    let rel = |v: &[f64]| [v[2] - v[3], v[4] - v[3]];
    for (a, b) in rel(&before).iter().zip(rel(&after)) {
        assert!((a - b).abs() < us / 2.0, "{before:?} {after:?}");
    }
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn no_trigger_within_the_travel_bound() {
    let cfg = trident("notrig", |t| t);
    // The rear point's bed 3.5 mm lower than at the homing point: beyond
    // the descent bound (trigger position - max-correction - 0.5 = -2.7).
    let (m, sim) = up(&cfg, &tilted([0.0, 0.0, 0.025], 0.0));
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("did not trigger within 7.70 mm"), "{s}");
    assert!(s.contains("bed moved back to Z5"), "{s}");
    assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
    assert_eq!(m.homed(), [true, true, true]);
    assert!((m.position().toolhead[2].unwrap() - 5.0).abs() < 1e-9);
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn probe_triggered_before_the_descent() {
    let cfg = trident("pretrig", |t| t);
    // The first (front) point's bed 6 mm higher than at the homing
    // point: the probe touches it already at the lift height.
    let (m, sim) = up(&cfg, &tilted([0.0, 0.0, 0.1], 0.0));
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(
        s.contains("reads triggered at Z5 before the descent"),
        "{s}"
    );
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn sample_spread_too_large() {
    let cfg = trident("spread", |t| t.replace("samples 3", "samples 4"));
    let (m, sim) = up(&cfg, &tilted(TILT, 0.05));
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("more than sample-tolerance"), "{s}");
    assert!(s.contains("nothing was corrected"), "{s}");
    assert!((m.position().toolhead[2].unwrap() - 5.0).abs() < 1e-9);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn correction_beyond_the_maximum_is_refused() {
    let cfg = trident("maxcorr", |t| {
        t.replace("max-correction 2 ", "max-correction 0.8 ")
            .replace("max-skew 4 ", "max-skew 4\n    coarse #false ")
    });
    assert_eq!(cfg.z_tilt.as_ref().unwrap().max_correction, 0.8);
    let (m, sim) = up(&cfg, &tilted(TILT, 0.0));
    let before = sim.motor_mm();
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("more than max-correction 0.8"), "{s}");
    assert!(
        s.contains("or a bed far off level (level it by hand first); with the motors released (M84) turn the screws by hand:"),
        "{s}"
    );
    assert!(!s.contains("coarse"), "{s}");
    assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
    let after = sim.motor_mm();
    assert!((after[2] - after[4] - (before[2] - before[4])).abs() < 1e-9);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn not_converged_leaves_z_unhomed_and_says_so() {
    // The machine has the rear pivot 30 mm off: one round leaves a
    // residual tilt, and one round is all it may do.
    let real = trident("noconv-real", |t| t);
    let wrong = trident("noconv", |t| {
        t.replace(
            "pivot \"z-rear\" 150.66 344.10",
            "pivot \"z-rear\" 150.66 314.10",
        )
        .replace("max-iterations 5", "max-iterations 1")
    });
    let (sim, links) = SimPrinter::spawn(&real, &tilted(TILT, 0.004)).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(
        s.contains("could not reach the tolerance in 1 rounds"),
        "{s}"
    );
    assert!(
        s.contains("stay applied") && s.contains("Z is no longer homed"),
        "{s}"
    );
    assert_eq!(m.homed(), [true, true, false]);
    // Home Z and the machine is usable, the correction kept.
    m.home(&[Axis::Z]).unwrap();
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn refused_unhomed_queued_or_without_config() {
    let cfg = trident("refuse", |t| t);
    let (m, sim) = bring_up(&cfg, &tilted(TILT, 0.0));
    let (r, _) = run(&m);
    assert!(matches!(r, Err(MachineError::NotHomed { .. })), "{r:?}");
    m.home(&[]).unwrap();
    // A print move in the queue: refused, not waited for.
    m.queue_move([Some(100.0), Some(100.0), None], None, 50.0)
        .unwrap();
    let (r, _) = run(&m);
    let s = format!("{:?}", r);
    assert!(
        matches!(r, Err(MachineError::Refused(_))) && s.contains("queued"),
        "{s}"
    );
    m.wait_idle().unwrap();
    m.shutdown().unwrap();
    sim.stop();
    // A config without z-tilt.
    let cfg = config("corexy-4z-ebb36.kdl");
    let (m, sim) = bring_up(&cfg, &sim_opts([150.0, 150.0, 50.0]));
    m.home(&[]).unwrap();
    let (r, _) = run(&m);
    assert!(
        matches!(&r, Err(MachineError::Refused(s)) if s.contains("no `z-tilt`")),
        "{r:?}"
    );
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn abort_stops_the_run() {
    let cfg = trident("abort", |t| t);
    let (m, sim) = up(&cfg, &tilted(TILT, 0.0));
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "ztilt", || m.z_tilt_adjust(&mut |_| {}))
            .unwrap();
        m.clock().sleep(Duration::from_millis(1500));
        m.abort();
        h.join().unwrap()
    });
    println!("{r:?}");
    assert!(
        matches!(&r, Err(MachineError::Faulted(s)) if s.contains("abort")),
        "{r:?}"
    );
    assert!(matches!(m.state(), State::Faulted(_)));
    let a = sim.motor_steps();
    m.clock().sleep(Duration::from_millis(100));
    assert_eq!(a, sim.motor_steps());
    let _ = m.shutdown();
    sim.stop();
}

/// Probe noise near the config's tolerances: uniform ±NEAR_TOL_NOISE, so one
/// point's samples spread up to 0.016 mm, 80 % of the config's
/// sample-tolerance 0.02 and 64 % of the Z tilt tolerance 0.025 (the same
/// 80 % of sample-tolerance as the earlier config's ±0.004 against 0.01).
const NEAR_TOL_NOISE: f64 = 0.008;

/// The tolerances `NEAR_TOL_NOISE` is scaled to; fails if the config's
/// change, so the noise is rescaled with them.
fn assert_near_tol_config() {
    let t = trident_text();
    assert!(
        t.contains("sample-tolerance 0.02 "),
        "probing sample-tolerance changed: rescale NEAR_TOL_NOISE"
    );
    assert!(
        t.contains("    tolerance 0.025 "),
        "z-tilt tolerance changed: rescale NEAR_TOL_NOISE"
    );
}

/// Correct geometry, probe noise near the tolerance (`NEAR_TOL_NOISE`):
/// over several tilts and noise seeds every run converges or ends with
/// "could not reach the tolerance", never "diverging".
#[test]
fn noise_near_the_tolerance_never_reads_as_divergence() {
    assert_near_tol_config();
    let cfg = trident("noise-tol", |t| t);
    let tilts = [
        TILT,
        [0.0, -0.002, 0.001],
        [0.0, 0.0001, 0.00005],
        [0.0, 0.00002, -0.00003],
    ];
    let mut converged = 0;
    for (k, tilt) in tilts.iter().enumerate() {
        for seed in [1u64, 7, 12345] {
            let so = SimOptions {
                seed: seed + k as u64 * 1000,
                ..tilted(*tilt, NEAR_TOL_NOISE)
            };
            let (m, sim) = up(&cfg, &so);
            let (r, _) = run(&m);
            match r {
                Ok(_) => converged += 1,
                Err(e) => {
                    let s = e.to_string();
                    assert!(
                        s.contains("could not reach the tolerance") && !s.contains("diverging"),
                        "tilt {tilt:?} seed {seed}: {s}"
                    );
                }
            }
            m.shutdown().unwrap();
            sim.stop();
        }
    }
    println!("{converged} of 12 converged");
    assert!(converged >= 6, "{converged} of 12 converged");
}

/// Swapped pivots are still detected with probe noise near the tolerance
/// (`NEAR_TOL_NOISE`).
#[test]
fn swapped_pivots_diverge_with_noise() {
    assert_near_tol_config();
    let real = trident("swapn-real", |t| t);
    let wrong = trident("swapn-wrong", |t| {
        t.replace(
            "pivot \"z-front-left\" -52.12 -32.11",
            "pivot \"z-front-left\" 351.20 -33.17",
        )
        .replace(
            "pivot \"z-front-right\" 351.20 -33.17",
            "pivot \"z-front-right\" -52.12 -32.11",
        )
    });
    let (sim, links) = SimPrinter::spawn(&real, &tilted(TILT, NEAR_TOL_NOISE)).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("diverging") && s.contains("undone"), "{s}");
    assert_eq!(m.homed(), [true, true, true]);
    m.shutdown().unwrap();
    sim.stop();
}

/// Racking across runs: the corrections accumulated since the motors were
/// last released may differ by at most max-skew; a run past it is refused
/// before moving; releasing the motors resets the count.
#[test]
fn racking_across_runs_is_capped_by_max_skew() {
    let cfg = trident("skew", |t| t.replace("max-skew 4 ", "max-skew 2 "));
    let (m, sim) = up(&cfg, &tilted(TILT, 0.0));
    let (r, _) = run(&m);
    r.unwrap();
    // The bed is knocked out of level the same way again: the next run
    // would rack the motors twice as far apart.
    sim.set_bed_tilt([0.0, 0.008, -0.006]);
    let before = sim.motor_mm();
    let (r, ev) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(
        s.contains("more than max-skew 2") && s.contains("M84"),
        "{s}"
    );
    assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
    assert!(!ev.iter().any(|e| matches!(e, ZTiltEvent::Corrected { .. })));
    let after = sim.motor_mm();
    assert!((after[2] - after[4] - (before[2] - before[4])).abs() < 1e-9);
    // Released and homed again: the count restarts and the run goes.
    m.disable().unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let (r, _) = run(&m);
    r.unwrap();
    m.shutdown().unwrap();
    sim.stop();
}

/// A fault after a correction (abort right after round 1) reports which
/// corrections stay applied.
#[test]
fn fault_after_a_correction_lists_what_stays_applied() {
    let cfg = trident("fault-applied", |t| t);
    let (m, sim) = up(&cfg, &tilted(TILT, 0.0));
    let r = m.z_tilt_adjust(&mut |e| {
        if matches!(e, ZTiltEvent::Corrected { round: 1, .. }) {
            m.abort();
        }
    });
    let s = format!("{r:?}");
    println!("{s}");
    assert!(
        matches!(&r, Err(MachineError::Faulted(s)) if s.contains("abort")
            && s.contains("corrections applied before the fault stay applied (z-front-left")),
        "{s}"
    );
    let _ = m.shutdown();
    sim.stop();
}

/// A fault part way through the first correction: nothing is recorded as
/// applied, but the motors' state is unknown, so the fault mentions it and
/// every later run is refused until the motors are released.
#[test]
fn fault_during_the_first_correction_is_refused_until_release() {
    let cfg = trident("fault-first", |t| t);
    let (m, sim) = up(&cfg, &tilted(TILT, 0.0));
    let r = std::thread::scope(|s| {
        let mut spawned = None;
        let r = m.z_tilt_adjust(&mut |e| {
            if matches!(e, ZTiltEvent::Probed { round: 0, .. }) && spawned.is_none() {
                spawned = Some(
                    m.clock()
                        .spawn_scoped(s, "aborter", || {
                            m.clock().sleep(Duration::from_millis(60));
                            m.abort();
                        })
                        .unwrap(),
                );
            }
        });
        if let Some(h) = spawned {
            h.join().unwrap();
        }
        r
    });
    let s = format!("{r:?}");
    println!("{s}");
    assert!(
        matches!(&r, Err(MachineError::Faulted(s)) if s.contains("stopped part way")
            && s.contains("stay applied")),
        "{s}"
    );
    m.recover().unwrap();
    m.home(&[]).unwrap();
    let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err().to_string();
    println!("{e}");
    assert!(e.contains("unknown") && e.contains("M84"), "{e}");
    // Released and homed again: the run goes.
    m.disable().unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let (r, _) = run(&m);
    r.unwrap();
    m.shutdown().unwrap();
    sim.stop();
}

/// The Z motors already enabled when the host enables them (a host
/// restart with the motors holding): how far they differ is unknown, so Z
/// tilt is refused until they have been released once.
#[test]
fn motors_enabled_before_the_host_connected_are_refused_until_release() {
    let cfg = trident("restart", |t| t);
    let (sim, links) = SimPrinter::spawn(&cfg, &tilted(TILT, 0.0)).unwrap();
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    // Something outside this session left the motors holding.
    m.with_devices(|devs, _| {
        for s in &cfg.steppers {
            devs[s.motor.device]
                .client
                .enable_motor(s.motor.index, true)
                .unwrap();
        }
    });
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err().to_string();
    println!("{e}");
    assert!(
        e.contains("already enabled when the host connected") && e.contains("M84"),
        "{e}"
    );
    m.disable().unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let (r, _) = run(&m);
    r.unwrap();
    m.shutdown().unwrap();
    sim.stop();
}

/// Enabled again in Ready (`M17` with the motors on): the host has tracked
/// the motors all along, so Z tilt runs, and what the runs racked still
/// counts towards max-skew.
#[test]
fn enabling_again_keeps_what_z_tilt_tracked() {
    let cfg = trident("enable-again", |t| t.replace("max-skew 4 ", "max-skew 2 "));
    let (m, sim) = up(&cfg, &tilted(TILT, 0.0));
    m.enable().unwrap();
    let (r, _) = run(&m);
    r.unwrap();
    m.enable().unwrap();
    sim.set_bed_tilt([0.0, 0.008, -0.006]);
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("more than max-skew 2"), "{s}");
    m.shutdown().unwrap();
    sim.stop();
}

/// Enabled again in Ready after one motor was released behind the host: it
/// may have moved, so Z tilt is refused, whichever motor it was.
#[test]
fn enabling_again_after_a_motor_was_released_is_refused() {
    let cfg = trident("enable-released", |t| t);
    for k in [0, cfg.steppers.len() - 1] {
        let (m, sim) = up(&cfg, &tilted(TILT, 0.0));
        let motor = &cfg.steppers[k].motor;
        m.with_devices(|devs, _| {
            devs[motor.device]
                .client
                .enable_motor(motor.index, false)
                .unwrap();
        });
        m.enable().unwrap();
        m.home(&[]).unwrap();
        let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err().to_string();
        println!("{e}");
        assert!(e.contains("unknown") && e.contains("M84"), "{e}");
        let _ = m.shutdown();
        sim.stop();
    }
}

/// Enabled again in Ready and aborted part way: the motors not reached yet
/// were not checked and `recover` takes over their positions, so Z tilt is
/// refused.
#[test]
fn enabling_again_aborted_part_way_is_refused() {
    let cfg = trident("enable-abort", |t| t);
    let (m, sim) = up(&cfg, &tilted(TILT, 0.0));
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "aborter", || {
                m.clock().sleep(Duration::from_millis(6));
                m.abort();
            })
            .unwrap();
        let r = m.enable();
        h.join().unwrap();
        r
    });
    assert!(matches!(r, Err(MachineError::Faulted(_))), "{r:?}");
    m.recover().unwrap();
    m.home(&[]).unwrap();
    let e = m.z_tilt_adjust(&mut |_| {}).unwrap_err().to_string();
    println!("{e}");
    assert!(e.contains("unknown") && e.contains("M84"), "{e}");
    m.shutdown().unwrap();
    sim.stop();
}

/// Pivots scaled by 2 about their centroid: every round overshoots by a
/// factor of 2 (eigenvalue -1), the spread never shrinks; the message
/// blames the pivot geometry, not only the bed and the probe.
#[test]
fn oscillating_geometry_names_the_pivots() {
    let real = trident("oscillate-real", compact);
    let wrong = trident("oscillate", |t| {
        compact(t)
            .replace(
                "pivot \"z-front-left\" -5 25",
                "pivot \"z-front-left\" -160 -76.7",
            )
            .replace("pivot \"z-rear\" 150 330", "pivot \"z-rear\" 150 533.3")
            .replace(
                "pivot \"z-front-right\" 305 25",
                "pivot \"z-front-right\" 460 -76.7",
            )
    });
    let (sim, links) = SimPrinter::spawn(&real, &tilted(TILT, 0.0)).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("pivot coordinates"), "{s}");
    let _ = m.shutdown();
    sim.stop();
}

/// Swapped pivots and a big first tilt: the doubled tilt puts the next
/// point below the descent floor. The run undoes its corrections like a
/// divergence and mentions the pivots.
#[test]
fn swapped_pivots_with_a_big_tilt_undo_when_the_probe_does_not_trigger() {
    let real = trident("swap-big-real", compact);
    let wrong = trident("swap-big", |t| {
        compact(t)
            .replace("max-correction 2 ", "max-correction 1 ")
            .replace(
                "pivot \"z-front-left\" -5 25",
                "pivot \"z-front-left\" 305 25",
            )
            .replace(
                "pivot \"z-front-right\" 305 25",
                "pivot \"z-front-right\" -5 25",
            )
    });
    let (sim, links) = SimPrinter::spawn(&real, &tilted([0.0, 0.0063, 0.0], 0.0)).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let before = sim.motor_mm();
    let (r, _) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("pivots") && s.contains("undone"), "{s}");
    let after = sim.motor_mm();
    let us = 1.0 / spm(&real, Axis::Z);
    let rel = |v: &[f64]| [v[2] - v[3], v[4] - v[3]];
    for (a, b) in rel(&before).iter().zip(rel(&after)) {
        assert!((a - b).abs() < us / 2.0, "{before:?} {after:?}");
    }
    assert_eq!(m.homed(), [true, true, true]);
    m.shutdown().unwrap();
    sim.stop();
}

/// Virtual time after the start at which a probing descent is running (not
/// necessarily the first one; the test checks the probing-phase wording, so
/// a halt outside a descent would fail it).
const HALT_AT_MS: u64 = 7000;

/// A device halted from outside in the middle of the probe descent: the
/// outcome and wording match homing (machine Faulted, "halted"), not
/// "the probe did not trigger".
#[test]
fn a_device_halted_mid_descent_faults_and_says_so() {
    let cfg = trident("halted", |t| t);
    // No trigger within the bound (as in no_trigger_within_the_travel_bound)
    // so the descent runs long enough to be halted in the middle.
    let (m, sim) = up(&cfg, &tilted([0.0, 0.0, 0.025], 0.0));
    let r = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "zt", || m.z_tilt_adjust(&mut |_| {}))
            .unwrap();
        m.clock().sleep(Duration::from_millis(HALT_AT_MS));
        sim.device(0).halt_device();
        h.join().unwrap()
    });
    let e = r.unwrap_err();
    let s = e.to_string();
    println!("{s}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(
        s.contains("probing: device(s) main stopped the motors"),
        "{s}"
    );
    assert!(!s.contains("did not trigger"), "{s}");
    assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    drop(m);
    sim.stop();
}
