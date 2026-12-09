// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Z tilt with the eddy probe as the Z endstop (bed probing slice b,
//! `docs/bed-probing-proposal.md`) on the simulated eddy Trident
//! (`configs/sim/trident-eddy.kdl`: three Z motors on the Manta, the coil on
//! the EBB36 20 mm behind the nozzle, readings at `lift` 3), in virtual
//! time: convergence, noise, every guard of the switch path (max-correction,
//! max-total-correction, max-skew, divergence and undo, unknown racking after
//! a fault), a bed beyond the reading window before and after a correction,
//! sensor failures, a halted device and abort during a reading, and the
//! re-homing after corrections (Z homed, its reference shifted by the
//! predicted bed shift: never below the homed approach floor on any path);
//! with the travel guard (slice 3, ksk-ipvt) a scan height below the old
//! travel clearance, converging and stopping cleanly on a bed racked beyond
//! the config.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::SimEddyProbeFault;
use std::time::Duration;

fn eddy_text() -> String {
    std::fs::read_to_string(root().join("configs/sim/trident-eddy.kdl")).unwrap()
}

/// The fixture, edited, written next to the test's other files; its
/// include found through `--include-dir configs/sim`.
fn trident(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("machine-zte-{test}"));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, edit(eddy_text())).unwrap();
    let mut o = opts();
    o.include_dirs.push(root().join("configs/sim"));
    kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&f, &o).unwrap())
}

/// The real pivots in the order left, rear, right; `swap` exchanges left
/// and right (what the machine believes in the divergence tests).
fn swapped(t: String) -> String {
    let out = t
        .replace(
            "pivot \"z-front-left\" -52.12 -32.11",
            "pivot \"z-front-left\" RIGHT",
        )
        .replace(
            "pivot \"z-front-right\" 351.20 -33.17",
            "pivot \"z-front-right\" -52.12 -32.11",
        )
        .replace("RIGHT", "351.20 -33.17");
    assert_ne!(out, t);
    out
}

/// A tilt that needs about 0.76 mm at the right screw (max-correction 1):
/// gap = c + bx x + by y, a larger gap a lower bed.
const TILT: [f64; 3] = [0.0, 0.0025, -0.002];

fn tilted(tilt: [f64; 3]) -> SimOptions {
    SimOptions {
        bed_tilt: tilt,
        ..sim_opts([150.0, 150.0, 30.0])
    }
}

fn up(cfg: &PrinterConfig, so: &SimOptions) -> (Machine, SimPrinter) {
    let (m, sim) = bring_up(cfg, so);
    m.home(&[]).unwrap();
    (m, sim)
}

fn run(m: &Machine) -> (Result<ZTiltReport, MachineError>, Vec<ZTiltEvent>) {
    let mut ev = Vec::new();
    let r = m.z_tilt_adjust(&mut |e| {
        println!("{e:?}");
        ev.push(e.clone());
    });
    (r, ev)
}

/// The Z motors' positions relative to the rear one (what a correction
/// changes and an undo restores).
fn rel(v: &[f64]) -> [f64; 2] {
    [v[2] - v[3], v[4] - v[3]]
}

fn assert_undone(cfg: &PrinterConfig, before: &[f64], after: &[f64]) {
    let us = 1.0 / spm(cfg, Axis::Z);
    for (a, b) in rel(before).iter().zip(rel(after)) {
        assert!((a - b).abs() < us / 2.0, "{before:?} {after:?}");
    }
}

/// Physical gap under the COIL with the nozzle at (x, y, z).
fn coil_gap(m: &Machine, sim: &SimPrinter, x: f64, y: f64, z: f64) -> f64 {
    m.move_to([Some(x), Some(y), Some(z)], 100.0).unwrap();
    sim.bed_gap().unwrap()
}

fn corrections(ev: &[ZTiltEvent]) -> usize {
    ev.iter()
        .filter(|e| matches!(e, ZTiltEvent::Corrected { .. }))
        .count()
}

/// The config window for this geometry: printed for the report, and the
/// fixture's numbers pinned (lift 3, calibrate height 5).
#[test]
fn the_fixture_loads_with_its_reading_window() {
    let cfg = trident("window", |t| t);
    let t = cfg.z_tilt.clone().unwrap();
    let p = cfg.eddy_probe.clone().unwrap();
    assert_eq!(cfg.probe_xy_offset(), (0.0, 20.0));
    assert_eq!(
        cfg.probing.height,
        kiseki_config::probing::ProbeHeight::ScanHeight(3.0)
    );
    let home = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
    let d = t.probe_depth(home, p.offset);
    println!(
        "window: lift {} +- {d:.3} within 0.5..{}",
        cfg.probing.height.z(),
        p.calibrate.height
    );
    assert!(cfg.probing.height.z() - d >= 0.5 && cfg.probing.height.z() + d <= p.calibrate.height);
}

/// From a tilt needing 0.76 mm at a screw (0.75 mm spread at the points):
/// levelled in rounds, the true gaps under the coil agree at every point
/// within the tolerance, Z homed again (the gap at the homing point is
/// the logical Z), probing reads level and a mesh afterwards is flat.
#[test]
fn converges_from_a_large_tilt() {
    let cfg = trident("converge", |t| t);
    let t = cfg.z_tilt.clone().unwrap();
    let (m, sim) = up(&cfg, &tilted(TILT));
    let off = cfg.probe_xy_offset();
    let gaps = |m: &Machine| -> Vec<f64> {
        t.points
            .iter()
            .map(|&(x, y)| coil_gap(m, &sim, x, y, 3.0))
            .collect()
    };
    let g0 = gaps(&m);
    let spread0 =
        g0.iter().cloned().fold(f64::MIN, f64::max) - g0.iter().cloned().fold(f64::MAX, f64::min);
    assert!(spread0 > 0.5, "tilted start: {g0:?}");
    let (r, ev) = run(&m);
    let r = r.unwrap();
    println!("{r:?}");
    assert!(r.rounds >= 1, "{r:?}");
    assert!(r.rehome.is_some());
    assert!(*r.spreads.last().unwrap() <= t.tolerance);
    match &ev[0] {
        ZTiltEvent::Probed { points, .. } => {
            assert!(points.iter().all(|p| p.kind == ProbeKind::Eddy));
            for p in points {
                assert_eq!(p.probe, (p.nozzle.0 + off.0, p.nozzle.1 + off.1));
            }
        }
        e => panic!("{e:?}"),
    }
    assert_eq!(m.homed(), [true, true, true]);
    let g1 = gaps(&m);
    let spread1 =
        g1.iter().cloned().fold(f64::MIN, f64::max) - g1.iter().cloned().fold(f64::MAX, f64::min);
    println!(
        "spread at the coil points: start {spread0:.4} mm, after {} round(s) {spread1:.5} mm (measured spreads {:?})",
        r.rounds, r.spreads
    );
    assert!(spread1 <= t.tolerance, "{g1:?}");
    // Z homed again at the coil's homing point: there the gap is the
    // logical Z (within the homing's few µm).
    let h = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
    for z in [1.0, 3.0] {
        let g = coil_gap(&m, &sim, h.0 - off.0, h.1 - off.1, z);
        assert!((g - z).abs() < 0.005, "Z{z}: gap {g}");
    }
    for &(x, y) in &t.points {
        let p = m.probe_point(x, y).unwrap();
        assert!(p.z.abs() <= t.tolerance, "{p:?}");
    }
    let mesh = m.bed_mesh_calibrate(&mut |_| {}).unwrap();
    let range = mesh.z.iter().cloned().fold(f64::MIN, f64::max)
        - mesh.z.iter().cloned().fold(f64::MAX, f64::min);
    println!("mesh after Z tilt: range {range:.5} mm");
    assert!(range <= t.tolerance, "{:?}", mesh.z);
    m.shutdown().unwrap();
    sim.stop();
}

#[test]
fn already_level_moves_nothing() {
    let cfg = trident("level", |t| t);
    let (m, sim) = up(&cfg, &tilted([0.0; 3]));
    let (r, _) = run(&m);
    let r = r.unwrap();
    assert_eq!(r.rounds, 0);
    assert!(r.rehome.is_none());
    let after = sim.motor_mm();
    assert!((after[2] - after[3]).abs() < 1e-9 && (after[3] - after[4]).abs() < 1e-9);
    m.shutdown().unwrap();
    sim.stop();
}

/// Reading noise near the tolerances: ±NOISE_HZ uniform per conversion.
/// At the lift (coil 3 mm above the bed, about 8.5 kHz/mm in the model)
/// that is ±18 µm per conversion, about 2 µm standard deviation for a
/// 100 ms reading of 25 conversions, so the three readings of a point
/// spread up to about 8 µm against `sample-tolerance` 0.01. Over several
/// tilts and seeds every run converges or stops with "could not reach the
/// tolerance", never "diverging".
#[test]
fn noise_near_the_tolerance_never_reads_as_divergence() {
    let cfg = trident("noise", |t| t.replace("samples 2", "samples 3"));
    let tilts = [TILT, [0.0, -0.0012, 0.0008], [0.0, 0.00003, -0.00002]];
    let mut converged = 0;
    let mut worst: f64 = 0.0;
    let mut point_spread: f64 = 0.0;
    for (k, tilt) in tilts.iter().enumerate() {
        for seed in [1u64, 9] {
            let so = SimOptions {
                seed: seed + 100 * k as u64,
                eddy_probe_spec: Some(kiseki_sim::SimEddyProbeSpec {
                    noise_hz: NOISE_HZ,
                    ..Default::default()
                }),
                ..tilted(*tilt)
            };
            let (m, sim) = up(&cfg, &so);
            let (r, ev) = run(&m);
            for e in &ev {
                if let ZTiltEvent::Probed { points, .. } = e {
                    for p in points {
                        point_spread = point_spread.max(p.spread);
                    }
                }
            }
            match r {
                Ok(r) => {
                    converged += 1;
                    worst = worst.max(*r.spreads.last().unwrap());
                }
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
    println!(
        "{converged} of 6 converged, last spread at most {worst:.5} mm, one point's readings spread at most {point_spread:.5} mm"
    );
    assert!(converged >= 4, "{converged} of 6 converged");
}

/// Per-conversion noise of the noise test, Hz (default model 5 Hz).
const NOISE_HZ: f64 = 150.0;

/// The machine believes left and right are swapped: the first correction
/// doubles the tilt, the run sees it, undoes every correction exactly and
/// Z stays homed.
#[test]
fn swapped_pivots_diverge_and_are_undone() {
    let real = trident("swap-real", |t| t);
    let wrong = trident("swap-wrong", swapped);
    let (sim, links) = SimPrinter::spawn(&real, &tilted(TILT)).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let before = sim.motor_mm();
    let (r, ev) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(
        s.contains("diverging") && s.contains("undone") && s.contains("pivots"),
        "{s}"
    );
    assert_eq!(corrections(&ev), 1);
    assert_undone(&real, &before, &sim.motor_mm());
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

/// An abort inside the undo move of a divergence: the fault path, and the
/// message says once what is left: the undo stopped part way, what remains
/// applied is unknown (at most the corrections listed, which are the
/// run's real totals, not zeros), Z is no longer homed, Z tilt is refused
/// until the motors are released.
#[test]
fn abort_during_the_undo_says_what_is_left() {
    let real = trident("undo-abort-real", |t| t);
    let wrong = trident("undo-abort-wrong", swapped);
    let (sim, links) = SimPrinter::spawn(&real, &tilted(TILT)).unwrap();
    let m = Machine::start(wrong, links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    let (mr, simr) = (&m, &sim);
    let (r, ev) = std::thread::scope(|s| {
        let mut h = None;
        let mut ev = Vec::new();
        let r = m.z_tilt_adjust(&mut |e| {
            // The diverging pass: the undo starts right after this event.
            if matches!(e, ZTiltEvent::Probed { round: 1, .. }) && h.is_none() {
                let at = sim.motor_steps();
                h = Some(
                    m.clock()
                        .spawn_scoped(s, "abort", move || {
                            for _ in 0..30_000 {
                                if simr.motor_steps() != at {
                                    mr.abort();
                                    return;
                                }
                                mr.clock().sleep(Duration::from_millis(1));
                            }
                            panic!("the undo never moved");
                        })
                        .unwrap(),
                );
            }
            ev.push(e.clone());
        });
        if let Some(h) = h {
            h.join().unwrap();
        }
        (r, ev)
    });
    let e = r.unwrap_err();
    let s = e.to_string();
    println!("{s}");
    assert_eq!(corrections(&ev), 1);
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(s.contains("undoing the corrections (z-front-left"), "{s}");
    assert!(s.contains("FAILED"), "{s}");
    assert!(
        s.contains("the undo stopped part way: what remains applied is unknown"),
        "{s}"
    );
    assert!(!s.contains("+0.0000"), "{s}");
    assert!(!s.contains("applied before the fault stay applied"), "{s}");
    assert!(!m.homed()[2]);
    drop(m);
    sim.stop();
}

/// max-correction with coarse steps off (`coarse #false`): a round needing
/// more is refused before anything moves, in the words of a run without
/// coarse steps plus the turn by hand at each screw (with coarse steps on,
/// `tests/integration/ztilt_coarse.rs`).
#[test]
fn correction_beyond_max_correction_is_refused() {
    let cfg = trident("maxcorr", |t| {
        t.replace("max-correction 1\n", "max-correction 0.5\n")
            .replace("max-skew 2\n", "max-skew 2\n    coarse #false\n")
    });
    assert_eq!(cfg.z_tilt.as_ref().unwrap().max_correction, 0.5);
    let (m, sim) = up(&cfg, &tilted(TILT));
    let before = sim.motor_mm();
    let (r, ev) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("more than max-correction 0.5"), "{s}");
    // The message of a run without coarse steps, plus the screw turns
    // (user, 2026-12-07).
    assert!(
        s.contains("more than max-correction 0.5: likely a geometry or wiring error (pivots, probe-offset, a motor's direction), or a bed far off level (level it by hand first); with the motors released (M84) turn the screws by hand: `z-front-left` "),
        "{s}"
    );
    assert!(
        s.contains(", then home (G28) and run again; nothing was corrected, Z stays homed"),
        "{s}"
    );
    assert!(!s.contains("coarse"), "{s}");
    assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
    assert_eq!(corrections(&ev), 0);
    assert_undone(&cfg, &before, &sim.motor_mm());
    assert_eq!(m.homed(), [true, true, true]);
    m.shutdown().unwrap();
    sim.stop();
}

/// max-total-correction: the bed knocked out of level again after the
/// first round, so the second would take a screw past the run's budget:
/// refused before moving; the first round stays applied, Z unhomed.
#[test]
fn correction_beyond_max_total_correction_is_refused() {
    let cfg = trident("maxtotal", |t| {
        t.replace("max-total-correction 2\n", "max-total-correction 1\n")
    });
    let (m, sim) = up(&cfg, &tilted(TILT));
    let mut after_first = None;
    let mut ev = Vec::new();
    let r = m.z_tilt_adjust(&mut |e| {
        if matches!(e, ZTiltEvent::Corrected { round: 1, .. }) {
            after_first = Some(sim.motor_mm());
            sim.set_bed_tilt([TILT[0], 2.0 * TILT[1], 2.0 * TILT[2]]);
        }
        ev.push(e.clone());
    });
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("more than max-total-correction 1"), "{s}");
    assert!(
        s.contains("corrections applied so far stay applied") && s.contains("Z is no longer homed"),
        "{s}"
    );
    assert_eq!(corrections(&ev), 1);
    assert_undone(&cfg, &after_first.unwrap(), &sim.motor_mm());
    assert_eq!(m.homed(), [true, true, false]);
    m.shutdown().unwrap();
    sim.stop();
}

/// max-skew: racking across runs is capped; refused before moving;
/// releasing the motors resets it.
#[test]
fn racking_across_runs_is_capped_by_max_skew() {
    let cfg = trident("skew", |t| t);
    let (m, sim) = up(&cfg, &tilted(TILT));
    run(&m).0.unwrap();
    sim.set_bed_tilt([TILT[0], 2.0 * TILT[1], 2.0 * TILT[2]]);
    let before = sim.motor_mm();
    let (r, ev) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(
        s.contains("more than max-skew 2") && s.contains("M84"),
        "{s}"
    );
    assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
    assert_eq!(corrections(&ev), 0);
    assert_undone(&cfg, &before, &sim.motor_mm());
    m.disable().unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    run(&m).0.unwrap();
    m.shutdown().unwrap();
    sim.stop();
}

/// A fault part way through the first correction: the racking is unknown,
/// so every later run is refused until the motors are released.
#[test]
fn fault_during_the_first_correction_is_refused_until_release() {
    let cfg = trident("fault-first", |t| t);
    let (m, sim) = up(&cfg, &tilted(TILT));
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
    m.disable().unwrap();
    m.enable().unwrap();
    m.home(&[]).unwrap();
    run(&m).0.unwrap();
    m.shutdown().unwrap();
    sim.stop();
}

/// The rear point's bed more than 2 mm below the homing point's (the top
/// of the calibration is 2 mm above the lift): refused at that point
/// before any correction, "level it by hand first", nothing moved.
#[test]
fn a_bed_beyond_the_reading_window_is_refused_before_any_correction() {
    let cfg = trident("window-before", |t| t);
    // Coil Y 100 (homing) to 260 (rear point): 0.015 x 160 = 2.4 mm.
    let (m, sim) = up(&cfg, &tilted([0.0, 0.0, 0.015]));
    let before = sim.motor_mm();
    let (r, ev) = run(&m);
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(s.contains("above the calibrated range"), "{s}");
    assert!(
        s.contains("outside the eddy reading window") && s.contains("level it by hand first"),
        "{s}"
    );
    assert!(s.contains("eddy probe at X150 Y260"), "{s}");
    assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
    assert!(!s.contains("pivots"), "{s}");
    assert!(ev.is_empty(), "{ev:?}");
    assert_undone(&cfg, &before, &sim.motor_mm());
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    // Readings never move Z: the toolhead stayed at the lift.
    assert!((m.position().toolhead[2].unwrap() - 3.0).abs() < 1e-3);
    m.shutdown().unwrap();
    sim.stop();
}

/// After a correction the bed at a point goes beyond the reading window
/// (here knocked: what doubled tilt from mis-declared pivots looks like to
/// the run): the run's corrections are undone exactly, the pivots are
/// mentioned, Z stays homed.
#[test]
fn a_bed_beyond_the_reading_window_after_a_correction_is_undone() {
    let cfg = trident("window-after", |t| t);
    let (m, sim) = up(&cfg, &tilted(TILT));
    let before = sim.motor_mm();
    let mut ev = Vec::new();
    let r = m.z_tilt_adjust(&mut |e| {
        if matches!(e, ZTiltEvent::Corrected { round: 1, .. }) {
            sim.set_bed_tilt([TILT[0], TILT[1], TILT[2] + 0.015]);
        }
        ev.push(e.clone());
    });
    let s = r.unwrap_err().to_string();
    println!("{s}");
    assert!(
        s.contains("outside the eddy reading window") && s.contains("level it by hand first"),
        "{s}"
    );
    assert!(s.contains("pivots are mis-declared"), "{s}");
    assert!(
        s.contains("every correction of this run was undone") && s.contains("Z stays homed"),
        "{s}"
    );
    assert_eq!(corrections(&ev), 1);
    assert_undone(&cfg, &before, &sim.motor_mm());
    assert_eq!(m.homed(), [true, true, true]);
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

/// Sensor failures during a reading: before any correction refused with
/// nothing corrected; after a correction refused with the corrections
/// undone (no pivot hint: a sensor error is a sensor error). The machine
/// stays Ready, Z homed. Injected inside the first reading of the round:
/// during the guarded travel to a point the same failure stops the travel
/// and faults the machine (`eddy_guard.rs`).
#[test]
fn eddy_stream_stale_or_erroring_during_a_pass() {
    for (fault, want) in [
        // Silent: the reading in progress keeps the samples before the
        // silence; the next point's guarded travel is refused at arm (no
        // fresh sample), nothing moved.
        (SimEddyProbeFault::Silent, "no eddy probe sample"),
        (SimEddyProbeFault::Bus, "(first Some(Bus))"),
        (SimEddyProbeFault::Amplitude, "(first Some(Status"),
    ] {
        for after_correction in [false, true] {
            let cfg = trident("stream", long_readings);
            let (m, sim) = up(&cfg, &tilted(TILT));
            let probe = sim.eddy_probe().unwrap();
            let before = sim.motor_mm();
            let (r, ev, a, b) =
                run_with_stop(&m, &sim, after_correction, IN_FIRST_READING_MS, &|| {
                    probe.lock().unwrap().fault = fault;
                });
            assert_eq!(a, b, "not inside a reading");
            let e = r.unwrap_err();
            let s = e.to_string();
            println!("{fault:?} after correction {after_correction}: {s}");
            assert!(matches!(e, MachineError::ZTilt(_)), "{e:?}");
            assert!(s.contains(want), "{s}");
            assert!(!s.contains("pivots"), "{s}");
            if after_correction {
                assert_eq!(corrections(&ev), 1);
                assert!(s.contains("every correction of this run was undone"), "{s}");
            } else {
                assert_eq!(corrections(&ev), 0);
                assert!(s.contains("nothing was corrected, Z stays homed"), "{s}");
            }
            assert_undone(&cfg, &before, &sim.motor_mm());
            assert_eq!(m.homed(), [true, true, true]);
            assert_eq!(m.state(), State::Ready);
            probe.lock().unwrap().fault = SimEddyProbeFault::None;
            m.shutdown().unwrap();
            sim.stop();
        }
    }
}

/// Long readings (one reading of 3 s per point), so that a stop at a fixed
/// time lands inside a reading.
fn long_readings(t: String) -> String {
    t.replace("samples 2", "samples 1")
        .replace("dwell-ms 100", "dwell-ms 3000")
}

/// Runs Z tilt; `act` runs `after` ms past `when` (the start, or the first
/// correction's event) on another thread. Returns the result, the events,
/// and the motor steps at the moment `act` ran and 500 ms before.
fn run_with_stop(
    m: &Machine,
    sim: &SimPrinter,
    after_correction: bool,
    after: u64,
    act: &(dyn Fn() + Sync),
) -> (
    Result<ZTiltReport, MachineError>,
    Vec<ZTiltEvent>,
    Vec<i64>,
    Vec<i64>,
) {
    let steps = std::sync::Mutex::new((Vec::new(), Vec::new()));
    let (r, ev) = std::thread::scope(|s| {
        let go = || {
            m.clock().sleep(Duration::from_millis(after - 500));
            let a = sim.motor_steps();
            m.clock().sleep(Duration::from_millis(500));
            let b = sim.motor_steps();
            act();
            *steps.lock().unwrap() = (a, b);
        };
        let mut h = None;
        if !after_correction {
            h = Some(m.clock().spawn_scoped(s, "stop", go).unwrap());
        }
        let mut ev = Vec::new();
        let r = m.z_tilt_adjust(&mut |e| {
            if after_correction && h.is_none() && matches!(e, ZTiltEvent::Corrected { .. }) {
                h = Some(m.clock().spawn_scoped(s, "stop", go).unwrap());
            }
            ev.push(e.clone());
        });
        if let Some(h) = h {
            h.join().unwrap();
        }
        (r, ev)
    });
    let (a, b) = steps.into_inner().unwrap();
    (r, ev, a, b)
}

/// Into the first point's reading: Z to the lift and about 150 mm of
/// travel at 200 mm/s take under 1.2 s, the settle 50 ms, the reading 3 s.
const IN_FIRST_READING_MS: u64 = 2500;

/// Abort during a reading: the fault path ("z-tilt: aborted"); after a
/// correction the message lists what stays applied and Z is unhomed.
#[test]
fn abort_during_a_reading() {
    for after_correction in [false, true] {
        let cfg = trident("abort", long_readings);
        let (m, sim) = up(&cfg, &tilted(TILT));
        let (r, ev, a, b) = run_with_stop(&m, &sim, after_correction, IN_FIRST_READING_MS, &|| {
            m.abort()
        });
        let s = format!("{r:?}");
        println!("after correction {after_correction}: {s}");
        // Nothing moved in the 500 ms before the abort: inside a reading.
        assert_eq!(a, b, "not inside a reading");
        assert!(
            matches!(&r, Err(MachineError::Faulted(s)) if s.contains("z-tilt: aborted")),
            "{s}"
        );
        if after_correction {
            assert_eq!(corrections(&ev), 1);
            assert!(
                s.contains("corrections applied before the fault stay applied (z-front-left")
                    && s.contains("Z is no longer homed"),
                "{s}"
            );
        } else {
            assert_eq!(corrections(&ev), 0);
        }
        assert!(matches!(m.state(), State::Faulted(_)));
        let _ = m.shutdown();
        sim.stop();
    }
}

/// A device fault during a reading (the firmware's tick-overrun guard
/// latching a shutdown fault, on the toolhead with the coil or on the
/// mainboard with the Z motors): the machine faults and says which device;
/// after a correction the message lists what stays applied, Z unhomed.
#[test]
fn a_device_fault_during_a_reading_faults() {
    for (dev, after_correction) in [(1usize, false), (0, false), (1, true)] {
        let cfg = trident("devfault", long_readings);
        let (m, sim) = up(&cfg, &tilted(TILT));
        let (r, ev, a, b) = run_with_stop(&m, &sim, after_correction, IN_FIRST_READING_MS, &|| {
            sim.device(dev).inject_tick_overrun()
        });
        assert_eq!(a, b, "not inside a reading");
        let e = r.unwrap_err();
        let s = e.to_string();
        println!("device {dev} after correction {after_correction}: {s}");
        assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
        let name = if dev == 0 { "main" } else { "tool" };
        assert!(s.contains(name) && s.contains("TickOverrun"), "{s}");
        if after_correction {
            assert_eq!(corrections(&ev), 1);
            assert!(
                s.contains("stay applied") && s.contains("Z is no longer homed"),
                "{s}"
            );
        } else {
            assert_eq!(corrections(&ev), 0);
        }
        assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
        drop(m);
        sim.stop();
    }
}

/// A device halted from outside (another client's `kiseki/halt`) during a
/// reading: a halt discards queued motion and disarms triggers, and during
/// a reading nothing is queued, so nothing is lost and the run goes on to
/// level the bed (a halt mid-move faults as for any move; `ztilt.rs`
/// `a_device_halted_mid_descent_faults_and_says_so` for the switch).
#[test]
fn a_device_halted_during_a_reading_loses_nothing() {
    for dev in [1usize, 0] {
        let cfg = trident("halt", long_readings);
        let t = cfg.z_tilt.clone().unwrap();
        let (m, sim) = up(&cfg, &tilted(TILT));
        let (r, _, a, b) = run_with_stop(&m, &sim, false, IN_FIRST_READING_MS, &|| {
            sim.device(dev).halt_device()
        });
        assert_eq!(a, b, "not inside a reading");
        let r = r.unwrap();
        println!("device {dev}: {r:?}");
        assert!(*r.spreads.last().unwrap() <= t.tolerance);
        let g: Vec<f64> = t
            .points
            .iter()
            .map(|&(x, y)| coil_gap(&m, &sim, x, y, 3.0))
            .collect();
        let sp =
            g.iter().cloned().fold(f64::MIN, f64::max) - g.iter().cloned().fold(f64::MAX, f64::min);
        assert!(sp <= t.tolerance, "{g:?}");
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// The predicted bed shift at the homing point (the plane through the
/// pivots' totals at the coil's homing X/Y) is what the re-homing finds:
/// with the coil homing at X150 Y150 (weights far from a third each) the
/// corrections move the bed there by tenths of a mm, and the re-homing's
/// correction (the measured Z minus the shifted Z at the stop) is only the
/// reading noise. A bed that is not where predicted by more than the
/// homed approach floor (here the whole bed knocked 1.7 mm down after the
/// first correction: a uniform drop leaves the spread alone and keeps
/// every reading in the window) is a fault at the floor, not a crash: the
/// coil stays above the floor, Z ends unhomed and the message says which
/// corrections stay applied.
#[test]
fn rehoming_finds_the_shifted_bed_and_faults_on_an_unpredicted_one() {
    let cfg = trident("rehome-shift", |t| {
        t.replace("xy-position 150 100", "xy-position 150 150")
    });
    let off = cfg.probe_xy_offset();
    let h = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
    assert_eq!(h, (150.0, 150.0));
    let (m, sim) = up(&cfg, &tilted(TILT));
    let r = run(&m).0.unwrap();
    println!("{r:?}");
    let rh = r.rehome.clone().unwrap();
    // The prediction: the plane through the totals at the homing point.
    let t = cfg.z_tilt.clone().unwrap();
    let tot: Vec<(f64, f64, f64)> = t
        .pivots
        .iter()
        .zip(&r.total)
        .map(|(p, (_, d))| (p.1, p.2, *d))
        .collect();
    let pl = kiseki_machine::ztilt::fit_plane(&tot).unwrap();
    let shift = pl[0] + pl[1] * h.0 + pl[2] * h.1;
    println!(
        "predicted shift {shift:.5}, re-homing correction {:.5}",
        rh.correction
    );
    assert!(
        shift.abs() > 0.05,
        "the geometry should move the bed here: {shift}"
    );
    assert!(rh.correction.abs() < 0.01, "{}", rh.correction);
    assert_eq!(m.homed(), [true, true, true]);
    for z in [1.0, 3.0] {
        let g = coil_gap(&m, &sim, h.0 - off.0, h.1 - off.1, z);
        assert!((g - z).abs() < 0.005, "Z{z}: gap {g}");
    }
    m.shutdown().unwrap();
    sim.stop();

    // A bed 1.7 mm off the prediction: the floor (0.5 mm of the shifted Z)
    // stops the approach 2.2 mm above the real bed.
    const DROP: f64 = 1.7;
    let cfg = trident("rehome-drop", |t| t);
    let (m, sim) = up(&cfg, &tilted(TILT));
    let probe = sim.eddy_probe().unwrap();
    probe.lock().unwrap().min_height = f64::INFINITY;
    let r = m.z_tilt_adjust(&mut |e| {
        if matches!(e, ZTiltEvent::Corrected { round: 1, .. }) {
            sim.set_bed_tilt([TILT[0] + DROP, TILT[1], TILT[2]]);
        }
    });
    let e = r.unwrap_err();
    let s = e.to_string();
    println!("{s}");
    assert!(matches!(e, MachineError::Faulted(_)), "{e:?}");
    assert!(s.contains("approach floor Z0.50"), "{s}");
    assert!(
        s.contains("stay applied") && s.contains("Z is not homed"),
        "{s}"
    );
    assert!(!m.homed()[2]);
    let low = probe.lock().unwrap().min_height;
    println!("lowest coil gap {low:.3}");
    assert!(low > 0.5 + DROP - 0.05, "{low}");
    drop(m);
    sim.stop();
}

/// Where a coil failure is injected around the re-homing after the
/// corrections.
#[derive(Debug, Clone, Copy)]
enum When {
    /// At the start of the final probing pass (its readings fail: the
    /// corrections are undone, no re-homing).
    FinalPass,
    /// At the final pass's `Probed` event: right before the re-homing.
    BeforeRehoming,
    /// During the re-homing's approach: the toolhead at the homing X/Y and
    /// 0.3 mm below the lift.
    InApproach,
}

/// What is injected.
#[derive(Debug, Clone, Copy)]
enum Inject {
    Coil(SimEddyProbeFault),
    Abort,
    /// Tick overrun on device 0 (Z motors) or 1 (the coil).
    DeviceFault(usize),
}

/// The lowest the coil may come over the bed on any path after a Z tilt
/// correction on the fixture: the homed approach floor (trigger height 2 -
/// 1.5 = 0.5 mm of the shifted Z) less the error of the predicted shift
/// and of the last homing (micrometres in the simulator), mm.
const COIL_FLOOR: f64 = 0.45;

/// Runs Z tilt from `TILT` with `inject` at `when`; returns the result
/// and the lowest coil gap from the start of the run.
fn rehome_case(
    inject: Inject,
    when: When,
) -> (Result<ZTiltReport, MachineError>, f64, Machine, SimPrinter) {
    let cfg = trident("rehome-bound", |t| t);
    let t = cfg.z_tilt.clone().unwrap();
    let h = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
    let off = cfg.probe_xy_offset();
    let nozzle = (h.0 - off.0, h.1 - off.1);
    let lift = cfg.probing.height.z();
    let (m, sim) = up(&cfg, &tilted(TILT));
    let probe = sim.eddy_probe().unwrap();
    probe.lock().unwrap().min_height = f64::INFINITY;
    let act = || match inject {
        Inject::Coil(f) => probe.lock().unwrap().fault = f,
        Inject::Abort => m.abort(),
        Inject::DeviceFault(d) => sim.device(d).inject_tick_overrun(),
    };
    let r = std::thread::scope(|s| {
        let mut h = None;
        let r = m.z_tilt_adjust(&mut |e| {
            let final_pass = matches!(e, ZTiltEvent::Probed { round, spread, .. }
                if *round >= 1 && *spread <= t.tolerance);
            match when {
                When::FinalPass if matches!(e, ZTiltEvent::Corrected { round: 1, .. }) => act(),
                When::BeforeRehoming if final_pass => act(),
                When::InApproach if final_pass && h.is_none() => {
                    h = Some(
                        m.clock()
                            .spawn_scoped(s, "inject", || {
                                for _ in 0..30_000 {
                                    let p = sim.toolhead();
                                    if (p[0] - nozzle.0).abs() < 0.01
                                        && (p[1] - nozzle.1).abs() < 0.01
                                        && p[2] < lift - 0.3
                                    {
                                        act();
                                        return;
                                    }
                                    m.clock().sleep(Duration::from_millis(1));
                                }
                                panic!("the re-homing approach never started");
                            })
                            .unwrap(),
                    );
                }
                _ => {}
            }
        });
        if let Some(h) = h {
            h.join().unwrap();
        }
        r
    });
    let low = probe.lock().unwrap().min_height;
    (r, low, m, sim)
}

/// Finding 1 of the slice b review, the regression: a coil that reads far
/// (or goes stale, errors, freezes, or loses its bus), an abort or a device
/// fault at the final probing pass, between it and the re-homing, or
/// during the re-homing's approach never takes the coil below the homed
/// approach floor of the shifted Z (before the fix the re-homing ran
/// unhomed and a far coil drove Z 256 mm down, through the bed). Every
/// failure leaves Z unhomed with the corrections that stay applied (or Z
/// homed with the corrections undone, for a failure inside the pass).
#[test]
fn no_path_after_a_correction_goes_below_the_homed_approach_floor() {
    use SimEddyProbeFault as F;
    let mut cases = Vec::new();
    for f in [
        F::Far,
        F::NoMetal,
        F::Silent,
        F::Bus,
        F::Amplitude,
        F::Stuck,
    ] {
        for w in [When::FinalPass, When::BeforeRehoming, When::InApproach] {
            cases.push((Inject::Coil(f), w));
        }
    }
    for w in [When::BeforeRehoming, When::InApproach] {
        cases.push((Inject::Abort, w));
        cases.push((Inject::DeviceFault(0), w));
        cases.push((Inject::DeviceFault(1), w));
    }
    for (inject, when) in cases {
        let (r, low, m, sim) = rehome_case(inject, when);
        let s = match &r {
            Ok(r) => format!("ok: {r:?}"),
            Err(e) => e.to_string(),
        };
        println!("{inject:?} at {when:?}: lowest coil gap {low:.3}: {s}");
        assert!(
            low >= COIL_FLOOR,
            "{inject:?} at {when:?}: coil down to {low:.3} mm: {s}"
        );
        match &r {
            Ok(_) => panic!("{inject:?} at {when:?} succeeded: {s}"),
            // A failed reading inside the pass is undone like any other
            // (a frozen coil reads level there and fails in the re-homing).
            Err(e) if s.contains("every correction of this run was undone") => {
                assert!(matches!(when, When::FinalPass), "{s}");
                assert!(matches!(e, MachineError::ZTilt(_)), "{e:?}");
                assert_eq!(m.homed(), [true, true, true]);
            }
            Err(_) => {
                assert!(!m.homed()[2], "{inject:?} at {when:?}: {s}");
                // "Z is no longer homed": a coil failure during the guarded
                // travel to a point faults the run (`eddy_guard.rs`).
                assert!(
                    s.contains("stay applied")
                        && (s.contains("Z is not homed") || s.contains("Z is no longer homed")),
                    "{inject:?} at {when:?}: {s}"
                );
            }
        }
        drop(m);
        sim.stop();
    }
}

/// Refusals before any motion on the eddy path: unhomed, a calibration
/// session open; without a calibration or with no chip at bring-up Z cannot
/// be homed, so the run is refused as unhomed (`bed_probe`'s own refusals
/// of those are slice a's `probe.rs` tests).
#[test]
fn refusals_before_motion() {
    let cfg = trident("refuse", |t| t);
    let (m, sim) = bring_up(&cfg, &tilted(TILT));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let before = sim.motor_steps();
    assert!(matches!(run(&m).0, Err(MachineError::NotHomed { .. })));
    assert_eq!(before, sim.motor_steps());
    m.home(&[]).unwrap();
    m.eddy_probe_calibrate_start().unwrap();
    let before = sim.motor_steps();
    let e = run(&m).0.unwrap_err().to_string();
    println!("{e}");
    assert!(e.contains("calibration session"), "{e}");
    assert_eq!(before, sim.motor_steps());
    m.eddy_probe_calibrate_abort();
    m.shutdown().unwrap();
    sim.stop();
    // Not calibrated.
    let mut raw = cfg.clone();
    let p = raw.eddy_probe.as_mut().unwrap();
    p.calibration = None;
    let (m, sim) = bring_up(&raw, &tilted(TILT));
    m.home(&[Axis::X, Axis::Y]).unwrap();
    assert!(m.home(&[Axis::Z]).is_err());
    let before = sim.motor_steps();
    let e = run(&m).0.unwrap_err();
    assert!(matches!(e, MachineError::NotHomed { .. }), "{e:?}");
    assert_eq!(before, sim.motor_steps());
    m.shutdown().unwrap();
    sim.stop();
}

/// `probing { scan-height }` is the eddy probe's travel and reading height
/// for every procedure, and the switch `lift` default (5) never leaks in:
/// on a flat bed (the coil gap is then its height over the bed at Z 0),
/// through a `probe.at`, a Z tilt and a mesh, every X/Y travel happens with
/// the coil at the scan height and, once there, the coil is never higher,
/// and while every motor stands still (the readings) never lower, within a
/// Z microstep. Run with
/// `scan-height 3` set, with it unset (the eddy default 3) and with 3.5.
#[test]
fn scan_height_is_the_eddy_travel_and_reading_height() {
    let line = "    scan-height 3 ";
    assert!(eddy_text().contains(line));
    for (name, edit, want) in [
        ("set", line, 3.0),
        ("unset", "    //", 3.0),
        ("3.5", "    scan-height 3.5 ", 3.5),
    ] {
        let cfg = trident(&format!("scan-{name}"), |t| t.replace(line, edit));
        assert_eq!(
            cfg.probing.height,
            kiseki_config::probing::ProbeHeight::ScanHeight(want),
            "{name}"
        );
        // The physical gap vs logical Z: the homing reference's few
        // microsteps (about 1 um), far below the 2 mm between 3 and 5.
        let tol = 0.01;
        let (m, sim) = up(&cfg, &tilted([0.0; 3]));
        // The flat bed: the coil gap at the homing point is Z.
        let h = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
        let off = cfg.probe_xy_offset();
        for (what, op) in [("probe-at", 0), ("z-tilt", 1), ("bed-mesh", 2)] {
            let stop = std::sync::atomic::AtomicBool::new(false);
            let track = std::thread::scope(|sc| {
                let hd = m
                    .clock()
                    .spawn_scoped(sc, "sampler", || {
                        let mut v = Vec::new();
                        for _ in 0..200_000 {
                            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                                break;
                            }
                            v.push((sim.toolhead(), sim.bed_gap().unwrap(), sim.motor_steps()));
                            m.clock().sleep(Duration::from_millis(1));
                        }
                        v
                    })
                    .unwrap();
                match op {
                    0 => {
                        m.probe_point(h.0 - off.0 + 60.0, h.1 - off.1 + 50.0)
                            .unwrap();
                    }
                    1 => {
                        run(&m).0.unwrap();
                    }
                    _ => {
                        m.bed_mesh_calibrate(&mut |_| {}).unwrap();
                    }
                }
                stop.store(true, std::sync::atomic::Ordering::SeqCst);
                hd.join().unwrap()
            });
            assert!(track.len() > 10, "{name} {what}");
            println!(
                "{name} {what}: {} samples, first {:?}, last {:?}, lowest gap {}",
                track.len(),
                track.first(),
                track.last(),
                track.iter().map(|t| t.1).fold(f64::INFINITY, f64::min)
            );
            // From where the coil first reaches the scan height (before it:
            // where the last procedure or homing left it; homing's retract
            // leaves it at 5 mm), it never goes higher.
            let at = track
                .iter()
                .position(|t| (t.1 - want).abs() <= tol)
                .unwrap_or_else(|| panic!("{name} {what}: never at the scan height"));
            let high = track[at..]
                .iter()
                .map(|t| t.1)
                .fold(f64::NEG_INFINITY, f64::max);
            println!("{name} {what}: highest coil gap {high:.4}");
            assert!(high <= want + tol, "{name} {what}: coil up to {high}");
            let mut travelled = 0;
            for w in track.windows(2) {
                let (a, b) = (w[0].0, w[1].0);
                if (a[0] - b[0]).abs() > 1e-6 || (a[1] - b[1]).abs() > 1e-6 {
                    travelled += 1;
                    assert!(
                        (w[1].1 - want).abs() <= tol,
                        "{name} {what}: X/Y travel with the coil at {} (scan-height {want}): {b:?}",
                        w[1].1
                    );
                }
            }
            assert!(travelled > 0, "{name} {what}: no travel seen");
            // The readings: every stretch with all motors standing still
            // for at least `STILL` samples (settle-ms 50 + dwell-ms 100 per
            // reading) after the coil first reached the scan height; the coil
            // is at the scan height there, within a Z microstep, never lower.
            const STILL: usize = 30;
            let us = 1.0 / spm(&cfg, Axis::Z);
            let mut runs = Vec::new();
            let mut start = at;
            for i in at + 1..=track.len() {
                if i == track.len() || track[i].2 != track[start].2 {
                    if i - start >= STILL {
                        runs.push((start, i - start, track[start].1));
                    }
                    start = i;
                }
            }
            println!(
                "{name} {what}: {} still stretches, lowest coil gap there {:.4}",
                runs.len(),
                runs.iter().map(|r| r.2).fold(f64::INFINITY, f64::min)
            );
            assert!(!runs.is_empty(), "{name} {what}: no reading seen");
            for &(i, n, g) in &runs {
                assert!(
                    g >= want - us - 1e-9,
                    "{name} {what}: coil at {g} (scan-height {want}) standing still for {n} samples from sample {i}"
                );
            }
        }
        assert_eq!(m.state(), State::Ready);
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// One reading-window depth per procedure, the same at load and at run time
/// (review finding of the scan-height branch): the fixture without the
/// Trident's `bed-mesh`, `calibrate { height 3.5 }`, `max-skew 1`,
/// `max-total-correction 1` and `scan-height 2.7`. Z tilt's own window
/// (its depth about 0.69 mm for this geometry: 1.19..2.81) accepts it, so
/// the config loads and Z tilt runs; `probe.at` reads with its own depth
/// (`max-correction` 1: 1.5..2.5) and refuses 2.7 at run time, before any
/// motion.
#[test]
fn z_tilt_and_probe_at_each_check_their_own_depth() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("machine-zte-own-depth");
    std::fs::create_dir_all(&dir).unwrap();
    let tri =
        std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl")).unwrap();
    let s = tri.find("\nbed-mesh {").unwrap() + 1;
    let e = s + tri[s..].find("\n}\n").unwrap() + 3;
    std::fs::write(
        dir.join("trident.kdl"),
        format!("{}{}", &tri[..s], &tri[e..]),
    )
    .unwrap();
    let t = eddy_text();
    let x = t
        .replace("../printers/trident-manta-ebb36.kdl", "trident.kdl")
        .replace("max-skew 2\n", "max-skew 1\n")
        .replace("max-total-correction 2\n", "max-total-correction 1\n")
        .replace("        height 5\n", "        height 3.5\n")
        .replace("    scan-height 3 ", "    scan-height 2.7 ");
    for w in [
        "trident.kdl",
        "max-skew 1\n",
        "max-total-correction 1\n",
        "height 3.5\n",
        "scan-height 2.7 ",
    ] {
        assert!(x.contains(w), "{w}: fixture changed");
    }
    let f = dir.join("printer.kdl");
    std::fs::write(&f, x).unwrap();
    let cfg =
        kiseki_machine::sim::with_model_calibration(PrinterConfig::load(&f, &opts()).unwrap());
    assert!(cfg.bed_mesh.is_none());
    let zt = cfg.z_tilt.clone().unwrap();
    let home = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
    let d = zt.probe_depth(home, cfg.probe_xy_offset());
    assert!(2.7 - d >= 0.5 && 2.7 + d <= 3.5, "Z tilt depth {d}");
    assert!(
        2.7 + zt.max_correction > 3.5,
        "probe-at depth fits: no test"
    );
    let (m, sim) = up(&cfg, &tilted([0.0; 3]));
    let rep = run(&m).0.unwrap();
    println!("{rep:?}");
    let h = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
    let before = sim.motor_steps();
    let e = m.probe_point(h.0, h.1 - 20.0).unwrap_err();
    println!("{e}");
    assert!(
        matches!(&e, MachineError::Probe(s)
            if s.contains("probing scan-height 2.7 (the eddy reading height)")
                && s.contains("(the probe-at depth)")
                && s.contains("must stay within 0.5..3.5 mm")),
        "{e}"
    );
    assert_eq!(before, sim.motor_steps(), "probe-at moved");
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

/// Eddy travel guard slice 3 (ksk-ipvt): the fixture at `scan-height 2`,
/// below the travel clearance's 3 (`max-skew 2` + 1), loads because the
/// guard's 2.5 % covers the 0.56 % that racking gives the bed.
fn low_scan(test: &str) -> PrinterConfig {
    let cfg = trident(test, |t| t.replace("scan-height 3 ", "scan-height 2 "));
    assert_eq!(cfg.probing.height.z(), 2.0);
    let t = cfg.z_tilt.as_ref().unwrap();
    assert!(cfg.probing.height.z() < t.max_skew.max(t.max_total_correction) + 1.0);
    assert!(t.racking_slope_pct() < cfg.probing.guard.slope_pct);
    cfg
}

/// The tilt of [`TILT`] scaled to need about 0.95 mm at a screw, near the
/// fixture's `max-correction` 1: the most one round may correct.
const TILT_NEAR_LIMIT: [f64; 3] = [0.0, 0.003125, -0.0025];

/// Slice 3: at the lowered scan-height Z tilt converges from a bed racked
/// near what one round may correct, the travel guard never stops (the
/// travel's ends are inside the reading window, so the coil stays at least
/// `scan-height - depth` over the bed, above the guard height), and the
/// nozzle never comes near the bed.
#[test]
fn a_scan_height_below_the_old_clearance_converges_with_the_nozzle_clear() {
    let cfg = low_scan("low-converge");
    let t = cfg.z_tilt.clone().unwrap();
    let (m, sim) = up(&cfg, &tilted(TILT_NEAR_LIMIT));
    sim.reset_min_nozzle_gap();
    let (r, ev) = run(&m);
    let r = r.unwrap();
    let low = sim.min_nozzle_gap();
    let first = ev
        .iter()
        .find_map(|e| match e {
            ZTiltEvent::Corrected {
                round: 1,
                corrections,
            } => Some(corrections.iter().map(|(_, d)| d.abs()).fold(0.0, f64::max)),
            _ => None,
        })
        .unwrap();
    println!(
        "{r:?}\nfirst round's largest correction {first:.3} mm, lowest nozzle gap {low:.3} mm"
    );
    assert!(first > 0.9 && first <= t.max_correction, "{first}");
    assert!(*r.spreads.last().unwrap() <= t.tolerance);
    assert!(r.rehome.is_some());
    assert_eq!(m.homed(), [true, true, true]);
    assert!(m.guard_stop().is_none(), "{:?}", m.guard_stop());
    // The nozzle stays above the reading window's floor less the slope over
    // the 20 mm offset (a few hundredths).
    assert!(low > 1.0, "lowest nozzle gap {low}");
    m.shutdown().unwrap();
    sim.stop();
}

/// Slice 3: a bed racked by hand far beyond what the config allows (1.5 %
/// rising toward the rear, the rear coil point 2.4 mm higher than the
/// homing point: more than the lowered scan-height 2, where the old
/// clearance would have been needed) but inside the guard's 2.5 %: the
/// travel to the rear point stops cleanly (a refusal, the machine Ready,
/// nothing corrected, the nozzle clear of the bed); the message says to
/// level by hand. Levelled, Z tilt converges from there.
#[test]
fn a_racking_beyond_the_config_stops_cleanly_and_z_tilt_converges_after_levelling() {
    let cfg = low_scan("low-beyond");
    let tilt = [0.0, 0.0, -0.015];
    let (m, sim) = up(&cfg, &tilted(tilt));
    sim.reset_min_nozzle_gap();
    let before = sim.motor_steps();
    let (r, ev) = run(&m);
    let low = sim.min_nozzle_gap();
    let e = r.unwrap_err();
    let s = e.to_string();
    let gs = m.guard_stop().unwrap();
    println!("{s}\n{gs:?}\nlowest nozzle gap {low:.3}");
    assert!(s.contains("travel stopped by the eddy travel guard"), "{s}");
    assert!(s.contains("Level the bed by hand first"), "{s}");
    assert_eq!(corrections(&ev), 0);
    assert_eq!(gs.travel, GuardedTravel::Travel);
    // Stopped on the way to the rear point (coil Y 260).
    assert!(
        gs.trigger_coil.1 > 100.0 && gs.trigger_coil.1 < 260.0,
        "{gs:?}"
    );
    assert_eq!(m.state(), State::Ready);
    assert!(low > 0.3, "lowest nozzle gap {low}");
    // The Z motors did not move against each other.
    let after = sim.motor_steps();
    assert_eq!(rel_steps(&before), rel_steps(&after));
    // Levelled by hand (motors released) to a bed Z tilt can correct; home
    // and run again.
    m.disable().unwrap();
    sim.set_bed_tilt(TILT_NEAR_LIMIT);
    m.enable().unwrap();
    m.home(&[]).unwrap();
    sim.reset_min_nozzle_gap();
    let (r, _) = run(&m);
    let r = r.unwrap();
    assert!(*r.spreads.last().unwrap() <= cfg.z_tilt.as_ref().unwrap().tolerance);
    assert!(sim.min_nozzle_gap() > 1.0, "{}", sim.min_nozzle_gap());
    m.shutdown().unwrap();
    sim.stop();
}

/// The Z motors' steps relative to the rear one (left, right).
fn rel_steps(v: &[i64]) -> [i64; 2] {
    [v[2] - v[3], v[4] - v[3]]
}

/// The bed tilt (`SimOptions::bed_tilt`, a larger gap a lower bed) at
/// `k` times the first-round tilt that raises the bed at `at` the most
/// above the bed at `home` with every screw's correction within
/// `max_correction`: a vertex of the allowed tilts, where two screws need
/// exactly `+-max_correction` (the bound of
/// `ZTiltConfig::correction_height`).
fn worst_tilt(cfg: &PrinterConfig, home: (f64, f64), at: (f64, f64), k: f64) -> [f64; 3] {
    let t = cfg.z_tilt.as_ref().unwrap();
    let pv: Vec<(f64, f64)> = t.pivots.iter().map(|p| (p.1, p.2)).collect();
    let c = t.pivot_centre();
    let a: Vec<(f64, f64)> = pv.iter().map(|p| (p.0 - c.0, p.1 - c.1)).collect();
    let m = t.max_correction;
    let mut best = (f64::NEG_INFINITY, (0.0, 0.0));
    for i in 0..a.len() {
        for j in i + 1..a.len() {
            let det = a[i].0 * a[j].1 - a[i].1 * a[j].0;
            for (si, sj) in [(m, m), (m, -m), (-m, m), (-m, -m)] {
                let g = (
                    (si * a[j].1 - sj * a[i].1) / det,
                    (a[i].0 * sj - a[j].0 * si) / det,
                );
                let ok = a
                    .iter()
                    .all(|q| (g.0 * q.0 + g.1 * q.1).abs() <= m * (1.0 + 1e-9));
                let rise = g.0 * (at.0 - home.0) + g.1 * (at.1 - home.1);
                if ok && rise > best.0 {
                    best = (rise, g);
                }
            }
        }
    }
    let g = best.1;
    [0.0, -g.0 * k, -g.1 * k]
}

/// Review finding 1 of ksk-ipvt: the toolhead waits at `scan-height` over
/// the last point while the Z motors move together (one move, unguarded), and
/// every correction leaves the bed level at its height over the pivots'
/// centre. With the pivots close together (centre X150 Y66.7) and Z homing
/// and the points in the far corner, that level can be 2.375 mm above the
/// homing point's with `max-correction 1` (4.75 with 2: the review's
/// layout, where `scan-height 2` put the nozzle 0.43 mm into the bed).
/// Config load refuses `scan-height 2` and names 3.38 with a 5.76 mm
/// calibration; there a first round at 97 % of the worst allowed tilt
/// converges with the nozzle clear of the bed by about the bound's
/// margin, nothing undone, no guard stop.
#[test]
fn the_correction_move_clears_the_bed_where_the_homing_point_is_far_from_the_pivots() {
    let corner = |scan: &'static str, cal: &'static str| {
        move |t: String| {
            t.replace("xy-position 150 100", "xy-position 290 290")
                .replace("scan-height 3 ", &format!("scan-height {scan} "))
                .replace("        height 5\n", &format!("        height {cal}\n"))
                .replace(
                    "pivot \"z-front-left\" -52.12 -32.11",
                    "pivot \"z-front-left\" 50 0",
                )
                .replace("pivot \"z-rear\" 150.66 344.10", "pivot \"z-rear\" 150 200")
                .replace(
                    "pivot \"z-front-right\" 351.20 -33.17",
                    "pivot \"z-front-right\" 250 0",
                )
                .replace(
                    "    point 10 40\n    point 150 240\n    point 290 40\n",
                    "    point 270 250\n    point 290 250\n    point 290 230\n",
                )
        }
    };
    // Refused at scan-height 2, naming the scan-height and calibration.
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("machine-zte-corner-2");
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("printer.kdl");
    std::fs::write(&f, corner("2", "5")(eddy_text())).unwrap();
    let mut o = opts();
    o.include_dirs.push(root().join("configs/sim"));
    let e = format!("{:?}", PrinterConfig::load(&f, &o).unwrap_err());
    assert!(e.contains("does not clear the correction move"), "{e}");
    assert!(
        e.contains("to at least 3.38 mm and `calibrate { height }` to at least 5.76 mm"),
        "{e}"
    );

    let cfg = trident("corner-338", corner("3.38", "5.76"));
    let t = cfg.z_tilt.clone().unwrap();
    let off = cfg.eddy_probe.as_ref().unwrap().offset;
    let home = (290.0, 290.0);
    let (h, at) = t.correction_height(home, off);
    assert_eq!(at, t.pivot_centre());
    assert!((h - 2.375).abs() < 1e-6, "{h}");
    let k = 0.97;
    let (m, sim) = up(&cfg, &tilted(worst_tilt(&cfg, home, at, k)));
    sim.reset_min_nozzle_gap();
    let (r, ev) = run(&m);
    let low = sim.min_nozzle_gap();
    println!("{r:?}\nlowest nozzle gap {low:.3} mm");
    let r = r.unwrap();
    let first = ev
        .iter()
        .find_map(|e| match e {
            ZTiltEvent::Corrected {
                round: 1,
                corrections,
            } => Some(corrections.iter().map(|(_, d)| d.abs()).fold(0.0, f64::max)),
            _ => None,
        })
        .unwrap();
    // At the allowed limit: the first round needs about 0.97 at a screw.
    assert!(first > 0.95 && first <= t.max_correction, "{first}");
    assert!(*r.spreads.last().unwrap() <= t.tolerance);
    assert!(r.rehome.is_some());
    assert_eq!(m.homed(), [true, true, true]);
    assert!(m.guard_stop().is_none(), "{:?}", m.guard_stop());
    // The bed under the parked nozzle rose to the level of the pivots'
    // centre, 0.97 x 2.375 = 2.30 mm: the nozzle stays about 3.38 - 2.30
    // = 1.08 mm clear, the bound's 1 mm margin plus the 3 %.
    let expect = 3.38 - k * h;
    assert!(low > 1.0, "lowest nozzle gap {low}");
    assert!(
        (low - expect).abs() < 0.1,
        "lowest nozzle gap {low}, expected {expect}"
    );
    m.shutdown().unwrap();
    sim.stop();
}
