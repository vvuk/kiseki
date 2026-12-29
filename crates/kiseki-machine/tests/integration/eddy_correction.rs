// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The correction of a drifted eddy probe after a homing tap, on the
//! simulator in virtual time (`docs/eddy-probe.md` "Correction"): what it
//! puts right, what drops it, and what refuses it. That the triggers do not
//! see it is tested beside the code (`eddy_correction::tests`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use crate::tap::{cfg, error, opts, start, tap};
use common::*;
use kiseki_config::eddy_tap::TapConfig;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::{SimEddyProbeFault, SimNozzleContact};
use std::time::Duration;

/// The coil's frequency falls by this at every height, Hz: it then reads
/// too high, by more the higher it is.
const DRIFT: f64 = -2500.0;

pub(crate) fn drift(sim: &SimPrinter, hz: f64) {
    sim.eddy_probe().unwrap().lock().unwrap().spec.f_far += hz;
}

fn correction(m: &Machine) -> Option<EddyCorrection> {
    m.eddy_probe_session().unwrap().correction
}

/// How much higher the bed is at `p` than at `from`, on the tilt `t`.
fn rise(t: [f64; 3], from: (f64, f64), p: (f64, f64)) -> f64 {
    -(t[1] * (p.0 - from.0) + t[2] * (p.1 - from.1))
}

fn worst(v: impl Iterator<Item = f64>) -> f64 {
    v.fold(0.0, |a: f64, e| a.max(e.abs()))
}

/// The coil 15 mm beside the nozzle over a bed that slopes both ways.
#[test]
fn a_drifted_probe_measures_right_after_a_tap() {
    let mut c = cfg(|_| {});
    c.eddy_probe.as_mut().unwrap().offset = (15.0, 0.0);
    c.axes[2].homing.as_mut().unwrap().random_distance = 5.0;
    let tilt = [-0.0025 * 117.5 + 0.001 * 117.5, 0.0025, -0.001];
    let mut so = opts();
    so.bed_tilt = tilt;
    let (sim, m) = start(c, &so);
    drift(&sim, DRIFT);
    m.home(&[Axis::Z]).unwrap();
    assert_eq!(correction(&m), None);

    // The heights along the slope, against the bed point where Z is 0, and
    // the largest error of a mesh by each method.
    let measure = || {
        let zero = m.bed_mesh_calibrate_with(None, Some(MeshMethod::Static), &mut |_| {});
        let zero = zero.unwrap();
        let scan = m
            .bed_mesh_calibrate_with(None, Some(MeshMethod::Scan), &mut |_| {})
            .unwrap();
        let mesh = |b: &BedMesh| {
            worst((0..b.z.len()).map(|k| {
                let (i, j) = (k % b.count.0, k / b.count.0);
                let at = |lo: f64, hi: f64, i: usize, n: usize| {
                    lo + (hi - lo) * i as f64 / (n - 1) as f64
                };
                let p = (
                    at(b.min.0, b.max.0, i, b.count.0),
                    at(b.min.1, b.max.1, j, b.count.1),
                );
                b.z[k] - rise(tilt, b.reference, p)
            }))
        };
        let probe = worst(
            [(30.0, 60.0), (100.0, 117.5), (190.0, 200.0)]
                .map(|(x, y)| {
                    let p = m.probe_point(x, y).unwrap();
                    p.z - rise(tilt, zero.reference, p.probe)
                })
                .into_iter(),
        );
        (probe, mesh(&zero), mesh(&scan), scan.shift)
    };
    let before = measure();
    let notes = tap(&m).unwrap().pop().unwrap().notes;
    let c = correction(&m).unwrap();
    println!("{notes:?}");
    assert!(notes[1].contains(&c.to_string()), "{notes:?}");
    assert!(error(&sim, &m).abs() < 0.01, "{}", error(&sim, &m));
    let after = measure();
    println!("PROBE, static, scan, shift: {before:?} before, {after:?} after");
    assert!(before.0 > 0.03, "{before:?}");
    assert!(before.1 > 0.03 && before.2 > 0.03, "{before:?}");
    assert!(after.0 < 0.01, "{after:?}");
    assert!(after.1 < 0.01 && after.2 < 0.01, "{after:?}");
    // The mesh's reference point reads 0.
    assert!(after.3.abs() < 0.008, "{after:?}");

    // The status shows both heights.
    m.move_to([Some(80.0), Some(117.5), Some(2.5)], 50.0)
        .unwrap();
    let st = m.eddy_probe_status().unwrap();
    assert_eq!(st.correction, Some(c));
    let gap = sim.nozzle_gap().unwrap() + 15.0 * tilt[1];
    let shown = st.corrected.unwrap();
    println!("gap {gap:.4}, {}, {shown:.4}", st.reading.unwrap().unwrap());
    assert!((shown - gap).abs() < 0.01, "{shown} {gap}");
}

/// The first pass of a levelling procedure, `level`, after a tap: it goes
/// through the correction, up to the procedure's own homing by scan.
fn first_pass(mut c: PrinterConfig, mut so: SimOptions, level: fn(&Machine) -> Vec<PointProbe>) {
    let tilt = [-0.12, 0.0004, 0.0004];
    c.eddy_probe.as_mut().unwrap().tap = Some(TapConfig::default());
    so.bed_tilt = tilt;
    so.eddy_probe_spec
        .get_or_insert_with(Default::default)
        .contact = Some(SimNozzleContact::default());
    let (sim, m) = start(c, &so);
    drift(&sim, DRIFT / 2.0);
    tap(&m).unwrap();
    let at = sim.toolhead();
    assert!(correction(&m).is_some());
    let points = level(&m);
    assert!(points.len() >= 3);
    let e = worst(
        points
            .iter()
            .map(|p| p.z - rise(tilt, (at[0], at[1]), p.probe)),
    );
    println!("{e:.4} mm: {points:?}");
    assert!(e < 0.012, "{e}: {points:?}");
    assert_eq!(correction(&m), None, "homed by scan at the end");
}

#[test]
fn z_tilt_measures_right_after_a_tap() {
    first_pass(
        config("../sim/trident-eddy.kdl"),
        sim_opts([150.0, 150.0, 15.0]),
        |m| {
            let mut first = Vec::new();
            m.z_tilt_adjust(&mut |e| {
                if let ZTiltEvent::Probed { points, .. } = e
                    && first.is_empty()
                {
                    first.clone_from(points);
                }
            })
            .unwrap();
            first
        },
    );
}

#[test]
fn gantry_level_measures_right_after_a_tap() {
    let mut so = sim_opts([175.0, 150.0, 12.0]);
    so.motor_groups = true;
    let c = crate::gantry_level_eddy::cfg("correction", &[]);
    first_pass(c, so, |m| {
        let mut first = Vec::new();
        m.quad_gantry_level(&Default::default(), &mut |e| {
            if let GantryLevelEvent::Probed { points, .. } = e
                && first.is_empty()
            {
                first.clone_from(points);
            }
        })
        .unwrap();
        first
    });
}

/// Way `ways.start` to `ways.end` of losing Z's reference.
fn dropped_after(some: std::ops::Range<usize>) {
    let c = cfg(|_| {});
    let x = usize::from(c.axis(Axis::X).endstop.as_ref().unwrap().index);
    type Do<'a> = &'a dyn Fn(&SimPrinter, &Machine);
    let ways: [(&str, Do<'_>); 6] = [
        ("a scan homing", &|_, m| {
            m.home(&[Axis::Z]).unwrap();
        }),
        ("a failed X homing", &|s, m| {
            s.device(0)
                .set_input(x, kiseki_sim::InputSource::Level(false));
            m.home(&[Axis::X]).unwrap_err();
            assert_eq!(m.state(), State::Ready);
            assert_eq!((m.homed(), correction(m)), ([false; 3], None));
        }),
        ("a calibration", &|_, m| {
            m.eddy_probe_calibrate_start().unwrap();
        }),
        ("released motors", &|_, m| m.disable().unwrap()),
        ("a fault", &|s, m| {
            s.unplug_device(0);
            m.probe_point(100.0, 100.0).unwrap_err();
            assert!(matches!(m.state(), State::Faulted(_)));
        }),
        ("an emergency stop", &|_, m| m.emergency_stop("test")),
    ];
    for (what, act) in &ways[some] {
        let (sim, m) = start(c.clone(), &opts());
        drift(&sim, DRIFT);
        tap(&m).unwrap();
        assert!(correction(&m).is_some());
        // Homing X leaves Z's reference alone, and a mesh too.
        m.home(&[Axis::X]).unwrap();
        assert!(correction(&m).is_some());
        act(&sim, &m);
        assert_eq!(correction(&m), None, "after {what}");
        // Nor does it come back.
        if m.homed()[2] {
            let p = m.probe_point(100.0, 100.0).unwrap();
            assert!(p.z.abs() > 0.03, "after {what}: {p:?}");
            assert_eq!(correction(&m), None, "after {what}");
        }
    }
}

#[test]
fn homing_and_calibration_drop_the_correction() {
    dropped_after(0..3);
}

/// A tap that fails leaves what was in force: the homing with its Z 0, the correction, the tapped point and the bed mesh.
#[test]
fn a_failed_tap_keeps_the_homing_the_correction_and_the_mesh() {
    let (sim, m) = start(cfg(|_| {}), &opts());
    tap(&m).unwrap();
    m.bed_mesh_calibrate(&mut |_| {}).unwrap();
    let kept = |m: &Machine| {
        let s = m.eddy_probe_session().unwrap();
        (m.homed(), s.correction, s.tap_homed, m.bed_mesh())
    };
    let (was, off) = (kept(&m), error(&sim, &m));
    assert!(was.1.is_some() && was.2.is_some() && was.3.is_some());
    m.take_warnings();
    drift(&sim, -5500.0);
    let e = tap(&m).unwrap_err().to_string();
    assert!(e.contains("stay homed"), "{e}");
    assert_eq!(kept(&m), was);
    assert!((error(&sim, &m) - off).abs() < 0.01, "{off}");
    assert!(sim.nozzle_gap().unwrap() > 2.4);
    assert_eq!(m.take_warnings().len(), 1);
}

#[test]
fn a_stop_and_released_motors_drop_the_correction() {
    dropped_after(3..6);
}

/// Drift that no straight line can put right, and a coil that says the same
/// at every height: the homing fails, with Z up and not homed, as before.
#[test]
fn an_implausible_correction_fails_the_homing() {
    let (sim, m) = start(cfg(|_| {}), &opts());
    drift(&sim, -5500.0);
    let e = tap(&m).unwrap_err();
    println!("{e}");
    assert!(
        matches!(e, MachineError::Homing { axis: Axis::Z, .. }),
        "{e:?}"
    );
    let e = e.to_string();
    assert!(e.contains("too far from its calibration"), "{e}");
    assert!(e.contains("ks eddy start"), "{e}");
    assert_eq!(m.homed(), [true, true, false]);
    assert_eq!(m.state(), State::Ready);
    assert_eq!(correction(&m), None);
    assert!(sim.nozzle_gap().unwrap() > 2.4, "{:?}", sim.nozzle_gap());

    // The same with Z homed before: it keeps its Z 0, although the tap had
    // found another.
    let (sim, m) = start(cfg(|_| {}), &opts());
    drift(&sim, -5500.0);
    m.home(&[Axis::Z]).unwrap();
    let off = error(&sim, &m);
    assert!(off.abs() > 0.3, "{off}");
    let e = tap(&m).unwrap_err().to_string();
    assert!(e.contains("too far from its calibration"), "{e}");
    assert_eq!(m.homed(), [true; 3]);
    assert!((error(&sim, &m) - off).abs() < 0.01, "{off}");
}

/// Something goes wrong at the second or at the third reading.
fn trouble(some: std::ops::Range<usize>) {
    type Do<'a> = &'a (dyn Fn(&SimPrinter, &Machine) + Sync);
    let fault = |s: &SimPrinter, f| s.eddy_probe().unwrap().lock().unwrap().fault = f;
    let ways: [(&str, bool, Do<'_>); 7] = [
        ("bus", false, &|s, _| fault(s, SimEddyProbeFault::Bus)),
        ("silent", false, &|s, _| fault(s, SimEddyProbeFault::Silent)),
        ("far", false, &|s, _| fault(s, SimEddyProbeFault::Far)),
        ("stuck", false, &|s, _| fault(s, SimEddyProbeFault::Stuck)),
        ("abort", true, &|_, m| m.abort()),
        ("emergency stop", true, &|_, m| m.emergency_stop("test")),
        ("host loss", true, &|s, _| s.unplug_device(0)),
    ];
    for &(what, faults, act) in &ways[some] {
        for height in [2.5, 2.0] {
            // Frozen at the last height is the right value there; the others
            // are the same at either.
            if (height < 2.5) == matches!(what, "stuck" | "silent" | "far" | "host loss") {
                continue;
            }
            let (sim, m) = start(cfg(|_| {}), &opts());
            m.home(&[Axis::Z]).unwrap();
            let clock = m.clock().clone();
            let r = std::thread::scope(|s| {
                let watch = clock
                    .spawn_scoped(s, "watch", || {
                        // The contact, the way up to 3.5 mm, the reading.
                        let mut step = 0;
                        for _ in 0..60_000 {
                            let gap = sim.nozzle_gap().unwrap();
                            step += u32::from(match step {
                                0 => gap < 0.0,
                                1 => gap > 3.4,
                                _ => gap < height + 0.02,
                            });
                            if step == 3 {
                                act(&sim, &m);
                                return;
                            }
                            clock.sleep(Duration::from_millis(1));
                        }
                        panic!("no reading at {height}");
                    })
                    .unwrap();
                let r = tap(&m);
                watch.join().unwrap();
                r
            });
            let e = r.unwrap_err();
            println!("{what} at {height}: {e}");
            assert_eq!(m.homed(), [!faults; 3], "{what}");
            assert_eq!(correction(&m), None, "{what}");
            assert_eq!(matches!(m.state(), State::Faulted(_)), faults, "{what}");
            let gap = sim.nozzle_gap().unwrap();
            assert!(gap > if faults { 1.9 } else { 2.4 }, "{what}: {gap}");
        }
    }
}

#[test]
fn a_failing_sensor_during_the_three_readings_fails_the_homing() {
    trouble(0..4);
}

#[test]
fn a_stop_during_the_three_readings_faults() {
    trouble(4..7);
}
