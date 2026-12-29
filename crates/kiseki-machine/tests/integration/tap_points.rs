// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `METHOD=tap` of `PROBE`, the bed mesh, Z tilt and the quad gantry level on
//! the simulator, in virtual time (`docs/eddy-probe.md` "Probing by tap"):
//! the heights against the simulated bed with a drifted sensor and the coil
//! beside the nozzle, how near the nozzle comes to the bed on every travel,
//! what is refused before anything moves, and how a run ends that fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use crate::common;
use crate::tap::{cfg, error, opts, start, tap};
use common::*;
use kiseki_config::eddy_tap::TapConfig;
use kiseki_config::{Axis, PrinterConfig};
use kiseki_machine::sim::{BedSurface, SimOptions, SimPrinter};
use kiseki_machine::*;
use kiseki_sim::{SimEddyProbeSpec, SimNozzleContact};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const DRIFT: f64 = -2500.0;
const OFFSET: (f64, f64) = (15.0, 0.0);
const TILT: [f64; 3] = [-0.0025 * 117.5 + 0.001 * 117.5, 0.0025, -0.001];
const WARP: BedSurface = BedSurface {
    centre: (117.5, 117.5),
    radius: 110.0,
    bowl: 0.12,
    twist: 0.08,
    bumps: 0.0,
    bump_count: 0,
    bump_width: 60.0,
    bump_seed: 1,
};

fn drift(sim: &SimPrinter, hz: f64) {
    sim.eddy_probe().unwrap().lock().unwrap().spec.f_far += hz;
}

/// The coil reads the bed about half a millimetre too high from here on, so
/// the next descent ends above it.
fn blind(sim: &SimPrinter) {
    drift(sim, 6000.0);
}

/// The bed's height at `p` over the one at `from`.
fn height(o: &SimOptions, from: (f64, f64), p: (f64, f64)) -> f64 {
    let gap = |q: (f64, f64)| {
        o.bed_tilt[0] + o.bed_tilt[1] * q.0 + o.bed_tilt[2] * q.1 + o.bed_surface.gap(q.0, q.1)
    };
    gap(from) - gap(p)
}

fn ender() -> PrinterConfig {
    let mut c = cfg(|_| {});
    c.eddy_probe.as_mut().unwrap().offset = OFFSET;
    c
}

fn warped() -> SimOptions {
    SimOptions {
        bed_tilt: TILT,
        bed_surface: WARP,
        ..opts()
    }
}

/// A printer with a warped, sloping bed and a drifted probe, homed by scan.
fn bed() -> (SimPrinter, Machine, SimOptions) {
    let so = warped();
    let (sim, m) = start(ender(), &so);
    drift(&sim, DRIFT);
    m.home(&[Axis::Z]).unwrap();
    (sim, m, so)
}

fn probe(m: &Machine, at: Option<(f64, f64)>) -> Result<PointProbe, MachineError> {
    m.probe(&ProbeRequest {
        x: at.map(|p| p.0),
        y: at.map(|p| p.1),
        method: Some(ProbeMethod::Tap),
    })
}

fn mesh(
    m: &Machine,
    area: Option<MeshArea>,
    f: &mut dyn FnMut(&MeshEvent),
) -> Result<BedMesh, MachineError> {
    m.bed_mesh_calibrate_with(area, Some(MeshMethod::Tap), f)
}

fn worst(v: impl Iterator<Item = f64>) -> f64 {
    v.fold(0.0, |a: f64, e| a.max(e.abs()))
}

/// The largest error of a mesh against the bed.
fn mesh_error(o: &SimOptions, b: &BedMesh) -> f64 {
    worst((0..b.z.len()).map(|k| {
        let (i, j) = (k % b.count.0, k / b.count.0);
        b.z[k] - height(o, b.reference, b.point(i, j))
    }))
}

/// Run `f` while the nozzle's gap is watched every 2 ms: the smallest while
/// the toolhead moves in X or Y.
fn travelling<R>(sim: &SimPrinter, m: &Machine, f: impl FnOnce() -> R) -> (R, f64) {
    let clock = m.clock().clone();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let watch = clock
            .spawn_scoped(s, "watch", || {
                let (mut least, mut was) = (f64::INFINITY, sim.toolhead());
                for _ in 0..2_000_000 {
                    if done.load(Ordering::SeqCst) {
                        return least;
                    }
                    clock.sleep(Duration::from_millis(2));
                    let now = sim.toolhead();
                    if (now[0] - was[0]).hypot(now[1] - was[1]) > 1e-9 {
                        least = least.min(sim.nozzle_gap().unwrap());
                    }
                    was = now;
                }
                panic!("the run never ended");
            })
            .unwrap();
        let r = f();
        done.store(true, Ordering::SeqCst);
        (r, watch.join().unwrap())
    })
}

/// The heights are the bed's, whatever the probe reads.
#[test]
fn probe_by_tap_finds_the_bed_under_the_nozzle() {
    let (sim, m, so) = bed();
    // Where a contact reads the true height: what Z 0 is off by.
    let z0 = error(&sim, &m);
    assert!(z0.abs() > 0.02, "the drift moves Z 0: {z0}");
    let here = sim.toolhead();
    let mut errors = Vec::new();
    for at in [
        None,
        Some((60.0, 60.0)),
        Some((180.0, 150.0)),
        Some((100.0, 190.0)),
    ] {
        sim.reset_min_nozzle_gap();
        let p = probe(&m, at).unwrap();
        let q = at.unwrap_or((here[0], here[1]));
        assert!((p.probe.0 - q.0).hypot(p.probe.1 - q.1) < 0.02, "{p:?}");
        assert_eq!(
            (p.nozzle, p.kind, p.samples.len()),
            (p.probe, ProbeKind::Tap, 3)
        );
        let now = sim.toolhead();
        assert!(
            (now[0] - q.0).hypot(now[1] - q.1) < 0.02,
            "ends there: {now:?}"
        );
        assert!(sim.nozzle_gap().unwrap() > 2.4);
        assert!(
            (-0.25..0.0).contains(&sim.min_nozzle_gap()),
            "{}",
            sim.min_nozzle_gap()
        );
        // Z where the nozzle touches: the Z shown less the gap.
        errors.push(p.z - error(&sim, &m));
        assert_eq!(m.status().last_probe.unwrap().z, p.z);
    }
    println!(
        "Z 0 off by {z0:.4}, PROBE errors {errors:.4?}; {so:?}",
        so = so.bed_tilt
    );
    assert!(worst(errors.into_iter()) < 0.006);
}

/// A mesh in force stays, and the height does not depend on it.
#[test]
fn a_mesh_in_force_changes_no_tapped_height() {
    let (_sim, m, _) = bed();
    let at = Some((170.0, 170.0));
    let bare = probe(&m, at).unwrap().z;
    let scan = |m: &Machine| m.probe_point(155.0, 170.0).unwrap().z;
    let bare_scan = scan(&m);
    let held = mesh(&m, None, &mut |_| {}).unwrap();
    assert!(held.at(170.0, 170.0).abs() > 0.05);
    let with = probe(&m, at).unwrap().z;
    assert_eq!(m.bed_mesh(), Some((held.clone(), true)));
    println!("{bare:.4} {with:.4}");
    assert!((bare - with).abs() < 0.004, "{bare} {with}");
    assert!((bare_scan - scan(&m)).abs() < 0.004);
    // A tap that fails keeps it too.
    blind(&_sim);
    probe(&m, at).unwrap_err();
    assert_eq!(m.bed_mesh(), Some((held, true)));
}

/// Homed by scan and by tap, whole and in part: zero where Z is 0, and right
/// everywhere, where the drifted probe is not.
#[test]
fn a_mesh_by_tap_is_the_bed() {
    let (sim, m, so) = bed();
    let scanned = m
        .bed_mesh_calibrate_with(None, Some(MeshMethod::Static), &mut |_| {})
        .unwrap();
    sim.reset_min_nozzle_gap();
    let (r, near) = travelling(&sim, &m, || mesh(&m, None, &mut |_| {}));
    let b = r.unwrap();
    assert_eq!(b.reference, scanned.reference);
    let (s, t) = (mesh_error(&so, &scanned), mesh_error(&so, &b));
    println!(
        "static {s:.4}, tap {t:.4}, nearest travel {near:.3}, shift {:.4}",
        b.shift
    );
    assert!(s > 0.015 && t < 0.006, "{s} {t}");
    assert!(near > 1.5, "{near}");
    assert!(sim.min_nozzle_gap() > -0.25);
    // Compensated: Z 1 is as far off the bed everywhere.
    let gap = |x, y| {
        m.move_to([Some(x), Some(y), Some(1.0)], 100.0).unwrap();
        m.wait_idle().unwrap();
        sim.nozzle_gap().unwrap()
    };
    let g = [gap(40.0, 60.0), gap(117.0, 117.0), gap(180.0, 180.0)];
    println!("{g:.4?}");
    assert!(
        (g[0] - g[1]).abs() < 0.03 && (g[2] - g[1]).abs() < 0.03,
        "{g:?}"
    );

    tap(&m).unwrap();
    let zero = sim.toolhead();
    let area = ((60.0, 60.0), (120.0, 100.0));
    let b = mesh(&m, Some(area), &mut |_| {}).unwrap();
    assert!(b.count.0 * b.count.1 < scanned.z.len(), "{:?}", b.count);
    assert!((b.reference.0 - zero[0]).hypot(b.reference.1 - zero[1]) < 0.02);
    println!("part {:.4}, shift {:.4}", mesh_error(&so, &b), b.shift);
    assert!(mesh_error(&so, &b) < 0.006 && b.shift.abs() < 0.006);
    // Procedures leave no `last`.
    assert_eq!(m.status().last_probe.map(|p| p.z), None);
}

fn trident(so: &mut SimOptions) -> PrinterConfig {
    *so = sim_opts([150.0, 150.0, 15.0]);
    config("../sim/trident-eddy.kdl")
}

fn sv08(so: &mut SimOptions) -> PrinterConfig {
    *so = sim_opts([175.0, 150.0, 12.0]);
    so.motor_groups = true;
    crate::gantry_level_eddy::cfg("tap-points", &[])
}

type Level =
    fn(&Machine, Option<ProbeMethod>, &mut dyn FnMut(&[PointProbe])) -> Result<usize, MachineError>;

fn z_tilt(
    m: &Machine,
    how: Option<ProbeMethod>,
    f: &mut dyn FnMut(&[PointProbe]),
) -> Result<usize, MachineError> {
    m.z_tilt_adjust_with(how, &mut |e| {
        if let ZTiltEvent::Probed { points, .. } = e {
            f(points);
        }
    })
    .map(|r| r.rounds + r.coarse_steps)
}

fn gantry(
    m: &Machine,
    how: Option<ProbeMethod>,
    f: &mut dyn FnMut(&[PointProbe]),
) -> Result<usize, MachineError> {
    let p = GantryLevelParams {
        method: how,
        ..Default::default()
    };
    m.quad_gantry_level(&p, &mut |e| {
        if let GantryLevelEvent::Probed { points, .. } = e {
            f(points);
        }
    })
    .map(|r| r.rounds)
}

fn seen(so: &mut SimOptions) {
    so.eddy_probe_spec = Some(SimEddyProbeSpec {
        contact: Some(SimNozzleContact::default()),
        ..so.eddy_probe_spec.take().unwrap_or_default()
    });
}

/// How far the true gaps at `at` differ, each less the Z shown.
fn unlevel(sim: &SimPrinter, m: &Machine, at: &[(f64, f64)]) -> f64 {
    let v: Vec<f64> = at
        .iter()
        .map(|p| {
            m.move_to([Some(p.0), Some(p.1), Some(10.0)], 100.0)
                .unwrap();
            m.wait_idle().unwrap();
            error(sim, m)
        })
        .collect();
    v.iter().fold(f64::MIN, |a, b| a.max(*b)) - v.iter().fold(f64::MAX, |a, b| a.min(*b))
}

fn levels(make: fn(&mut SimOptions) -> PrinterConfig, change: fn(&mut SimOptions), level: Level) {
    let mut so = SimOptions::default();
    let mut c = make(&mut so);
    c.eddy_probe.as_mut().unwrap().tap = Some(TapConfig::default());
    seen(&mut so);
    change(&mut so);
    let (sim, m) = start(c, &so);
    drift(&sim, DRIFT / 2.0);
    m.home(&[Axis::Z]).unwrap();
    sim.reset_min_nozzle_gap();
    let mut at = Vec::new();
    let (r, near) = travelling(&sim, &m, || {
        level(&m, Some(ProbeMethod::Tap), &mut |p| {
            println!("{:.4?}", p.iter().map(|p| p.z).collect::<Vec<_>>());
            assert!(
                p.iter()
                    .all(|p| p.kind == ProbeKind::Tap && p.nozzle == p.probe)
            );
            at = p.iter().map(|p| p.probe).collect();
        })
    });
    let rounds = r.unwrap();
    let left = unlevel(&sim, &m, &at);
    println!(
        "{rounds} rounds, {left:.4} mm left, nearest travel {near:.3}, pressed {:.3}",
        -sim.min_nozzle_gap()
    );
    assert!(rounds > 0);
    assert!(left < 0.03, "{left}");
    assert!(near > 0.5, "{near}");
    assert!(sim.min_nozzle_gap() > -0.25, "{}", sim.min_nozzle_gap());
    assert_eq!(m.homed(), [true; 3]);
    // Homed by scan at the end: no tapped point, no correction.
    assert_eq!(m.eddy_probe_session().unwrap().correction, None);
}

#[test]
fn z_tilt_by_tap_levels_a_tilted_bed() {
    levels(trident, |o| o.bed_tilt = [-0.12, 0.0015, 0.001], z_tilt);
}

/// More than one correction can do: coarse steps first.
#[test]
fn z_tilt_by_tap_levels_a_strongly_tilted_bed() {
    levels(trident, |o| o.bed_tilt = [-0.05, 0.0037, -0.0031], z_tilt);
}

#[test]
fn gantry_level_by_tap_levels_a_twisted_gantry() {
    levels(sv08, |o| o.gantry_corners = [0.6, -0.4, 0.3, -0.5], gantry);
}

#[test]
fn gantry_level_by_tap_levels_a_strongly_tilted_gantry() {
    levels(sv08, |o| o.gantry_corners = [2.5, 1.0, -2.5, -1.0], gantry);
}

/// One of the commands, by tap.
type Do = fn(&Machine) -> Result<(), MachineError>;
const PROBE: Do = |m| probe(m, Some((100.0, 100.0))).map(|_| ());
const MESH: Do = |m| mesh(m, None, &mut |_| {}).map(|_| ());
const TILT_BY_TAP: Do = |m| z_tilt(m, Some(ProbeMethod::Tap), &mut |_| {}).map(|_| ());
const LEVEL: Do = |m| gantry(m, Some(ProbeMethod::Tap), &mut |_| {}).map(|_| ());

fn homed(
    make: fn(&mut SimOptions) -> PrinterConfig,
    t: Option<TapConfig>,
) -> (SimPrinter, Machine) {
    let mut so = SimOptions::default();
    let mut c = make(&mut so);
    c.eddy_probe.as_mut().unwrap().tap = t;
    seen(&mut so);
    let (sim, m) = start(c, &so);
    m.home(&[Axis::Z]).unwrap();
    (sim, m)
}

fn plain(so: &mut SimOptions) -> PrinterConfig {
    *so = opts();
    ender()
}

#[test]
fn refusals_before_anything_moves() {
    type Make = fn(&mut SimOptions) -> PrinterConfig;
    let all: [(&str, Make, Do); 4] = [
        ("probe", plain, PROBE),
        ("mesh", plain, MESH),
        ("z tilt", trident, TILT_BY_TAP),
        ("gantry", sv08, LEVEL),
    ];
    for (what, make, run) in all {
        let stays = |sim: &SimPrinter, m: &Machine, why: &str| {
            let before = sim.motor_steps();
            let e = run(m).unwrap_err();
            assert_eq!(sim.motor_steps(), before, "{what}: {why}");
            assert!(matches!(e, MachineError::Refused(_)), "{what}: {e:?}");
            assert!(e.to_string().contains(why), "{what}: {e}");
            assert_eq!((m.state(), m.homed()), (State::Ready, [true; 3]), "{what}");
            assert_eq!(m.bed_mesh(), None);
        };
        let (sim, m) = homed(make, None);
        stays(&sim, &m, "`tap` block");
        let (sim, m) = homed(make, Some(TapConfig::default()));
        let hotend = m
            .config()
            .heaters
            .iter()
            .find(|h| h.kind == kiseki_config::HeaterKind::Hotend)
            .map(|h| h.name.clone());
        if let Some(h) = hotend {
            m.set_temperature(&h, 200.0).unwrap();
            stays(&sim, &m, "target 200 C");
        }
        let (sim, m) = homed(
            make,
            Some(TapConfig {
                sensitivity: 1e9,
                ..Default::default()
            }),
        );
        stays(&sim, &m, "sensitivity");
    }
}

/// The nozzle has to get to the point, and the coil too.
#[test]
fn a_point_out_of_reach_is_refused_before_the_first() {
    let (sim, m) = homed(plain, Some(TapConfig::default()));
    let x = m.config().axis(Axis::X).clone();
    let before = sim.motor_steps();
    for (at, why) in [
        ((x.min + 5.0, 100.0), "the coil there"),
        ((x.max + 5.0, 100.0), "position"),
    ] {
        let e = probe(&m, Some(at)).unwrap_err().to_string();
        println!("{e}");
        assert!(at.0 > x.max || e.contains(why), "{e}");
    }
    // Under the nozzle, which stands where the coil cannot follow.
    m.move_to([Some(x.min + 2.0), Some(100.0), None], 100.0)
        .unwrap();
    m.wait_idle().unwrap();
    let there = sim.motor_steps();
    assert_ne!(there, before);
    let e = probe(&m, None).unwrap_err().to_string();
    assert!(e.contains("the coil there"), "{e}");
    assert_eq!(sim.motor_steps(), there);

    // Only the last column of the mesh, for the nozzle: whole and in part.
    let mut so = opts();
    let mut c = plain(&mut so);
    let max = c.bed_mesh.as_ref().unwrap().max.0;
    c.axes[0].max = max - 1.0;
    let (sim, m) = start(c, &so);
    m.home(&[Axis::Z]).unwrap();
    let before = sim.motor_steps();
    for area in [None, Some(((max - 40.0, 100.0), (max, 130.0)))] {
        let e = mesh(&m, area, &mut |_| {}).unwrap_err().to_string();
        assert!(
            e.contains("the nozzle there") && e.contains("nothing moved"),
            "{e}"
        );
        assert_eq!(sim.motor_steps(), before);
    }
    mesh(&m, Some(((60.0, 60.0), (90.0, 90.0))), &mut |_| {}).unwrap();
}

/// A failure at a later point: Z up, the point named, nothing applied.
#[test]
fn a_mesh_that_fails_on_the_way_changes_nothing() {
    let (sim, m, _) = bed();
    let part = Some(((60.0, 60.0), (90.0, 90.0)));
    let old = mesh(&m, part, &mut |_| {}).unwrap();
    let mut n = 0;
    let e = mesh(&m, None, &mut |_| {
        n += 1;
        if n == 3 {
            blind(&sim);
        }
    })
    .unwrap_err()
    .to_string();
    println!("{e}");
    assert_eq!(n, 3);
    assert!(
        e.contains("tapping at X") && e.contains("no contact"),
        "{e}"
    );
    assert!(e.contains("no mesh applied"), "{e}");
    assert_eq!((m.state(), m.homed()), (State::Ready, [true; 3]));
    assert!(sim.nozzle_gap().unwrap() > 2.0);
    assert_eq!(m.bed_mesh(), Some((old, true)));
}

/// In the second pass, after a correction: undone.
#[test]
fn a_levelling_that_fails_after_a_correction_undoes_it() {
    type Case = (
        fn(&mut SimOptions) -> PrinterConfig,
        fn(&mut SimOptions),
        Level,
    );
    let cases: [Case; 2] = [
        (trident, |o| o.bed_tilt = [-0.12, 0.0015, 0.001], z_tilt),
        (sv08, |o| o.gantry_corners = [0.6, -0.4, 0.3, -0.5], gantry),
    ];
    for (make, change, level) in cases {
        for passes in [0, 1] {
            let mut so = SimOptions::default();
            let mut c = make(&mut so);
            c.eddy_probe.as_mut().unwrap().tap = Some(TapConfig::default());
            seen(&mut so);
            change(&mut so);
            let (sim, m) = start(c, &so);
            m.home(&[Axis::Z]).unwrap();
            sim.reset_min_nozzle_gap();
            let mut at = Vec::new();
            let first = {
                if passes == 0 {
                    blind(&sim);
                }
                level(&m, Some(ProbeMethod::Tap), &mut |p| {
                    at.push(p.iter().map(|p| p.z).collect::<Vec<_>>());
                    blind(&sim);
                })
            };
            let e = first.unwrap_err().to_string();
            println!("{e}");
            assert_eq!(at.len(), passes);
            assert!(
                e.contains("tapping at X")
                    && (e.contains("no contact") || e.contains("does not follow Z")),
                "{e}"
            );
            assert!(
                e.contains(if passes == 0 {
                    "nothing was corrected"
                } else {
                    "undone"
                }),
                "{e}"
            );
            assert_eq!((m.state(), m.homed()), (State::Ready, [true; 3]));
            assert!(sim.nozzle_gap().unwrap() > 1.5, "{:?}", sim.nozzle_gap());
            // `max-press` and what the coil misjudges the bed by.
            assert!(sim.min_nozzle_gap() > -0.27, "{}", sim.min_nozzle_gap());
        }
    }
}

/// Between two points and on the way down in one.
#[test]
fn an_abort_and_an_emergency_stop_end_every_procedure() {
    type Make = fn(&mut SimOptions) -> PrinterConfig;
    let all: [(&str, Make, Do); 4] = [
        ("probe", plain, PROBE),
        ("mesh", plain, MESH),
        ("z tilt", trident, TILT_BY_TAP),
        ("gantry", sv08, LEVEL),
    ];
    for (what, make, run) in all {
        for gap in [1.0, 2.9] {
            for stop in [
                |m: &Machine| m.abort(),
                |m: &Machine| m.emergency_stop("test"),
            ] {
                let (sim, m) = homed(make, Some(TapConfig::default()));
                sim.reset_min_nozzle_gap();
                let clock = m.clock().clone();
                let r = std::thread::scope(|s| {
                    let t = clock
                        .spawn_scoped(s, "watch", || {
                            // 1.0: on the way down. 2.9: once back up from it.
                            let mut low = false;
                            for _ in 0..600_000 {
                                let g = sim.nozzle_gap().unwrap();
                                low |= g < 1.0;
                                if low && g >= gap || low && gap <= 1.0 {
                                    return stop(&m);
                                }
                                clock.sleep(Duration::from_millis(1));
                            }
                            panic!("{what}: never at {gap}");
                        })
                        .unwrap();
                    let r = run(&m);
                    t.join().unwrap();
                    r
                });
                assert!(matches!(r, Err(MachineError::Faulted(_))), "{what}: {r:?}");
                assert!(matches!(m.state(), State::Faulted(_)), "{what}");
                assert_eq!(m.bed_mesh(), None);
                let at = sim.toolhead();
                clock.sleep(Duration::from_secs(1));
                assert_eq!(sim.toolhead(), at, "{what}: still moving");
                if gap <= 1.0 {
                    assert!(
                        sim.min_nozzle_gap() > 0.5,
                        "{what}: {}",
                        sim.min_nozzle_gap()
                    );
                }
            }
        }
    }
}

/// `last` after success, a refusal, a failure and a procedure.
#[test]
fn last_is_the_last_tap() {
    let (sim, m) = homed(plain, Some(TapConfig::default()));
    let last = |m: &Machine| m.status().last_probe.map(|p| (p.kind, p.z));
    let p = probe(&m, Some((100.0, 100.0))).unwrap();
    assert_eq!(last(&m), Some((ProbeKind::Tap, p.z)));
    mesh(&m, Some(((60.0, 60.0), (90.0, 90.0))), &mut |_| {}).unwrap();
    assert_eq!(last(&m), Some((ProbeKind::Tap, p.z)), "a mesh leaves it");
    probe(&m, Some((-500.0, 100.0))).unwrap_err();
    assert_eq!(last(&m), None);
    probe(&m, Some((100.0, 100.0))).unwrap();
    blind(&sim);
    let e = probe(&m, Some((110.0, 100.0))).unwrap_err().to_string();
    assert!(
        e.contains("tapping at X110 Y100") && e.contains("no contact"),
        "{e}"
    );
    assert_eq!(last(&m), None);
    assert_eq!((m.state(), m.homed()), (State::Ready, [true; 3]));
}

type Stuck = (&'static str, fn(&mut SimOptions) -> PrinterConfig, f64, Do);

/// A command that taps, with a lift that is refused, as for a homing. The
/// link turns bad where the clock model is too poor by the lift.
fn could_not_lift(all: &[Stuck]) {
    for &(what, make, from, run) in all {
        let mut so = SimOptions::default();
        let mut c = make(&mut so);
        c.eddy_probe.as_mut().unwrap().tap = Some(TapConfig::default());
        crate::tap_safety::deaf(&mut c);
        seen(&mut so);
        let (sim, m) = start(c, &so);
        m.home(&[Axis::Z]).unwrap();
        crate::tap_safety::cannot_lift(what, &sim, &m, from, run);
    }
}

#[test]
fn a_procedure_whose_tap_could_not_lift_keeps_no_axis_homed() {
    could_not_lift(&[
        ("mesh", plain, 0.8, MESH),
        ("z tilt", trident, 0.8, TILT_BY_TAP),
        // Its first descents end above the bed.
        ("sensitivity", plain, -0.05, |m| {
            m.measure_tap_sensitivity(&mut |_| {}).map(|_| ())
        }),
    ]);
}

#[test]
fn a_gantry_level_whose_tap_could_not_lift_keeps_no_axis_homed() {
    could_not_lift(&[("gantry", sv08, 1.2, LEVEL)]);
}

/// The first corner lies higher than the travel height.
#[test]
fn a_tap_on_a_high_corner_that_could_not_lift_keeps_no_axis_homed() {
    let high = |so: &mut SimOptions| {
        let c = sv08(so);
        so.gantry_corners = [-4.2, -1.0, 4.2, 1.0];
        c
    };
    could_not_lift(&[("a high corner", high, 1.2, LEVEL)]);
}

/// A descent that is refused before it begins leaves the nozzle up: the axes
/// stay homed, and nothing says that it may be on the bed.
#[test]
fn a_descent_that_never_began_keeps_the_axes_homed() {
    let (sim, m) = homed(plain, Some(TapConfig::default()));
    let r = crate::tap_safety::on(
        &sim,
        &m,
        // In the first descent of several.
        |g| g < 1.2,
        |s, _| crate::tap_safety::jitter(s, 12),
        || m.measure_tap_sensitivity(&mut |_| {}),
    );
    let e = r.unwrap_err().to_string();
    println!("{e}, gap {:?}", sim.nozzle_gap());
    assert!(e.contains("for the descent"), "{e}");
    assert!(!e.contains("may be on the bed"), "{e}");
    assert!(sim.nozzle_gap().unwrap() > 2.9);
    assert_eq!(m.homed(), [true; 3]);
}

/// A tap that found nothing, and an abort in the lift after it: the error
/// says where the nozzle may be.
#[test]
fn an_abort_in_the_lift_after_a_failed_tap_warns_of_the_bed() {
    let homing: Do = |m| tap(m).map(|_| ());
    for (what, run) in [("homing", homing), ("probe", PROBE), ("mesh", MESH)] {
        let mut so = SimOptions::default();
        let mut c = plain(&mut so);
        c.eddy_probe.as_mut().unwrap().tap = Some(TapConfig::default());
        crate::tap_safety::deaf(&mut c);
        let (sim, m) = start(c, &so);
        m.home(&[Axis::Z]).unwrap();
        let mut low = 0.0f64;
        let lifting = |g: f64| {
            low = low.min(g);
            low < -0.1 && g > low + 0.02
        };
        let r = crate::tap_safety::on(&sim, &m, lifting, |_, m| m.abort(), || run(&m));
        let e = r.unwrap_err().to_string();
        println!("{what}: {e}");
        assert_eq!(e.matches("may be on the bed").count(), 1, "{what}: {e}");
        assert!(matches!(m.state(), State::Faulted(_)));
        assert_eq!(m.homed(), [false; 3]);
    }
}
