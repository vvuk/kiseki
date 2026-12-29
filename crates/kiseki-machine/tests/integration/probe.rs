// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Measuring the bed at a point (`Machine::probe_point`, `probe.at`) with
//! both probe kinds on the simulator, in virtual time
//! (`docs/host-architecture.md` "Probe at a
//! point"): the switch probe on the Voron Trident and the eddy probe on the
//! Ender 3 fixture give the same bed-surface Z for the same bed relative to
//! their homing points; the eddy probe's value, its refusals before motion,
//! its failures after travel, abort mid-reading, and the toolhead never
//! below the scan height.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use common::*;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{BedSurface, SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::SimEddyProbeFault;
use std::time::Duration;

fn text(name: &str) -> String {
    std::fs::read_to_string(root().join("configs/printers").join(name)).unwrap()
}

fn ender(test: &str, edit: impl Fn(String) -> String) -> PrinterConfig {
    config_text(
        &format!("probe-{test}"),
        &edit(text("ender3-skr-mini-test-fixture.kdl")),
    )
}

/// A planar tilt (gap = t0 + t1 x + t2 y; a larger gap is a lower bed).
const TILT: [f64; 3] = [0.0, 0.002, -0.003];

fn so(start: [f64; 3], tilt: [f64; 3], surface: BedSurface) -> SimOptions {
    SimOptions {
        bed_tilt: tilt,
        bed_surface: surface,
        ..sim_opts(start)
    }
}

fn gap(o: &SimOptions, x: f64, y: f64) -> f64 {
    o.bed_tilt[0] + o.bed_tilt[1] * x + o.bed_tilt[2] * y + o.bed_surface.gap(x, y)
}

/// The bed surface Z the proposal defines at bed X/Y `p`, with the homing
/// reading taken at bed X/Y `reference`: + = the bed higher there.
fn expected(o: &SimOptions, p: (f64, f64), reference: (f64, f64)) -> f64 {
    -(gap(o, p.0, p.1) - gap(o, reference.0, reference.1))
}

/// The bed X/Y Z homing measured: the switch probe at the nozzle's
/// `xy-position` plus `probe-offset`, the eddy coil at `xy-position` (the
/// coil's position, `docs/config.md`).
fn homed_bed_point(cfg: &PrinterConfig) -> (f64, f64) {
    let z = cfg.axis(Axis::Z);
    let h = z.homing.clone().unwrap().xy.unwrap();
    if z.eddy_probe.is_some() {
        h
    } else {
        let off = cfg.probe_xy_offset();
        (h.0 + off.0, h.1 + off.1)
    }
}

fn zus(cfg: &PrinterConfig) -> f64 {
    1.0 / spm(cfg, Axis::Z)
}

/// Same bed, same displacements from each printer's homing point: the
/// switch probe (Trident) and the eddy probe (Ender) agree with the
/// injected bed and with each other, sign included.
#[test]
fn switch_and_eddy_give_the_same_bed_height() {
    let d = [(60.0, -50.0), (-60.0, 50.0), (0.0, 0.0), (40.0, 30.0)];
    let mut res: Vec<Vec<f64>> = Vec::new();
    for kind in [ProbeKind::Switch, ProbeKind::Eddy] {
        let (cfg, start) = match kind {
            ProbeKind::Switch => (
                config_text("probe-agree-switch", &text("trident-manta-ebb36.kdl")),
                [150.0, 150.0, 30.0],
            ),
            ProbeKind::Eddy | ProbeKind::LoadCell | ProbeKind::Tap => {
                (ender("agree-eddy", |t| t), [30.0, 25.0, 12.0])
            }
        };
        let o = so(start, TILT, BedSurface::default());
        let (m, sim) = bring_up(&cfg, &o);
        m.home(&[]).unwrap();
        let h = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
        let off = cfg.probe_xy_offset();
        let reference = homed_bed_point(&cfg);
        // Switch: the trigger quantization of homing and of the descents
        // (as the mesh's physical-zero bound).
        let tol = match kind {
            ProbeKind::Switch => 3.0 * zus(&cfg),
            ProbeKind::Eddy | ProbeKind::LoadCell | ProbeKind::Tap => 0.01,
        };
        let mut zs = Vec::new();
        for &(dx, dy) in &d {
            let (x, y) = (h.0 + dx, h.1 + dy);
            let p = m.probe_point(x, y).unwrap();
            println!("{kind}: {p:?}");
            assert_eq!(p.kind, kind);
            assert_eq!(p.nozzle, (x, y));
            assert_eq!(p.probe, (x + off.0, y + off.1));
            let want = expected(&o, p.probe, reference);
            assert!(
                (p.z - want).abs() <= tol,
                "{kind} at X{x} Y{y}: z {} want {want}",
                p.z
            );
            assert!(p.samples.len() == cfg.probing.samples as usize);
            zs.push(p.z);
        }
        assert_eq!(m.state(), State::Ready);
        res.push(zs);
        m.shutdown().unwrap();
        sim.stop();
    }
    // The shared meaning: same z for the same displacement (+0.27 where
    // the bed is higher, -0.27 where it is lower).
    assert!(res[0][0] < -0.2 && res[0][1] > 0.2, "{res:?}");
    for (a, b) in res[0].iter().zip(&res[1]) {
        assert!((a - b).abs() <= 0.012, "{res:?}");
    }
}

/// The switch probe at a Z homing `position` other than 0 (the Trident
/// with `position 0.8` and `-0.4`, `lift 6` for its racking check): `z`
/// is the bed surface Z (trigger minus `position`), so it is 0 at the
/// homing point and follows the injected bed elsewhere; Z tilt converges
/// on it and the mesh afterwards is flat. Dropping or doubling the
/// `- position` fails the first assertion by 0.8 or 0.4 mm.
#[test]
fn switch_probe_at_a_nonzero_homing_position() {
    for pos in ["0.8", "-0.4"] {
        let t = text("trident-manta-ebb36.kdl");
        let edited = t
            .replace(
                "        position -0.2\n",
                &format!("        position {pos}\n"),
            )
            .replacen("    lift 5 ", "    lift 6 ", 1);
        assert_eq!(edited.matches(&format!("position {pos}\n")).count(), 1);
        assert!(edited.contains("    lift 6 "));
        let cfg = config_text(&format!("probe-pos-{pos}"), &edited);
        let trig = cfg.axis(Axis::Z).homing.clone().unwrap().position;
        assert_eq!(trig, pos.parse::<f64>().unwrap());
        let o = so(
            [150.0, 150.0, 50.0],
            [0.0, 0.004, -0.003],
            BedSurface::default(),
        );
        let (m, sim) = bring_up(&cfg, &o);
        m.home(&[]).unwrap();
        let h = cfg.axis(Axis::Z).homing.clone().unwrap().xy.unwrap();
        let reference = homed_bed_point(&cfg);
        let tol = 3.0 * zus(&cfg);
        for (x, y) in [(60.0, 200.0), (240.0, 40.0), h] {
            let p = m.probe_point(x, y).unwrap();
            let want = expected(&o, p.probe, reference);
            println!("position {pos}: X{x} Y{y}: z {} want {want}", p.z);
            assert!(
                (p.z - want).abs() <= tol,
                "position {pos}: z {} want {want}",
                p.z
            );
        }
        // Z tilt on the same bed: converges, the bed level afterwards.
        let r = m.z_tilt_adjust(&mut |_| {}).unwrap();
        let zt = cfg.z_tilt.clone().unwrap();
        println!("position {pos}: {:?}", r.spreads);
        assert!(*r.spreads.last().unwrap() <= zt.tolerance, "{r:?}");
        for (x, y) in [(60.0, 200.0), (240.0, 40.0), h] {
            let p = m.probe_point(x, y).unwrap();
            assert!(
                p.z.abs() <= zt.tolerance,
                "position {pos}: after Z tilt z {}",
                p.z
            );
        }
        // The mesh afterwards: flat.
        let mesh = m.bed_mesh_calibrate(&mut |_| {}).unwrap();
        println!("position {pos}: mesh {:?}", mesh.stats);
        assert!(mesh.stats.range <= zt.tolerance, "{:?}", mesh.stats);
        assert_eq!(m.state(), State::Ready);
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// The eddy probe with an offset coil, over a non-planar bed: the value is
/// the bed surface Z under the coil; the toolhead goes up to the scan
/// height first and never below it; Z does not move during the readings.
#[test]
fn eddy_probe_point_value_and_never_below_the_lift() {
    let cfg = ender("eddy-value", |t| {
        t.replace("offset x=0 y=0 ", "offset x=0 y=20 ")
    });
    let s = BedSurface {
        centre: (117.5, 117.5),
        radius: 117.5,
        bowl: 0.3,
        twist: 0.1,
        bumps: 0.03,
        bump_count: 6,
        bump_width: 117.5 / 4.0,
        bump_seed: 7,
    };
    let o = so([30.0, 25.0, 12.0], TILT, s);
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    let reference = homed_bed_point(&cfg);
    assert_eq!(reference, (117.5, 117.5));
    let lift = cfg.probing.height.z();
    let us = zus(&cfg);
    for (x, y) in [(40.0, 30.0), (190.0, 180.0), (117.5, 117.5)] {
        // Motor-frame Z minus physical Z at rest (the frame homing set).
        let i = cfg
            .steppers
            .iter()
            .position(|s| crate::common::role_moves(s.drives, Axis::Z))
            .unwrap();
        let c = m.position().motors[i].mm - sim.toolhead()[2];
        let z_before = sim.toolhead()[2] + c;
        let stop = std::sync::atomic::AtomicBool::new(false);
        let (p, track) = std::thread::scope(|sc| {
            let hd = m
                .clock()
                .spawn_scoped(sc, "sampler", || {
                    let mut v = Vec::new();
                    for _ in 0..5000 {
                        if stop.load(std::sync::atomic::Ordering::SeqCst) {
                            break;
                        }
                        v.push(sim.toolhead());
                        m.clock().sleep(Duration::from_millis(1));
                    }
                    v
                })
                .unwrap();
            let p = m.probe_point(x, y);
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            (p, hd.join().unwrap())
        });
        let p = p.unwrap();
        println!("{p:?}");
        assert_eq!(p.kind, ProbeKind::Eddy);
        assert_eq!(p.probe, (x, y + 20.0));
        let want = expected(&o, p.probe, reference);
        assert!((p.z - want).abs() <= 0.01, "z {} want {want}", p.z);
        // Never below the lift (nor below where it started, if lower);
        // ends at the lift.
        let low = track.iter().map(|t| t[2] + c).fold(f64::INFINITY, f64::min);
        assert!(low >= lift.min(z_before) - us, "lowest Z {low}");
        assert!((sim.toolhead()[2] + c - lift).abs() <= us);
        // X/Y moved only at the lift height.
        let first_xy = track.first().unwrap();
        for t in &track {
            if (t[0] - first_xy[0]).abs() > 1e-6 || (t[1] - first_xy[1]).abs() > 1e-6 {
                assert!((t[2] + c - lift).abs() <= us, "travel low: {t:?}");
            }
        }
    }
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

/// Z homing with `xy-position` moves X/Y there (switch and sensorless
/// path alike, `move_to_homing_xy`), so an open eddy calibration session
/// refuses it before any motion, as any X/Y-moving operation
/// (ksk-cibe delta review D1). Ender fixture with Z on its switch and the
/// probe's calibration point away from the Z homing point.
#[test]
fn z_homing_at_xy_position_is_refused_while_a_calibration_session_is_open() {
    let cfg = ender("session-home-z", |mut t| {
        // `probing` and `bed-mesh` want the eddy probe as the Z endstop.
        for block in ["\nprobing {", "\nbed-mesh {"] {
            let i = t.find(block).unwrap();
            let j = i + t[i..].find("\n}\n").unwrap() + 2;
            t.replace_range(i..j, "");
        }
        t.replace(
            "endstop eddy-probe=\"eddy\"",
            "endstop \"main:Z-STOP\" trigger=\"high\"",
        )
        .replace(
            "    offset x=0 y=0 ",
            "    calibration-xy 60 60\n    offset x=0 y=0 ",
        )
    });
    assert!(cfg.axis(Axis::Z).eddy_probe.is_none());
    assert_eq!(
        cfg.axis(Axis::Z).homing.as_ref().unwrap().xy,
        Some((117.5, 117.5))
    );
    let (m, sim) = bring_up(
        &cfg,
        &so([30.0, 25.0, 12.0], [0.0; 3], BedSurface::default()),
    );
    m.home(&[Axis::X, Axis::Y]).unwrap();
    m.eddy_probe_calibrate_start().unwrap();
    let before = sim.motor_steps();
    let e = m.home(&[Axis::Z]).unwrap_err();
    assert!(
        matches!(&e, MachineError::Refused(s) if s.contains("calibration session is open")),
        "{e}"
    );
    assert_no_motion(&sim, &before, "session");
    m.eddy_probe_calibrate_abort();
    // Without the session Z homes (at the homing point).
    m.home(&[Axis::Z]).unwrap();
    let th = sim.toolhead();
    assert!(
        (th[0] - 117.5).abs() < 0.1 && (th[1] - 117.5).abs() < 0.1,
        "{th:?}"
    );
    m.shutdown().unwrap();
    sim.stop();
}

fn assert_no_motion(sim: &SimPrinter, before: &[i64], what: &str) {
    assert_eq!(sim.motor_steps(), before, "{what}: moved");
}

/// Every refusal that needs no motion comes before any: not homed, not
/// calibrated, not working, calibration session open.
#[test]
fn eddy_probe_point_refusals_before_motion() {
    // Not homed.
    let cfg = ender("refuse-unhomed", |t| t);
    let (m, sim) = bring_up(
        &cfg,
        &so([30.0, 25.0, 12.0], [0.0; 3], BedSurface::default()),
    );
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let before = sim.motor_steps();
    let e = m.probe_point(100.0, 100.0).unwrap_err();
    assert!(matches!(e, MachineError::NotHomed { .. }), "{e}");
    assert_no_motion(&sim, &before, "unhomed");
    // A calibration session open (also refuses any X/Y move).
    m.home(&[]).unwrap();
    m.eddy_probe_calibrate_start().unwrap();
    let before = sim.motor_steps();
    let e = m.probe_point(100.0, 100.0).unwrap_err();
    assert!(
        matches!(&e, MachineError::Refused(s) if s.contains("calibration session is open")),
        "{e}"
    );
    assert_no_motion(&sim, &before, "session");
    m.eddy_probe_calibrate_abort();
    m.shutdown().unwrap();
    sim.stop();

    // Not calibrated (Z can not be homed without a calibration, so this
    // refusal is the first one met).
    let mut cfg = ender("refuse-uncal", |t| t);
    let _ = std::fs::remove_file(&cfg.saved_data);
    let p = cfg.eddy_probe.as_mut().unwrap();
    p.calibration = None;
    let (m, sim) = bring_up(
        &cfg,
        &so([30.0, 25.0, 12.0], [0.0; 3], BedSurface::default()),
    );
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let before = sim.motor_steps();
    let e = m.probe_point(100.0, 100.0).unwrap_err();
    assert!(
        matches!(&e, MachineError::Probe(s) if s.contains("not calibrated")),
        "{e}"
    );
    assert_no_motion(&sim, &before, "uncalibrated");
    m.shutdown().unwrap();
    sim.stop();

    // Not working (no chip at bring-up).
    let cfg = ender("refuse-missing", |t| t);
    let o = so([30.0, 25.0, 12.0], [0.0; 3], BedSurface::default());
    let (sim, links) = SimPrinter::spawn(&cfg, &o).unwrap();
    sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Missing;
    let m = Machine::start(cfg.clone(), links, MachineOptions::default()).unwrap();
    m.enable().unwrap();
    m.home(&[Axis::X, Axis::Y]).unwrap();
    let before = sim.motor_steps();
    let e = m.probe_point(100.0, 100.0).unwrap_err();
    assert!(
        matches!(&e, MachineError::Probe(s) if s.contains("not working")),
        "{e}"
    );
    assert_no_motion(&sim, &before, "missing");
    m.shutdown().unwrap();
    sim.stop();
}

/// The reading window (`kiseki_config::probing::eddy_window_problem`,
/// the rule config load applies with a mesh): a scan height too low to keep 0.5 mm off a bed
/// up to the probe-at depth higher, or too high for a bed that much lower
/// to read inside the calibration, is refused before any motion. (Config
/// load refuses both configs; this builds them in code.)
#[test]
fn eddy_probe_point_refuses_a_lift_outside_the_reading_window() {
    for (lift, why) in [(1.4, "low"), (4.5, "top"), (5.0, "top")] {
        let mut cfg = ender(&format!("window-{why}-{lift}"), |t| t);
        // The fixture's depth: the bed mesh's max-range 1; window 1.5..4.
        assert_eq!(cfg.bed_mesh.as_ref().unwrap().max_range, 1.0);
        cfg.probing.height = kiseki_config::probing::ProbeHeight::ScanHeight(lift);
        let (m, sim) = bring_up(
            &cfg,
            &so([30.0, 25.0, 12.0], [0.0; 3], BedSurface::default()),
        );
        m.home(&[]).unwrap();
        let before = sim.motor_steps();
        let e = m.probe_point(100.0, 100.0).unwrap_err();
        assert!(
            matches!(&e, MachineError::Probe(s) if s.contains("must stay within 0.5..5 mm")),
            "{lift}: {e}"
        );
        assert_no_motion(&sim, &before, why);
        assert_eq!(m.state(), State::Ready);
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// An eddy printer with neither `bed-mesh` nor `z-tilt` loads whatever its
/// `scan-height` (nothing checks it at load); `probe.at` refuses one outside
/// the reading window (depth 1 mm: 1.5..4 with `calibrate { height 5 }`) at
/// run time, before any motion: no motor step.
#[test]
fn eddy_without_mesh_or_z_tilt_loads_and_probe_at_refuses_before_motion() {
    for (scan, ok) in [("4.5", false), ("1.4", false), ("2.5", true)] {
        let cfg = ender(&format!("no-mesh-{scan}"), |t| {
            let start = t.find("bed-mesh {").unwrap();
            let end = start + t[start..].find("\n}\n").unwrap() + 3;
            let out = format!("{}{}", &t[..start], &t[end..])
                .replace("    scan-height 2.5 ", &format!("    scan-height {scan} "));
            assert!(out.contains(&format!("scan-height {scan} ")));
            out
        });
        assert!(cfg.bed_mesh.is_none() && cfg.z_tilt.is_none());
        let (m, sim) = bring_up(
            &cfg,
            &so([30.0, 25.0, 12.0], [0.0; 3], BedSurface::default()),
        );
        m.home(&[]).unwrap();
        let before = sim.motor_steps();
        let r = m.probe_point(100.0, 100.0);
        if ok {
            r.unwrap();
        } else {
            let e = r.unwrap_err();
            assert!(
                matches!(&e, MachineError::Probe(s)
                    if s.contains(&format!("probing scan-height {scan} (the eddy reading height)"))
                        && s.contains("must stay within 0.5..5 mm")),
                "{scan}: {e}"
            );
            assert_no_motion(&sim, &before, scan);
        }
        assert_eq!(m.state(), State::Ready);
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// Failures met at the point (after travel): far, reading errors, a stale
/// stream, a bed so far below that the reading is above the calibrated
/// range. (Below the range needs the coil within the calibration's lowest
/// heights, about touching the bed: not reachable without a descent.) Each is a refusal naming the
/// point and the coil, the machine stays Ready, the toolhead at the lift.
#[test]
fn eddy_probe_point_failures_at_the_point() {
    // A long settle: the faults are injected inside it, after the guarded
    // travel (and its trigger's settle) has ended.
    let cfg = ender("fail", |t| t.replace("settle-ms 50", "settle-ms 500"));
    assert_eq!(cfg.probing.settle_ms, 500.0);
    let (m, sim) = bring_up(
        &cfg,
        &so([30.0, 25.0, 12.0], [0.0; 3], BedSurface::default()),
    );
    m.home(&[]).unwrap();
    let lift = cfg.probing.height.z();
    let us = zus(&cfg);
    let cases: [(SimEddyProbeFault, &str); 3] = [
        (SimEddyProbeFault::Far, "reads far"),
        (SimEddyProbeFault::Bus, ""),
        (SimEddyProbeFault::Silent, "no eddy probe sample"),
    ];
    for (k, (fault, why)) in cases.into_iter().enumerate() {
        let (x, y) = (60.0 + 30.0 * k as f64, 80.0);
        // At the point: injected 250 ms after the guarded travel arrived
        // (its trigger is disarmed 50 ms after the planned end; the 500 ms
        // `settle-ms` before the first reading has begun). Injected
        // before the travel an erroring or silent coil stops the travel and
        // faults the machine (`eddy_guard.rs`).
        let e = std::thread::scope(|s| {
            let h = m
                .clock()
                .spawn_scoped(s, "probe", || m.probe_point(x, y))
                .unwrap();
            let mut arrived = false;
            for _ in 0..5000 {
                let t = sim.toolhead();
                if (t[0] - x).abs() < 0.01 && (t[1] - y).abs() < 0.01 {
                    arrived = true;
                    break;
                }
                m.clock().sleep(Duration::from_millis(1));
            }
            assert!(arrived, "{fault:?}: never arrived");
            m.clock().sleep(Duration::from_millis(250));
            sim.eddy_probe().unwrap().lock().unwrap().fault = fault;
            h.join().unwrap()
        })
        .unwrap_err();
        println!("{fault:?}: {e}");
        let s = e.to_string();
        assert!(matches!(e, MachineError::Probe(_)), "{e:?}");
        assert!(
            s.starts_with(&format!("probing at X{x} Y{y} (eddy probe at X{x} Y{y}): ")),
            "{s}"
        );
        assert!(s.contains(why), "{fault:?}: {s}");
        assert_eq!(m.state(), State::Ready, "{fault:?}");
        let p = m.position().toolhead;
        assert_eq!((p[0], p[1]), (Some(x), Some(y)), "{fault:?}: travelled");
        assert!((p[2].unwrap() - lift).abs() <= us, "{fault:?}: {p:?}");
        assert!(!s.contains("moved back"), "{s}");
        sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::None;
        // The next point's guarded travel arms only on a fresh error-free
        // sample: give the probe a few sample periods after the fault
        // (otherwise the outcome depends on the sampling phase, which any
        // change of host traffic shifts).
        m.clock().sleep(Duration::from_millis(50));
    }
    // Readings work again.
    m.probe_point(100.0, 100.0).unwrap();
    // A bed far below the reading height at one side: above the calibrated
    // range (calibrate height 5, lift 2.5: 3 mm lower there).
    sim.set_bed_tilt([-0.03 * 117.5, 0.03, 0.0]);
    let e = m.probe_point(215.0, 117.5).unwrap_err();
    println!("{e}");
    assert!(
        matches!(&e, MachineError::Probe(s) if s.contains("above the calibrated range")),
        "{e}"
    );
    assert_eq!(m.state(), State::Ready);
    m.shutdown().unwrap();
    sim.stop();
}

/// `Machine::abort` during a reading: the fault path, as homing.
#[test]
fn eddy_probe_point_abort_mid_reading() {
    let cfg0 = ender("abort", |t| t.replace("dwell-ms 100 ", "dwell-ms 2000 "));
    assert_eq!(cfg0.probing.dwell_ms, 2000.0);
    let (m, sim) = bring_up(
        &cfg0,
        &so([30.0, 25.0, 12.0], [0.0; 3], BedSurface::default()),
    );
    m.home(&[]).unwrap();
    let i = cfg0
        .steppers
        .iter()
        .position(|s| crate::common::role_moves(s.drives, Axis::Z))
        .unwrap();
    let c = m.position().motors[i].mm - sim.toolhead()[2];
    let (lift, us) = (cfg0.probing.height.z(), zus(&cfg0));
    // The toolhead is at the homing point: Z down to the lift (about
    // 0.3 s), settle 50 ms, then two readings of 2 s; abort 1.5 s in.
    // Proof it lands inside the first reading: the motors stand still at
    // the lift from 1.0 s to the abort (the Z move and the settle are
    // over) and the measurement has not returned.
    let returned = std::sync::atomic::AtomicBool::new(false);
    let (r, still, z_at, done) = std::thread::scope(|s| {
        let h = m
            .clock()
            .spawn_scoped(s, "probe", || {
                let r = m.probe_point(117.5, 117.5);
                returned.store(true, std::sync::atomic::Ordering::SeqCst);
                r
            })
            .unwrap();
        m.clock().sleep(Duration::from_millis(1000));
        let steps = sim.motor_steps();
        m.clock().sleep(Duration::from_millis(500));
        let still = sim.motor_steps() == steps;
        let z_at = sim.toolhead()[2] + c;
        let done = returned.load(std::sync::atomic::Ordering::SeqCst);
        m.abort();
        (h.join().unwrap(), still, z_at, done)
    });
    println!("{r:?}");
    assert!(still && !done, "abort not during a reading");
    assert!((z_at - lift).abs() <= us, "Z {z_at} at the abort");
    assert!(
        matches!(&r, Err(MachineError::Faulted(s)) if s.contains("probe: aborted")),
        "{r:?}"
    );
    assert!(matches!(m.state(), State::Faulted(_)), "{:?}", m.state());
    let _ = m.shutdown();
    sim.stop();
}

fn last(m: &Machine) -> Option<PointProbe> {
    m.status().last_probe
}

/// The Ender 3 fixture with its coil 20 mm behind the nozzle.
fn ender_offset(test: &str) -> PrinterConfig {
    ender(test, |t| {
        let e = t.replace("offset x=0 y=0 ", "offset x=0 y=20 ");
        assert_ne!(e, t);
        e
    })
}

/// `Status::last_probe` is the last single measurement, and only while Z
/// keeps the reference it was made in.
#[test]
fn the_last_probe_goes_with_the_z_reference() {
    let cfg = ender("last", |t| t);
    let o = so([30.0, 25.0, 12.0], TILT, BedSurface::default());
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    assert!(last(&m).is_none());
    let z = cfg
        .steppers
        .iter()
        .find(|s| s.name.contains('z'))
        .unwrap()
        .name
        .clone();
    let probe = |what: &str| {
        let p = m
            .probe_point(100.0, 90.0)
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        let l = last(&m).unwrap_or_else(|| panic!("{what}: no last"));
        assert_eq!((l.probe, l.z, l.spread), (p.probe, p.z, p.spread), "{what}");
    };
    // What leaves Z's reference alone leaves it.
    probe("first");
    m.home(&[Axis::X]).unwrap();
    m.home(&[Axis::Y]).unwrap();
    assert!(last(&m).is_some(), "X and Y homing");
    m.force_move([Some(1.0), None, None], None).unwrap();
    assert!(last(&m).is_some(), "force move of X");
    m.home(&[Axis::X]).unwrap();
    // What replaces or loses it.
    m.home(&[Axis::Z]).unwrap();
    assert!(last(&m).is_none(), "Z homing");
    probe("before force move");
    m.force_move([None, None, Some(1.0)], None).unwrap();
    assert!(last(&m).is_none(), "force move of Z");
    m.home(&[]).unwrap();
    assert!(last(&m).is_none(), "homed after the force move");
    probe("before the single motor");
    m.force_move_stepper(&z, 1.0, None).unwrap();
    assert!(last(&m).is_none(), "one Z motor");
    m.home(&[]).unwrap();
    probe("before a Z motor's driver");
    let x = cfg.steppers.iter().find(|s| s.name.contains('x')).unwrap();
    m.set_tmc_field(&x.name, TmcField::Toff, 0).unwrap();
    m.set_tmc_field(&x.name, TmcField::Toff, 3).unwrap();
    assert!(last(&m).is_some(), "the X motor powered again");
    m.set_tmc_field(&z, TmcField::Toff, 0).unwrap();
    m.set_tmc_field(&z, TmcField::Toff, 3).unwrap();
    assert!(last(&m).is_none(), "the Z motor powered again");
    m.home(&[]).unwrap();
    probe("before a calibration session");
    m.eddy_probe_calibrate_start().unwrap();
    assert!(last(&m).is_none(), "calibration session");
    m.eddy_probe_calibrate_abort();
    m.home(&[]).unwrap();
    probe("before motors off");
    m.disable().unwrap();
    assert!(last(&m).is_none(), "motors off");
    m.enable().unwrap();
    assert!(last(&m).is_none(), "motors on");
    m.home(&[]).unwrap();
    probe("before a fault");
    m.halt("test");
    assert!(last(&m).is_none(), "fault");
    m.recover().unwrap();
    assert!(last(&m).is_none(), "recover");
    let _ = m.shutdown();
    sim.stop();
}

/// Every probe that fails, also one refused before it moves, leaves none.
#[test]
fn a_failed_probe_leaves_no_last() {
    let cfg = ender("last-failed", |t| t);
    let o = so([30.0, 25.0, 12.0], [0.0; 3], BedSurface::default());
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    let at = |x, method| ProbeRequest {
        x: Some(x),
        y: Some(100.0),
        method,
    };
    for (what, bad, why) in [
        ("outside", at(1000.0, None), "1000"),
        ("tap", at(100.0, Some(ProbeMethod::Tap)), "`tap` block"),
    ] {
        m.probe(&at(100.0, Some(ProbeMethod::Scan))).unwrap();
        assert!(last(&m).is_some());
        let before = sim.motor_steps();
        let e = m.probe(&bad).unwrap_err().to_string();
        assert!(e.contains(why), "{what}: {e}");
        assert_no_motion(&sim, &before, what);
        assert!(last(&m).is_none(), "{what}");
    }
    // One that fails at the point.
    m.probe(&at(100.0, None)).unwrap();
    sim.eddy_probe().unwrap().lock().unwrap().fault = SimEddyProbeFault::Missing;
    m.probe(&at(110.0, None)).unwrap_err();
    assert!(last(&m).is_none(), "failed reading");
    let _ = m.shutdown();
    sim.stop();
}

/// The points of a bed mesh and of a Z tilt are not the last probe, and
/// Z tilt's homing drops it. The switch probe refuses `METHOD=scan`.
#[test]
fn mesh_and_tilt_points_are_not_the_last_probe() {
    let cfg = config_text("probe-last-switch", &text("trident-manta-ebb36.kdl"));
    let o = so(
        [150.0, 150.0, 30.0],
        [0.0, 0.0005, 0.0],
        BedSurface::default(),
    );
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    m.bed_mesh_calibrate(&mut |_| {}).unwrap();
    assert!(last(&m).is_none(), "a mesh sets none");
    let p = m.probe_point(100.0, 100.0).unwrap();
    m.bed_mesh_calibrate(&mut |_| {}).unwrap();
    let l = last(&m).expect("a mesh keeps it");
    assert_eq!((l.probe, l.z), (p.probe, p.z));
    m.z_tilt_adjust(&mut |_| {}).unwrap();
    assert!(last(&m).is_none(), "Z tilt homes Z again");
    let before = sim.motor_steps();
    let e = m
        .probe(&ProbeRequest {
            method: Some(ProbeMethod::Scan),
            ..Default::default()
        })
        .unwrap_err()
        .to_string();
    assert!(e.contains("needs an eddy probe"), "{e}");
    assert_no_motion(&sim, &before, "scan with a switch");
    m.shutdown().unwrap();
    sim.stop();
}

fn end_xy(m: &Machine) -> (f64, f64) {
    let t = m.position().toolhead;
    (t[0].unwrap(), t[1].unwrap())
}

/// A repeated probe measures the same bed: an axis left out goes back to
/// where it stood, at the travel height, and a given one stays where it was
/// sent. With the eddy probe and with a switch, both offset in X and Y.
#[test]
fn a_repeated_probe_measures_the_same_point() {
    let ender = ender("repeat", |t| {
        let e = t.replace("offset x=0 y=0 ", "offset x=10 y=20 ");
        assert_ne!(e, t);
        e
    });
    let t = text("trident-manta-ebb36.kdl");
    let e = t.replace("probe-offset x=0 y=0", "probe-offset x=10 y=20");
    assert_ne!(e, t);
    let trident = config_text("probe-repeat-switch", &e);
    // Each with its travel height, the config's `scan-height` or `lift`.
    for (cfg, start, travel) in [
        (ender, [30.0, 25.0, 12.0], 2.5),
        (trident, [150.0, 150.0, 30.0], 5.0),
    ] {
        let (m, sim) = bring_up(&cfg, &so(start, TILT, BedSurface::default()));
        m.home(&[]).unwrap();
        for (x, y, bed, end) in [
            (None, None, (100.0, 90.0), (100.0, 90.0)),
            (Some(60.0), None, (70.0, 90.0), (60.0, 90.0)),
            (None, Some(50.0), (100.0, 70.0), (100.0, 50.0)),
        ] {
            m.move_to([Some(100.0), Some(90.0), Some(travel + 2.0)], 50.0)
                .unwrap();
            let mut first = None;
            for k in 0..3 {
                let what = format!("travel Z{travel}, X{x:?} Y{y:?} run {k}");
                let p = m.probe(&ProbeRequest { x, y, method: None }).unwrap();
                let near = |a: (f64, f64), b: (f64, f64)| {
                    assert!(
                        (a.0 - b.0).abs() < 0.02 && (a.1 - b.1).abs() < 0.02,
                        "{what}: {a:?} {b:?}"
                    );
                };
                near(p.probe, bed);
                near(end_xy(&m), end);
                let z = m.position().toolhead[2].unwrap();
                assert!((z - travel).abs() < 0.01, "{what}: ends at Z{z}");
                let z = *first.get_or_insert(p.z);
                assert!((p.z - z).abs() < 0.01, "{what}: {} {z}", p.z);
                assert_eq!(last(&m).unwrap().z, p.z);
            }
        }
        m.shutdown().unwrap();
        sim.stop();
    }
}

/// A travel guard stop on the way back is an error, and the measurement
/// before it is not kept.
#[test]
fn a_guard_stop_on_the_way_back_leaves_no_last() {
    let cfg = ender_offset("back-guard");
    let o = so([30.0, 25.0, 12.0], [0.0; 3], BedSurface::default());
    let (m, sim) = bring_up(&cfg, &o);
    m.home(&[]).unwrap();
    m.move_to([Some(160.0), Some(90.0), Some(5.0)], 50.0)
        .unwrap();
    let req = ProbeRequest {
        x: Some(60.0),
        ..Default::default()
    };
    m.probe(&req).unwrap();
    m.move_to([Some(160.0), Some(90.0), None], 50.0).unwrap();
    // The bed level along the coil's way out, X160 Y110 to X60 Y90, and
    // 2.8 mm higher at the end of its way back, X60 Y110.
    let (a, b) = (0.028, -0.14);
    sim.set_bed_tilt([-(a * 60.0 + b * 90.0), a, b]);
    let e = m.probe(&req).unwrap_err().to_string();
    println!("{e}");
    assert!(
        e.contains("going back to X60 Y90 failed") && e.contains("eddy travel guard"),
        "{e}"
    );
    assert!(last(&m).is_none());
    assert_eq!(m.state(), State::Ready);
    assert!(m.guard_stop().is_some());
    let _ = m.shutdown();
    sim.stop();
}

/// Without X and Y the bed under the nozzle is measured: the coil comes to
/// where the nozzle stood, and the nozzle goes back there. Where the coil
/// cannot come, nothing moves.
#[test]
fn a_probe_without_a_point_measures_under_the_nozzle() {
    let cfg = ender_offset("under");
    let o = so([30.0, 25.0, 12.0], TILT, BedSurface::default());
    let (m, sim) = bring_up(&cfg, &o);
    let e = m.probe(&ProbeRequest::default()).unwrap_err();
    assert!(matches!(e, MachineError::NotHomed { .. }), "{e}");
    m.home(&[]).unwrap();
    let near = |a: (f64, f64), b: (f64, f64)| {
        assert!(
            (a.0 - b.0).abs() < 0.02 && (a.1 - b.1).abs() < 0.02,
            "{a:?} {b:?}"
        );
    };
    m.probe_point(100.0, 90.0).unwrap();
    let p = m.probe(&ProbeRequest::default()).unwrap();
    near(p.probe, (100.0, 90.0));
    near(p.nozzle, (100.0, 70.0));
    let want = expected(&o, p.probe, homed_bed_point(&cfg));
    assert!((p.z - want).abs() < 0.01, "{} {want}", p.z);
    near(end_xy(&m), (100.0, 90.0));
    // One axis given: the nozzle's X there, the bed's Y of now.
    m.probe_point(100.0, 70.0).unwrap();
    let p = m
        .probe(&ProbeRequest {
            x: Some(60.0),
            ..Default::default()
        })
        .unwrap();
    near(p.probe, (60.0, 70.0));
    near(end_xy(&m), (60.0, 70.0));
    // At the limit within a microstep, then out of reach.
    m.probe_point(100.0, 20.0).unwrap();
    near(
        m.probe(&ProbeRequest::default()).unwrap().nozzle,
        (100.0, 0.0),
    );
    m.probe_point(100.0, 10.0).unwrap();
    let before = sim.motor_steps();
    let e = m.probe(&ProbeRequest::default()).unwrap_err().to_string();
    println!("{e}");
    assert!(
        e.contains("cannot reach the bed under the nozzle") && e.contains("Y-10"),
        "{e}"
    );
    assert_no_motion(&sim, &before, "out of reach");
    assert!(last(&m).is_none());
    m.shutdown().unwrap();
    sim.stop();
}
